use super::*;
use crate::app::{MaskStripActions, MaskStripCommand};
use crate::i18n::{tr, tr_fmt};
use crate::performance_settings::{MaskListPlacement, MaskOverlayTint};
use eframe::egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind};
use egui_phosphor::bold;

/// Width of the floating list, in points.
const LIST_WIDTH: f32 = 176.0;
/// The narrowest the floating list gets before it collapses, in points.
const MIN_LIST_WIDTH: f32 = 160.0;
/// The floating list's width and its narrowest on tablets: the pointer
/// list's, with room for the menu button a touch screen always shows and
/// its larger eye.
const TABLET_LIST_WIDTH: f32 = 224.0;
const TABLET_MIN_LIST_WIDTH: f32 = 208.0;
/// Space between the floating list or the side strip and the canvas edges,
/// in points.
pub(in crate::ui::sidebar) const LIST_INSET: f32 = 12.0;
/// Space between the floating list's edge and its rows, in points.
const LIST_MARGIN: i8 = 6;
const PORTRAIT_INSET: f32 = 8.0;
pub(super) const THUMBNAIL_TARGET: f32 = 70.0;
/// Accent opacity of the selected rows, and of the open mask in the
/// Portrait strip.
pub(super) const SELECTED_ROW_TINT: f32 = 0.28;
/// Opacity of the surfaces that float over the photo.
const SURFACE_OPACITY: f32 = 0.84;
/// Diameter of an overlay swatch's colour dot, in points.
const SWATCH_DOT_EDGE: f32 = 12.0;
/// The selected mask's preview takes the photo's ratio across the list, up
/// to this height in points; a taller photo's preview is narrower than the
/// list and centred in it, so the list stays a few rows' worth.
const PREVIEW_MAX_HEIGHT: f32 = 200.0;
/// The ratios (width over height) the preview keeps; a photo beyond them is
/// fitted inside with bars, so the name bar and the overlay controls keep
/// their room.
const PREVIEW_ASPECT_RANGE: std::ops::RangeInclusive<f32> = 0.4..=2.5;
/// Space left of the selected mask's component rows; a guide line runs down
/// its middle.
const COMPONENT_INDENT: f32 = 10.0;
/// Where an action row such as New mask puts its plus (its centre) and
/// starts its label (`KIND_CENTER - KIND_ICON_EDGE / 2`), from the row's
/// left edge.
const SIGN_CENTER: f32 = 10.0;
const KIND_CENTER: f32 = 27.0;
const KIND_ICON_EDGE: f32 = 15.0;
/// Width of an eye's target in a desktop row; it spans the row's height.
const EYE_TARGET_WIDTH: f32 = 28.0;
/// Space above and below the divider over the expanded list's last row.
const FOOTER_GAP: f32 = 4.0;
/// Space between the side strip's edge and its contents, as the Portrait
/// strip's.
const STRIP_MARGIN: f32 = 4.0;
/// The overlay colours in the order the swatches show them.
const OVERLAY_TINTS: [(MaskOverlayTint, &str); 6] = [
    (MaskOverlayTint::Auto, "Auto"),
    (MaskOverlayTint::Red, "Red"),
    (MaskOverlayTint::Green, "Green"),
    (MaskOverlayTint::Blue, "Blue"),
    (MaskOverlayTint::Yellow, "Yellow"),
    (MaskOverlayTint::White, "White"),
];

/// The translucent surface the mask list and the AI update card float over
/// the photo on, with a hairline edge and, where it floats free of the
/// canvas edges, [`Self::SHADOW`].
pub(in crate::ui::sidebar) struct PhotoSurface {
    pub(in crate::ui::sidebar) fill: Color32,
    pub(in crate::ui::sidebar) edge: Stroke,
}

impl PhotoSurface {
    pub(in crate::ui::sidebar) const SHADOW: egui::epaint::Shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(70),
    };

    /// A `floating` surface, such as the expanded list, takes a stronger
    /// edge than a strip.
    pub(in crate::ui::sidebar) fn of(ui: &Ui, floating: bool) -> Self {
        let visuals = ui.visuals();
        Self {
            fill: visuals.panel_fill.gamma_multiply(SURFACE_OPACITY),
            edge: Stroke::new(
                1.0,
                visuals.panel_fill.lerp_to_gamma(
                    visuals.strong_text_color(),
                    if floating { 0.42 } else { 0.22 },
                ),
            ),
        }
    }
}

impl Sidebar {
    pub(crate) fn shows_mask_list(app: &CalibRawApp) -> bool {
        app.ui.sidebar_tab == SidebarTab::Masks
    }

    fn mask_list_height_id(shown: MaskListOnPhoto) -> egui::Id {
        egui::Id::new(("floating-mask-list-height", shown))
    }

