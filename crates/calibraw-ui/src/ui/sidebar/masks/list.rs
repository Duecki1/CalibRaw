use super::*;
use crate::app::{MaskStripActions, MaskStripCommand};
use crate::i18n::{tr, tr_fmt};
use crate::performance_settings::{MaskListCorner, MaskListPlacement, MaskOverlayTint};
use crate::ui::develop_viewport::{FLING_LOOKAHEAD, HANDLE_STRIP_HEIGHT, SETTLE_ANIMATION};
use eframe::egui::{Color32, Pos2, Rect, Response, Sense, Stroke, StrokeKind};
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
/// Space between a surface floating over the photo and the edges of a canvas
/// the photo reaches, in points.
const SURFACE_INSET: f32 = 12.0;
/// Space between a surface floating over the canvas, such as the mask list
/// or the AI update button, and a control above, below or beside it, in
/// points.
pub(in crate::ui::sidebar) const CONTROL_GAP: f32 = 8.0;
/// Space between the floating list's edge and its rows, in points.
const LIST_MARGIN: i8 = 6;
/// Accent opacity of the selected rows, and of the open mask in the mask
/// strips.
pub(super) const SELECTED_ROW_TINT: f32 = 0.28;
/// Opacity of the surfaces that float over the photo.
const SURFACE_OPACITY: f32 = 0.84;
/// Diameter of an overlay swatch's colour dot, in points.
const SWATCH_DOT_EDGE: f32 = 12.0;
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
/// The divider with the space on both sides of it.
const FOOTER_DIVIDER_HEIGHT: f32 = 2.0 * FOOTER_GAP + 1.0;
/// Space between the side strip's edge and its contents.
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
/// The corners the floating mask list moves to, in the order its handle's
/// menu lists them.
const MASK_LIST_CORNERS: [(MaskListCorner, &str); 4] = [
    (MaskListCorner::TopLeft, "Top left"),
    (MaskListCorner::TopRight, "Top right"),
    (MaskListCorner::BottomLeft, "Bottom left"),
    (MaskListCorner::BottomRight, "Bottom right"),
];

