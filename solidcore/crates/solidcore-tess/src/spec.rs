//! The mesh path: a body meshed as a mesh in its own right, for mesh bodies, mesh export (STL,
//! OBJ, 3MF, PLY) and analysis meshers, never for display. Every face goes through constrained
//! Delaunay with an equilateral lattice of seeds, refinement for sag and side length, and
//! Ruppert shaping; it is slow by design.

use solidcore_record::{Vec3, brep};

use crate::hash::BitsMap;
use crate::mesher::{Purpose, Shape, Sides, plan_at};
use crate::{MeshTolerance, PlanStats, RefusedFace, Result, TessError, TessPlan};

/// The smallest angle the mesh path aims for unless asked otherwise (degrees).
pub const MESH_MIN_ANGLE: f64 = 25.0;

/// The largest smallest angle the mesh path takes (degrees): the bound of the Ruppert refinement
/// its 3D shaping runs (Delaunay refinement on the surface, a point at the 3D circumcentre of
/// each triangle sharper than the angle). Asked for more than about 30°, that refinement may not
/// end: each point it adds can make new triangles sharper than the angle. spade only makes the
/// first triangulation in (u, v), which the shaping then refines; this bound is the shaping's.
pub const MAX_MESH_MIN_ANGLE: f64 = 30.0;

/// How the mesh path ([`mesh()`]) meshes a body. Plain data: a size that varies from point to
/// point is passed to [`mesh()`] beside it, as a function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshSpec {
    /// The farthest a facet or an edge segment may stand off the surface or curve it stands for
    /// (mm), as [`MeshTolerance::chord`]: never finer than a millionth of the body.
    pub chord: f64,
    /// The longest triangle side asked (mm). `None`: a fifth of the body's extent (twice the
    /// largest distance of a vertex or an edge's point from their centroid), the longest side the
    /// display allows. A curved face takes less where its curvature asks for less.
    pub size: Option<f64>,
    /// The smallest angle Ruppert refinement aims for (degrees, more than 0 and at most
    /// [`MAX_MESH_MIN_ANGLE`]). A corner of the boundary sharper than it keeps its angle.
    pub min_angle: f64,
}

impl MeshSpec {
    /// `chord`, no size asked and [`MESH_MIN_ANGLE`].
    #[must_use]
    pub const fn chord(chord: f64) -> Self {
        MeshSpec {
            chord,
            size: None,
            min_angle: MESH_MIN_ANGLE,
        }
    }
}

