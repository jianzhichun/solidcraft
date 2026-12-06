//! How each changed rectangle travels (design §2.3): small ones raw (no encode at all), large
//! ones as JPEG stripes the page decodes concurrently; lossless PNG for snapshots and for the
//! idle refinement that replaces what JPEG blurred.

use super::damage::Rect;
use super::draft::Draft;
use super::wire::Codec;

/// Rectangles up to this many pixels go raw: at most 256 KiB, cheaper than any encode.
pub const RAW_MAX_PIXELS: u64 = 65_536;
/// While the page is remote, only rectangles this small go raw (16 KiB); the rest of the small
/// ones go as PNG, which squeezes flat UI pixels many times over.
pub const REMOTE_RAW_MAX_PIXELS: u64 = 4_096;
/// Stripe height for large rectangles: each stripe is its own image, encoded in parallel here
/// and decoded in parallel by the page. A multiple of every draft scale but 3.
pub const STRIPE_ROWS: u32 = 256;
/// Quality of the refinement while the page is remote (a lossless one can weigh megabytes).
pub const REMOTE_REFINE_QUALITY: u8 = 90;
/// Quiet time after which the JPEG-covered region is sent again losslessly.
pub const REFINE_AFTER_MS: u64 = 200;

/// One image of a frame: where it goes and how it is encoded (`scale`, `quality`: JPEG only;
/// the image is `1/scale` of the rectangle's size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub rect: Rect,
    pub codec: Codec,
    pub scale: u32,
    pub quality: u8,
}

/// How a frame's rectangles go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// A frame of the UI changing: large rectangles as (draft) JPEG; `remote` also squeezes the
    /// small ones.
    Moving { draft: Draft, remote: bool },
    /// Again what went lossily, sharp: PNG, or full-size JPEG of this quality while remote.
    Refine { jpeg: Option<u8> },
}

/// The pieces for `rects`.
pub fn plan(rects: &[Rect], style: Style) -> Vec<Piece> {
    let (raw_max, big) = match style {
        Style::Moving { draft, remote } => (
            if remote { REMOTE_RAW_MAX_PIXELS } else { RAW_MAX_PIXELS },
            (Codec::Jpeg, draft.scale.max(1), draft.quality),
        ),
        Style::Refine { jpeg: Some(q) } => (RAW_MAX_PIXELS, (Codec::Jpeg, 1, q)),
        Style::Refine { jpeg: None } => (RAW_MAX_PIXELS, (Codec::Png, 1, 0)),
    };
    let (codec, scale, quality) = big;
    let mut out = Vec::new();
    for r in rects.iter().filter(|r| r.area() > 0) {
        if r.area() <= raw_max {
            out.push(Piece { rect: *r, codec: Codec::Rgba, scale: 1, quality: 0 });
            continue;
        }
        if r.area() <= RAW_MAX_PIXELS {
            out.push(Piece { rect: *r, codec: Codec::Png, scale: 1, quality: 0 });
            continue;
        }
        let mut y = r.y;
        while y < r.y + r.h {
            let h = STRIPE_ROWS.min(r.y + r.h - y);
            out.push(Piece { rect: Rect { x: r.x, y, w: r.w, h }, codec, scale, quality });
            y += h;
        }
    }
    out
}

/// The region sent lossily since the last refinement.
#[derive(Debug, Default)]
pub struct LossyRegion {
    rects: Vec<Rect>,
}

impl LossyRegion {
    /// Remember the lossy pieces; true when there were any (the quiet spell before the refinement
    /// starts again). A frame of only exact pieces (a caret, a hover, a small animation) is not
    /// a reason to wait longer: 12-06, a remote page kept its drafted view while one 64×64 corner
    /// repainted ten times a second.
    pub fn add(&mut self, pieces: &[Piece]) -> bool {
        let before = self.rects.len();
        self.rects.extend(pieces.iter().filter(|p| p.codec == Codec::Jpeg).map(|p| p.rect));
        let grew = self.rects.len() > before;
        // Bounded: past a few dozen, their union is as good.
        if self.rects.len() > 64 {
            let all = self.rects.iter().skip(1).fold(self.rects[0], |a, r| a.union(r));
            self.rects = vec![all];
        }
        grew
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn take(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.rects)
    }

    pub fn clear(&mut self) {
        self.rects.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::draft::LEVELS;

    const SHARP: Style = Style::Moving { draft: LEVELS[0], remote: false };

    #[test]
    fn a_remote_page_gets_drafted_stripes_and_squeezed_small_rectangles() {
        let draft = LEVELS[2];
        let pieces = plan(&[Rect { x: 0, y: 0, w: 30, h: 30 }, Rect { x: 0, y: 0, w: 200, h: 200 }, Rect { x: 0, y: 0, w: 900, h: 300 }], Style::Moving { draft, remote: true });
        assert_eq!((pieces[0].codec, pieces[1].codec), (Codec::Rgba, Codec::Png), "16 KiB raw at most, the rest of the small ones PNG");
        assert!(pieces[2..].iter().all(|p| p.codec == Codec::Jpeg && p.scale == 3 && p.quality == draft.quality));
        let refine = plan(&[Rect { x: 0, y: 0, w: 900, h: 300 }], Style::Refine { jpeg: Some(REMOTE_REFINE_QUALITY) });
        assert!(refine.iter().all(|p| p.codec == Codec::Jpeg && p.scale == 1 && p.quality == REMOTE_REFINE_QUALITY));
    }

    #[test]
    fn small_rectangles_go_raw_and_large_ones_in_stripes() {
        let caret = Rect { x: 5, y: 5, w: 2, h: 20 };
        let view = Rect { x: 0, y: 10, w: 1000, h: 600 };
        let pieces = plan(&[caret, view], SHARP);
        assert_eq!(pieces[0], Piece { rect: caret, codec: Codec::Rgba, scale: 1, quality: 0 });
        let stripes = &pieces[1..];
        assert!(stripes.iter().all(|p| p.codec == Codec::Jpeg && p.rect.h <= STRIPE_ROWS && p.rect.w == 1000 && p.scale == 1 && p.quality == 80));
        assert_eq!(stripes.iter().map(|p| p.rect.h).sum::<u32>(), 600);
        assert_eq!((stripes[0].rect.y, stripes.last().map(|p| p.rect.y + p.rect.h)), (10, Some(610)));
        assert!(plan(&[view], Style::Refine { jpeg: None }).iter().all(|p| p.codec == Codec::Png));
    }

    #[test]
    fn only_lossy_pieces_need_refining() {
        let mut lossy = LossyRegion::default();
        assert!(!lossy.add(&plan(&[Rect { x: 0, y: 0, w: 10, h: 10 }], SHARP)));
        assert!(lossy.is_empty(), "raw pieces are exact");
        assert!(lossy.add(&plan(&[Rect { x: 0, y: 0, w: 400, h: 400 }], SHARP)));
        assert!(!lossy.add(&plan(&[Rect { x: 0, y: 0, w: 64, h: 64 }], Style::Moving { draft: LEVELS[2], remote: true })), "a small exact repaint does not restart the wait");
        assert_eq!(lossy.take().len(), 2);
        assert!(lossy.is_empty());
    }
}