    /// The docked column's width while the list is docked, expanded and
    /// fits beside the panel; otherwise the list shows over the photo
    /// ([`Self::mask_list_on_canvas`]).
    pub(crate) fn mask_list_docked_width(app: &CalibRawApp, ui: &Ui) -> Option<f32> {
        (Self::shows_mask_list(app)
            && app.preferences.mask_list_placement == MaskListPlacement::Docked
            && !app.preferences.mask_list_collapsed)
            .then(|| Self::docked_mask_list_width(ui.ctx()))
            .filter(|&width| ui.available_width() >= width + 160.0)
    }

    /// The docked column's width, the gap beside it included: 244 points
    /// wide in Modern, 212 in Compact and 292 on tablets, as much wider as
    /// their floating list.
    fn docked_mask_list_width(ctx: &egui::Context) -> f32 {
        let surfaces = crate::ui::layout::DockedSurfaces::of(ctx);
        let metrics = moduwu_design::Metrics::of(ctx);
        let column = if metrics.touch_layout {
            292.0
        } else if metrics.density.is_compact() {
            212.0
        } else {
            244.0
        };
        column + surfaces.gap()
    }

    /// The floating list's width and the narrowest it gets before it
    /// collapses.
    pub(in crate::ui::sidebar) fn floating_mask_list_widths(ctx: &egui::Context) -> (f32, f32) {
        if moduwu_design::Metrics::of(ctx).touch_layout {
            (TABLET_LIST_WIDTH, TABLET_MIN_LIST_WIDTH)
        } else {
            (LIST_WIDTH, MIN_LIST_WIDTH)
        }
    }

    /// Whether the collapsed list can expand where it is placed: the
    /// floating list needs the canvas wide enough for it, the docked column
    /// a window wide enough for it beside the panel.
    fn mask_list_can_expand(app: &CalibRawApp, ctx: &egui::Context) -> bool {
        match app.preferences.mask_list_placement {
            MaskListPlacement::Docked => ctx.content_rect().width() >= 640.0,
            MaskListPlacement::Floating => {
                let (_, min_width) = Self::floating_mask_list_widths(ctx);
                crate::ui::preview::exposed_canvas(ctx)
                    .is_none_or(|canvas| canvas.width() >= min_width + 2.0 * LIST_INSET)
            }
        }
    }

    /// The height `shown` measured for itself, its margins included, when
    /// it was last drawn.
    fn measured_mask_list_height(ctx: &egui::Context, shown: MaskListOnPhoto) -> Option<f32> {
        ctx.data(|data| data.get_temp(Self::mask_list_height_id(shown)))
    }

    /// Remembers the measured `height` of `shown`. When it changed, the
    /// list was placed with the old one this pass, so the pass is discarded
    /// and laid out again; where egui declines another pass, the next frame
    /// corrects it.
    fn remember_mask_list_height(ctx: &egui::Context, shown: MaskListOnPhoto, height: f32) {
        if Self::measured_mask_list_height(ctx, shown)
            .is_some_and(|known| (known - height).abs() < 0.5)
        {
            return;
        }
        ctx.data_mut(|data| data.insert_temp(Self::mask_list_height_id(shown), height));
        ctx.request_discard("floating mask list height");
        ctx.request_repaint();
    }