/// The mesh of `b`, a body of size `size` (its box diagonal, as [`crate::plan`] takes it), to
/// `spec`, as a plan the CPU evaluates ([`TessPlan::evaluate`] for a mesh with each face's own
/// normals, [`TessPlan::welded`] for one whose faces share their vertices).
///
/// **Not for display**: for mesh bodies, mesh export (STL, OBJ, 3MF, PLY) and analysis meshers.
/// Every face, planar ones included, goes through constrained Delaunay in its own (u, v): seeds
/// of an equilateral lattice a side apart in 3D, refined where a triangle sags off the surface
/// by more than `spec.chord` or has a side longer than 1.5 times the side asked there, then
/// shaped by its triangles in 3D (Delaunay refinement on the surface: flips by the 3D angles,
/// and a point at the 3D circumcentre of each triangle sharper than `spec.min_angle`, longer
/// than asked or off the surface). It is slow by design; [`crate::plan`] is the display's.
///
/// A face's side is `spec.size` where its curvature asks for no less, and less where
/// `size_at` asks for less at a point (a value that is not finite and positive asks for nothing
/// there). Every edge is sampled once, its segments no longer than the side of either face it
/// bounds or than `size_at` asks at their middles, and both faces take its nodes, so the mesh
/// is closed wherever the B-rep is. Where shaping would add a point that encroaches on a
/// boundary side (Ruppert's rule), the side's edge takes a node at its middle instead, and every
/// face of the edge is planned again with it, until no face asks for one.
///
/// What the plan's stats name: [`PlanStats::unshaped`], each face left short of its shape (a
/// triangle sharper than `spec.min_angle`, or a bound that stopped the shaping: its points, the
/// rounds of splitting sides, a side on no edge kept whole), with its smallest angle in
/// 3D; [`PlanStats::over_tolerance`], faces limited by a bound or measured outside the chord
/// tolerance with a displaced shared boundary, as on the display path; and
/// [`PlanStats::edges_capped`], each edge a bound of its sampling stopped. Faces are planned in
/// parallel where there are several, each on its own, and collected in the record's order: the
/// plan is the same for any number of threads.
///
/// # Errors
/// [`TessError::Invalid`] for a `spec` out of range (a chord or size that is not a positive
/// length, an angle outside (0, [`MAX_MESH_MIN_ANGLE`]]). [`TessError::Failed`] naming the first
/// face that could not be planned at all and why ([`PlanStats::unmeshed`]); a face whose boundary
/// cannot be triangulated strictly is filled leniently once, as the display path fills it, and
/// named in [`PlanStats::lenient`] so the caller can report it.
pub fn mesh(
    b: &brep::Brep,
    spec: &MeshSpec,
    size: f64,
    size_at: Option<&(dyn Fn(Vec3) -> f64 + Sync)>,
) -> Result<(TessPlan, PlanStats)> {
    let positive = |x: f64| x.is_finite() && x > 0.0;
    if !positive(spec.chord) {
        return Err(TessError::Invalid(format!(
            "mesh: a chord of {} mm",
            spec.chord
        )));
    }
    if let Some(side) = spec.size
        && !positive(side)
    {
        return Err(TessError::Invalid(format!("mesh: a size of {side} mm")));
    }
    let angle_in_range = spec.min_angle > 0.0 && spec.min_angle <= MAX_MESH_MIN_ANGLE;
    if !angle_in_range {
        return Err(TessError::Invalid(format!(
            "mesh: a smallest angle of {} degrees, outside (0, {MAX_MESH_MIN_ANGLE}]",
            spec.min_angle
        )));
    }
    let (tol, _) = MeshTolerance::chord(spec.chord).rules(size);
    let field = size_at.map(|f| move |p: solidcore::Vec3| f(solidcore_convert::record_vec3(p)));
    let shape = Shape {
        min_angle: spec.min_angle,
        side: spec.size,
        sides: Sides::Split,
        size_at: field
            .as_ref()
            .map(|f| f as &(dyn Fn(solidcore::Vec3) -> f64 + Sync)),
    };
    let (plan, stats) = plan_at(b, tol, None, Purpose::Mesh(shape))?;
    if let Some(left_out) = stats.unmeshed.first() {
        return Err(TessError::Failed(format!(
            "mesh: face {}: {}",
            left_out.face, left_out.reason
        )));
    }
    Ok((plan, stats))
}

/// A plan's mesh with its faces joined ([`TessPlan::welded`]): one vertex for each point the
/// faces share.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeldedMesh {
    /// Vertex positions.
    pub positions: Vec<Vec3>,
    /// Triangles as vertex index triples (counter-clockwise seen from outside).
    pub triangles: Vec<[u32; 3]>,
    /// The B-rep face index of each triangle.
    pub tri_face: Vec<u32>,
    /// Each B-rep edge's nodes as vertex indices, in the record's edge order.
    pub edges: Vec<Vec<u32>>,
    /// Undirected edges used by more than two triangles, ascending by `(vertices[0],
    /// vertices[1])`: the mesh is not edge-manifold there (a face the record lists twice, two
    /// faces whose boundaries coincide exactly, or sheets meeting along one curve). Empty for a
    /// manifold mesh. At most [`MAX_REPORTED_EDGES`] are listed; `non_manifold_total` counts all
    /// of them. Welding itself never fails or changes a triangle because of this.
    pub non_manifold_edges: Vec<NonManifoldEdge>,
    /// How many undirected edges the mesh has with more than two uses.
    pub non_manifold_total: usize,
}

/// Most triangle and face ids one [`NonManifoldEdge`] lists.
const MAX_LISTED_TRIANGLES: usize = 8;
const MAX_LISTED_FACES: usize = 8;
/// Most non-manifold edges a [`WeldedMesh`] lists (all are counted, `non_manifold_total`).
const MAX_REPORTED_EDGES: usize = 1024;

