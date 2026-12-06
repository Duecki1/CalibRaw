use super::masks::{PhotoSurface, LIST_INSET};
use super::*;
use crate::i18n::tr;
use eframe::egui::Rect;

/// Space between the AI update card and a control above or beside it, in
/// points.
const CONTROL_GAP: f32 = 8.0;
/// Space between the AI update card's edge and its contents, in points.
const CARD_MARGIN: i8 = 10;

impl Sidebar {
    /// Shows user edits, then requests content results those edits newly
    /// depend on, such as scene depth once depth fog is added. Loads, pastes
    /// and undo do not pass through here, so they only mark results stale.
    pub(super) fn requesting_new_content<R>(
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        show: impl FnOnce(&mut CalibRawApp) -> R,
    ) -> R {
        let before = app.masks.stack.content_dependencies();
        let shown = show(app);
        app.request_new_content_dependencies(&before, frame);
        shown
    }

    /// Whether the open tool edits results derived from image content (the
    /// masks, or the edits while a depth effect is on) and they are out of
    /// date with no update running.
    fn shows_ai_update(app: &CalibRawApp) -> bool {
        let edits_content_results = match app.ui.sidebar_tab {
            SidebarTab::Masks => true,
            SidebarTab::Adjustments => app.masks.stack.has_scene_depth_effect(),
            _ => false,
        };
        edits_content_results && app.ai_update_needed() && !app.ai_update_busy()
    }

    /// Offers the AI update over the top right of `canvas`, on the mask
    /// list's surface and as wide as the floating list: below the mask list
    /// and Compare where they sit there, or left of a list that leaves no
    /// room below it. Call it after the preview's controls are remembered
    /// and before the preview, which keeps pointer input over the card off
    /// the photo.
    pub(crate) fn show_ai_update_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        canvas: Rect,
    ) {
        let id = egui::Id::new("ai-update-on-photo");
        let placed = Self::shows_ai_update(app)
            .then(|| Self::place_ai_update_card(ctx, id, canvas))
            .flatten();
        let shown = placed.map(|rect| {
            egui::Area::new(id)
                .order(egui::Order::Middle)
                .fixed_pos(rect.min)
                .movable(false)
                .constrain(false)
                .show(ctx, |ui| {
                    crate::app::canvas_gesture::fade_surface(ui);
                    let surface = PhotoSurface::of(ui, true);
                    let margin = f32::from(CARD_MARGIN) + surface.edge.width;
                    egui::Frame::new()
                        .fill(surface.fill)
                        .stroke(surface.edge)
                        .corner_radius(moduwu_design::Metrics::of(ui.ctx()).card_radius)
                        .shadow(PhotoSurface::SHADOW)
                        .inner_margin(egui::Margin::same(CARD_MARGIN))
                        .show(ui, |ui| {
                            ui.set_width(rect.width() - 2.0 * margin);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new(tr("AI results need updating")).strong(),
                                );
                            });
                            ui.add_space(moduwu_design::SPACE_XS);
                            ui.vertical_centered_justified(|ui| {
                                if moduwu_design::secondary_button(ui, tr("Update AI results"))
                                    .on_hover_text(tr("The image changed since AI masks or scene depth were made. Update them to match it without changing your edits."))
                                    .clicked()
                                {
                                    app.request_ai_update(frame);
                                }
                            });
                        });
                })
                .response
                .rect
        });
        crate::ui::preview::remember_ai_update_card(ctx, shown);
    }

    /// Where the card `id` goes over `canvas`, at the height it took when
    /// last drawn, or nowhere when the canvas has no room for it.
    fn place_ai_update_card(ctx: &egui::Context, id: egui::Id, canvas: Rect) -> Option<Rect> {
        let (list_width, min_width) = Self::floating_mask_list_widths(ctx);
        let width = list_width.min(canvas.width() - 2.0 * LIST_INSET);
        if width < min_width {
            return None;
        }
        // Before the card was first drawn it takes no height; it is placed
        // again with its own the next frame.
        let height = ctx
            .memory(|memory| memory.area_rect(id))
            .map_or(0.0, |rect| rect.height());
        let corner = Rect::from_min_size(
            egui::pos2(
                canvas.right() - LIST_INSET - width,
                canvas.top() + LIST_INSET,
            ),
            egui::vec2(width, height),
        );
        let mut controls: Vec<Rect> = [
            crate::ui::preview::photo_control(ctx),
            crate::ui::preview::mask_list_rect(ctx),
        ]
        .into_iter()
        .flatten()
        .collect();
        controls.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let mut rect = corner;
        let mut beside = canvas.right() - LIST_INSET;
        for control in &controls {
            if control.intersects(rect) {
                rect = rect.translate(egui::vec2(0.0, control.bottom() + CONTROL_GAP - rect.top()));
                beside = beside.min(control.left() - CONTROL_GAP);
            }
        }
        if rect.bottom() <= canvas.bottom() - LIST_INSET {
            return Some(rect);
        }
        // A list down the whole canvas: the card sits left of it instead.
        let rect = corner.translate(egui::vec2(beside - corner.right(), 0.0));
        (rect.left() >= canvas.left() + LIST_INSET
            && rect.bottom() <= canvas.bottom() - LIST_INSET
            && !controls.iter().any(|control| control.intersects(rect)))
        .then_some(rect)
    }
}