    /// Where the mask list shows over the docked arrangement's `canvas`,
    /// unless it is `docked` beside the panel: the expanded list floating
    /// at the top right, or, while it is collapsed or its placement has no
    /// room for it, the side strip down the right edge.
    pub(crate) fn mask_list_on_canvas(
        app: &CalibRawApp,
        ctx: &egui::Context,
        canvas: Rect,
        docked: bool,
    ) -> Option<(Rect, MaskListOnPhoto)> {
        if !Self::shows_mask_list(app) || docked {
            return None;
        }
        let available = canvas.width() - 2.0 * LIST_INSET;
        // A canvas too short for the list hides it. Otherwise the list is as
        // tall as it measured itself, up to the canvas, however short that
        // is: a list that is only New mask is shorter than the threshold, and
        // a hidden list would never measure itself again. Before the first
        // measurement it takes the canvas; that pass is discarded.
        let room = canvas.height() - 2.0 * LIST_INSET;
        if room < 70.0 {
            return None;
        }
        let (list_width, min_width) = Self::floating_mask_list_widths(ctx);
        let shown = if app.preferences.mask_list_placement == MaskListPlacement::Floating
            && !app.preferences.mask_list_collapsed
            && available >= min_width
        {
            MaskListOnPhoto::List
        } else {
            MaskListOnPhoto::SideStrip
        };
        let width = match shown {
            MaskListOnPhoto::List => list_width.min(available),
            MaskListOnPhoto::SideStrip | MaskListOnPhoto::BottomStrip => {
                Self::SIDE_MASK_STRIP_WIDTH
            }
        };
        if available < width {
            return None;
        }
        let height = Self::measured_mask_list_height(ctx, shown)
            .unwrap_or(f32::INFINITY)
            .min(room);
        let rect = Rect::from_min_size(
            egui::pos2(
                canvas.right() - LIST_INSET - width,
                canvas.top() + LIST_INSET,
            ),
            egui::vec2(width, height),
        );
        Some((rect, shown))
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
        shown: MaskListOnPhoto,
    ) {
        let id = match shown {
            MaskListOnPhoto::List => "floating-mask-list",
            MaskListOnPhoto::BottomStrip => "portrait-mask-strip",
            MaskListOnPhoto::SideStrip => "side-mask-strip",
        };
        let strip = shown != MaskListOnPhoto::List;
        egui::Area::new(egui::Id::new(id))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                // A painter fill keeps the scroll fade off the surface, as
                // content cannot fade into a translucent colour.
                let surface = PhotoSurface::of(ui, !strip);
                let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius;
                if shown != MaskListOnPhoto::BottomStrip {
                    ui.painter()
                        .add(PhotoSurface::SHADOW.as_shape(rect, radius));
                }
                ui.set_clip_rect(rect);
                ui.painter()
                    .rect(rect, radius, surface.fill, surface.edge, StrokeKind::Inside);
                let margin = if strip {
                    STRIP_MARGIN
                } else {
                    f32::from(LIST_MARGIN)
                };
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(margin)));
                let height = match shown {
                    MaskListOnPhoto::BottomStrip => {
                        Self::show_mask_strip(
                            &mut ui,
                            app,
                            frame,
                            MaskListStyle::Strip(MaskStripOrientation::Horizontal),
                        );
                        return;
                    }
                    MaskListOnPhoto::SideStrip => Self::show_side_mask_strip(&mut ui, app, frame),
                    MaskListOnPhoto::List => {
                        Self::show_desktop_mask_list(&mut ui, app, frame, false)
                    }
                };
                Self::remember_mask_list_height(ctx, shown, height + 2.0 * margin);
            });
    }

    /// The collapsed desktop list: Expand, then the Portrait strip turned
    /// upright, its cards stacked down the canvas's right edge. Returns the
    /// height the contents need, cards scrolled out of view included.
    fn show_side_mask_strip(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) -> f32 {
        let top = ui.cursor().top();
        let can_expand = Self::mask_list_can_expand(app, ui.ctx());
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let edge = egui::Vec2::splat(if metrics.touch_layout {
            touch_button_edge(metrics)
        } else {
            28.0
        });
        ui.vertical_centered(|ui| {
            if ui
                .add_enabled_ui(can_expand, |ui| {
                    moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::Expand,
                        edge,
                        tr("Expand mask list"),
                    )
                })
                .inner
                .clicked()
            {
                app.set_mask_list_collapsed(false);
                ui.ctx().request_discard("mask list expanded");
            }
        });
        ui.add_space(moduwu_design::SPACE_XS);
        let header = ui.cursor().top() - top;
        let cards = Self::show_mask_strip(
            ui,
            app,
            frame,
            MaskListStyle::Strip(MaskStripOrientation::Vertical),
        );
        header + cards.height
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
    /// the panel, the same in both: a row per mask in stack order, the
    /// selected one opened into its coverage preview and its indented
    /// components, then New mask, Dock or Float and Collapse in the last
    /// row. Collapsed, it is the side strip instead
    /// ([`Self::show_side_mask_strip`]). New's picker opens left of the
    /// list, over the canvas.
    ///
    /// Returns the height the contents need, rows scrolled out of view
    /// included, which the floating list takes as its own.
    pub(crate) fn show_desktop_mask_list(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        docked: bool,
    ) -> f32 {
        let can_add_group = app.masks.stack.masks.len() < MAX_LOCAL_MASKS;
        // Like the panel, the list leaves its own space between its parts.
        ui.spacing_mut().item_spacing.y = 0.0;
        let list_edge = if docked {
            ui.max_rect().left() - Self::docked_mask_list_margin(ui.ctx())
        } else {
            ui.max_rect().left() - f32::from(LIST_MARGIN)
        };

        let footer_height = list_footer_height(ui.ctx());
        let body = ui.available_rect_before_wrap();
        let split = (body.bottom() - footer_height).max(body.top());
        let list_rect = Rect::from_min_max(body.min, egui::pos2(body.right(), split));
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        list.shrink_clip_rect(list_rect);
        let cards = Self::show_mask_strip(&mut list, app, frame, MaskListStyle::Rows);
        if let Some(preview) = cards.preview {
            Self::show_preview_overlay_controls(&mut list, app, preview);
        }
        // The last row follows the masks, and stays at the bottom once they
        // fill the list.
        let footer_top = list.min_rect().bottom().clamp(body.top(), split);
        let footer_rect = Rect::from_min_max(
            egui::pos2(body.left(), footer_top),
            egui::pos2(body.right(), footer_top + footer_height),
        );
        let mut footer = ui.new_child(egui::UiBuilder::new().max_rect(footer_rect));
        footer.shrink_clip_rect(footer_rect);
        let new_mask =
            Self::show_mask_list_footer(&mut footer, app, docked, can_add_group, list_edge);
        Self::create_listed_mask(ui, app, frame, new_mask);
        ui.advance_cursor_after_rect(body);
        cards.height + footer_height
    }

    /// Creates a mask of the `kind` picked from the list's New mask.
    fn create_listed_mask(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        kind: Option<MaskKind>,
    ) {
        let Some(kind) = kind else {
            return;
        };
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

    /// The expanded list's last row under a divider: New mask, then Dock or
    /// Float and Collapse. Returns the kind picked for a new mask.
    fn show_mask_list_footer(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        docked: bool,
        can_add_group: bool,
        list_edge: f32,
    ) -> Option<MaskKind> {
        let row = MaskListMetrics::of(ui.ctx()).mask_row;
        let divider = ui.max_rect().top() + FOOTER_GAP;
        ui.painter().hline(
            ui.max_rect().x_range(),
            divider,
            Stroke::new(1.0, moduwu_design::divider_color(ui.visuals())),
        );
        ui.add_space(2.0 * FOOTER_GAP + 1.0);
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let edge = egui::Vec2::splat(if metrics.touch_layout {
            touch_button_edge(metrics)
        } else {
            28.0
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), row),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if moduwu_design::ghost_icon_button(
                    ui,
                    moduwu_design::Icon::Collapse,
                    edge,
                    tr("Collapse mask list"),
                )
                .clicked()
                {
                    app.set_mask_list_collapsed(true);
                    ui.ctx().request_discard("mask list collapsed");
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
                if moduwu_design::ghost_icon_button(ui, glyph, edge, label).clicked() {
                    app.set_mask_list_placement(next);
                    ui.ctx().request_discard("mask list placement");
                }
                kind_picker::new_mask_row(ui, can_add_group, list_edge, row)
            },
        )
        .inner
    }

    /// The overlay switch and colour menu at the top right of the selected
    /// mask's `preview`: a dark pill over the photo holding the switch,
    /// filled with the accent while on, and a dot of the overlay colour that
    /// opens the swatches.
    fn show_preview_overlay_controls(ui: &mut Ui, app: &mut CalibRawApp, preview: Rect) {
        use crate::app::preview_visibility::PreviewVisibility;
        const INSET: f32 = 6.0;
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let edge = if metrics.touch_layout {
            touch_button_edge(metrics) - 4.0
        } else {
            24.0
        };
        let pill = Rect::from_min_size(
            egui::pos2(preview.right() - INSET - 2.0 * edge, preview.top() + INSET),
            egui::vec2(2.0 * edge, edge),
        );
        let (switch_rect, colour_rect) = pill.split_left_right_at_fraction(0.5);
        // Under the list's own id: the frame Float is pressed in draws both
        // the docked column and the floating list, each with these controls.
        let id = ui.make_persistent_id("mask-list-overlay");
        let forced = PreviewVisibility::mask_overlay_forced(ui.ctx());
        let switch_label = tr("Keep overlay visible");
        let switch = ui.interact(switch_rect, id.with("switch"), Sense::click());
        switch.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                forced,
                switch_label,
            )
        });
        let colour_label = tr("Overlay color");
        let colour = ui.interact(colour_rect, id.with("colour"), Sense::click());
        colour.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), colour_label)
        });

        if ui.is_rect_visible(pill) {
            let painter = ui.painter();
            let radius = (edge * 0.5) as u8;
            let left = egui::CornerRadius {
                nw: radius,
                sw: radius,
                ne: 0,
                se: 0,
            };
            let right = egui::CornerRadius {
                nw: 0,
                sw: 0,
                ne: radius,
                se: radius,
            };
            painter.rect_filled(pill, radius, Color32::from_black_alpha(150));
            if forced {
                painter.rect_filled(switch_rect, left, ui.visuals().selection.bg_fill);
            }
            for (response, rect, corners) in
                [(&switch, switch_rect, left), (&colour, colour_rect, right)]
            {
                if response.hovered() || response.has_focus() {
                    painter.rect_filled(rect, corners, Color32::from_white_alpha(28));
                }
                if response.has_focus() {
                    painter.rect_stroke(
                        rect,
                        corners,
                        ui.visuals().selection.stroke,
                        StrokeKind::Inside,
                    );
                }
            }
            moduwu_design::Glyph::from(bold::DROP_HALF).paint(
                painter,
                switch_rect.center(),
                edge * 0.6,
                Color32::WHITE,
            );
            paint_tint_dot(
                painter,
                colour_rect.center(),
                SWATCH_DOT_EDGE * 0.5,
                app.preferences.mask_overlay_tint,
                Color32::from_white_alpha(150),
            );
        }
        if switch.on_hover_text(switch_label).clicked() {
            PreviewVisibility::toggle_mask_overlay(ui.ctx());
        }
        let colour = colour.on_hover_text(colour_label);
        moduwu_design::dropdown_menu(&colour, |ui| {
            moduwu_design::menu_title(ui, colour_label);
            let edge = overlay_swatch_edge(moduwu_design::Metrics::of(ui.ctx()));
            ui.allocate_ui_with_layout(
                egui::vec2(6.0 * edge, edge),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| Self::show_overlay_swatches(ui, app, edge),
            );
        });
    }

    /// The overlay colours as a row of swatches `edge` points square, the
    /// chosen one ringed.
    fn show_overlay_swatches(ui: &mut Ui, app: &mut CalibRawApp, edge: f32) {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (tint, label) in OVERLAY_TINTS {
            let selected = app.preferences.mask_overlay_tint == tint;
            if overlay_swatch(ui, tint, tr(label), selected, edge).clicked() {
                app.set_mask_overlay_tint(tint);
            }
        }
    }

    /// Colour swatches and the switch that keeps the mask overlay visible,
    /// for the Portrait Mask tab.
    pub(super) fn show_mask_overlay_controls(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::app::preview_visibility::PreviewVisibility;
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let stacked = stacked_overlay_controls(metrics, ui.available_width());
        let edge = overlay_swatch_edge(metrics);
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
                |ui| Self::show_overlay_swatches(ui, app, edge.min(ui.available_width() / 6.0)),
            );
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), edge.max(metrics.control_height)),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    Self::show_overlay_swatches(ui, app, edge.min(ui.available_width() / 6.0));
                    ui.add_space(moduwu_design::SPACE_SM);
                    show_switch(ui);
                },
            );
        }
    }
}

