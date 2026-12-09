//! Compare on the canvas: the original or a reference photo beside the edit,
//! or in its place (`CompareCanvas`). Side by side lays the canvas out in two
//! views, the edit's with its tools and the other one, which navigates the
//! photo too (`Preview::navigate_compare_view`); Split view paints the other
//! picture over one side of a divider the user drags.

use super::viewport::PreviewViewport;
use super::*;
use crate::app::{CompareLayout, CompareOrientation, CompareOther};
use crate::i18n::tr;

/// Space between Side by side's two views, in points.
const SIDE_BY_SIDE_GAP: f32 = 8.0;
/// How far from Split view's divider it can be grabbed, in points.
const DIVIDER_GRAB: f32 = 10.0;
/// The radius of the divider's grip, in points.
const DIVIDER_GRIP_RADIUS: f32 = 15.0;
/// How far the arrow keys move a focused divider, as a share of the photo.
const DIVIDER_KEY_STEP: f32 = 0.02;
/// Space between a label and the edge or divider it sits at, in points.
const LABEL_MARGIN: f32 = 10.0;

/// Which way Compare divides the canvas: the original or the reference goes
/// left of the edit (`Columns`) or above it (`Rows`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompareAxis {
    Columns,
    Rows,
}

impl CompareAxis {
    /// `orientation` on `canvas` for a photo `aspect` (width / height) wide:
    /// automatically, Side by side takes the arrangement whose views show
    /// the photo larger, and Split view divides across the canvas's longer
    /// side.
    pub(crate) fn resolve(
        orientation: CompareOrientation,
        layout: CompareLayout,
        canvas: Rect,
        aspect: f32,
    ) -> Self {
        match orientation {
            CompareOrientation::LeftRight => Self::Columns,
            CompareOrientation::TopBottom => Self::Rows,
            CompareOrientation::Automatic if layout == CompareLayout::SideBySide => {
                let size = canvas.size();
                let columns = fitted_image_size(
                    egui::vec2((size.x - SIDE_BY_SIDE_GAP) * 0.5, size.y),
                    aspect,
                );
                let rows = fitted_image_size(
                    egui::vec2(size.x, (size.y - SIDE_BY_SIDE_GAP) * 0.5),
                    aspect,
                );
                if rows.x > columns.x {
                    Self::Rows
                } else {
                    Self::Columns
                }
            }
            CompareOrientation::Automatic => {
                if canvas.height() > canvas.width() {
                    Self::Rows
                } else {
                    Self::Columns
                }
            }
        }
    }
}

/// The other view of Side by side, which the edit's view navigates with.
pub(crate) struct CompareView<'a> {
    pub(crate) ui: &'a mut Ui,
    /// Its interaction over the whole view.
    pub(crate) response: egui::Response,
    /// Where it is relative to the edit's view.
    pub(crate) offset: egui::Vec2,
}

impl Preview {
    /// Side by side's views of `canvas` along `axis`: the original's or the
    /// reference's, then the edit's, the same size.
    pub(crate) fn side_by_side_views(canvas: Rect, axis: CompareAxis) -> (Rect, Rect) {
        match axis {
            CompareAxis::Columns => {
                let width = ((canvas.width() - SIDE_BY_SIDE_GAP) * 0.5).max(0.0);
                (
                    Rect::from_min_size(canvas.min, egui::vec2(width, canvas.height())),
                    Rect::from_min_size(
                        egui::pos2(canvas.right() - width, canvas.top()),
                        egui::vec2(width, canvas.height()),
                    ),
                )
            }
            CompareAxis::Rows => {
                let height = ((canvas.height() - SIDE_BY_SIDE_GAP) * 0.5).max(0.0);
                (
                    Rect::from_min_size(canvas.min, egui::vec2(canvas.width(), height)),
                    Rect::from_min_size(
                        egui::pos2(canvas.left(), canvas.bottom() - height),
                        egui::vec2(canvas.width(), height),
                    ),
                )
            }
        }
    }

    /// The part of `viewport`'s canvas before Split view's divider at `split`.
    pub(crate) fn split_side(viewport: &PreviewViewport, axis: CompareAxis, split: f32) -> Rect {
        let canvas = viewport.canvas_rect();
        let photo = viewport.photo_rect();
        match axis {
            CompareAxis::Columns => Rect::from_min_max(
                canvas.min,
                egui::pos2(photo.left() + split * photo.width(), canvas.bottom()),
            ),
            CompareAxis::Rows => Rect::from_min_max(
                canvas.min,
                egui::pos2(canvas.right(), photo.top() + split * photo.height()),
            ),
        }
    }

