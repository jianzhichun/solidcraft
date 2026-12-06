//! Tightening a boundary side of a surface that is close to singular into an exactly singular
//! one, when a certificate bounds how far the surface moves.
//!
//! A face of a B-rep may end in a side whose control row is not one point but a short stretch:
//! the surface narrows to within the vertex tolerance there, and the kernel's pole classifier
//! calls its nodes poles (within a reach), yet their 3D points differ. The triangulation then
//! meets the side as a run of distinct points, and the cap logic that treats a pole as one point
//! cannot fan it. Moving that row's control points onto one point makes the side exactly singular
//! (SMLib's "collapse to an exact pole") and the run one point, at the cost of moving the surface
//! by at most the certificate below.
//!
//! The certificate is the convex-combination bound of the import-side pole tightening: with every
//! weight of the net finite, non-zero and of one sign, a rational surface point is a convex
//! combination of its control points, so moving the row to `c` moves every point by at most
//! `max_k |P_k - c|`. Only clamped ends whose face parameter box reaches them are considered;
//! closed directions, interior knot lines, nets of mixed weights and nets whose row is not
//! narrower than the budget are left as they are.

use solidcore::Vec3;
use solidcore::eval::plan::EvalSurface;

use super::surface::Params;

/// How much narrower than the budget a face's other rows must be for the side to be a pole
/// rather than a thin strip (SMLib's `width <= 10 * tol` guard, mirrored).
const NARROWNESS: f64 = 10.0;
/// Most sides one face is tightened on (one per parameter direction, at most both ends of one).
const MAX_TIGHTENED_SIDES: usize = 2;
/// The unit roundoff used by the certified bounds (`2^-53`).
const U: f64 = f64::EPSILON / 2.0;
/// `γ_n = n·u / (1 − n·u)` at `n = 12`, from the distance bound `|ê| <= γ_n |e|`.
const GAMMA_12: f64 = 12.0 * U / (1.0 - 12.0 * U);
/// A weight below this fraction of the net's largest is not certified non-zero.
const WEIGHT_FLOOR: f64 = 64.0 * U;
/// How far a parameter box may miss a knot end and still count as reaching it.
const PARAM_ULPS: f64 = 64.0 * U;
/// Whether tightening runs at all (the rollback switch).
const POLE_TIGHTEN: bool = true;

/// A boundary side made exactly singular: `side` is the parameter held (0 = u, 1 = v), `end` the
/// low (0) or high (1) end of its range, `at` the knot value there, `point` the pole, and
/// `moved` the largest displacement the certificate allows (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TightenedSide {
    pub(crate) side: usize,
    pub(crate) end: usize,
    pub(crate) at: f64,
    pub(crate) point: Vec3,
    pub(crate) moved: f64,
}