/// The translucent surface the mask list and the AI update button float over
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

    /// The handle at the top of the floating list and the side strip; only
    /// one of them shows at a time.
    fn mask_list_grip_id() -> egui::Id {
        egui::Id::new("mask-list-grip")
    }

    /// Where the handle's drag took hold, from the surface's top left.
    fn mask_list_grab_id() -> egui::Id {
        Self::mask_list_grip_id().with("grab")
    }

    /// The running [`MaskListSettle`].
    fn mask_list_settle_id() -> egui::Id {
        Self::mask_list_grip_id().with("settle")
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

    /// The part of a docked `canvas` that surfaces float in: where its photo
    /// is inset, the area that is fitted to, so their edges line up with those
    /// of a photo that fills it.
    pub(crate) fn docked_photo_area(ctx: &egui::Context, canvas: Rect) -> Rect {
        let photo_inset = crate::ui::layout::DockedSurfaces::of(ctx).photo_inset();
        canvas.shrink(photo_inset.max(SURFACE_INSET))
    }

    /// The part of an overlay layout's `exposed` canvas that surfaces float
    /// in.
    pub(crate) fn overlay_photo_area(exposed: Rect) -> Rect {
        exposed.shrink(SURFACE_INSET)
    }

    /// The floating list's width and the narrowest it gets before it
    /// collapses.
    fn floating_mask_list_widths(ctx: &egui::Context) -> (f32, f32) {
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
                    .is_none_or(|canvas| Self::docked_photo_area(ctx, canvas).width() >= min_width)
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
    /// unless it is `docked` beside the panel: the expanded list floating in
    /// the corner it was moved to, or, while it is collapsed or its
    /// placement has no room for it, the side strip down that corner's
    /// edge. It stays clear of the histogram overlay and of the
    /// `filmstrip_toggle`, and shows where its handle drags it or on its way
    /// to its corner.
    pub(crate) fn mask_list_on_canvas(
        app: &CalibRawApp,
        ctx: &egui::Context,
        canvas: Rect,
        docked: bool,
        filmstrip_toggle: Rect,
    ) -> Option<(Rect, MaskListOnPhoto)> {
        if !Self::shows_mask_list(app) || docked {
            return None;
        }
        let inner = Self::docked_photo_area(ctx, canvas);
        let available = inner.width();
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
            MaskListOnPhoto::SideStrip => Self::SIDE_MASK_STRIP_WIDTH,
        };
        if available < width {
            return None;
        }
        let corner = app.preferences.mask_list_corner;
        let left = if corner.is_left() {
            inner.left()
        } else {
            inner.right() - width
        };
        // The list's column ends short of the controls that own a corner of
        // the canvas: below one in its upper half, above one in its lower.
        let column = egui::Rangef::new(left, left + width);
        let (mut start, mut end) = (inner.top(), inner.bottom());
        for reserved in [
            Self::histogram_overlay_placement(ctx, app, inner),
            Some(filmstrip_toggle),
        ]
        .into_iter()
        .flatten()
        .filter(|reserved| reserved.x_range().intersects(column))
        {
            if reserved.center().y < canvas.center().y {
                start = start.max(reserved.bottom() + CONTROL_GAP);
            } else {
                end = end.min(reserved.top() - CONTROL_GAP);
            }
        }
        // A column too short for the list hides it. Otherwise the list is as
        // tall as it measured itself, up to the column, however short that
        // is: a list that is only New mask is shorter than the threshold, and
        // a hidden list would never measure itself again. Before the first
        // measurement it takes the column; that pass is discarded.
        let room = end - start;
        if room < 70.0 {
            return None;
        }
        let height = Self::measured_mask_list_height(ctx, shown)
            .unwrap_or(f32::INFINITY)
            .min(room);
        let top = if corner.is_top() { start } else { end - height };
        let resting = Rect::from_min_size(egui::pos2(left, top), egui::vec2(width, height));
        Some((Self::moving_mask_list(ctx, resting, inner), shown))
    }

    /// Where the list `resting` in its corner shows: on its way there from
    /// where it was released or moved from ([`MaskListSettle`]), or, while
    /// its handle is dragged and on the frame it is released, under the
    /// pointer within `inner`. A canvas resize alone moves it at once.
    fn moving_mask_list(ctx: &egui::Context, resting: Rect, inner: Rect) -> Rect {
        let settle_id = Self::mask_list_settle_id();
        let mut rect = resting;
        if let Some(settle) = ctx.data(|data| data.get_temp::<MaskListSettle>(settle_id)) {
            let now = ctx.input(|input| input.time);
            let t = ((now - settle.started) / f64::from(SETTLE_ANIMATION)).clamp(0.0, 1.0) as f32;
            if t < 1.0 && crate::ui::guide::motion::enabled(ctx) {
                let min = settle
                    .from
                    .lerp(resting.min, egui::emath::easing::cubic_out(t));
                rect = Rect::from_min_size(min, resting.size());
                ctx.request_repaint();
            } else {
                ctx.data_mut(|data| data.remove::<MaskListSettle>(settle_id));
            }
        }
        let grip = Self::mask_list_grip_id();
        if !ctx.is_being_dragged(grip) && ctx.drag_stopped_id() != Some(grip) {
            return rect;
        }
        let grab_id = Self::mask_list_grab_id();
        if ctx.drag_started_id() == Some(grip) {
            // Taken from where the list shows, on its way to a corner too, so
            // the point it was pressed at stays under the pointer.
            if let Some(origin) = ctx.input(|input| input.pointer.press_origin()) {
                ctx.data_mut(|data| data.insert_temp(grab_id, origin - rect.min));
            }
        }
        let Some(pointer) = ctx.input(|input| input.pointer.interact_pos()) else {
            return rect;
        };
        let grab = ctx
            .data(|data| data.get_temp::<egui::Vec2>(grab_id))
            .unwrap_or_default();
        // The list is never larger than `inner`.
        let min = (pointer - grab).clamp(inner.min, inner.max - rect.size());
        Rect::from_min_size(min, rect.size())
    }

    /// Moves the list to the corner it rests in from `from`, where it shows
    /// now, over [`SETTLE_ANIMATION`].
    fn settle_mask_list(ctx: &egui::Context, from: Pos2) {
        let started = ctx.input(|input| input.time);
        ctx.data_mut(|data| {
            data.insert_temp(
                Self::mask_list_settle_id(),
                MaskListSettle { from, started },
            );
        });
        ctx.request_repaint();
    }

    /// Shows the mask list `shown` at `rect` over `canvas`, under the handle
    /// that moves it to another corner.
    pub(crate) fn show_mask_list_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        rect: Rect,
        canvas: Rect,
        shown: MaskListOnPhoto,
    ) {
        let id = match shown {
            MaskListOnPhoto::List => "floating-mask-list",
            MaskListOnPhoto::SideStrip => "side-mask-strip",
        };
        let strip = shown != MaskListOnPhoto::List;
        crate::ui::keyboard_focus::region(
            ctx,
            crate::ui::keyboard_focus::FocusRegion::MaskList,
            rect,
        );
        egui::Area::new(egui::Id::new(id))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_mask_list(ui);
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                // A painter fill keeps the scroll fade off the surface, as
                // content cannot fade into a translucent colour.
                let surface = PhotoSurface::of(ui, !strip);
                let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius;
                ui.painter()
                    .add(PhotoSurface::SHADOW.as_shape(rect, radius));
                ui.set_clip_rect(rect);
                ui.painter()
                    .rect(rect, radius, surface.fill, surface.edge, StrokeKind::Inside);
                let band =
                    Rect::from_min_size(rect.min, egui::vec2(rect.width(), HANDLE_STRIP_HEIGHT));
                Self::show_mask_list_grip(ui, app, band, rect, canvas);
                let margin = if strip {
                    STRIP_MARGIN
                } else {
                    f32::from(LIST_MARGIN)
                };
                let mut contents = rect.shrink(margin);
                contents.min.y += HANDLE_STRIP_HEIGHT;
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(contents));
                let height = match shown {
                    MaskListOnPhoto::SideStrip => Self::show_side_mask_strip(&mut ui, app, frame),
                    MaskListOnPhoto::List => {
                        Self::show_desktop_mask_list(&mut ui, app, frame, false)
                    }
                };
                Self::remember_mask_list_height(
                    ctx,
                    shown,
                    HANDLE_STRIP_HEIGHT + height + 2.0 * margin,
                );
            });
        anchors::mark_rect(ctx, Anchor::MaskList, rect);
    }

    /// The handle in the `band` at the top of the list shown at `rect`: a
    /// drag moves the list over `canvas` and settles it in the corner of the
    /// quadrant it is released towards; a click, or Enter or Space while it
    /// has focus, opens a menu of the corners.
    fn show_mask_list_grip(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        band: Rect,
        rect: Rect,
        canvas: Rect,
    ) {
        let label = tr("Move mask list");
        let grip = Self::mask_list_grip_id();
        let response = ui.interact(band, grip, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let dragged = response.dragged();
        // egui counts the dragged widget as hovered, so Grab is set only
        // while it is not dragged, or it would replace Grabbing.
        let response = if dragged {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            response
        } else {
            response.on_hover_cursor(egui::CursorIcon::Grab)
        }
        .on_hover_text(label);
        if response.drag_stopped() {
            // The pointer, carried on by the speed it was released at, picks
            // the quadrant: a list nearly as tall as the canvas keeps its
            // centre near the canvas's whatever the user meant.
            let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
            let velocity = ui.ctx().input(|input| input.pointer.velocity());
            Self::settle_mask_list(ui.ctx(), rect.min);
            app.set_mask_list_corner(corner_at(pointer + velocity * FLING_LOOKAHEAD, canvas));
        }
        let visuals = ui.visuals();
        let painter = ui.painter();
        crate::ui::develop_viewport::paint_handle_pill(painter, band, dragged, visuals);
        if response.has_focus() {
            painter.rect_stroke(
                band.shrink(1.0),
                moduwu_design::Metrics::of(ui.ctx()).card_radius,
                visuals.selection.stroke,
                StrokeKind::Inside,
            );
        }
        moduwu_design::dropdown_menu(&response, |ui| {
            moduwu_design::menu_title(ui, label);
            let current = app.preferences.mask_list_corner;
            for (corner, name) in MASK_LIST_CORNERS {
                if ui
                    .add(moduwu_design::MenuItem::new(tr(name)).selected(corner == current))
                    .clicked()
                {
                    Self::settle_mask_list(ui.ctx(), rect.min);
                    app.set_mask_list_corner(corner);
                    ui.close();
                }
            }
        });
    }

    /// The collapsed desktop list: Expand, then the mask selector turned
    /// upright, its cards stacked down the edge of the list's corner. Returns the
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
                        collapse_expand_icons(app, false).1,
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
        header + cards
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
    /// selected one opened into its indented components, then New mask, the
    /// overlay switch and colour, Dock or Float and Collapse in the last
    /// row. Collapsed, it is the side strip instead
    /// ([`Self::show_side_mask_strip`]). New's picker opens left of the
    /// list, over the canvas, or below or above New where the list floats
    /// at a left corner ([`pickers_open_left`]).
    ///
    /// Returns the height the contents need, rows scrolled out of view
    /// included, which the floating list takes as its own.
    pub(crate) fn show_desktop_mask_list(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        docked: bool,
    ) -> f32 {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::MaskList);
        let can_add_group = app.masks.stack.masks.len() < MAX_LOCAL_MASKS;
        // Like the panel, the list leaves its own space between its parts.
        ui.spacing_mut().item_spacing.y = 0.0;
        let list_edge = if docked {
            Some(ui.max_rect().left() - Self::docked_mask_list_margin(ui.ctx()))
        } else {
            pickers_open_left(app).then(|| ui.max_rect().left() - f32::from(LIST_MARGIN))
        };

        // Without masks there is nothing to divide the last row from: it is
        // the whole list, centred in it.
        let divided = !app.masks.stack.masks.is_empty();
        let footer_height = list_footer_height(ui.ctx(), divided);
        let body = ui.available_rect_before_wrap();
        let split = (body.bottom() - footer_height).max(body.top());
        let list_rect = Rect::from_min_max(body.min, egui::pos2(body.right(), split));
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        list.shrink_clip_rect(list_rect);
        crate::ui::photo_contents::fade_in(&mut list);
        let cards = Self::show_mask_strip(&mut list, app, frame, MaskListStyle::Rows);
        // The last row follows the masks, and stays at the bottom once they
        // fill the list.
        let footer_top = list.min_rect().bottom().clamp(body.top(), split);
        let footer_rect = Rect::from_min_max(
            egui::pos2(body.left(), footer_top),
            egui::pos2(body.right(), footer_top + footer_height),
        );
        let mut footer = ui.new_child(egui::UiBuilder::new().max_rect(footer_rect));
        footer.shrink_clip_rect(footer_rect);
        let new_mask = Self::show_mask_list_footer(
            &mut footer,
            app,
            docked,
            divided,
            can_add_group,
            list_edge,
        );
        Self::create_listed_mask(ui, app, frame, new_mask);
        anchors::mark_rect(
            ui.ctx(),
            Anchor::MaskList,
            list.min_rect().union(footer_rect).intersect(ui.clip_rect()),
        );
        ui.advance_cursor_after_rect(body);
        cards + footer_height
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

    /// The expanded list's last row, under a divider where it is `divided`
    /// from masks above: New mask, the overlay switch and colour while a mask
    /// is selected, then Dock or Float and Collapse. Returns the kind picked
    /// for a new mask.
    fn show_mask_list_footer(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        docked: bool,
        divided: bool,
        can_add_group: bool,
        list_edge: Option<f32>,
    ) -> Option<MaskKind> {
        let row = MaskListMetrics::of(ui.ctx()).mask_row;
        if divided {
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.max_rect().top() + FOOTER_GAP,
                Stroke::new(1.0, moduwu_design::divider_color(ui.visuals())),
            );
            ui.add_space(FOOTER_DIVIDER_HEIGHT);
        }
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let edge = egui::Vec2::splat(if metrics.touch_layout {
            touch_button_edge(metrics)
        } else {
            24.0
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), row),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                // The four buttons are `edge` square with glyphs of one size:
                // font glyphs, which Moduwu sizes by the button's height.
                ui.spacing_mut().interact_size.y = edge.y;
                if moduwu_design::ghost_icon_button(
                    ui,
                    collapse_expand_icons(app, docked).0.glyph(),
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
                        moduwu_design::Icon::PopOut.glyph(),
                        tr("Float mask list"),
                        MaskListPlacement::Floating,
                    )
                } else {
                    (
                        moduwu_design::Icon::Dock.glyph(),
                        tr("Dock mask list"),
                        MaskListPlacement::Docked,
                    )
                };
                if moduwu_design::ghost_icon_button(ui, glyph, edge, label).clicked() {
                    app.set_mask_list_placement(next);
                    ui.ctx().request_discard("mask list placement");
                }
                if app.masks.stack.selected_mask.is_some() {
                    Self::show_footer_overlay_controls(ui, app, edge);
                }
                kind_picker::new_mask_row(ui, can_add_group, list_edge, row)
            },
        )
        .inner
    }

    /// The list's overlay controls, right to left: a dot of the overlay
    /// colour that opens the swatches, then the switch that keeps the overlay
    /// visible. Both are `size` points.
    fn show_footer_overlay_controls(ui: &mut Ui, app: &mut CalibRawApp, size: egui::Vec2) {
        use crate::app::preview_visibility::PreviewVisibility;
        let colour_label = tr("Overlay color");
        let (rect, colour) = ui.allocate_exact_size(size, Sense::click());
        colour.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), colour_label)
        });
        if ui.is_rect_visible(rect) {
            let visuals = ui.visuals();
            let painter = ui.painter();
            let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
            if colour.hovered() || colour.has_focus() {
                painter.rect_filled(rect, radius, visuals.widgets.hovered.weak_bg_fill);
            }
            if colour.has_focus() {
                painter.rect_stroke(rect, radius, visuals.selection.stroke, StrokeKind::Inside);
            }
            paint_tint_dot(
                painter,
                rect.center(),
                // As wide as the glyphs beside it draw.
                size.y * 0.22,
                app.preferences.mask_overlay_tint,
                visuals.weak_text_color(),
            );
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
        if moduwu_design::ghost_icon_toggle_button(
            ui,
            bold::DROP_HALF,
            PreviewVisibility::mask_overlay_forced(ui.ctx()),
            size,
            tr("Keep overlay visible"),
        )
        .clicked()
        {
            PreviewVisibility::toggle_mask_overlay(ui.ctx());
        }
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

/// Height of the expanded list's last row, with the divider and the space
/// around it where it is `divided` from masks above.
fn list_footer_height(ctx: &egui::Context, divided: bool) -> f32 {
    let divider = if divided { FOOTER_DIVIDER_HEIGHT } else { 0.0 };
    divider + MaskListMetrics::of(ctx).mask_row
}

/// What the mask list shows over the photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MaskListOnPhoto {
    /// The expanded desktop list, in the corner it was moved to.
    List,
    /// The collapsed desktop list: the mask selector turned upright, down
    /// the edge of the corner the list was moved to.
    SideStrip,
}