/// One overlay colour as a round swatch `edge` points square, ringed while
/// `selected`.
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
    paint_tint_dot(painter, center, radius, tint, outline);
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

/// The overlay colour `tint` as a dot of `radius` at `center`, edged in
/// `outline`. Auto shows the add and subtract component colours as halves.
fn paint_tint_dot(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    tint: MaskOverlayTint,
    outline: Color32,
) {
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

/// Height of the expanded list's last row with the divider and the space
/// around it.
fn list_footer_height(ctx: &egui::Context) -> f32 {
    2.0 * FOOTER_GAP + 1.0 + MaskListMetrics::of(ctx).mask_row
}

/// Size of the selected mask's preview in a list `width` points wide, for
/// a photo of `aspect` (width over height): the photo's ratio, as wide as
/// the list unless that would be taller than [`PREVIEW_MAX_HEIGHT`].
pub(super) fn preview_size(width: f32, aspect: f32) -> egui::Vec2 {
    let aspect = aspect.clamp(*PREVIEW_ASPECT_RANGE.start(), *PREVIEW_ASPECT_RANGE.end());
    let height = (width / aspect).min(PREVIEW_MAX_HEIGHT);
    egui::vec2((height * aspect).min(width), height)
}

/// What the mask list shows over the photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MaskListOnPhoto {
    /// The expanded desktop list, at the canvas's top right.
    List,
    /// The Portrait strip, along the bottom of the photo.
    BottomStrip,
    /// The collapsed desktop list: the Portrait strip turned upright, down
    /// the canvas's right edge.
    SideStrip,
}

