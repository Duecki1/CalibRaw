//! Snapping a rectangle dragged over the photo to lines, such as a frame's
//! edges and centre, and the guides that show which lines it met. The export
//! watermark and the Text and Image effects' blocks snap to their frame's
//! nine anchor positions ([`SnapLines::frame_anchors`]), so they line up with
//! each other; other canvas tools can build their own [`SnapLines`].
//!
//! Lines and rectangles are in screen points, so the reach is the same at
//! every zoom.

use super::handles;
use crate::pipeline::WatermarkPlacement;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

/// How near, in points, a dragged rectangle comes to a line before it snaps.
pub(super) const SNAP_REACH: f32 = 10.0;

/// The part of a dragged rectangle that meets a line on one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SnapEdge {
    /// The left or top edge.
    Start,
    Center,
    /// The right or bottom edge.
    End,
}

impl SnapEdge {
    /// Where this part of the span `start..start + length` lies.
    fn of(self, start: f32, length: f32) -> f32 {
        match self {
            Self::Start => start,
            Self::Center => start + length * 0.5,
            Self::End => start + length,
        }
    }
}

/// A line a part of the rectangle snaps to: a vertical line at `at` on the
/// horizontal axis, a horizontal one on the vertical axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SnapLine {
    pub(super) edge: SnapEdge,
    pub(super) at: f32,
}

/// The lines a dragged rectangle snaps to on each axis.
#[derive(Clone, Debug, Default)]
pub(super) struct SnapLines {
    horizontal: Vec<SnapLine>,
    vertical: Vec<SnapLine>,
}

impl SnapLines {
    /// [`Self::anchors`] inset by the margin of the watermark's default
    /// place, [`WatermarkPlacement::DEFAULT_MARGIN`] percent of the frame's
    /// shorter edge.
    pub(super) fn frame_anchors(frame: Rect) -> Self {
        Self::anchors(
            frame,
            frame.size().min_elem() * WatermarkPlacement::DEFAULT_MARGIN / 100.0,
        )
    }

    /// The nine anchor positions in `frame`: on each axis, the rectangle's
    /// start `inset` in from the frame's start, its centre on the frame's
    /// centre, and its end `inset` in from the frame's end.
    fn anchors(frame: Rect, inset: f32) -> Self {
        let axis = |range: egui::Rangef| {
            vec![
                SnapLine {
                    edge: SnapEdge::Start,
                    at: range.min + inset,
                },
                SnapLine {
                    edge: SnapEdge::Center,
                    at: range.center(),
                },
                SnapLine {
                    edge: SnapEdge::End,
                    at: range.max - inset,
                },
            ]
        };
        Self {
            horizontal: axis(frame.x_range()),
            vertical: axis(frame.y_range()),
        }
    }

    /// `rect` moved, on each axis, so the part nearest a line within `reach`
    /// lies on it. A rectangle within reach of no line stays where it is on
    /// that axis.
    pub(super) fn snap(&self, rect: Rect, reach: f32) -> Snapped {
        let horizontal = nearest(&self.horizontal, rect.left(), rect.width(), reach);
        let vertical = nearest(&self.vertical, rect.top(), rect.height(), reach);
        let shift = egui::vec2(
            horizontal.map_or(0.0, |(_, shift)| shift),
            vertical.map_or(0.0, |(_, shift)| shift),
        );
        Snapped {
            rect: rect.translate(shift),
            vertical_line: horizontal.map(|(line, _)| line.at),
            horizontal_line: vertical.map(|(line, _)| line.at),
        }
    }
}

/// The line among `lines` that the span `start..start + length` comes
/// nearest within `reach`, and how far the span moves to meet it.
fn nearest(lines: &[SnapLine], start: f32, length: f32, reach: f32) -> Option<(SnapLine, f32)> {
    lines
        .iter()
        .map(|line| (*line, line.at - line.edge.of(start, length)))
        .filter(|(_, shift)| shift.abs() <= reach)
        .min_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
}

/// A rectangle after [`SnapLines::snap`], with the lines it met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Snapped {
    pub(super) rect: Rect,
    /// The x of the vertical line it met.
    pub(super) vertical_line: Option<f32>,
    /// The y of the horizontal line it met.
    pub(super) horizontal_line: Option<f32>,
}

impl Snapped {
    /// The lines it met, drawn across `frame`.
    pub(super) fn paint_guides(&self, painter: &egui::Painter, frame: Rect) {
        let stroke = Stroke::new(1.0, Color32::from_white_alpha(210));
        if let Some(x) = self.vertical_line {
            handles::paint_guide(
                painter,
                vec![Pos2::new(x, frame.top()), Pos2::new(x, frame.bottom())],
                stroke,
            );
        }
        if let Some(y) = self.horizontal_line {
            handles::paint_guide(
                painter,
                vec![Pos2::new(frame.left(), y), Pos2::new(frame.right(), y)],
                stroke,
            );
        }
    }
}
