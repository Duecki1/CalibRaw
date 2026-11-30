use super::*;
use crate::app::{MaskStripActions, MaskStripCommand};
use crate::i18n::{tr, tr_fmt};
use crate::performance_settings::{MaskListPlacement, MaskOverlayTint};
use eframe::egui::{Rect, Response, Sense, Stroke, StrokeKind};

const LIST_WIDTH: f32 = 200.0;
const MIN_LIST_WIDTH: f32 = 174.0;
const COLLAPSED_WIDTH: f32 = 64.0;
/// Space between the floating list and the canvas edges, in points.
const LIST_INSET: f32 = 12.0;
const LIST_MARGIN: i8 = 10;
const PORTRAIT_INSET: f32 = 8.0;
pub(super) const THUMBNAIL_TARGET: f32 = 70.0;
/// Height of the list's header row and size of its title.
const LIST_HEADER_HEIGHT: f32 = 32.0;
const LIST_TITLE_SIZE: f32 = 15.0;
/// Space between a card's edge and its thumbnail and component rows.
pub(super) const CARD_INSET: i8 = 7;
/// Width over height of a mask card's thumbnail.
pub(super) const THUMBNAIL_ASPECT: f32 = 1.4;
/// Space between mask cards, in points.
pub(super) const CARD_GAP: f32 = 6.0;
/// Accent opacity of the selected card's fill and of the
/// selected component row.
const SELECTED_CARD_TINT: f32 = 0.16;
const SELECTED_ROW_TINT: f32 = 0.28;
/// Opacity of the surfaces that float over the photo.
const SURFACE_OPACITY: f32 = 0.84;
/// Diameter of an overlay swatch's colour dot, in points.
const SWATCH_DOT_EDGE: f32 = 12.0;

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
                let requested = if Self::mask_list_collapsed(ui.ctx()) {
                    COLLAPSED_WIDTH
                } else {
                    Self::docked_mask_list_width(ui.ctx())
                };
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

    /// The docked column's width, the gap beside it included: 244 points
    /// wide in Modern and 212 in Compact.
    fn docked_mask_list_width(ctx: &egui::Context) -> f32 {
        let surfaces = crate::ui::layout::DockedSurfaces::of(ctx);
        let column = if moduwu_design::Metrics::of(ctx).density.is_compact() {
            212.0
        } else {
            244.0
        };
        column + surfaces.gap()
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
        let available = canvas.width() - 2.0 * LIST_INSET;
        let collapsed = Self::mask_list_collapsed(ctx) || available < MIN_LIST_WIDTH;
        let width = if collapsed {
            COLLAPSED_WIDTH
        } else {
            Self::mask_list_width(ctx).min(available)
        };
        if available < width {
            return None;
        }
        let metrics = moduwu_design::Metrics::of(ctx);
        let card = MaskCardMetrics::of(ctx, true);
        let groups = app.masks.stack.masks.len() as f32;
        let components = app
            .masks
            .stack
            .selected_mask()
            .map_or(0.0, |mask| mask.components.len() as f32);
        let rows = if collapsed {
            // Expand, New, then one thumbnail and its gap per mask.
            96.0 + groups * 40.0
        } else {
            // The header, the cards (the selected one with its components
            // and Add component row) and the overlay footer. Cards in the
            // list are 2 points apart beside their gap.
            let footer = overlay_footer_height(metrics, width - 2.0 * f32::from(LIST_MARGIN));
            let spacing = moduwu_design::SPACE_XXS;
            // Every card keeps room for the selected card's outline
            // ([`mask_card`]).
            let outline = moduwu_design::selected_card_stroke(&ctx.global_style().visuals).width;
            // Rows in a card follow each other without a gap; Add
            // component is a row and 2 points tall.
            let open_card = if components > 0.0 {
                4.0 + card.row + 2.0 + f32::from(CARD_INSET)
            } else {
                0.0
            };
            // The header row's controls and the list's own spacing add a
            // little more than the rows themselves.
            const SLACK: f32 = 24.0;
            let preview = if app.masks.stack.selected_mask().is_some() {
                card.header(true).preview
            } else {
                0.0
            };
            SLACK
                + 2.0 * f32::from(LIST_MARGIN)
                + LIST_HEADER_HEIGHT
                + metrics.control_height
                + moduwu_design::SPACE_XS
                + preview
                + moduwu_design::SPACE_SM
                + groups * (card.header + CARD_GAP + 2.0 * spacing + 2.0 * outline)
                + components * card.row
                + open_card
                + footer
        };
        let height = rows.min(canvas.height() - 2.0 * LIST_INSET);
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
                // A translucent surface over the photo, with a hairline edge
                // and, on desktop, a soft shadow. A painter fill keeps the
                // scroll fade off it, as content cannot fade into a
                // translucent colour.
                let metrics = moduwu_design::Metrics::of(ui.ctx());
                let radius = metrics.card_radius;
                if !strip {
                    let shadow = egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 20,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(70),
                    };
                    ui.painter().add(shadow.as_shape(rect, radius));
                }
                ui.set_clip_rect(rect);
                let visuals = ui.visuals();
                ui.painter().rect(
                    rect,
                    radius,
                    visuals.panel_fill.gamma_multiply(SURFACE_OPACITY),
                    Stroke::new(
                        1.0,
                        visuals.panel_fill.lerp_to_gamma(
                            visuals.strong_text_color(),
                            if strip { 0.22 } else { 0.42 },
                        ),
                    ),
                    StrokeKind::Inside,
                );
                let content = rect.shrink(if strip { 4.0 } else { f32::from(LIST_MARGIN) });
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
                if strip {
                    Self::show_mask_strip(&mut ui, app, frame, MaskListStyle::Strip);
                } else {
                    Self::show_desktop_mask_list(&mut ui, app, frame, false);
                }
            });
    }

    pub(crate) fn mask_list_frame(
        ui: &Ui,
        surfaces: crate::ui::layout::DockedSurfaces,
    ) -> egui::Frame {
        let margin = Self::docked_mask_list_margin(ui.ctx());
        surfaces.column_frame(ui, egui::Margin::same(margin.round() as i8))
    }

    /// The docked column pads like the panel, up to 12 points.
    fn docked_mask_list_margin(ctx: &egui::Context) -> f32 {
        crate::ui::layout::panel_padding(ctx).min(12.0)
    }

    /// The desktop mask list, floating over the photo or `docked` beside
    /// the panel, the same in both: a header with the title, New, Dock or
    /// Float and Collapse, one card per mask, the selected one with a larger
    /// preview, then the overlay colour and switch in one row. Collapsed, it
    /// shows Expand, New and a thumbnail per mask. New's picker opens left
    /// of the list, over the canvas.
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
                .is_none_or(|canvas| canvas.width() >= MIN_LIST_WIDTH + 2.0 * LIST_INSET)
        };
        let collapsed = Self::mask_list_collapsed(ui.ctx())
            || ui.available_width() < MIN_LIST_WIDTH - 2.0 * f32::from(LIST_MARGIN);
        let can_add_group = app.masks.stack.masks.len() < MAX_LOCAL_MASKS;
        // Like the panel, the list leaves its own space between its parts.
        ui.spacing_mut().item_spacing.y = 0.0;
        let icon_size = egui::Vec2::splat(28.0);
        let collapse_label = if collapsed {
            tr("Expand mask list")
        } else {
            tr("Collapse mask list")
        };
        let list_edge = if docked {
            ui.max_rect().left() - Self::docked_mask_list_margin(ui.ctx())
        } else {
            ui.max_rect().left() - f32::from(LIST_MARGIN)
        };
        let mut new_mask = None;
        if collapsed {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_XS;
                if ui
                    .add_enabled_ui(can_expand, |ui| {
                        moduwu_design::ghost_icon_button(
                            ui,
                            moduwu_design::Icon::Expand,
                            icon_size,
                            collapse_label,
                        )
                    })
                    .inner
                    .clicked()
                {
                    Self::set_mask_list_collapsed(ui.ctx(), false);
                }
                new_mask = kind_picker::new_mask_icon(ui, can_add_group, list_edge);
                ui.add_space(moduwu_design::SPACE_XS);
            });
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), LIST_HEADER_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.label(
                        egui::RichText::new(tr("Masks"))
                            .size(LIST_TITLE_SIZE)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if ui
                            .add_enabled_ui(can_expand, |ui| {
                                moduwu_design::ghost_icon_button(
                                    ui,
                                    moduwu_design::Icon::Collapse,
                                    icon_size,
                                    collapse_label,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            Self::set_mask_list_collapsed(ui.ctx(), true);
                        }
                        let (glyph, label, next) = if docked {
                            (
                                moduwu_design::Icon::PopOut,
                                tr("Float mask list"),
                                MaskListPlacement::Floating,
                            )
                        } else {
                            (
                                moduwu_design::Icon::Dock,
                                tr("Dock mask list"),
                                MaskListPlacement::Docked,
                            )
                        };
                        if moduwu_design::ghost_icon_button(ui, glyph, icon_size, label).clicked() {
                            app.set_mask_list_placement(next);
                        }
                        ui.add_space(4.0);
                        new_mask = kind_picker::new_mask_button(ui, can_add_group, list_edge);
                    });
                },
            );
            ui.add_space(moduwu_design::SPACE_SM);
        }
        if let Some(kind) = new_mask {
            Self::requesting_new_content(app, frame, |app| {
                Self::apply_mask_list_actions(
                    ui,
                    app,
                    frame,
                    MaskStripActions {
                        command: Some(MaskStripCommand::CreateGroup(kind)),
                        ..Default::default()
                    },
                );
            });
        }

        if collapsed {
            Self::show_mask_strip(ui, app, frame, MaskListStyle::Thumbnails);
            return;
        }
        let body = ui.available_rect_before_wrap();
        let footer_height =
            overlay_footer_height(moduwu_design::Metrics::of(ui.ctx()), body.width());
        let split = (body.bottom() - footer_height).max(body.top());
        let list_rect = Rect::from_min_max(body.min, egui::pos2(body.right(), split));
        let footer_rect = Rect::from_min_max(egui::pos2(body.left(), split), body.max);
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        list.shrink_clip_rect(list_rect);
        Self::show_mask_strip(&mut list, app, frame, MaskListStyle::Rows);
        // The overlay row follows the last card, and stays at the bottom
        // once the cards fill the list.
        let footer_top = list.min_rect().bottom().clamp(body.top(), split);
        let footer_rect = Rect::from_min_max(
            egui::pos2(footer_rect.left(), footer_top),
            egui::pos2(footer_rect.right(), footer_top + footer_height),
        );
        let mut footer = ui.new_child(egui::UiBuilder::new().max_rect(footer_rect));
        footer.shrink_clip_rect(footer_rect);
        footer.add_space(4.0);
        moduwu_design::section_divider(&mut footer);
        footer.add_space(6.0);
        Self::show_mask_overlay_controls(&mut footer, app);
        ui.advance_cursor_after_rect(body);
    }

    fn set_mask_list_collapsed(ctx: &egui::Context, collapsed: bool) {
        ctx.data_mut(|data| data.insert_temp(Self::mask_list_collapsed_id(), collapsed));
    }

    /// Colour swatches and the switch that keeps the mask overlay visible.
    pub(super) fn show_mask_overlay_controls(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::app::preview_visibility::PreviewVisibility;
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let stacked = stacked_overlay_controls(metrics, ui.available_width());
        let edge = overlay_swatch_edge(metrics);
        let mut show_swatches = |ui: &mut Ui| {
            let edge = edge.min(ui.available_width() / 6.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            for (tint, label) in [
                (MaskOverlayTint::Auto, tr("Auto")),
                (MaskOverlayTint::Red, tr("Red")),
                (MaskOverlayTint::Green, tr("Green")),
                (MaskOverlayTint::Blue, tr("Blue")),
                (MaskOverlayTint::Yellow, tr("Yellow")),
                (MaskOverlayTint::White, tr("White")),
            ] {
                let selected = app.preferences.mask_overlay_tint == tint;
                if overlay_swatch(ui, tint, label, selected, edge).clicked() {
                    app.set_mask_overlay_tint(tint);
                }
            }
        };
        let show_switch = |ui: &mut Ui| {
            let mut forced = PreviewVisibility::mask_overlay_forced(ui.ctx());
            let tooltip = tr("Keep overlay visible");
            let response = moduwu_design::toggle_row(ui, &mut forced, tr("Overlay"));
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    ui.is_enabled(),
                    forced,
                    tooltip,
                )
            });
            if response.on_hover_text(tooltip).changed() {
                PreviewVisibility::toggle_mask_overlay(ui.ctx());
            }
        };
        if stacked {
            show_switch(ui);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), edge),
                egui::Layout::left_to_right(egui::Align::Center),
                show_swatches,
            );
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), edge.max(metrics.control_height)),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    show_swatches(ui);
                    ui.add_space(moduwu_design::SPACE_SM);
                    show_switch(ui);
                },
            );
        }
    }
}