/// How the mask cards draw: as the desktop list's rows, or as the strip of
/// thumbnails running one way.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MaskListStyle {
    Rows,
    Strip(MaskStripOrientation),
}

impl MaskListStyle {
    pub(super) fn orientation(self) -> MaskStripOrientation {
        match self {
            Self::Strip(orientation) => orientation,
            Self::Rows => MaskStripOrientation::Vertical,
        }
    }
}

/// Row heights of the desktop mask list: compact density packs them
/// tighter; touch layouts keep finger-sized rows.
#[derive(Clone, Copy)]
pub(super) struct MaskListMetrics {
    /// The list's last row and the name bar on the open mask's preview.
    pub(super) mask_row: f32,
    /// The area, in square points, of the coverage thumbnail of a mask that
    /// is not open, in the photo's ratio ([`super::thumbnails::thumbnail_size`]):
    /// large enough to tell the masks apart. Its row is as tall as it.
    pub(super) closed_thumbnail_area: f32,
    /// The least height of a component's row, and of Add, Subtract and
    /// Intersect.
    pub(super) component_row: f32,
    /// The area, in square points, of a component row's coverage
    /// thumbnail, in the photo's ratio: a little smaller than a closed
    /// mask's, large enough to read.
    pub(super) component_thumbnail_area: f32,
}