/// One undirected edge of a welded mesh used by more than two triangles: a B-rep face listed
/// twice, two faces whose boundaries coincide exactly, or two sheets meeting along the same
/// curve. Reported by [`TessPlan::welded`]; never an error.
#[derive(Clone, Debug, PartialEq)]
pub struct NonManifoldEdge {
    /// The edge's vertices, ascending (indices into `WeldedMesh::positions`).
    pub vertices: [u32; 2],
    /// The endpoints `positions[vertices[0]]` and `positions[vertices[1]]` (mm).
    pub at: [Vec3; 2],
    /// How many triangles use the edge (3 or more).
    pub uses: u32,
    /// Uses one way (low to high vertex) less the other: 0 for copies traversed oppositely,
    /// ±uses for copies that all run the same way.
    pub net: i32,
    /// The triangles using it, ascending, at most [`MAX_LISTED_TRIANGLES`].
    pub triangles: Vec<u32>,
    /// Distinct `tri_face` values of those triangles, ascending, at most [`MAX_LISTED_FACES`].
    pub faces: Vec<u32>,
    /// How many distinct faces there are in all (listed or not).
    pub faces_total: u32,
}

/// What [`WeldedMesh::merge_coincident_triangles`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeReport {
    /// Whether the removal was committed; `false` leaves the mesh unchanged.
    pub applied: bool,
    /// How many triangles were removed.
    pub removed: usize,
    /// Their indices in the mesh as it came in, ascending, at most [`MAX_LISTED_TRIANGLES`].
    pub triangles: Vec<u32>,
    /// Why nothing was committed; `None` when `applied`.
    pub refused: Option<MergeRefusal>,
}

/// Why [`WeldedMesh::merge_coincident_triangles`] left the mesh alone.
#[derive(Clone, Debug, PartialEq)]
pub enum MergeRefusal {
    /// No two triangles share all three vertices: a genuine non-manifold fold, not a duplicate.
    NoDuplicates,
    /// A vertex triple has copies in neither a single orientation nor balanced counts (e.g. 2
    /// forward + 1 backward): which copy is the extra one cannot be decided safely.
    Ambiguous { triple: [u32; 3], forward: u32, backward: u32 },
    /// Removing the copies would leave no triangles.
    Empty,
    /// An edge still has more than two uses after the removal.
    StillNonManifold { vertices: [u32; 2], uses: u32 },
    /// An edge that had one or two uses before would change its use count or orientation: the
    /// removal would open the surface or leave a flipped pair.
    TouchesSurface { vertices: [u32; 2] },
}

impl TessPlan {
    /// The mesh with its faces joined, for formats and meshers that need the vertices shared:
    /// each face's boundary node (a shared edge node, at its exact position, bit for bit the
    /// same in every face that runs the edge) is one vertex however many faces run it, numbered
    /// where the first face in the record's order meets it, and every other point is its face's
    /// own. No normals: a face's are [`TessPlan::evaluate`]'s. Returns the mesh and the faces
    /// left out of it, each with why (the surface does not evaluate at one of its nodes), as
    /// [`TessPlan::evaluate`] leaves them out.
    ///
    /// # Errors
    /// [`TessError::TooManyVertices`] for a mesh with more vertices than a `u32` index names:
    /// none is numbered past `u32::MAX`, so no two vertices share an index.
    pub fn welded(&self) -> Result<(WeldedMesh, Vec<RefusedFace>)> {
        self.welded_with_parallel(self.parallel_eval())
    }

