use super::masks::{PhotoSurface, CONTROL_GAP};
use super::*;
use crate::i18n::tr;
use crate::ui::preview::AiUpdateButton;
use eframe::egui::{emath::GuiRounding as _, Rect};

/// Space right of the AI update button's text, in points.
const TEXT_MARGIN: f32 = 12.0;
/// How long the button takes to open and to close, in seconds.
const OPEN_SECONDS: f32 = 0.15;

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

    /// Offers the AI update as a small button at the top right of `area`,
    /// on the mask list's surface: below the mask list and Compare where they
    /// sit there, or left of a list that leaves no room below it. A click
    /// asks whether to update ([`Self::show_ai_update_dialog`]). Call it
    /// after the preview's controls are remembered and before the preview,
    /// which keeps pointer input over the button off the photo.
    pub(crate) fn show_ai_update_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        area: Rect,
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
            .then(|| Self::place_ai_update_button(ctx, area))
            .flatten();
        let button = placed.map(|rest| {
            let response = Self::ai_update_button(ctx, rest, area);
            if response.clicked() {
                app.develop_ui.ai_update_prompt = true;
                ctx.request_repaint();
            }
            AiUpdateButton {
                rest,
                shown: response.rect,
            }
        });
        crate::ui::preview::remember_ai_update_button(ctx, button);
    }

    /// The button, at `rest` the square around its icon. With a mouse it opens
    /// to the left over `area` while it is hovered or focused, to show its
    /// text; where it cannot, the text is its tooltip.
    fn ai_update_button(ctx: &egui::Context, rest: Rect, area: Rect) -> egui::Response {
        let area_id = egui::Id::new("ai-update-on-photo");
        let id = area_id.with("button");
        let text = tr("Update AI results");
        let font = egui::TextStyle::Button.resolve(&ctx.global_style());
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
        });
        let metrics = moduwu_design::Metrics::of(ctx);
        // On whole pixels, so the icon is centred in its square exactly.
        let pixels_per_point = ctx.pixels_per_point();
        let rest = moduwu_design::pixel_box(rest, pixels_per_point);
        let mut open = rest;
        open.min.x -= galley.size().x + TEXT_MARGIN;
        let opens = !metrics.touch_layout
            && open.left() >= area.left()
            && !Self::controls_beside_ai_update(ctx)
                .chain(Self::histogram_overlay_rect(ctx))
                .any(|control| control.intersects(open));
        let active = opens
            && ctx
                .read_response(id)
                .is_some_and(|last| last.hovered() || last.has_focus());
        // Eased here, as egui eases closing along another curve than opening,
        // so a button left while it opens would jump.
        let seconds = crate::ui::guide::motion::seconds(ctx, OPEN_SECONDS);
        let progress =
            egui::emath::easing::cubic_out(ctx.animate_bool_with_time(id, active, seconds));
        let mut rect = rest;
        rect.min.x =
            egui::lerp(rest.left()..=open.left(), progress).round_to_pixels(pixels_per_point);
        egui::Area::new(area_id)
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                ui.set_min_size(rect.size());
                let response = ui.interact(rect, id, egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), text)
                });
                let surface = PhotoSurface::of(ui, true);
                let visuals = ui.visuals();
                let state = if response.is_pointer_button_down_on() {
                    visuals.widgets.active.weak_bg_fill
                } else if response.hovered() || response.has_focus() {
                    visuals.widgets.hovered.weak_bg_fill
                } else {
                    egui::Color32::TRANSPARENT
                };
                let edge = if response.has_focus() {
                    egui::Stroke::new(1.5, moduwu_design::selection_outline(visuals))
                } else {
                    surface.edge
                };
                let radius = metrics.control_radius();
                let painter = ui.painter();
                painter.add(PhotoSurface::SHADOW.as_shape(rect, radius));
                painter.rect(
                    rect,
                    radius,
                    surface.fill.blend(state),
                    edge,
                    egui::StrokeKind::Inside,
                );
                let icon = Rect::from_min_size(rect.min, rest.size());
                moduwu_design::Glyph::from(egui_phosphor::bold::SPARKLE).paint_in(
                    painter,
                    icon,
                    rest.height() * 0.5,
                    visuals.warn_fg_color,
                );
                painter.with_clip_rect(rect).galley(
                    egui::pos2(icon.right(), rect.center().y - galley.size().y * 0.5),
                    galley,
                    visuals.text_color().gamma_multiply(progress),
                );
                if opens {
                    response
                } else {
                    response.on_hover_text(text)
                }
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

    /// Compare and the mask list, where they show over the photo.
    fn controls_beside_ai_update(ctx: &egui::Context) -> impl Iterator<Item = Rect> {
        [
            crate::ui::preview::photo_control(ctx),
            crate::ui::preview::mask_list_rect(ctx),
        ]
        .into_iter()
        .flatten()
    }

    /// Where the button rests in `area`, or nowhere when that has no room for
    /// it.
    fn place_ai_update_button(ctx: &egui::Context, area: Rect) -> Option<Rect> {
        let edge = moduwu_design::Metrics::of(ctx)
            .control_height
            .max(moduwu_design::TOOLBAR_ICON_EDGE);
        let corner = Rect::from_min_size(
            egui::pos2(area.right() - edge, area.top()),
            egui::Vec2::splat(edge),
        );
        let mut controls: Vec<Rect> = Self::controls_beside_ai_update(ctx).collect();
        controls.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let mut rect = corner;
        let mut beside = area.right();
        for control in &controls {
            if control.intersects(rect) {
                rect = rect.translate(egui::vec2(0.0, control.bottom() + CONTROL_GAP - rect.top()));
                beside = beside.min(control.left() - CONTROL_GAP);
            }
        }
        if rect.bottom() <= area.bottom() {
            return Some(rect);
        }
        // A list down the whole area: the button sits left of it instead.
        let rect = corner.translate(egui::vec2(beside - corner.right(), 0.0));
        (rect.left() >= area.left()
            && rect.bottom() <= area.bottom()
            && !controls.iter().any(|control| control.intersects(rect)))
        .then_some(rect)
    }
}