/// The sides of `s` that can be made exactly singular within `budget` mm; those found are
/// applied to `s` before returning. `params` is how the face's record parameters map onto the
/// evaluator's (only [`Params::Same`] surfaces are splines whose control net is the record's);
/// `domain` is the face's parameter box; `vertices` are the face's boundary vertices in 3D.
pub(crate) fn sides(
    s: &mut EvalSurface,
    params: Params,
    domain: [[f64; 2]; 2],
    budget: f64,
    vertices: &[Vec3],
) -> Vec<TightenedSide> {
    if !POLE_TIGHTEN || params != Params::Same || !(budget.is_finite() && budget > 0.0) {
        return Vec::new();
    }
    let (degree, knots, count, closed, ctrl) = match s {
        EvalSurface::Nurbs {
            degree,
            knots,
            count,
            ctrl,
            closed,
        } => (*degree, knots.clone(), *count, *closed, ctrl.clone()),
        _ => return Vec::new(),
    };
    if ctrl.len() != count[0].saturating_mul(count[1]) {
        return Vec::new();
    }
    // One sign, non-zero, finite: the convex-combination bound needs a positive denominator.
    let max_w = ctrl
        .iter()
        .map(|c| c[3].abs())
        .filter(|w| w.is_finite())
        .fold(0.0f64, f64::max);
    if !(max_w > 0.0)
        || ctrl.iter().any(|c| !c[3].is_finite() || c[3].abs() <= WEIGHT_FLOOR * max_w)
        || !(ctrl.iter().all(|c| c[3] > 0.0) || ctrl.iter().all(|c| c[3] < 0.0))
    {
        return Vec::new();
    }
    let index = |side: usize, row: usize, k: usize| {
        if side == 0 {
            k * count[0] + row
        } else {
            row * count[0] + k
        }
    };
    let point = |h: [f64; 4]| Vec3::new(h[0] / h[3], h[1] / h[3], h[2] / h[3]);
    // The certified spread of one control row along the line direction.
    let row_spread = |side: usize, row: usize| -> f64 {
        let n = count[1 - side];
        let ps: Vec<Vec3> = (0..n).map(|k| point(ctrl[index(side, row, k)])).collect();
        let c = ps.iter().fold(Vec3::ZERO, |a, p| a + *p) * (1.0 / n as f64);
        ps.iter()
            .map(|p| p.distance(c) + GAMMA_12 * p.length().max(c.length()))
            .fold(0.0f64, f64::max)
    };
    struct Candidate {
        side: usize,
        end: usize,
        at: f64,
        point: Vec3,
        moved: f64,
        spread: f64,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for side in 0..2 {
        if closed[side] {
            continue;
        }
        let p = degree[side];
        let n = count[side];
        let k = &knots[side];
        for end in 0..2 {
            // Clamped ends only: the low end has p + 1 equal leading knots, the high end as many
            // trailing ones (an interior knot line or a periodic end has neither).
            let clamped = match end {
                0 => k.get(0..=p).is_some_and(|w| w.windows(2).all(|a| a[0] == a[1])),
                _ => k.get(n..=n + p).is_some_and(|w| w.windows(2).all(|a| a[0] == a[1])),
            };
            if !(clamped && n > p) {
                continue;
            }
            let at = if end == 0 { k[p] } else { k[n] };
            let edge = if end == 0 { domain[side][0] } else { domain[side][1] };
            if !(at.is_finite() && (edge - at).abs() <= PARAM_ULPS * at.abs().max(1.0)) {
                continue;
            }
            let row = if end == 0 { 0 } else { n - 1 };
            let spread = row_spread(side, row);
            if !spread.is_finite() || spread > budget {
                continue;
            }
            // A row already at one point is an exact pole: the classifier names it as it is, and
            // recording a tightened side would make the plan report it as one.
            let ps: Vec<Vec3> = (0..count[1 - side]).map(|j| point(ctrl[index(side, row, j)])).collect();
            let scale = ps.iter().map(|p| p.length()).fold(1.0f64, f64::max);
            if ps.iter().all(|p| p.distance(ps[0]) <= 1e-12 * scale) {
                continue;
            }
            // A face that is narrow all the way through is a sliver, not a pole: leave it to the
            // sliver path.
            let width = (0..n).map(|r| row_spread(side, r)).fold(0.0f64, f64::max);
            if !(width > NARROWNESS * budget) {
                continue;
            }
            // The pole point: a boundary vertex within the budget of the whole row, else the
            // row's centroid (whose spread is already within the budget).
            let mut best: Option<(f64, Vec3)> = None;
            for v in vertices {
                let far = (0..count[1 - side])
                    .map(|j| {
                        let q = point(ctrl[index(side, row, j)]);
                        q.distance(*v) + GAMMA_12 * q.length().max(v.length())
                    })
                    .fold(0.0f64, f64::max);
                if far <= budget && best.is_none_or(|(b, _)| far < b) {
                    best = Some((far, *v));
                }
            }
            let (moved, c) = match best {
                Some((far, v)) => (far, v),
                None => {
                    let nline = count[1 - side];
                    let ps: Vec<Vec3> = (0..nline).map(|j| point(ctrl[index(side, row, j)])).collect();
                    let cen = ps.iter().fold(Vec3::ZERO, |a, q| a + *q) * (1.0 / nline as f64);
                    (spread, cen)
                }
            };
            if !moved.is_finite() || moved > budget {
                continue;
            }
            candidates.push(Candidate {
                side,
                end,
                at,
                point: c,
                moved,
                spread,
            });
        }
    }
    // One side a direction first (its narrower end), then a second end of one side only when it
    // is a different pole and a slot remains.
    candidates.sort_by(|a, b| a.side.cmp(&b.side).then(a.spread.total_cmp(&b.spread)));
    let mut chosen: Vec<Candidate> = Vec::new();
    for side in 0..2 {
        if let Some(k) = candidates.iter().position(|c| c.side == side) {
            if chosen.len() < MAX_TIGHTENED_SIDES {
                chosen.push(candidates.remove(k));
            }
        }
    }
    for c in candidates {
        if chosen.len() >= MAX_TIGHTENED_SIDES {
            break;
        }
        if chosen.iter().any(|x| x.side == c.side && x.end == c.end) {
            continue;
        }
        if chosen.iter().any(|x| x.side == c.side && x.point.distance(c.point) <= NARROWNESS * budget) {
            continue;
        }
        chosen.push(c);
    }
    if chosen.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(chosen.len());
    let mut ctrl = ctrl;
    for c in chosen {
        let n = count[c.side];
        let row = if c.end == 0 { 0 } else { n - 1 };
        for j in 0..count[1 - c.side] {
            let i = index(c.side, row, j);
            let w = ctrl[i][3];
            ctrl[i] = [c.point.x * w, c.point.y * w, c.point.z * w, w];
        }
        out.push(TightenedSide {
            side: c.side,
            end: c.end,
            at: c.at,
            point: c.point,
            moved: c.moved,
        });
    }
    *s = EvalSurface::nurbs(degree, knots, count, ctrl);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit5() -> Vec<f64> {
        vec![0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0]
    }
    fn unit3() -> Vec<f64> {
        vec![0.0, 0.0, 0.5, 1.0, 1.0]
    }

    /// A 5 x 3 net whose v = 0 row is a short stretch (its points within 5e-4 mm of the origin),
    /// widening along v: a near-singular side, not a thin strip.
    fn near_singular(spread: f64) -> EvalSurface {
        let mut ctrl = Vec::with_capacity(15);
        for j in 0..3 {
            for i in 0..5 {
                let w = if j == 1 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                let (x, y, z) = match j {
                    0 => (spread * (i as f64 / 4.0), spread * 0.5, 0.0),
                    1 => (i as f64 * 0.5, 1.0, 0.0),
                    _ => (i as f64 * 0.5, 2.0, 0.0),
                };
                ctrl.push([x * w, y * w, z * w, w]);
            }
        }
        EvalSurface::nurbs([1, 1], [unit5(), unit3()], [5, 3], ctrl)
    }

    #[test]
    fn a_near_singular_swept_side_is_made_exactly_singular_within_the_budget() {
        let mut s = near_singular(4e-4);
        let before = s.clone();
        let pole = Vec3::new(0.0, 0.0, 0.0);
        let tightened = sides(&mut s, Params::Same, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[pole]);
        assert_eq!(tightened.len(), 1, "{tightened:?}");
        let t = tightened[0];
        assert_eq!((t.side, t.end), (1, 0), "{t:?}");
        assert!(t.moved <= 1e-3 + 1e-15, "{t:?}");
        // The whole side classifies as collapsed along the line direction.
        let kernel = super::super::poles::kernel_form(&s);
        for i in 0..=16 {
            let u = i as f64 / 16.0;
            let q = [u, 0.0];
            let answer = solidcore::eval::uv::degenerate_within(&kernel, q, 0, 0.0)
                .unwrap_or_else(|e| panic!("classifies {q:?}: {e}"));
            assert!(answer, "collapsed at {q:?}");
        }
        // The certificate, measured: the surface moved by at most the budget everywhere.
        // The kernel's eval does not answer exactly at the parameter ends; sample inside.
        for i in 0..8 {
            for j in 0..8 {
                let q = [(i as f64 + 0.5) / 8.0, (j as f64 + 0.5) / 8.0];
                let (a, _, _) = before.derivs(q[0], q[1]).unwrap_or_else(|| panic!("before evaluates not at {q:?}"));
                let (b, _, _) = s.derivs(q[0], q[1]).unwrap_or_else(|| panic!("tightened evaluates not at {q:?}"));
                assert!(a.distance(b) <= 1e-3 + 1e-12, "at {q:?}: {}", a.distance(b));
            }
        }
    }

    #[test]
    fn a_short_extrusion_of_positive_radius_is_not_tightened() {
        // A strip 2e-4 wide all along: a sliver, not a pole.
        let mut ctrl = Vec::new();
        for j in 0..3 {
            for i in 0..5 {
                let w = 1.0;
                let (x, y) = (2e-4 * (i as f64 / 4.0), j as f64);
                ctrl.push([x * w, y * w, 0.0, w]);
            }
        }
        let mut s = EvalSurface::nurbs([1, 1], [unit5(), unit3()], [5, 3], ctrl);
        let before = s.clone();
        assert!(sides(&mut s, Params::Same, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[]).is_empty());
        assert_eq!(s, before);
    }

    #[test]
    fn a_side_farther_than_the_budget_is_not_tightened() {
        let mut s = near_singular(2e-3);
        let before = s.clone();
        assert!(sides(&mut s, Params::Same, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[]).is_empty());
        assert_eq!(s, before);
    }

    #[test]
    fn a_net_with_weights_of_both_signs_is_not_tightened() {
        let mut s = near_singular(4e-4);
        if let EvalSurface::Nurbs { ctrl, .. } = &mut s {
            // One interior weight of the other sign: the convex-combination bound fails.
            let i = 1 * 5 + 2;
            ctrl[i][3] = -ctrl[i][3];
            for c in ctrl[i][..3].iter_mut() {
                *c = -*c;
            }
        }
        let before = s.clone();
        assert!(sides(&mut s, Params::Same, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[]).is_empty());
        assert_eq!(s, before);
    }

    #[test]
    fn a_side_at_an_interior_knot_is_not_tightened() {
        // v knots not clamped at their low end: a periodic or interior end, not a boundary.
        let mut s = near_singular(4e-4);
        if let EvalSurface::Nurbs { knots, .. } = &mut s {
            knots[1] = vec![-1.0, 0.0, 0.0, 1.0, 2.0];
        }
        let before = s.clone();
        assert!(sides(&mut s, Params::Same, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[]).is_empty());
        assert_eq!(s, before);
    }

    #[test]
    fn reordered_parameters_are_not_tightened() {
        let mut s = near_singular(4e-4);
        let before = s.clone();
        assert!(sides(&mut s, Params::Height, [[0.0, 1.0], [0.0, 1.0]], 1e-3, &[]).is_empty());
        assert_eq!(s, before);
    }
}