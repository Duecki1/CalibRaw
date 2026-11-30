use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::performance_settings::{MaskListPlacement, MaskOverlayTint};
use eframe::egui::{Rect, Response, Sense, Stroke, StrokeKind};
use egui_phosphor::regular;

const LIST_WIDTH: f32 = 236.0;
const COLLAPSED_WIDTH: f32 = 84.0;
const LIST_INSET: f32 = 8.0;
const LIST_MARGIN: i8 = 8;
const PORTRAIT_INSET: f32 = 8.0;
pub(super) const THUMBNAIL_TARGET: f32 = 52.0;

impl Sidebar {
    pub(crate) fn shows_mask_list(app: &CalibRawApp) -> bool {
        app.ui.sidebar_tab == SidebarTab::Masks
    }

    fn mask_list_collapsed_id() -> egui::Id {
        egui::Id::new("develop-mask-list-collapsed")
    }

    pub(crate) fn mask_list_docked_width(app: &CalibRawApp, ui: &Ui) -> Option<f32> {
        (Self::shows_mask_list(app)
            && app.preferences.mask_list_placement == MaskListPlacement::Docked)
            .then(|| {
                let requested = Self::mask_list_width(ui.ctx());
                if ui.available_width() >= requested + 160.0 {
                    requested
                } else {
                    COLLAPSED_WIDTH
                }
            })
    }

    fn mask_list_width(ctx: &egui::Context) -> f32 {
        if Self::mask_list_collapsed(ctx) {
            COLLAPSED_WIDTH
        } else {
            LIST_WIDTH
        }
    }

    fn mask_list_collapsed(ctx: &egui::Context) -> bool {
        ctx.data(|data| data.get_temp(Self::mask_list_collapsed_id()))
            .unwrap_or(false)
    }

    pub(crate) fn floating_mask_list_rect(
        app: &CalibRawApp,
        ctx: &egui::Context,
        canvas: Rect,
    ) -> Option<Rect> {
        if !Self::shows_mask_list(app)
            || app.preferences.mask_list_placement != MaskListPlacement::Floating
        {
            return None;
        }
        let width = Self::mask_list_width(ctx).min(canvas.width() - 2.0 * LIST_INSET);
        let collapsed = Self::mask_list_collapsed(ctx) || width < 212.0;
        let metrics = moduwu_design::Metrics::of(ctx);
        let groups = app.masks.stack.masks.len() as f32;
        let components = app
            .masks
            .stack
            .selected_mask()
            .map_or(0.0, |mask| mask.components.len() as f32);
        let rows = if collapsed {
            65.0 + groups * 56.0
        } else {
            // Header, New and the overlay footer, then the selected mask's
            // Add component row and the scrolling entries.
            (metrics.control_height + 4.0) * (3.0 + f32::from(components > 0.0))
                + 82.0
                + (groups + components) * (metrics.control_height.max(32.0) + 4.0)
        };
        let height = rows.min(580.0).min(canvas.height() - 2.0 * LIST_INSET);
        (width >= COLLAPSED_WIDTH && height >= 70.0).then(|| {
            Rect::from_min_size(
                egui::pos2(
                    canvas.right() - LIST_INSET - width,
                    canvas.top() + LIST_INSET,
                ),
                egui::vec2(width, height),
            )
        })
    }

    pub(crate) fn portrait_mask_strip_rect(app: &CalibRawApp, exposed: Rect) -> Option<Rect> {
        let height = Self::PORTRAIT_MASK_STRIP_HEIGHT;
        (Self::shows_mask_list(app)
            && exposed.width() >= THUMBNAIL_TARGET + 2.0 * PORTRAIT_INSET
            && exposed.height() >= height + 2.0 * PORTRAIT_INSET)
            .then(|| {
                Rect::from_min_size(
                    egui::pos2(
                        exposed.left() + PORTRAIT_INSET,
                        exposed.bottom() - height - PORTRAIT_INSET,
                    ),
                    egui::vec2(exposed.width() - 2.0 * PORTRAIT_INSET, height),
                )
            })
    }