/// One overlay colour as a round swatch `edge` points square, ringed while
/// `selected`. Auto shows the add and subtract component colours as halves.
fn overlay_swatch(
    ui: &mut Ui,
    tint: MaskOverlayTint,
    label: &str,
    selected: bool,
    edge: f32,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(edge), Sense::click());
    let response = response.on_hover_text(label);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let visuals = ui.visuals();
    let painter = ui.painter();
    let center = rect.center();
    let radius = SWATCH_DOT_EDGE * 0.5;
    let outline = visuals.panel_fill.lerp_to_gamma(
        visuals.text_color(),
        if visuals.dark_mode { 0.42 } else { 0.55 },
    );
    match tint.color() {
        Some(color) => {
            painter.circle_filled(center, radius, color);
        }
        None => {
            painter.circle_filled(center, radius, crate::ui::theme::MASK_ADD);
            painter.add(egui::Shape::convex_polygon(
                half_disc(center, radius),
                crate::ui::theme::MASK_SUBTRACT,
                Stroke::NONE,
            ));
        }
    }
    painter.circle_stroke(center, radius, Stroke::new(1.0, outline));
    if selected || response.has_focus() {
        painter.circle_stroke(
            center,
            radius + 3.0,
            Stroke::new(1.5, visuals.strong_text_color()),
        );
    } else if response.hovered() {
        painter.circle_stroke(center, radius + 3.0, Stroke::new(1.0, outline));
    }
    response
}