/// The floating mask list on its way to its corner, from `from` (its top
/// left) since `started` (egui's input time, in seconds).
#[derive(Clone, Copy)]
struct MaskListSettle {
    from: Pos2,
    started: f64,
}

/// The corner of `canvas` whose quadrant holds `point`.
fn corner_at(point: Pos2, canvas: Rect) -> MaskListCorner {
    let center = canvas.center();
    match (point.x < center.x, point.y < center.y) {
        (true, true) => MaskListCorner::TopLeft,
        (false, true) => MaskListCorner::TopRight,
        (true, false) => MaskListCorner::BottomLeft,
        (false, false) => MaskListCorner::BottomRight,
    }
}

/// Whether the kind pickers of the floating list and the side strip open
/// left of them, over the canvas: they do at a right corner. Moduwu's
/// pickers open only left of an edge or below or above their button, so at
/// a left corner they open below or above it.
pub(super) fn pickers_open_left(app: &CalibRawApp) -> bool {
    !app.preferences.mask_list_corner.is_left()
}

/// The Collapse and Expand icons of the list, `docked` or floating: they
/// point towards the edge the list collapses to and away from it. Moduwu's
/// point right and left, for the docked column and a right corner, so a
/// list at a left corner swaps them.
fn collapse_expand_icons(
    app: &CalibRawApp,
    docked: bool,
) -> (moduwu_design::Icon, moduwu_design::Icon) {
    use moduwu_design::Icon;
    if !docked && app.preferences.mask_list_corner.is_left() {
        (Icon::Expand, Icon::Collapse)
    } else {
        (Icon::Collapse, Icon::Expand)
    }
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
    /// The least height of a mask's row, and of the list's last row.
    pub(super) mask_row: f32,
    /// The area, in square points, of a mask row's coverage thumbnail, in
    /// the photo's ratio ([`super::thumbnails::thumbnail_size`]): large
    /// enough to tell the masks apart.
    pub(super) mask_thumbnail_area: f32,
    /// The least height of a component's row, and of Add, Subtract and
    /// Intersect.
    pub(super) component_row: f32,
    /// The area, in square points, of a component row's coverage
    /// thumbnail, in the photo's ratio: a little smaller than a mask's,
    /// large enough to read.
    pub(super) component_thumbnail_area: f32,
}