    pub(crate) fn welded_with_parallel(
        &self,
        parallel: bool,
    ) -> Result<(WeldedMesh, Vec<RefusedFace>)> {
        let evaluated = crate::par::map("face welding evaluation", &self.faces, parallel, |f| {
            let nodes = self.nodes(f);
            Ok((nodes.positions, nodes.failure))
        });
        let mut total_tris = 0usize;
        let mut est_verts = 0usize;
        let mut est_shared = 0usize;
        for (f, res) in self.faces.iter().zip(&evaluated) {
            if let Ok((positions, None)) = res {
                let nodes = positions.len();
                let valid = f
                    .triangles
                    .iter()
                    .filter(|t| t.iter().all(|&i| (i as usize) < nodes))
                    .count();
                total_tris = total_tris.saturating_add(valid);
                let shared_n = f.fixed.len().min(nodes);
                est_shared = est_shared.saturating_add(shared_n / 2);
                est_verts = est_verts.saturating_add(nodes - shared_n);
            }
        }
        let mut out = WeldedMesh::default();
        let _ = out
            .positions
            .try_reserve(est_verts.saturating_add(est_shared));
        let _ = out.triangles.try_reserve_exact(total_tris);
        let _ = out.tri_face.try_reserve_exact(total_tris);
        let _ = out.edges.try_reserve_exact(self.edges.len());
        let mut refused = Vec::new();
        // The shared nodes so far, by position bit for bit (-0.0 as 0.0). Only looked up: the
        // numbering follows the faces' order.
        let mut shared: BitsMap<[u64; 3], u32> = BitsMap::default();
        let _ = shared.try_reserve(est_shared);
        let key = |p: Vec3| [p.x, p.y, p.z].map(|x| (x + 0.0).to_bits());
        let push = |positions: &mut Vec<Vec3>, p: Vec3| -> Result<u32> {
            let i = vertex_index(positions.len())?;
            positions.push(p);
            Ok(i)
        };
        let shared_id = |shared: &mut BitsMap<[u64; 3], u32>,
                         positions: &mut Vec<Vec3>,
                         p: Vec3|
         -> Result<u32> {
            if let Some(id) = shared.get(&key(p)) {
                return Ok(*id);
            }
            let id = push(positions, p)?;
            shared.insert(key(p), id);
            Ok(id)
        };
        for (f, res) in self.faces.iter().zip(evaluated) {
            let (positions, failure) = match res {
                Ok(pair) => pair,
                Err(e) => {
                    refused.push(RefusedFace {
                        face: f.face as usize,
                        reason: e.to_string(),
                        at: f.fixed.first().copied(),
                    });
                    continue;
                }
            };
            if let Some(reason) = failure {
                refused.push(RefusedFace {
                    face: f.face as usize,
                    reason,
                    at: f.fixed.first().copied(),
                });
                continue;
            }
            let mut ids: Vec<u32> = Vec::with_capacity(positions.len());
            for (k, p) in positions.iter().enumerate() {
                let id = if k < f.fixed.len() {
                    shared_id(&mut shared, &mut out.positions, *p)?
                } else {
                    push(&mut out.positions, *p)?
                };
                ids.push(id);
            }
            for t in &f.triangles {
                let corner = |i: u32| ids.get(i as usize).copied();
                if let (Some(a), Some(b), Some(c)) = (corner(t[0]), corner(t[1]), corner(t[2])) {
                    out.triangles.push([a, b, c]);
                    out.tri_face.push(f.face);
                }
            }
        }
        for e in &self.edges {
            let line = e
                .iter()
                .map(|p| shared_id(&mut shared, &mut out.positions, *p))
                .collect::<Result<Vec<u32>>>()?;
            out.edges.push(line);
        }
        // Every undirected edge's uses, so a caller can name a face pair whose boundary
        // coincides (the analysis meshers refuse such a surface with only counts today).
        let (non_manifold, total) = edge_census(&out.triangles, &out.tri_face, &out.positions);
        out.non_manifold_edges = non_manifold;
        out.non_manifold_total = total;
        Ok((out, refused))
    }
}

/// Every undirected edge's (uses, net) over `triangles`: net counts a use from the lower vertex
/// to the higher +1 and the other way −1.
fn edge_tally(triangles: &[[u32; 3]]) -> BitsMap<(u32, u32), (u32, i32)> {
    let mut map: BitsMap<(u32, u32), (u32, i32)> = BitsMap::default();
    let _ = map.try_reserve(triangles.len() * 3 / 2);
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let e = map.entry((a.min(b), a.max(b))).or_insert((0, 0));
            e.0 = e.0.saturating_add(1);
            e.1 += if a < b { 1 } else { -1 };
        }
    }
    map
}

