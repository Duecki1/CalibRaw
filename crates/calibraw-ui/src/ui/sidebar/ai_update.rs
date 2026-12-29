use super::masks::{PhotoSurface, CONTROL_GAP, LIST_INSET};
use super::*;
use crate::i18n::tr;
use eframe::egui::Rect;

/// Radius of the dot that marks the AI update button, in points.
const ATTENTION_DOT_RADIUS: f32 = 3.5;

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

    /// Offers the AI update as a small button over the top right of `canvas`,
    /// on the mask list's surface: below the mask list and Compare where they
    /// sit there, or left of a list that leaves no room below it. A click
    /// asks whether to update ([`Self::show_ai_update_dialog`]). Call it
    /// after the preview's controls are remembered and before the preview,
    /// which keeps pointer input over the button off the photo.
    pub(crate) fn show_ai_update_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        canvas: Rect,
    ) {
        let due = Self::shows_ai_update(app);
        // Before the button, so the Enter that presses it does not also
        // confirm the question.
        if due && app.develop_ui.ai_update_prompt {
            Self::show_ai_update_dialog(ctx, app, frame);
        } else {
            app.develop_ui.ai_update_prompt = false;
        }
        let placed = due
            .then(|| Self::place_ai_update_button(ctx, canvas))
            .flatten();
        if let Some(rect) = placed {
            if Self::ai_update_button(ctx, rect).clicked() {
                app.develop_ui.ai_update_prompt = true;
                ctx.request_repaint();
            }
        }
        crate::ui::preview::remember_ai_update_button(ctx, placed);
    }

    fn ai_update_button(ctx: &egui::Context, rect: Rect) -> egui::Response {
        egui::Area::new(egui::Id::new("ai-update-on-photo"))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                let surface = PhotoSurface::of(ui, true);
                let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
                ui.painter()
                    .add(PhotoSurface::SHADOW.as_shape(rect, radius));
                ui.painter().rect(
                    rect,
                    radius,
                    surface.fill,
                    surface.edge,
                    egui::StrokeKind::Inside,
                );
                let response = moduwu_design::ghost_icon_button(
                    ui,
                    egui_phosphor::bold::SPARKLE,
                    rect.size(),
                    tr("AI results need updating"),
                );
                let glyph = rect.width() * 0.25;
                ui.painter().circle_filled(
                    rect.center() + egui::vec2(glyph, -glyph),
                    ATTENTION_DOT_RADIUS,
                    ui.visuals().warn_fg_color,
                );
                response
            })
            .inner
    }

    /// Asks whether to update the AI results now.
    fn show_ai_update_dialog(ctx: &egui::Context, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("ai-update-dialog", tr("AI results need updating")).show_with_footer(
            ctx,
            |ui| {
                ui.label(tr("The image changed since AI masks or scene depth were made. Update them to match it without changing your edits."));
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Not now"),
                    tr("Update AI results"),
                    true,
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
        match action {
            moduwu_design::DialogAction::Confirm => {
                app.develop_ui.ai_update_prompt = false;
                app.request_ai_update(frame);
            }
            moduwu_design::DialogAction::Cancel => app.develop_ui.ai_update_prompt = false,
            moduwu_design::DialogAction::None => {}
        }
    }

    /// Where the button goes over `canvas`, or nowhere when the canvas has no
    /// room for it.
    fn place_ai_update_button(ctx: &egui::Context, canvas: Rect) -> Option<Rect> {
        let edge = moduwu_design::Metrics::of(ctx)
            .control_height
            .max(moduwu_design::TOOLBAR_ICON_EDGE);
        let corner = Rect::from_min_size(
            egui::pos2(
                canvas.right() - LIST_INSET - edge,
                canvas.top() + LIST_INSET,
            ),
            egui::Vec2::splat(edge),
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
        // A list down the whole canvas: the button sits left of it instead.
        let rect = corner.translate(egui::vec2(beside - corner.right(), 0.0));
        (rect.left() >= canvas.left() + LIST_INSET
            && rect.bottom() <= canvas.bottom() - LIST_INSET
            && !controls.iter().any(|control| control.intersects(rect)))
        .then_some(rect)
    }
}