    pub(crate) fn show_mask_list_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        rect: Rect,
        strip: bool,
    ) {
        let id = if strip {
            "portrait-mask-strip"
        } else {
            "floating-mask-list"
        };
        egui::Area::new(egui::Id::new(id))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                ui.set_clip_rect(rect);
                let color = ui.visuals().panel_fill.gamma_multiply(0.90);
                // A painter fill keeps the scroll fade off translucent surfaces.
                ui.painter().rect_filled(rect, 12.0, color);
                let content = rect.shrink(if strip { 4.0 } else { LIST_INSET });
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
                if strip {
                    Self::show_mask_strip(&mut ui, app, frame, MaskListStyle::Strip);
                } else {
                    Self::show_desktop_mask_list(&mut ui, app, frame, false);
                }
            });
    }

    pub(crate) fn mask_list_frame(ui: &Ui) -> egui::Frame {
        moduwu_design::panel_frame(ui).inner_margin(egui::Margin::same(LIST_MARGIN))
    }

    pub(crate) fn show_desktop_mask_list(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        docked: bool,
    ) {
        let can_expand = if docked {
            ui.ctx().content_rect().width() >= 640.0
        } else {
            crate::ui::preview::exposed_canvas(ui.ctx())
                .is_none_or(|canvas| canvas.width() >= LIST_WIDTH + 2.0 * LIST_INSET)
        };
        let collapsed = Self::mask_list_collapsed(ui.ctx()) || ui.available_width() < 196.0;
        let next_placement = if docked {
            MaskListPlacement::Floating
        } else {
            MaskListPlacement::Docked
        };
        let icon_size = egui::Vec2::splat(26.0);
        ui.horizontal(|ui| {
            if !collapsed {
                ui.strong(tr("Masks"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled_ui(can_expand, |ui| {
                        moduwu_design::ghost_icon_button(
                            ui,
                            if collapsed {
                                regular::LIST_DASHES
                            } else {
                                regular::SIDEBAR_SIMPLE
                            },
                            icon_size,
                            if collapsed {
                                tr("Expand mask list")
                            } else {
                                tr("Collapse mask list")
                            },
                        )
                    })
                    .inner
                    .clicked()
                {
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(Self::mask_list_collapsed_id(), !collapsed)
                    });
                }
                let label = if docked {
                    tr("Float mask list")
                } else {
                    tr("Dock mask list")
                };
                if moduwu_design::ghost_icon_button(
                    ui,
                    if docked {
                        regular::CORNERS_OUT
                    } else {
                        regular::CORNERS_IN
                    },
                    icon_size,
                    label,
                )
                .clicked()
                {
                    app.set_mask_list_placement(next_placement);
                }
            });
        });

        if !collapsed {
            let body = ui.available_rect_before_wrap();
            let metrics = moduwu_design::Metrics::of(ui.ctx());
            let swatch_edge = overlay_swatch_edge(metrics);
            let gap = ui.spacing().item_spacing.y;
            let columns = ((body.width() + 3.0) / (swatch_edge + 3.0))
                .floor()
                .clamp(1.0, 6.0);
            let rows = (6.0 / columns).ceil();
            let footer_height = metrics.control_height + rows * (swatch_edge + gap) + gap;
            let split = (body.bottom() - footer_height).max(body.top());
            let list_rect = Rect::from_min_max(
                body.min,
                egui::pos2(body.right(), (split - gap).max(body.top())),
            );
            let footer_rect = Rect::from_min_max(egui::pos2(body.left(), split), body.max);
            let mut list = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
            list.shrink_clip_rect(list_rect);
            Self::show_mask_strip(&mut list, app, frame, MaskListStyle::Rows { docked });
            ui.painter().hline(
                footer_rect.x_range(),
                split,
                Stroke::new(1.0, moduwu_design::divider_color(ui.visuals())),
            );
            let mut footer = ui.new_child(egui::UiBuilder::new().max_rect(footer_rect));
            footer.shrink_clip_rect(footer_rect);
            Self::show_mask_overlay_controls(&mut footer, app);
            ui.advance_cursor_after_rect(body);
        } else {
            Self::show_mask_strip(ui, app, frame, MaskListStyle::Thumbnails);
        }
    }

    pub(super) fn show_mask_overlay_controls(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::app::preview_visibility::PreviewVisibility;
        let mut forced = PreviewVisibility::mask_overlay_forced(ui.ctx());
        if moduwu_design::toggle_row(ui, &mut forced, tr("Keep overlay visible")).changed() {
            PreviewVisibility::toggle_mask_overlay(ui.ctx());
        }
        let choices = [
            (MaskOverlayTint::Auto, tr("Auto")),
            (MaskOverlayTint::Red, tr("Red")),
            (MaskOverlayTint::Green, tr("Green")),
            (MaskOverlayTint::Blue, tr("Blue")),
            (MaskOverlayTint::Yellow, tr("Yellow")),
            (MaskOverlayTint::White, tr("White")),
        ];
        let edge = overlay_swatch_edge(moduwu_design::Metrics::of(ui.ctx()));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (tint, label) in choices {
                let selected = app.preferences.mask_overlay_tint == tint;
                let (rect, response) =
                    ui.allocate_exact_size(egui::Vec2::splat(edge), Sense::click());
                let response = response.on_hover_text(label);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        label,
                    )
                });
                let painter = ui.painter();
                if let Some(color) = tint.color() {
                    painter.circle_filled(rect.center(), 8.0, color);
                    painter.circle_stroke(
                        rect.center(),
                        8.0,
                        Stroke::new(1.0, ui.visuals().text_color()),
                    );
                } else {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(10.0),
                        ui.visuals().text_color(),
                    );
                }
                if selected || response.has_focus() || response.hovered() {
                    painter.rect_stroke(
                        rect.shrink(1.0),
                        6.0,
                        Stroke::new(
                            if selected || response.has_focus() {
                                2.0
                            } else {
                                1.0
                            },
                            moduwu_design::selection_outline(ui.visuals()),
                        ),
                        StrokeKind::Inside,
                    );
                }
                if response.clicked() {
                    app.set_mask_overlay_tint(tint);
                }
            }
        });
    }
}