    /// Paints what the edit is compared with in `viewport`, within `ui`'s
    /// clip: the original from the pictures the preview rendered (`base`,
    /// the whole photo, and `crop`, the last zoomed crop), or the reference
    /// at the view's zoom and centre on the `backdrop`, which hides the edit.
    pub(crate) fn paint_compare_other(
        ui: &Ui,
        viewport: &PreviewViewport,
        other: &CompareOther,
        original: (Option<egui::TextureId>, Option<&PreviewDetailImage>),
        backdrop: Color32,
    ) {
        let (base, crop) = original;
        match other {
            CompareOther::Original => {
                if let Some(base) = base {
                    Self::paint_preview_image(ui, viewport, base, crop);
                }
            }
            CompareOther::Reference {
                picture,
                loading,
                error,
                ..
            } => {
                let canvas = viewport.canvas_rect();
                let painter = ui.painter_at(canvas);
                painter.rect_filled(canvas, 0.0, backdrop);
                match picture {
                    Some((texture, size)) => {
                        painter.image(
                            *texture,
                            viewport.image_rect_for(*size),
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        let message = if *loading {
                            tr("Loading reference…").to_owned()
                        } else {
                            error.clone().unwrap_or_default()
                        };
                        let text = painter.layout(
                            message,
                            egui::FontId::proportional(13.0),
                            Color32::WHITE,
                            (canvas.width() - 32.0).max(1.0),
                        );
                        let pill = Rect::from_center_size(
                            viewport.photo_rect().center(),
                            text.size() + egui::vec2(20.0, 12.0),
                        );
                        painter.rect_filled(pill, 8.0, Color32::from_black_alpha(170));
                        painter.galley(pill.center() - text.size() * 0.5, text, Color32::WHITE);
                        if *loading {
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(120));
                        }
                    }
                }
            }
        }
    }

    /// Split view's divider across the photo in `viewport`, at `split`,
    /// drawn over the tools and taking the pointer over them. Drag it, or
    /// move it with the arrow keys once focused; a double-click centres it.
    /// Returns where it was moved to.
    pub(crate) fn split_divider(
        ui: &Ui,
        viewport: &PreviewViewport,
        axis: CompareAxis,
        split: f32,
    ) -> Option<f32> {
        let photo = viewport.photo_rect();
        if photo.width() < 2.0 || photo.height() < 2.0 {
            return None;
        }
        let position = match axis {
            CompareAxis::Columns => photo.left() + split * photo.width(),
            CompareAxis::Rows => photo.top() + split * photo.height(),
        };
        let (line, grip_center) = match axis {
            CompareAxis::Columns => (
                Rect::from_min_max(
                    egui::pos2(position - DIVIDER_GRAB, photo.top()),
                    egui::pos2(position + DIVIDER_GRAB, photo.bottom()),
                ),
                egui::pos2(position, photo.center().y),
            ),
            CompareAxis::Rows => (
                Rect::from_min_max(
                    egui::pos2(photo.left(), position - DIVIDER_GRAB),
                    egui::pos2(photo.right(), position + DIVIDER_GRAB),
                ),
                egui::pos2(photo.center().x, position),
            ),
        };
        let grip =
            Rect::from_center_size(grip_center, egui::Vec2::splat(2.0 * DIVIDER_GRIP_RADIUS));
        let response = ui
            .interact(
                line.union(grip),
                ui.id().with("compare-split-divider"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(match axis {
                CompareAxis::Columns => egui::CursorIcon::ResizeHorizontal,
                CompareAxis::Rows => egui::CursorIcon::ResizeVertical,
            });
        response.widget_info(|| {
            egui::WidgetInfo::slider(ui.is_enabled(), f64::from(split), tr("Split view"))
        });

        let mut moved = None;
        if response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                moved = Some(match axis {
                    CompareAxis::Columns => (pointer.x - photo.left()) / photo.width(),
                    CompareAxis::Rows => (pointer.y - photo.top()) / photo.height(),
                });
            }
        }
        if response.has_focus() {
            let step = ui.input_mut(|input| {
                let (back, forward) = match axis {
                    CompareAxis::Columns => (egui::Key::ArrowLeft, egui::Key::ArrowRight),
                    CompareAxis::Rows => (egui::Key::ArrowUp, egui::Key::ArrowDown),
                };
                f32::from(u8::from(input.consume_key(egui::Modifiers::NONE, forward)))
                    - f32::from(u8::from(input.consume_key(egui::Modifiers::NONE, back)))
            });
            if step != 0.0 {
                moved = Some(split + step * DIVIDER_KEY_STEP);
            }
        }
        if moduwu_design::double_tapped(&response) {
            moved = Some(0.5);
        }

        let painter = ui.painter_at(photo.expand(DIVIDER_GRIP_RADIUS));
        let (start, end) = match axis {
            CompareAxis::Columns => (
                egui::pos2(position, photo.top()),
                egui::pos2(position, photo.bottom()),
            ),
            CompareAxis::Rows => (
                egui::pos2(photo.left(), position),
                egui::pos2(photo.right(), position),
            ),
        };
        // A dark edge keeps the line visible over bright photos.
        painter.line_segment(
            [start, end],
            Stroke::new(4.0, Color32::from_black_alpha(110)),
        );
        painter.line_segment([start, end], Stroke::new(2.0, Color32::WHITE));
        let active = response.hovered() || response.dragged() || response.has_focus();
        // On whole pixels, so the arrows sit exactly in the middle of the grip.
        let grip = moduwu_design::pixel_box(
            egui::Rect::from_center_size(grip_center, egui::Vec2::splat(DIVIDER_GRIP_RADIUS * 2.0)),
            ui.pixels_per_point(),
        );
        painter.circle(
            grip.center(),
            grip.width() * 0.5,
            Color32::from_black_alpha(if active { 210 } else { 170 }),
            Stroke::new(1.5, Color32::WHITE),
        );
        let arrows = match axis {
            CompareAxis::Columns => egui_phosphor::bold::ARROWS_LEFT_RIGHT,
            CompareAxis::Rows => egui_phosphor::bold::ARROWS_DOWN_UP,
        };
        moduwu_design::Glyph::from(arrows).paint_in(&painter, grip, 16.0, Color32::WHITE);
        moved.map(|split| split.clamp(0.0, 1.0))
    }