/// The undirected edges used by more than two triangles, ascending, and how many there are.
fn edge_census(triangles: &[[u32; 3]], tri_face: &[u32], positions: &[Vec3]) -> (Vec<NonManifoldEdge>, usize) {
    let tally = edge_tally(triangles);
    let mut keys: Vec<(u32, u32)> = tally.iter().filter(|(_, v)| v.0 > 2).map(|(k, _)| *k).collect();
    let total = keys.len();
    if keys.is_empty() {
        return (Vec::new(), 0);
    }
    keys.sort_unstable();
    keys.truncate(MAX_REPORTED_EDGES);
    let index: BitsMap<(u32, u32), usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let mut found: Vec<(Vec<u32>, crate::hash::BitsSet<u32>)> = (0..keys.len()).map(|_| (Vec::new(), crate::hash::BitsSet::default())).collect();
    for (ti, t) in triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if let Some(&i) = index.get(&(a.min(b), a.max(b)))
                && let Some((ids, faces)) = found.get_mut(i)
            {
                if ids.len() < MAX_LISTED_TRIANGLES {
                    ids.push(u32::try_from(ti).unwrap_or(u32::MAX));
                }
                faces.insert(tri_face.get(ti).copied().unwrap_or(u32::MAX));
            }
        }
    }
    let zero = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
    let edges = keys
        .iter()
        .zip(found)
        .map(|(&(lo, hi), (triangles, faces))| {
            let (uses, net) = tally.get(&(lo, hi)).copied().unwrap_or((0, 0));
            let mut faces: Vec<u32> = faces.into_iter().collect();
            faces.sort_unstable();
            let faces_total = u32::try_from(faces.len()).unwrap_or(u32::MAX);
            faces.truncate(MAX_LISTED_FACES);
            NonManifoldEdge {
                vertices: [lo, hi],
                at: [positions.get(lo as usize).copied().unwrap_or(zero), positions.get(hi as usize).copied().unwrap_or(zero)],
                uses,
                net,
                triangles,
                faces,
                faces_total,
            }
        })
        .collect();
    (edges, total)
}

/// The orientation parity of `tri` against its sorted vertex triple: `true` for an even
/// permutation (that is, one of the two ways a copy may run).
fn even_copy(tri: [u32; 3]) -> bool {
    let mut sorted = tri;
    sorted.sort_unstable();
    let pos = |v: u32| sorted.iter().position(|&s| s == v).unwrap_or(0);
    let inv = |a: usize, b: usize| (pos(tri[a]) > pos(tri[b])) as usize;
    (inv(0, 1) + inv(0, 2) + inv(1, 2)) % 2 == 0
}