fn overlay_swatch_edge(metrics: moduwu_design::Metrics) -> f32 {
    if metrics.touch_layout {
        48.0
    } else {
        29.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MaskListStyle {
    Rows { docked: bool },
    Thumbnails,
    Strip,
}

impl MaskListStyle {
    pub(super) fn orientation(self) -> MaskStripOrientation {
        match self {
            Self::Strip => MaskStripOrientation::Horizontal,
            Self::Rows { .. } | Self::Thumbnails => MaskStripOrientation::Vertical,
        }
    }
}

pub(super) fn row_selection(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    enabled: bool,
    leading_width: f32,
    leading: impl FnOnce(&egui::Painter, Rect),
) -> Response {
    let height = moduwu_design::Metrics::of(ui.ctx())
        .control_height
        .max(32.0);
    let size = egui::vec2(ui.available_width().max(1.0), height);
    let (rect, response) = ui.allocate_exact_size(size, mask_selection_sense(ui));
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            name,
        )
    });
    let visual = moduwu_design::interaction_visuals(ui, &response, selected);
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(
            rect,
            6.0,
            ui.visuals().selection.bg_fill.gamma_multiply(0.25),
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 6.0, visual.weak_fill);
    }
    if response.has_focus() {
        painter.rect_stroke(rect, 6.0, ui.visuals().selection.stroke, StrokeKind::Inside);
    }
    leading(
        &painter,
        Rect::from_min_size(rect.min, egui::vec2(leading_width, height)),
    );
    let available = (rect.width() - leading_width - 8.0).max(1.0);
    let text = egui::WidgetText::from(name).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        available,
        egui::TextStyle::Body,
    );
    let y = rect.center().y - text.size().y * 0.5;
    let color = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    painter.galley(
        egui::pos2(rect.left() + leading_width + 4.0, y),
        text,
        color,
    );
    response.on_hover_text(name)
}

/// Keep selection, eye and overflow targets alongside one another.
pub(super) fn mask_row(
    ui: &mut Ui,
    name: &str,
    enabled: bool,
    select: impl FnOnce(&mut Ui) -> Response,
    menu: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let edge = if metrics.touch_layout { 48.0 } else { 24.0 };
    let toggle = if enabled {
        "Disable {name}"
    } else {
        "Enable {name}"
    };
    let label = tr_fmt(toggle, &[("name", &name)]);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 2.0 * (edge + ui.spacing().item_spacing.x)).max(1.0);
        let selection = ui
            .allocate_ui(egui::vec2(width, edge), |ui| {
                ui.set_width(width);
                select(ui)
            })
            .inner;
        let eye = moduwu_design::ghost_icon_button(
            ui,
            if enabled {
                regular::EYE
            } else {
                regular::EYE_SLASH
            },
            egui::Vec2::splat(edge),
            &label,
        );
        let more = moduwu_design::ghost_icon_button(
            ui,
            regular::DOTS_THREE,
            egui::Vec2::splat(edge),
            tr("More actions"),
        );
        moduwu_design::dropdown_menu(&more, |ui| {
            moduwu_design::menu_title(ui, name);
            menu(ui);
        });
        (selection, eye.clicked())
    })
    .inner
}

pub(super) fn mask_selection_sense(ui: &Ui) -> Sense {
    if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        Sense::click()
    } else {
        Sense::click_and_drag()
    }
}