    /// Split view's labels, either side of the divider at `split`: `other`
    /// before it and the edit after it.
    pub(crate) fn paint_split_labels(
        ui: &Ui,
        viewport: &PreviewViewport,
        axis: CompareAxis,
        split: f32,
        other: &str,
    ) {
        let area = label_area(ui, viewport);
        let before = Self::split_side(viewport, axis, split).intersect(area);
        let after = match axis {
            CompareAxis::Columns => {
                Rect::from_min_max(egui::pos2(before.right(), area.top()), area.max)
            }
            CompareAxis::Rows => {
                Rect::from_min_max(egui::pos2(area.left(), before.bottom()), area.max)
            }
        };
        let (other_anchor, other_align, edit_anchor, edit_align) = match axis {
            CompareAxis::Columns => (
                egui::pos2(before.right() - LABEL_MARGIN, area.top() + LABEL_MARGIN),
                egui::Align2::RIGHT_TOP,
                egui::pos2(after.left() + LABEL_MARGIN, area.top() + LABEL_MARGIN),
                egui::Align2::LEFT_TOP,
            ),
            CompareAxis::Rows => (
                egui::pos2(area.right() - LABEL_MARGIN, before.bottom() - LABEL_MARGIN),
                egui::Align2::RIGHT_BOTTOM,
                egui::pos2(area.right() - LABEL_MARGIN, after.top() + LABEL_MARGIN),
                egui::Align2::RIGHT_TOP,
            ),
        };
        paint_compare_label(ui, before, other_anchor, other_align, other);
        paint_compare_label(ui, after, edit_anchor, edit_align, tr("Edited"));
    }

    /// A Side by side view's label, `text`, at the top right of its photo.
    pub(crate) fn paint_view_label(ui: &Ui, viewport: &PreviewViewport, text: &str) {
        let area = label_area(ui, viewport);
        paint_compare_label(
            ui,
            area,
            area.right_top() + egui::vec2(-LABEL_MARGIN, LABEL_MARGIN),
            egui::Align2::RIGHT_TOP,
            text,
        );
    }
}

/// Where Compare's labels may sit: the photo in `viewport`, within the
/// exposed canvas. Portrait places the photo under its see-through top bar
/// as well, and Compare leaves it there, so the before and after keep one
/// position; the labels stay below the bar.
fn label_area(ui: &Ui, viewport: &PreviewViewport) -> Rect {
    let photo = viewport.photo_rect();
    exposed_canvas(ui.ctx()).map_or(photo, |exposed| photo.intersect(exposed))
}

/// A label over the photo: white text on a dark pill at `anchor`, aligned by
/// `align`, within `clip` and below a photo control it would cover.
fn paint_compare_label(ui: &Ui, clip: Rect, anchor: Pos2, align: egui::Align2, text: &str) {
    if clip.width() < 1.0 || clip.height() < 1.0 {
        return;
    }
    let painter = ui.painter_at(clip);
    let padding = egui::vec2(8.0, 4.0);
    let galley = painter.layout(
        text.to_owned(),
        egui::FontId::proportional(12.0),
        Color32::WHITE,
        (clip.width() - 2.0 * (padding.x + LABEL_MARGIN)).max(1.0),
    );
    let mut pill = align.anchor_size(anchor, galley.size() + 2.0 * padding);
    if let Some(control) = photo_control(ui.ctx()).filter(|control| control.intersects(pill)) {
        pill = pill.translate(egui::vec2(0.0, control.bottom() + 6.0 - pill.top()));
    }
    painter.rect_filled(pill, pill.height() * 0.5, Color32::from_black_alpha(160));
    painter.galley(pill.min + padding, galley, Color32::WHITE);
}
