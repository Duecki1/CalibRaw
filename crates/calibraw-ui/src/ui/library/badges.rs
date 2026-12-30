//! Status badges painted on photo thumbnails (Library grid and Develop
//! filmstrip): one size in points on every tile, whatever its size or shape.
//! Interface size (egui's zoom) scales them with the rest of the UI; density
//! does not. Badges are placed corner by corner in priority order, and one
//! that does not fit at full size is left out, never shrunk.

use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect};

/// Height of every badge, in points; a badge with one glyph is a square of this edge.
pub(crate) const BADGE_EDGE: f32 = 18.0;
/// Size of a glyph alone on a badge (flag, refresh arrows, Compare reference), in points.
pub(super) const BADGE_GLYPH: f32 = 12.0;
/// Behind every badge, and the ring of the edited dot.
pub(super) const BADGE_FILL: Color32 = Color32::from_black_alpha(160);
/// From the tile's edges to its badges, in all four corners.
const INSET: f32 = 6.0;
/// Least space between two badges, or between a badge and a reserved control.
const GAP: f32 = 4.0;
const RADIUS: f32 = 5.0;
/// The least thumbnail width that holds one column of badges.
pub(crate) const MIN_BADGE_TILE_WIDTH: f32 = BADGE_EDGE + 2.0 * INSET;
/// Float slack of the fit tests, in points: positions are sums of the constants above.
const SLACK: f32 = 0.01;
/// Reference, edit mark, copy and format pills, focus, flag, rating, and the select check.
const MAX_RECTS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// The badges placed on one thumbnail so far.
pub(crate) struct BadgeSlots {
    tile: Rect,
    /// The corner of each badge (None: a reserved control), with its rect.
    taken: [(Option<Corner>, Rect); MAX_RECTS],
    len: usize,
}

impl BadgeSlots {
    pub(crate) fn new(tile: Rect) -> Self {
        Self {
            tile,
            taken: [(None, Rect::NOTHING); MAX_RECTS],
            len: 0,
        }
    }

    /// Keeps badges clear of `rect`, another fixed control on the tile.
    pub(crate) fn reserve(&mut self, rect: Rect) {
        self.push(None, rect);
    }

    /// The next slot `width` × [`BADGE_EDGE`] in `corner`, beside the badges
    /// already there, if it lies within the tile's inset and keeps [`GAP`]
    /// from every other badge and reserved control. Fit tests use the exact
    /// rect: snapping it to pixels first could move it out of the inset.
    pub(crate) fn place(&mut self, corner: Corner, width: f32) -> Option<Rect> {
        let area = self.tile.shrink(INSET);
        let beside = self.taken[..self.len]
            .iter()
            .filter(|(taken, _)| *taken == Some(corner))
            .map(|(_, rect)| *rect);
        let left = match corner {
            Corner::TopLeft | Corner::BottomLeft => beside
                .map(|rect| rect.right() + GAP)
                .fold(area.left(), f32::max),
            Corner::TopRight | Corner::BottomRight => {
                beside
                    .map(|rect| rect.left() - GAP)
                    .fold(area.right(), f32::min)
                    - width
            }
        };
        let top = match corner {
            Corner::TopLeft | Corner::TopRight => area.top(),
            Corner::BottomLeft | Corner::BottomRight => area.bottom() - BADGE_EDGE,
        };
        let slot = Rect::from_min_size(pos2(left, top), vec2(width, BADGE_EDGE));
        let fits = self.len < MAX_RECTS
            && self.tile.shrink(INSET - SLACK).contains_rect(slot)
            && self.taken[..self.len]
                .iter()
                .all(|(_, rect)| apart(slot, *rect));
        fits.then(|| {
            self.push(Some(corner), slot);
            slot
        })
    }

    /// The bottom of the top-right badges, or the tile's top without any.
    pub(crate) fn top_right_bottom(&self) -> f32 {
        self.taken[..self.len]
            .iter()
            .filter(|(corner, _)| *corner == Some(Corner::TopRight))
            .map(|(_, rect)| rect.bottom())
            .fold(self.tile.top(), f32::max)
    }

    fn push(&mut self, corner: Option<Corner>, rect: Rect) {
        if let Some(entry) = self.taken.get_mut(self.len) {
            *entry = (corner, rect);
            self.len += 1;
        }
    }
}

/// Whether `a` and `b` keep at least [`GAP`] between them on either axis.
/// `Rect::intersects` counts touching edges, so it is not used.
fn apart(a: Rect, b: Rect) -> bool {
    let gap = GAP - SLACK;
    a.min.x - b.max.x >= gap
        || b.min.x - a.max.x >= gap
        || a.min.y - b.max.y >= gap
        || b.min.y - a.max.y >= gap
}

/// Fills a badge's box at `rect`, snapped to whole pixels, and returns the
/// snapped box for its content. Equal sizes snap to equal pixel boxes, so
/// glyphs centred in them are drawn alike on every tile.
pub(super) fn paint_badge_box(painter: &egui::Painter, rect: Rect) -> Rect {
    let snapped = moduwu_design::pixel_box(rect, painter.pixels_per_point());
    painter.rect_filled(snapped, RADIUS, BADGE_FILL);
    snapped
}

/// A badge with one white glyph in its middle.
pub(crate) fn paint_glyph_badge(painter: &egui::Painter, rect: Rect, glyph: &str) {
    let badge = paint_badge_box(painter, rect);
    moduwu_design::paint_glyph_in(
        painter,
        badge,
        glyph,
        FontId::proportional(BADGE_GLYPH),
        Color32::WHITE,
    );
}