impl MaskListMetrics {
    pub(super) fn of(ctx: &egui::Context) -> Self {
        let metrics = moduwu_design::Metrics::of(ctx);
        // A tablet's rows hold its 36 pt buttons (`touch_button_edge`) at the
        // touch control height, with Modern's thumbnails.
        let (mask_row, closed_thumbnail_area, component_row, component_thumbnail_area) =
            if metrics.phone_layout {
                (48.0, 72.0 * 48.0, 42.0, 66.0 * 44.0)
            } else if metrics.touch_layout {
                (40.0, 60.0 * 40.0, 36.0, 54.0 * 36.0)
            } else if metrics.density.is_compact() {
                (30.0, 54.0 * 36.0, 24.0, 48.0 * 32.0)
            } else {
                (32.0, 60.0 * 40.0, 26.0, 54.0 * 36.0)
            };
        Self {
            mask_row,
            closed_thumbnail_area,
            component_row,
            component_thumbnail_area,
        }
    }
}

/// Height of a component row in the Portrait Mask tab.
pub(super) fn sheet_component_row(ctx: &egui::Context) -> f32 {
    let metrics = moduwu_design::Metrics::of(ctx);
    if metrics.touch_layout {
        42.0
    } else if metrics.density.is_compact() {
        26.0
    } else {
        30.0
    }
}

/// A mask that is not open in the list: a coverage thumbnail `thumbnail`
/// points large in the photo's ratio, which `paint_thumbnail` paints, the
/// name and the enable eye, on a row as tall as the thumbnail and its inset,
/// tinted while `selected`. Touch layouts add the menu `menu` fills;
/// elsewhere it opens with a secondary click. The row left of the buttons
/// selects the mask (and drags it, with a pointer). Returns that response
/// and whether the eye was clicked.
pub(super) fn mask_row(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    enabled: bool,
    thumbnail: egui::Vec2,
    paint_thumbnail: impl FnOnce(&egui::Painter, Rect, f32),
    menu: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let touch = metrics.touch_layout;
    let height = (thumbnail.y + 8.0).max(MaskListMetrics::of(ui.ctx()).mask_row);
    // The eye keeps the size it has on the list's other rows.
    let edge = if touch {
        touch_button_edge(metrics)
    } else {
        24.0
    };
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = edge;
            let full = ui.available_rect_before_wrap();
            let full = Rect::from_min_size(full.min, egui::vec2(full.width(), height));
            let eye = eye_target(touch, edge, height);
            let more = if touch { edge + 2.0 } else { 0.0 };
            let width = (ui.available_width() - more - eye.x - 2.0).max(1.0);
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
            // Inset by 4 points on every side but the far one.
            let thumb = Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.center().y - thumbnail.y * 0.5),
                thumbnail,
            );
            paint_thumbnail(&painter, thumb, Sidebar::COVER_RADIUS);
            let color = if enabled {
                visuals.text_color()
            } else {
                visuals.weak_text_color()
            };
            let text_left = thumb.right() + 8.0;
            let text = egui::WidgetText::from(egui::RichText::new(name).color(color)).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (rect.right() - text_left - 2.0).max(1.0),
                egui::TextStyle::Body,
            );
            painter.galley(
                egui::pos2(text_left, rect.center().y - text.size().y * 0.5),
                text,
                color,
            );
            if touch {
                more_button(ui, edge, menu);
            }
            let eye = eye_button(ui, name, enabled, eye, edge);
            (response.on_hover_text(name), eye.clicked())
        },
    )
    .inner
}