/// The right half of the disc at `center` as a convex polygon.
fn half_disc(center: egui::Pos2, radius: f32) -> Vec<egui::Pos2> {
    const STEPS: usize = 16;
    (0..=STEPS)
        .map(|step| {
            let angle =
                -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * step as f32 / STEPS as f32;
            center + radius * egui::vec2(angle.cos(), angle.sin())
        })
        .collect()
}

/// Six finger-sized swatches fit across a phone's content width.
fn overlay_swatch_edge(metrics: moduwu_design::Metrics) -> f32 {
    if metrics.touch_layout {
        48.0
    } else {
        22.0
    }
}

fn stacked_overlay_controls(metrics: moduwu_design::Metrics, width: f32) -> bool {
    width < 6.0 * overlay_swatch_edge(metrics) + 100.0
}

/// Height of the overlay controls, the divider and the space around it.
fn overlay_footer_height(metrics: moduwu_design::Metrics, width: f32) -> f32 {
    let edge = overlay_swatch_edge(metrics);
    let controls = if stacked_overlay_controls(metrics, width) {
        metrics.control_height + edge
    } else {
        edge.max(metrics.control_height)
    };
    11.0 + controls
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MaskListStyle {
    Rows,
    Thumbnails,
    Strip,
}

impl MaskListStyle {
    pub(super) fn orientation(self) -> MaskStripOrientation {
        match self {
            Self::Strip => MaskStripOrientation::Horizontal,
            Self::Rows | Self::Thumbnails => MaskStripOrientation::Vertical,
        }
    }
}

/// Heights of a mask card's header row and of a component row inside it:
/// the floating list and compact density pack them tighter than the docked
/// column; touch layouts keep finger-sized rows.
#[derive(Clone, Copy)]
pub(super) struct MaskCardMetrics {
    header: f32,
    pub(super) row: f32,
}

impl MaskCardMetrics {
    pub(super) fn of(ctx: &egui::Context, dense: bool) -> Self {
        let metrics = moduwu_design::Metrics::of(ctx);
        let (header, row) = if metrics.touch_layout {
            (54.0, 42.0)
        } else if dense || metrics.density.is_compact() {
            (40.0, 26.0)
        } else {
            (48.0, 30.0)
        };
        Self { header, row }
    }
}

/// The name row and the optional larger preview above it.
#[derive(Clone, Copy, Default)]
pub(super) struct MaskCardHeader {
    row: f32,
    preview: f32,
}

impl MaskCardMetrics {
    pub(super) fn header(self, large_preview: bool) -> MaskCardHeader {
        MaskCardHeader {
            row: self.header,
            preview: if large_preview { 104.0 } else { 0.0 },
        }
    }
}

/// A mask's card: a rounded surface around its header and, while
/// `selected`, its components. The selected card is tinted in the accent
/// and outlined like a selected preset; the others take a neutral fill that
/// brightens on hover.
pub(super) fn mask_card<R>(
    ui: &mut Ui,
    selected: bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let visuals = ui.visuals().clone();
    let accent = visuals.selection.bg_fill;
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius * 0.75;
    // A frame grows by its stroke's width, so every card lays out with the
    // outline's width and only the selected one colours it: the outline
    // then stays within the space the card took, and the contents do not
    // move when the selection changes.
    let outline = moduwu_design::selected_card_stroke(&visuals);
    let mut prepared = egui::Frame::new()
        .corner_radius(radius)
        .inner_margin(egui::Margin::symmetric(CARD_INSET, 0))
        .stroke(Stroke::new(outline.width, egui::Color32::TRANSPARENT))
        .begin(ui);
    // The header and component rows follow each other without a gap.
    prepared.content_ui.spacing_mut().item_spacing.y = 0.0;
    let inner = add_contents(&mut prepared.content_ui);
    let rect = prepared.frame.widget_rect(prepared.content_ui.min_rect());
    if selected {
        prepared.frame.fill = accent.gamma_multiply(SELECTED_CARD_TINT);
        prepared.frame.stroke = outline;
    } else if ui.rect_contains_pointer(rect) {
        prepared.frame.fill = visuals.widgets.hovered.weak_bg_fill;
    } else {
        prepared.frame.fill = visuals.faint_bg_color.gamma_multiply(0.9);
    }
    prepared.end(ui);
    inner
}

/// A mask card's header: the coverage thumbnail `thumbnail` paints, the
/// name, the enable eye and the menu `menu` fills. The row left of the eye
/// selects the mask (and drags it, with a pointer). Returns that response
/// and whether the eye was clicked.
pub(super) fn mask_card_header(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    enabled: bool,
    header: MaskCardHeader,
    thumbnail: impl FnOnce(&egui::Painter, Rect),
    menu: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let height = header.row;
    let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
    let edge = if touch {
        40.0
    } else {
        (height - 16.0).max(24.0)
    };
    let width = ui.available_width();
    let (id, rect) = ui.allocate_space(egui::vec2(width, height + header.preview));
    let selection = ui.interact(rect, id, mask_selection_sense(ui));
    selection.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            name,
        )
    });

    let row = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - height), rect.max);
    let (thumb, text_left) = if header.preview > 0.0 {
        let thumb = Rect::from_min_max(
            rect.left_top() + egui::vec2(0.0, f32::from(CARD_INSET)),
            row.right_top() - egui::vec2(0.0, 1.0),
        );
        (thumb, row.left() + 3.0)
    } else {
        let thumb_height = height - 2.0 * f32::from(CARD_INSET);
        let thumb = Rect::from_min_size(
            egui::pos2(row.left(), row.center().y - thumb_height * 0.5),
            egui::vec2(thumb_height * THUMBNAIL_ASPECT, thumb_height),
        );
        (thumb, thumb.right() + 7.0)
    };
    thumbnail(ui.painter(), thumb);
    if header.preview > 0.0 {
        ui.painter().rect_stroke(
            thumb,
            6.0,
            Stroke::new(1.0, moduwu_design::selection_outline(ui.visuals())),
            StrokeKind::Inside,
        );
    }
    if selection.has_focus() {
        ui.painter().rect_stroke(
            rect,
            moduwu_design::Metrics::of(ui.ctx()).control_radius(),
            ui.visuals().selection.stroke,
            StrokeKind::Inside,
        );
    }
    let color = if enabled {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let actions_left = row.right() - 2.0 * edge - 2.0;
    let mut job = egui::text::LayoutJob::simple(
        name.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        color,
        (actions_left - text_left - 3.0).max(1.0),
    );
    job.wrap.max_rows = if header.preview > 0.0 { 2 } else { 1 };
    let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter().galley(
        egui::pos2(text_left, row.center().y - text.size().y * 0.5),
        text,
        color,
    );
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_x_y_ranges(
                actions_left..=row.right(),
                row.y_range(),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    actions.spacing_mut().item_spacing.x = 2.0;
    actions.spacing_mut().interact_size.y = edge;
    let eye = eye_button(&mut actions, name, enabled, edge);
    let more = moduwu_design::ghost_icon_button(
        &mut actions,
        moduwu_design::Icon::More,
        egui::Vec2::splat(edge),
        tr("More actions"),
    );
    moduwu_design::dropdown_menu(&more, |ui| {
        moduwu_design::menu_title(ui, name);
        menu(ui);
    });
    (selection.on_hover_text(name), eye.clicked())
}

/// How a component row draws its kind.
pub(super) struct ComponentGlyphs {
    /// How it combines with the components above it; `None` for the first.
    pub(super) combine: Option<MaskCombineMode>,
    pub(super) kind_icon: moduwu_design::Icon,
    /// Made by an AI model, which a small badge says.
    pub(super) ai: bool,
}

/// A component row inside its mask's card: the combine sign, the kind's
/// icon, the name, an AI badge where it applies and the enable eye. The
/// selected row is tinted and also offers its menu. Returns the selection
/// response (which also drags the row) and whether the eye was clicked.
pub(super) fn component_row(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    enabled: bool,
    height: f32,
    glyphs: ComponentGlyphs,
    menu: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
    let edge = if touch {
        40.0
    } else {
        (height - 6.0).max(20.0)
    };
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    let row = ui
        .allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = edge;
                let full = ui.available_rect_before_wrap();
                let full = Rect::from_min_size(full.min, egui::vec2(full.width(), height));
                // The eye ends the row, where every row has it; the
                // selected row's menu sits before it.
                let buttons = if selected { 2.0 } else { 1.0 };
                let end_gap = (height - edge) * 0.5;
                let width = (ui.available_width() - buttons * (edge + 2.0) - end_gap).max(1.0);
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, height), mask_selection_sense(ui));
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        name,
                    )
                });
                let visuals = ui.visuals().clone();
                let painter = ui.painter().clone();
                if selected {
                    painter.rect_filled(
                        full,
                        radius,
                        visuals.selection.bg_fill.gamma_multiply(SELECTED_ROW_TINT),
                    );
                } else if ui.rect_contains_pointer(full) {
                    painter.rect_filled(full, radius, visuals.widgets.hovered.weak_bg_fill);
                }
                if response.has_focus() {
                    painter.rect_stroke(full, radius, visuals.selection.stroke, StrokeKind::Inside);
                }
                let color = if enabled {
                    visuals.text_color()
                } else {
                    visuals.weak_text_color()
                };
                let sign = match glyphs.combine {
                    None | Some(MaskCombineMode::Add) => moduwu_design::Icon::Plus,
                    Some(MaskCombineMode::Subtract) => moduwu_design::Icon::Minus,
                    Some(MaskCombineMode::Intersect) => moduwu_design::Icon::Intersect,
                };
                let y = rect.center().y;
                moduwu_design::paint_icon(
                    &painter,
                    Rect::from_center_size(
                        egui::pos2(rect.left() + 14.0, y),
                        egui::Vec2::splat(12.0),
                    ),
                    sign,
                    color,
                );
                moduwu_design::paint_icon(
                    &painter,
                    Rect::from_center_size(
                        egui::pos2(rect.left() + 34.0, y),
                        egui::Vec2::splat(15.0),
                    ),
                    glyphs.kind_icon,
                    color,
                );
                let badge = glyphs.ai.then(|| {
                    painter.layout_no_wrap(
                        "AI".to_owned(),
                        egui::FontId::proportional(10.0),
                        visuals.weak_text_color(),
                    )
                });
                let badge_width = badge.as_ref().map_or(0.0, |badge| badge.size().x + 6.0);
                let text = egui::WidgetText::from(egui::RichText::new(name).color(color))
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        (rect.right() - rect.left() - 50.0 - badge_width).max(1.0),
                        egui::TextStyle::Body,
                    );
                painter.galley(
                    egui::pos2(rect.left() + 50.0, y - text.size().y * 0.5),
                    text,
                    color,
                );
                if let Some(badge) = badge {
                    painter.galley(
                        egui::pos2(rect.right() - badge.size().x, y - badge.size().y * 0.5),
                        badge,
                        visuals.weak_text_color(),
                    );
                }
                if selected {
                    let more = moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::More,
                        egui::Vec2::splat(edge),
                        tr("More actions"),
                    );
                    moduwu_design::dropdown_menu(&more, |ui| {
                        moduwu_design::menu_title(ui, name);
                        menu(ui);
                    });
                }
                let eye = eye_button(ui, name, enabled, edge);
                (response.on_hover_text(name), eye.clicked())
            },
        )
        .inner;
    row
}