impl MaskListMetrics {
    pub(super) fn of(ctx: &egui::Context) -> Self {
        let metrics = moduwu_design::Metrics::of(ctx);
        // A tablet's rows hold its 36 pt buttons (`touch_button_edge`) at the
        // touch control height.
        let (mask_row, mask_thumbnail_area, component_row, component_thumbnail_area) =
            if metrics.phone_layout {
                (48.0, 72.0 * 48.0, 42.0, 66.0 * 44.0)
            } else if metrics.touch_layout {
                (40.0, 60.0 * 40.0, 36.0, 54.0 * 36.0)
            } else if metrics.density.is_compact() {
                (28.0, 54.0 * 36.0, 24.0, 48.0 * 32.0)
            } else {
                (30.0, 60.0 * 40.0, 28.0, 54.0 * 36.0)
            };
        Self {
            mask_row,
            mask_thumbnail_area,
            component_row,
            component_thumbnail_area,
        }
    }
}

/// A mask's row in the list: a coverage thumbnail `thumbnail`
/// points large in the photo's ratio, which `paint_thumbnail` paints, the
/// name and the enable eye, on a row as tall as the thumbnail and its inset,
/// tinted while `selected`. Touch layouts add a ⋯ button that opens the menu
/// `menu` fills; the caller opens the same menu on a secondary click or a
/// long press. The row left of the buttons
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
    // Space above and below the thumbnail, both together.
    let inset = if touch { 8.0 } else { 3.0 };
    let height = (thumbnail.y + inset).max(MaskListMetrics::of(ui.ctx()).mask_row);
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
            // Inset by 4 points from the left.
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

