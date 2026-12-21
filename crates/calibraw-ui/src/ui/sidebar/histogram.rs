use super::{Sidebar, SidebarTab};
use crate::app::CalibRawApp;
use crate::i18n::tr;
use crate::ui::{photo_contents, theme};
use eframe::egui::{self, Ui};

/// How long the curves take to rise out of the plot's baseline and to fall
/// back to it, in seconds.
const CURVES_RISE: f32 = 0.2;

impl Sidebar {
    /// Whether `tab` shows the histogram: Edit, Presets and Masks.
    pub(super) fn tab_shows_histogram(tab: SidebarTab) -> bool {
        matches!(
            tab,
            SidebarTab::Adjustments | SidebarTab::Presets | SidebarTab::Masks
        )
    }

    /// The channel the histogram is limited to (0 red, 1 green, 2 blue,
    /// 3 luminance), or `None` for all of them.
    fn histogram_channel(ctx: &egui::Context) -> Option<usize> {
        ctx.data(|data| data.get_temp::<Option<usize>>(egui::Id::new("develop-histogram-channel")))
            .flatten()
    }

    fn set_histogram_channel(ctx: &egui::Context, channel: Option<usize>) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("develop-histogram-channel"), channel));
    }

    /// The histogram's channels: the choice, its short label in the plot,
    /// its name and its colour.
    fn histogram_channels(
        ui: &Ui,
    ) -> [(Option<usize>, &'static str, &'static str, egui::Color32); 5] {
        [
            (None, "RGB", tr("All channels"), ui.visuals().text_color()),
            (Some(0), "R", tr("Red"), theme::CHANNEL_RED),
            (Some(1), "G", tr("Green"), theme::CHANNEL_GREEN),
            (Some(2), "B", tr("Blue"), theme::CHANNEL_BLUE),
            (Some(3), "L", tr("Luminance"), ui.visuals().text_color()),
        ]
    }

    /// The histogram in the panel of Edit and Masks while it is open and not
    /// over the photo, with its controls on the plot
    /// ([`Self::show_histogram_plot_controls`]).
    pub(super) fn show_histogram(ui: &mut Ui, app: &mut CalibRawApp) {
        if !app.develop_ui.histogram_open
            || app.develop_ui.histogram_overlay
            || !Self::tab_shows_histogram(app.ui.sidebar_tab)
        {
            return;
        }
        let height = if moduwu_design::is_compact_portrait(ui) {
            72.0
        } else if moduwu_design::Metrics::of(ui.ctx()).density.is_compact() {
            56.0
        } else {
            88.0
        };
        let size = egui::vec2(ui.available_width(), height);
        let rect = Self::show_histogram_plot(ui, app, size, false);
        Self::show_histogram_plot_controls(ui, app, rect);
        // Three quarters of the panel padding below the plot.
        let below = crate::ui::layout::panel_padding(ui.ctx()) * 0.75;
        ui.add_space((below - ui.spacing().item_spacing.y).max(0.0));
    }

    /// The controls on the histogram plot `rect`: the shadow and highlight
    /// clipping toggles in its top corners, the channel menu beside the
    /// shadow toggle, and the placement toggle in the bottom right corner.
    /// The menu also lists the clipping toggles with their names, for touch
    /// screens, where the corners are small targets.
    fn show_histogram_plot_controls(ui: &mut Ui, app: &mut CalibRawApp, rect: egui::Rect) {
        const CORNER: f32 = 18.0;
        const INSET: f32 = 4.0;
        let clipping = &mut app.preview.clipping;
        for (left, enabled, color, label, help) in [
            (
                true,
                &mut clipping.shadows,
                theme::CHANNEL_BLUE,
                tr("Shadow clipping"),
                tr("Shadow clipping: mark pixels blue when all processed RGB channels reach 0"),
            ),
            (
                false,
                &mut clipping.highlights,
                theme::CHANNEL_RED,
                tr("Highlight clipping"),
                tr("Highlight clipping: mark pixels red when any processed RGB channel reaches 255"),
            ),
        ] {
            let corner = if left {
                egui::Rect::from_min_size(rect.min + egui::Vec2::splat(INSET), egui::Vec2::splat(CORNER))
            } else {
                egui::Rect::from_min_size(
                    egui::pos2(rect.right() - INSET - CORNER, rect.top() + INSET),
                    egui::Vec2::splat(CORNER),
                )
            };
            let response = ui.interact(
                corner,
                ui.id().with(("histogram-clipping", left)),
                egui::Sense::click(),
            );
            let on = *enabled;
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label)
            });
            let response = response.on_hover_text(help);
            if response.clicked() {
                *enabled = !on;
            }
            let lit = response.hovered() || response.has_focus();
            paint_clipping_corner(ui, corner, *enabled, color, lit);
        }

        let selected = Self::histogram_channel(ui.ctx());
        let channels = Self::histogram_channels(ui);
        let short = channels
            .iter()
            .find(|(channel, ..)| *channel == selected)
            .map_or("", |(_, short, ..)| *short);
        // The channel's short name and a small triangle, opening the menu.
        let font = egui::FontId::proportional(10.0);
        let weak = ui.visuals().weak_text_color();
        let galley = ui.painter().layout_no_wrap(short.to_owned(), font, weak);
        let label_left = rect.left() + INSET + CORNER + 4.0;
        let channel_rect = egui::Rect::from_min_size(
            egui::pos2(label_left - 2.0, rect.top() + INSET),
            egui::vec2(galley.size().x + 18.0, CORNER),
        );
        let channel_button = ui
            .interact(
                channel_rect,
                ui.id().with("histogram-channel"),
                egui::Sense::click(),
            )
            .on_hover_text(tr("Histogram"));
        channel_button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("Histogram"))
        });
        if channel_button.hovered() || channel_button.has_focus() {
            ui.painter()
                .rect_filled(channel_rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let text_top = channel_rect.center().y - galley.size().y * 0.5;
        let text_right = label_left + galley.size().x;
        ui.painter()
            .galley(egui::pos2(label_left, text_top), galley, weak);
        moduwu_design::paint_disclosure_triangle(
            ui.painter(),
            egui::pos2(text_right + 8.0, channel_rect.center().y),
            1.0,
            weak,
        );
        moduwu_design::dropdown_menu(&channel_button, |ui| Self::histogram_menu(ui, app, false));

        let placement_rect = egui::Rect::from_min_size(
            rect.right_bottom() - egui::Vec2::splat(28.0),
            egui::Vec2::splat(24.0),
        );
        let overlay = app.develop_ui.histogram_overlay;
        if ui
            .put(placement_rect, |ui: &mut Ui| {
                moduwu_design::ghost_icon_button(
                    ui,
                    if overlay {
                        moduwu_design::Icon::Dock
                    } else {
                        moduwu_design::Icon::PopOut
                    },
                    egui::Vec2::splat(24.0),
                    tr("Histogram over the photo"),
                )
            })
            .clicked()
        {
            app.develop_ui.histogram_overlay = !overlay;
            app.persist_performance_settings();
            ui.ctx().request_repaint();
        }
    }

    /// The histogram's menu: its channels and the clipping toggles, named
    /// for touch screens, where the plot's corners are small targets, and
    /// with its `placement` switch where the plot has no room for it.
    fn histogram_menu(ui: &mut Ui, app: &mut CalibRawApp, placement: bool) {
        moduwu_design::menu_title(ui, tr("Histogram"));
        let selected = Self::histogram_channel(ui.ctx());
        for (channel, _, name, _) in Self::histogram_channels(ui) {
            if ui
                .add(moduwu_design::MenuItem::new(name).selected(selected == channel))
                .clicked()
            {
                Self::set_histogram_channel(ui.ctx(), channel);
                ui.close();
            }
        }
        ui.separator();
        let clipping = &mut app.preview.clipping;
        moduwu_design::menu_checkbox_item(ui, &mut clipping.shadows, tr("Shadow clipping"));
        moduwu_design::menu_checkbox_item(ui, &mut clipping.highlights, tr("Highlight clipping"));
        if placement
            && moduwu_design::menu_checkbox_item(
                ui,
                &mut app.develop_ui.histogram_overlay,
                tr("Histogram over the photo"),
            )
            .changed()
        {
            app.persist_performance_settings();
        }
    }

    /// The histogram overlay's rect as last placed, while it is shown.
    fn histogram_overlay_rect(ctx: &egui::Context) -> Option<egui::Rect> {
        ctx.data(|data| data.get_temp(egui::Id::new("develop-histogram-overlay-rect")))
    }

    /// The part of the preview overlays from the panel may take (the tone
    /// curve, the mask quick controls): the exposed canvas below the
    /// histogram overlay, beside the mask list on whichever side it floats
    /// and above Compare, as last laid out.
    pub(super) fn photo_overlay_region(ctx: &egui::Context) -> Option<egui::Rect> {
        let mut region = crate::ui::preview::exposed_canvas(ctx)?;
        if let Some(histogram) = Self::histogram_overlay_rect(ctx) {
            region.min.y = region.min.y.max(histogram.bottom());
        }
        if let Some(list) = crate::ui::preview::mask_list_rect(ctx) {
            if list.center().x < region.center().x {
                region.min.x = list.right().max(region.min.x).min(region.max.x);
            } else {
                region.max.x = list.left().min(region.max.x).max(region.min.x);
            }
        }
        // The AI update card takes the top of a narrow canvas, and the
        // right of a wide one.
        if let Some(card) = crate::ui::preview::ai_update_card(ctx) {
            if card.width() > region.width() * 0.5 {
                region.min.y = region.min.y.max(card.bottom()).min(region.max.y);
            } else {
                region.max.x = card.left().min(region.max.x).max(region.min.x);
            }
        }
        if let Some(control) = crate::ui::preview::photo_control(ctx) {
            if control.center().y < region.center().y {
                region.min.y = region.min.y.max(control.bottom()).min(region.max.y);
            } else if crate::ui::preview::mask_list_rect(ctx).is_none() {
                region.max.y = region.max.y.min(control.top()).max(region.min.y);
            }
        }
        Some(region)
    }

    /// Where a canvas label at the top left of `rect` starts: below the
    /// histogram overlay while it covers that corner, and right of the mask
    /// list while it covers the label's start.
    pub(crate) fn canvas_label_origin(ctx: &egui::Context, rect: egui::Rect) -> egui::Pos2 {
        let origin = rect.left_top() + egui::vec2(12.0, 12.0);
        let origin = match Self::histogram_overlay_rect(ctx) {
            Some(overlay)
                if overlay.x_range().contains(origin.x) && overlay.bottom() > origin.y =>
            {
                egui::pos2(origin.x, overlay.bottom() + 8.0)
            }
            _ => origin,
        };
        match crate::ui::preview::mask_list_rect(ctx) {
            Some(list) if list.contains(origin) => egui::pos2(list.right() + 12.0, origin.y),
            _ => origin,
        }
    }

    /// Where the histogram overlay shows over the top left of the preview
    /// `canvas` this frame, while it is switched on and the canvas has room
    /// for it. Keeps clear of any control placed in the upper right (such as
    /// Compare in Portrait Masks).
    pub(in crate::ui::sidebar) fn histogram_overlay_placement(
        ctx: &egui::Context,
        app: &CalibRawApp,
        canvas: egui::Rect,
    ) -> Option<egui::Rect> {
        if !app.develop_ui.histogram_open
            || !app.develop_ui.histogram_overlay
            || !Self::tab_shows_histogram(app.ui.sidebar_tab)
            || canvas.width() < 120.0
            || canvas.height() < 120.0
        {
            return None;
        }
        let mut max_width = (canvas.width() - 16.0).min(220.0);
        if let Some(control) = crate::ui::preview::photo_control(ctx)
            .filter(|control| control.center().y < canvas.center().y)
        {
            let room = control.left() - canvas.left() - 16.0;
            if room < 100.0 {
                return None;
            }
            max_width = max_width.min(room);
        }
        let size = egui::vec2(max_width.max(100.0), 64.0);
        Some(egui::Rect::from_min_size(
            canvas.left_top() + egui::vec2(8.0, 8.0),
            size,
        ))
    }

    /// The histogram plot alone, translucent over the top left of the
    /// preview `canvas`, while it is switched on.
    pub(crate) fn show_histogram_overlay(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        canvas: egui::Rect,
    ) {
        let placed = egui::Id::new("develop-histogram-overlay-rect");
        ctx.data_mut(|data| data.remove::<egui::Rect>(placed));
        let Some(rect) = Self::histogram_overlay_placement(ctx, app, canvas) else {
            return;
        };
        // On Portrait the whole plot opens its menu, as its corners are too
        // small to tap; elsewhere its controls are on the plot.
        let controls = !Self::cards_use_footer(ctx);
        let (origin, size) = (rect.min, rect.size());
        ctx.data_mut(|data| data.insert_temp(placed, rect));
        egui::Area::new(egui::Id::new("develop-histogram-overlay"))
            .order(egui::Order::Middle)
            .fixed_pos(origin)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                let rect = Self::show_histogram_plot(ui, app, size, true);
                if controls {
                    Self::show_histogram_plot_controls(ui, app, rect);
                } else {
                    let response = ui
                        .interact(rect, ui.id().with("histogram-menu"), egui::Sense::click())
                        .on_hover_text(tr("Histogram"));
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("Histogram"))
                    });
                    moduwu_design::dropdown_menu(&response, |ui| {
                        Self::histogram_menu(ui, app, true);
                    });
                }
            });
    }

    /// Draws the plot at `size`, translucent when it is an `overlay`, and
    /// returns its rect.
    fn show_histogram_plot(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        size: egui::Vec2,
        overlay: bool,
    ) -> egui::Rect {
        let selected = Self::histogram_channel(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        super::anchors::mark(ui, super::Anchor::Histogram, rect);
        app.preview.histogram.visible_this_frame |= ui.is_rect_visible(rect);
        let mut painter = ui.painter_at(rect);
        let background = ui.visuals().extreme_bg_color;
        let background = if overlay {
            background.gamma_multiply(0.45)
        } else {
            background
        };
        painter.rect_filled(rect, if overlay { 8.0 } else { 10.0 }, background);
        let plot = rect.shrink2(egui::vec2(10.0, 8.0));
        let grid = egui::Stroke::new(
            1.0,
            ui.visuals()
                .widgets
                .noninteractive
                .bg_stroke
                .color
                .gamma_multiply(0.6),
        );
        for fraction in [0.25, 0.5, 0.75] {
            painter.vline(egui::lerp(plot.x_range(), fraction), plot.y_range(), grid);
        }
        // In docked Develop the curves rise as a photo's histogram arrives and
        // the last ones fall as it goes.
        let current = app.current_preview_histogram();
        let rise = ui.ctx().animate_bool_with_time_and_easing(
            egui::Id::new("develop-histogram-rise"),
            current.is_some(),
            photo_contents::seconds(ui.ctx(), CURVES_RISE),
            egui::emath::easing::cubic_out,
        );
        let Some(histogram) = current.or(app.last_preview_histogram().filter(|_| rise > 0.0))
        else {
            return rect;
        };
        painter.multiply_opacity(rise);
        // Scaled to the channels drawn, so a selected one fills the plot.
        let peak = histogram
            .channels
            .iter()
            .enumerate()
            .filter(|(channel, _)| selected.is_none_or(|selected| selected == *channel))
            .flat_map(|(_, bins)| bins)
            .copied()
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        for (channel, color) in [
            (3, ui.visuals().text_color()),
            (0, theme::CHANNEL_RED),
            (1, theme::CHANNEL_GREEN),
            (2, theme::CHANNEL_BLUE),
        ] {
            if selected.is_some_and(|selected| selected != channel) {
                continue;
            }
            let points: Vec<_> = histogram.channels[channel]
                .iter()
                .enumerate()
                .map(|(bin, &count)| {
                    // Any occupied bin stays visible, so a few clipped
                    // pixels still reach the end of the plot.
                    let height = if count == 0 {
                        0.0
                    } else {
                        ((count as f32 / peak).sqrt() * plot.height()).max(1.5) * rise
                    };
                    egui::pos2(
                        egui::lerp(plot.x_range(), bin as f32 / 255.0),
                        plot.bottom() - height,
                    )
                })
                .collect();
            let mut mesh = egui::Mesh::default();
            let fill = color.gamma_multiply(if channel == 3 { 0.12 } else { 0.18 });
            for point in &points {
                mesh.colored_vertex(egui::pos2(point.x, plot.bottom()), fill);
                mesh.colored_vertex(*point, fill);
            }
            for bin in 0..255_u32 {
                let i = bin * 2;
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 1, i + 3, i + 2);
            }
            painter.add(egui::Shape::mesh(mesh));
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.0, color)));
        }
        rect
    }
}

/// A Phosphor triangle marks each histogram clipping control. When enabled,
/// its fill matches the colour of the clipping overlay on the photo.
fn paint_clipping_corner(
    ui: &Ui,
    corner: egui::Rect,
    on: bool,
    color: egui::Color32,
    hovered: bool,
) {
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(corner, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let size = (corner.width() - 3.0).max(1.0);
    let (font, color) = if on {
        (crate::ui::theme::filled_icon_font(size), color)
    } else {
        (
            egui::FontId::proportional(size),
            ui.visuals().weak_text_color(),
        )
    };
    // Centred in the hover fill, so the triangle sits exactly in it.
    moduwu_design::paint_glyph_in(painter, corner, egui_phosphor::bold::TRIANGLE, font, color);
}