/// The enable eye of the mask or component `name`, an `edge`-point button
/// named for what it does, such as "Disable Sky".
pub(super) fn eye_button(ui: &mut Ui, name: &str, enabled: bool, edge: f32) -> Response {
    let action = if enabled {
        "Disable {name}"
    } else {
        "Enable {name}"
    };
    let label = tr_fmt(action, &[("name", &name)]);
    // An eye, struck through and weak while disabled, filling 58 % of the
    // button; hovering fills a circle behind it.
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(edge), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        if response.hovered() || response.has_focus() {
            painter.rect_filled(rect, edge * 0.5, visuals.widgets.hovered.weak_bg_fill);
        }
        let color = if enabled {
            visuals.text_color()
        } else {
            visuals.weak_text_color()
        };
        let icon = Rect::from_center_size(rect.center(), egui::Vec2::splat(edge * 0.58));
        let glyph = if enabled {
            moduwu_design::Icon::Eye
        } else {
            moduwu_design::Icon::EyeSlash
        };
        moduwu_design::paint_icon(painter, icon, glyph, color);
    }
    response.on_hover_text(label)
}

pub(super) fn mask_selection_sense(ui: &Ui) -> Sense {
    if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        Sense::click()
    } else {
        Sense::click_and_drag()
    }
}