impl WeldedMesh {
    /// Remove exact coincident copies of triangles — the repair for a face the B-rep lists
    /// twice. Two triangles pair only when their three vertices are the same ids; nothing is
    /// matched by distance, so no tolerance can eat a real thin wall. If every bucket is one
    /// orientation or balanced between the two, the redundant copies are removed and the result
    /// is accepted only if the edge census shows no regression; otherwise the mesh is left
    /// exactly as it was and [`MergeReport::refused`] says why. Never called by
    /// [`TessPlan::welded`] or [`crate::mesh`]: reporting is the default.
    pub fn merge_coincident_triangles(&mut self) -> MergeReport {
        let before = edge_tally(&self.triangles);
        if before.values().all(|v| v.0 <= 2) {
            return MergeReport { refused: Some(MergeRefusal::NoDuplicates), ..MergeReport::default() };
        }
        // By sorted vertex triple: how many copies run each way, and the first such triangle.
        let mut buckets: BitsMap<[u32; 3], (u32, u32, u32)> = BitsMap::default();
        for (i, t) in self.triangles.iter().enumerate() {
            let mut key = *t;
            key.sort_unstable();
            let slot = buckets.entry(key).or_insert((u32::try_from(i).unwrap_or(u32::MAX), 0, 0));
            if even_copy(*t) {
                slot.1 += 1;
            } else {
                slot.2 += 1;
            }
        }
        let mut remove: Vec<u32> = Vec::new();
        let mut buckets: Vec<([u32; 3], (u32, u32, u32))> = buckets.into_iter().collect();
        buckets.sort_unstable_by_key(|(k, _)| *k);
        for (triple, (first, forward, backward)) in buckets {
            if forward + backward < 2 {
                continue;
            }
            if forward == 0 || backward == 0 {
                // Copies that all run the same way: one is enough (its twin is redundant).
                let mut seen = false;
                for (i, t) in self.triangles.iter().enumerate() {
                    let mut key = *t;
                    key.sort_unstable();
                    if key == triple {
                        if seen {
                            remove.push(u32::try_from(i).unwrap_or(u32::MAX));
                        }
                        seen = true;
                    }
                }
                let _ = first;
            } else if forward == backward {
                // Oppositely run copies cancel: a face recorded twice, or an internal sheet.
                for (i, t) in self.triangles.iter().enumerate() {
                    let mut key = *t;
                    key.sort_unstable();
                    if key == triple {
                        remove.push(u32::try_from(i).unwrap_or(u32::MAX));
                    }
                }
            } else {
                return MergeReport { refused: Some(MergeRefusal::Ambiguous { triple, forward, backward }), ..MergeReport::default() };
            }
        }
        if remove.is_empty() {
            return MergeReport { refused: Some(MergeRefusal::NoDuplicates), ..MergeReport::default() };
        }
        remove.sort_unstable();
        let gone: std::collections::BTreeSet<u32> = remove.iter().copied().collect();
        let mut kept = Vec::with_capacity(self.triangles.len().saturating_sub(gone.len()));
        let mut kept_face = Vec::with_capacity(kept.capacity());
        for (i, t) in self.triangles.iter().enumerate() {
            if !gone.contains(&u32::try_from(i).unwrap_or(u32::MAX)) {
                kept.push(*t);
                kept_face.push(self.tri_face.get(i).copied().unwrap_or(u32::MAX));
            }
        }
        if kept.is_empty() {
            return MergeReport { refused: Some(MergeRefusal::Empty), ..MergeReport::default() };
        }
        let after = edge_tally(&kept);
        for (&key, &(uses, net)) in &after {
            let now = (uses, net);
            match before.get(&key).copied() {
                None => {
                    let vertices = [key.0, key.1];
                    return MergeReport { refused: Some(MergeRefusal::TouchesSurface { vertices }), ..MergeReport::default() };
                }
                Some((uses0, _)) if uses0 > 2 => {
                    if !((uses == 2 && net == 0) || uses == 0) {
                        let vertices = [key.0, key.1];
                        return MergeReport { refused: Some(MergeRefusal::TouchesSurface { vertices }), ..MergeReport::default() };
                    }
                }
                Some(before_now) => {
                    if now != before_now && uses != 0 {
                        let vertices = [key.0, key.1];
                        return MergeReport { refused: Some(MergeRefusal::TouchesSurface { vertices }), ..MergeReport::default() };
                    }
                }
            }
            if uses > 2 {
                return MergeReport { refused: Some(MergeRefusal::StillNonManifold { vertices: [key.0, key.1], uses }), ..MergeReport::default() };
            }
        }
        let listed: Vec<u32> = remove.iter().copied().take(MAX_LISTED_TRIANGLES).collect();
        let removed = remove.len();
        self.triangles = kept;
        self.tri_face = kept_face;
        let (non_manifold, total) = edge_census(&self.triangles, &self.tri_face, &self.positions);
        self.non_manifold_edges = non_manifold;
        self.non_manifold_total = total;
        MergeReport { applied: true, removed, triangles: listed, refused: None }
    }
}

/// The index of the vertex after `numbered` others, or [`TessError::TooManyVertices`] where a
/// `u32` cannot name it.
fn vertex_index(numbered: usize) -> Result<u32> {
    u32::try_from(numbered).map_err(|_| TessError::TooManyVertices {
        vertices: numbered.saturating_add(1),
    })
}

#[cfg(test)]
mod welded_tests {
    use super::*;