/// The mask open in the list: its coverage preview `size` points large,
/// centred across the list, which `thumbnail` paints, with the name, the enable eye
/// and the menu `menu` fills on a scrim along its lower edge. The preview
/// selects the mask (and drags it, with a pointer). Returns that response
/// and whether the eye was clicked.
pub(super) fn mask_preview(
    ui: &mut Ui,
    name: &str,
    enabled: bool,
    size: egui::Vec2,
    thumbnail: impl FnOnce(&egui::Painter, Rect, f32),
    menu: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let (id, row) = ui.allocate_space(egui::vec2(ui.available_width(), size.y));
    let rect = Rect::from_center_size(row.center(), size);
    let selection = ui.interact(rect, id, mask_selection_sense(ui));
    selection.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            true,
            name,
        )
    });
    // Rounded as the list's surface, whose corners it sits in.
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius;
    thumbnail(ui.painter(), rect, radius);
    let bar_height = MaskListMetrics::of(ui.ctx()).mask_row;
    let bar = Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - bar_height),
        rect.max,
    );
    paint_bottom_scrim(ui.painter(), rect, bar.top() - 12.0, radius);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, moduwu_design::selection_outline(ui.visuals())),
        StrokeKind::Inside,
    );
    if selection.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            ui.visuals().selection.stroke,
            StrokeKind::Inside,
        );
    }

    // The name and buttons read in white over the scrim in every theme.
    let mut bar_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar.shrink2(egui::vec2(4.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    {
        let visuals = bar_ui.visuals_mut();
        visuals.override_text_color = Some(Color32::WHITE);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_white_alpha(36);
        visuals.widgets.active.weak_bg_fill = Color32::from_white_alpha(56);
    }
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let edge = if metrics.touch_layout {
        touch_button_edge(metrics)
    } else {
        (bar_height - 8.0).max(20.0)
    };
    bar_ui.spacing_mut().item_spacing.x = 2.0;
    bar_ui.spacing_mut().interact_size.y = edge;
    more_button(&mut bar_ui, edge, menu);
    let eye = eye_button(&mut bar_ui, name, enabled, egui::Vec2::splat(edge), edge);
    let name_rect = bar_ui.available_rect_before_wrap();
    let color = if enabled {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(150)
    };
    let text = egui::WidgetText::from(egui::RichText::new(name).strong().color(color)).into_galley(
        &bar_ui,
        Some(egui::TextWrapMode::Truncate),
        (name_rect.width() - 6.0).max(1.0),
        egui::TextStyle::Body,
    );
    ui.painter().galley(
        egui::pos2(name_rect.left() + 4.0, bar.center().y - text.size().y * 0.5),
        text,
        color,
    );
    (selection.on_hover_text(name), eye.clicked())
}

/// A mask's ⋯ button `edge` points square, opening `menu`, which titles
/// itself.
fn more_button(ui: &mut Ui, edge: f32, menu: impl FnOnce(&mut Ui)) {
    let more = moduwu_design::ghost_icon_button(
        ui,
        moduwu_design::Icon::More,
        egui::Vec2::splat(edge),
        tr("More actions"),
    );
    moduwu_design::dropdown_menu(&more, menu);
}

/// Darkens the lower part of `rect`, whose corners are rounded by `radius`,
/// from clear at `top` to a scrim at its bottom edge, so text over a photo
/// stays legible.
fn paint_bottom_scrim(painter: &egui::Painter, rect: Rect, top: f32, radius: f32) {
    const STEPS: usize = 6;
    const DARKEST: f32 = 190.0;
    let top = top.clamp(rect.top(), rect.bottom() - radius);
    let shade = |y: f32| {
        let t = ((y - top) / (rect.bottom() - top)).clamp(0.0, 1.0);
        Color32::from_black_alpha((t * DARKEST) as u8)
    };
    // The outline from the top left, clockwise: down the right edge, round
    // both lower corners, and up the left edge. It is convex, so a fan from
    // its middle fills it; the shade varies linearly with height, which the
    // triangles interpolate exactly.
    let mut outline = vec![egui::pos2(rect.left(), top), egui::pos2(rect.right(), top)];
    let corners = [
        (
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            std::f32::consts::FRAC_PI_2,
        ),
    ];
    for (center, start) in corners {
        for step in 0..=STEPS {
            let angle = start + std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
            outline.push(center + radius * egui::vec2(angle.cos(), angle.sin()));
        }
    }
    let middle = egui::pos2(rect.center().x, (top + rect.bottom()) * 0.5);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(middle, shade(middle.y));
    for point in &outline {
        mesh.colored_vertex(*point, shade(point.y));
    }
    let count = outline.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % count);
    }
    painter.add(mesh);
}

/// The selected mask's component rows and its Add component row, indented
/// under its preview with a guide line down the indent.
pub(super) fn component_group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let left = ui.max_rect().left();
    let shown = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: COMPONENT_INDENT as i8,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            add_contents(ui)
        });
    let rows = shown.response.rect;
    ui.painter().vline(
        left + COMPONENT_INDENT * 0.5,
        rows.y_range().shrink(4.0),
        Stroke::new(1.0, moduwu_design::divider_color(ui.visuals())),
    );
    shown.inner
}

/// A plain row `height` points tall that starts the action `label`: a plus
/// where component rows show their combine sign, then the label where their
/// kind icon starts. It fills on hover like the rows around it.
pub(super) fn action_row(ui: &mut Ui, label: &str, height: f32) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
        let active = ui.is_enabled() && (response.hovered() || response.has_focus());
        if active {
            painter.rect_filled(rect, radius, visuals.widgets.hovered.weak_bg_fill);
        }
        if response.has_focus() {
            painter.rect_stroke(rect, radius, visuals.selection.stroke, StrokeKind::Inside);
        }
        let color = if !ui.is_enabled() {
            visuals.weak_text_color().gamma_multiply(0.5)
        } else if active {
            visuals.text_color()
        } else {
            visuals.weak_text_color()
        };
        moduwu_design::paint_icon(
            painter,
            Rect::from_center_size(
                egui::pos2(rect.left() + SIGN_CENTER, rect.center().y),
                egui::Vec2::splat(12.0),
            ),
            moduwu_design::Icon::Plus,
            color,
        );
        let text_left = rect.left() + KIND_CENTER - KIND_ICON_EDGE * 0.5;
        let text = egui::WidgetText::from(label).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (rect.right() - text_left - 4.0).max(1.0),
            egui::TextStyle::Body,
        );
        painter.galley(
            egui::pos2(text_left, rect.center().y - text.size().y * 0.5),
            text,
            color,
        );
    }
    response
}