/// The selected mask's component rows and its Add component row, indented
/// under its row with a guide line down the indent.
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
/// where component rows show their combine sign, then where their kind icon
/// starts the label, or `short` where the label does not fit, or nothing
/// where neither does. It fills on hover like the rows around it.
pub(super) fn action_row(ui: &mut Ui, label: &str, short: &str, height: f32) -> Response {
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
        let room = rect.right() - text_left - 4.0;
        let text = [label, short].into_iter().find_map(|text| {
            let galley = egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            (galley.size().x <= room).then_some(galley)
        });
        if let Some(text) = text {
            painter.galley(
                egui::pos2(text_left, rect.center().y - text.size().y * 0.5),
                text,
                color,
            );
        }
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
/// thumbnail with how it combines on the corner, as the mask strips'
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
    let height = min_height.max(thumbnail.size.y + if touch { 8.0 } else { 4.0 });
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
        // Whole pixels, the same in every row, so every eye is drawn alike.
        let hover = moduwu_design::pixel_box(
            Rect::from_center_size(
                rect.center(),
                egui::vec2(size.x, size.y.min(edge.max(size.x))),
            ),
            ui.pixels_per_point(),
        );
        if response.hovered() || response.has_focus() {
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
        let glyph = if enabled {
            moduwu_design::Icon::Eye
        } else {
            moduwu_design::Icon::EyeSlash
        };
        // Exactly in the middle of the hover fill.
        moduwu_design::Glyph::from(glyph).paint_in(painter, hover, edge * 0.58, color);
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