    /// The vertex past `u32::MAX` is an error naming the count, not a second vertex numbered
    /// `u32::MAX` (as the index was capped before). Only where `usize` holds a count past
    /// `u32::MAX` (64-bit targets): on 32-bit ones no such count exists.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_vertex_past_u32_max_is_an_error_not_a_capped_index() {
        assert_eq!(vertex_index(0), Ok(0));
        assert_eq!(vertex_index(u32::MAX as usize), Ok(u32::MAX));
        let past = u32::MAX as usize + 1;
        assert_eq!(
            vertex_index(past),
            Err(TessError::TooManyVertices { vertices: past + 1 })
        );
        let message = vertex_index(past).unwrap_err().to_string();
        assert!(message.contains(&u32::MAX.to_string()), "{message}");
    }

    #[test]
    fn parallel_welded_matches_serial_bit_for_bit() {
        use crate::{EvalSurface, FacePlan};
        use solidcore::Vec3 as K;

        let w = std::f64::consts::FRAC_1_SQRT_2;
        let nurbs = EvalSurface::nurbs(
            [2, 1],
            [vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
            [3, 2],
            vec![
                [1.0, 0.0, 0.0, 1.0],
                [w, w, 0.0, w],
                [0.0, 1.0, 0.0, 1.0],
                [1.0, 0.0, 2.0, 1.0],
                [w, w, 2.0 * w, w],
                [0.0, 1.0, 2.0, 1.0],
            ],
        );
        let degenerate = EvalSurface::Plane {
            origin: K::ZERO,
            du: K::ZERO,
            dv: K::ZERO,
        };
        let shared_a = Vec3::new(1.0, 0.0, 0.0);
        let shared_b = Vec3::new(0.0, 1.0, 0.0);
        let grid_uv: Vec<[f64; 2]> = (0..64u32)
            .map(|k| [f64::from(k % 8) / 7.0, f64::from(k / 8) / 7.0])
            .collect();
        let mut tris = Vec::new();
        for r in 0..7u32 {
            for c in 0..7u32 {
                let i = r * 8 + c;
                tris.push([i, i + 1, i + 8]);
                tris.push([i + 1, i + 9, i + 8]);
            }
        }
        let mut faces = Vec::new();
        for fi in 0..8u32 {
            faces.push(FacePlan {
                face: fi,
                surface: Some(u32::from(fi == 4)),
                uv: grid_uv.clone(),
                fixed: vec![shared_a, shared_b],
                normals: vec![],
                flip: false,
                triangles: tris.clone(),
                poles: vec![],
            });
        }
        let plan = TessPlan {
            surfaces: vec![nurbs, degenerate],
            faces,
            edges: vec![vec![shared_a, shared_b]],
            edge_faces: vec![vec![0, 1]],
        };
        assert!(plan.parallel_eval());
        let (serial_mesh, serial_refused) = plan.welded_with_parallel(false).unwrap();
        let (par_mesh, par_refused) = plan.welded_with_parallel(true).unwrap();
        let (auto_mesh, auto_refused) = plan.welded().unwrap();
        assert_eq!(serial_refused.len(), 1);
        assert_eq!(serial_refused[0].face, 4);
        assert_eq!(serial_refused, par_refused);
        assert_eq!(serial_refused, auto_refused);
        let bits = |vs: &[Vec3]| -> Vec<[u64; 3]> {
            vs.iter()
                .map(|v| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()])
                .collect()
        };
        for other in [&par_mesh, &auto_mesh] {
            assert_eq!(bits(&serial_mesh.positions), bits(&other.positions));
            assert_eq!(serial_mesh.triangles, other.triangles);
            assert_eq!(serial_mesh.tri_face, other.tri_face);
            assert_eq!(serial_mesh.edges, other.edges);
            assert_eq!(serial_mesh.non_manifold_edges, other.non_manifold_edges);
            assert_eq!(serial_mesh.non_manifold_total, other.non_manifold_total);
        }
    }

    /// A welded mesh over `positions` with `triangles` on face 0 each, census filled in.
    fn welded(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> WeldedMesh {
        let tri_face = vec![0; triangles.len()];
        let (non_manifold_edges, non_manifold_total) = edge_census(&triangles, &tri_face, &positions);
        WeldedMesh { positions, triangles, tri_face, edges: Vec::new(), non_manifold_edges, non_manifold_total }
    }

    fn point(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3 { x, y, z }
    }

    /// Two faces sharing one boundary edge, each with a triangle on either side of it: the edge
    /// is used by four triangles (the P0-7 fold), and it is named with its faces and count.
    #[test]
    fn a_fold_between_two_faces_reports_one_four_triangle_edge() {
        use crate::{EvalSurface, FacePlan};
        use solidcore::Vec3 as K;

        let (p0, p1) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0));
        let plane = EvalSurface::Plane { origin: K::ZERO, du: K { x: 1.0, y: 0.0, z: 0.0 }, dv: K { x: 0.0, y: 1.0, z: 0.0 } };
        let face = |fi: u32, dv: f64| FacePlan {
            face: fi,
            surface: Some(0),
            uv: vec![[0.0, 0.0], [1.0, 0.0], [0.0, dv], [1.0, dv]],
            fixed: vec![p0, p1],
            normals: vec![],
            flip: false,
            triangles: vec![[0, 2, 1], [0, 1, 3]],
            poles: vec![],
        };
        let plan = TessPlan { surfaces: vec![plane], faces: vec![face(0, 1.0), face(1, -1.0)], edges: vec![vec![p0, p1]], edge_faces: vec![vec![0, 1]] };
        let (mesh, refused) = plan.welded().unwrap();
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(mesh.non_manifold_total, 1, "{:?}", mesh.non_manifold_edges);
        let e = &mesh.non_manifold_edges[0];
        assert_eq!(e.uses, 4, "{e:?}");
        assert_eq!((e.net, e.faces_total), (0, 2), "{e:?}");
        assert_eq!(e.faces, vec![0, 1], "{e:?}");
        assert_eq!(e.triangles.len(), 4, "{e:?}");
        // The merged repair has nothing exact to pair here: the fold is genuine.
        let mut mesh = mesh;
        let report = mesh.merge_coincident_triangles();
        assert!(!report.applied && report.refused == Some(MergeRefusal::NoDuplicates), "{report:?}");
        assert_eq!(mesh.non_manifold_total, 1);
    }

    /// Two coincident faces (all four corners shared) report every edge between them.
    #[test]
    fn two_coincident_faces_report_every_edge_between_them() {
        use crate::{EvalSurface, FacePlan};
        use solidcore::Vec3 as K;

        let corners = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 0.0)];
        let plane = EvalSurface::Plane { origin: K::ZERO, du: K { x: 1.0, y: 0.0, z: 0.0 }, dv: K { x: 0.0, y: 1.0, z: 0.0 } };
        let face = |fi: u32| FacePlan {
            face: fi,
            surface: Some(0),
            uv: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
            fixed: corners.to_vec(),
            normals: vec![],
            flip: false,
            triangles: vec![[0, 2, 1], [0, 1, 3]],
            poles: vec![],
        };
        let plan = TessPlan { surfaces: vec![plane], faces: vec![face(0), face(1)], edges: vec![], edge_faces: vec![] };
        let (mesh, refused) = plan.welded().unwrap();
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(mesh.non_manifold_total, 1, "{:?}", mesh.non_manifold_edges);
        let e = &mesh.non_manifold_edges[0];
        assert_eq!((e.vertices, e.uses, e.net, e.faces.clone()), ([0, 1], 4, 0, vec![0, 1]), "{e:?}");
        assert_eq!(e.triangles, vec![0, 1, 2, 3], "{e:?}");
    }

    /// A closed manifold mesh reports nothing.
    #[test]
    fn a_manifold_weld_reports_no_non_manifold_edges() {
        let v = vec![point(0.0, 0.0, 0.0), point(1.0, 0.0, 0.0), point(0.0, 1.0, 0.0), point(0.0, 0.0, 1.0)];
        let t = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]];
        let mesh = welded(v, t);
        assert_eq!(mesh.non_manifold_total, 0, "{:?}", mesh.non_manifold_edges);
    }

    /// Two tetrahedra glued along one face the record lists twice: three 4-triangle edges, and
    /// the exact duplicate face pair is removed, leaving the closed double cone.
    #[test]
    fn merging_removes_a_shared_face_the_record_lists_twice() {
        let (a, b, c, d, e) = (
            point(0.0, 0.0, 0.0),
            point(1.0, 0.0, 0.0),
            point(0.0, 1.0, 0.0),
            point(0.0, 0.0, 1.0),
            point(0.0, 0.0, -1.0),
        );
        let v = vec![a, b, c, d, e];
        let t = vec![[0, 1, 3], [1, 2, 3], [2, 0, 3], [0, 2, 1], [0, 4, 1], [2, 1, 4], [2, 4, 0], [0, 1, 2]];
        let mut mesh = welded(v, t);
        assert_eq!(mesh.non_manifold_total, 3, "{:?}", mesh.non_manifold_edges);
        let report = mesh.merge_coincident_triangles();
        assert!(report.applied, "{report:?}");
        assert_eq!(report.removed, 2, "{report:?}");
        assert_eq!(mesh.triangles.len(), 6, "{:?}", mesh.triangles);
        assert_eq!(mesh.non_manifold_total, 0, "{:?}", mesh.non_manifold_edges);
    }
}