/// A component row's coverage thumbnail: `size` points large in the
/// photo's ratio, which `paint` paints, with how the component combines
/// with the components above it (`None` for the first) on its corner.
pub(super) struct ComponentThumbnail<P> {
    pub(super) combine: Option<MaskCombineMode>,
    pub(super) size: egui::Vec2,
    pub(super) paint: P,
}

/// A component row at least `min_height` points tall: its coverage
/// thumbnail with how it combines on the corner, as the Portrait strip's
/// cards show it, then the name and the enable eye, whose target spans the
/// row's height. The selected row is tinted. Its menu opens with a
/// secondary click and from the panel's component heading. Returns the
/// selection response (which also drags the row) and whether the eye was
/// clicked.
pub(super) fn component_row(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    enabled: bool,
    min_height: f32,
    thumbnail: ComponentThumbnail<impl FnOnce(&egui::Painter, Rect)>,
) -> (Response, bool) {
    /// Space left of the thumbnail, which the combine glyph on its corner
    /// reaches into, and between the thumbnail and the name.
    const THUMBNAIL_LEFT: f32 = 6.0;
    const NAME_GAP: f32 = 8.0;
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let touch = metrics.touch_layout;
    let height = min_height.max(thumbnail.size.y + 8.0);
    // The eye keeps the size it has on the list's other rows.
    let edge = if touch {
        touch_button_edge(metrics)
    } else {
        20.0
    };
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = edge;
            let full = ui.available_rect_before_wrap();
            let full = Rect::from_min_size(full.min, egui::vec2(full.width(), height));
            let eye = eye_target(touch, edge, height);
            let width = (ui.available_width() - eye.x - 2.0).max(1.0);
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
            let y = rect.center().y;
            let image = Rect::from_min_size(
                egui::pos2(rect.left() + THUMBNAIL_LEFT, y - thumbnail.size.y * 0.5),
                thumbnail.size,
            );
            (thumbnail.paint)(&painter, image);
            if let Some(combine) = thumbnail.combine {
                super::thumbnails::paint_combine_corner(ui, image, combine, enabled);
            }
            let color = if enabled {
                visuals.text_color()
            } else {
                visuals.weak_text_color()
            };
            let text_left = image.right() + NAME_GAP;
            let text = egui::WidgetText::from(egui::RichText::new(name).color(color)).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (rect.right() - text_left - 2.0).max(1.0),
                egui::TextStyle::Body,
            );
            painter.galley(egui::pos2(text_left, y - text.size().y * 0.5), text, color);
            let eye = eye_button(ui, name, enabled, eye, edge);
            (response.on_hover_text(name), eye.clicked())
        },
    )
    .inner
}

/// The size of a row's eye target: finger-sized on touch layouts, and with
/// a pointer as tall as the row `height`, so it is easy to hit although its
/// glyph is small.
/// Edge of the list's eye, menu and footer buttons on touch screens, in
/// points: 40 on phones and 36 on tablets, whose list keeps the pointer
/// list's proportions.
fn touch_button_edge(metrics: moduwu_design::Metrics) -> f32 {
    if metrics.phone_layout {
        40.0
    } else {
        36.0
    }
}

fn eye_target(touch: bool, edge: f32, height: f32) -> egui::Vec2 {
    if touch {
        egui::Vec2::splat(edge)
    } else {
        egui::vec2(EYE_TARGET_WIDTH, height)
    }
}

/// The enable eye of the mask or component `name`, a button `size` points
/// large named for what it does, such as "Disable Sky". Its glyph fills
/// 58 % of `edge`.
pub(super) fn eye_button(
    ui: &mut Ui,
    name: &str,
    enabled: bool,
    size: egui::Vec2,
    edge: f32,
) -> Response {
    let action = if enabled {
        "Disable {name}"
    } else {
        "Enable {name}"
    };
    let label = tr_fmt(action, &[("name", &name)]);
    // An eye, struck through and weak while disabled; hovering fills a
    // rounded shape behind it.
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        if response.hovered() || response.has_focus() {
            let hover = Rect::from_center_size(
                rect.center(),
                egui::vec2(size.x, size.y.min(edge.max(size.x))),
            );
            painter.rect_filled(
                hover,
                hover.height() * 0.5,
                visuals.widgets.hovered.weak_bg_fill,
            );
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
