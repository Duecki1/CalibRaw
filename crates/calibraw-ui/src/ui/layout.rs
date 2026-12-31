use eframe::egui;
use eframe::egui::Vec2;

use moduwu_design::ScreenLayout;

use crate::platform::PlatformCaps;

pub(crate) const DEVELOP_TOOL_RAIL_ID: &str = "develop_tool_rail";
pub(crate) const DEVELOP_SIDEBAR_ID: &str = "develop_sidebar_right";
pub(crate) const DEVELOP_MASK_STRIP_ID: &str = "develop_horizontal_mask_strip";
pub(crate) const DEVELOP_SIDE_PANEL_ID: &str = "develop_side_panel_left";

/// The frame the app puts around its destinations. It follows the device
/// class, not the orientation, so turning a tablet keeps its shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shell {
    /// Library | Develop and Settings in a top bar on every destination,
    /// Folders in a column beside the library, Settings categories beside
    /// their page, and inset surfaces: desktops, and tablets with touch
    /// controls.
    Desktop,
    /// Each destination draws its own header, Folders and Settings open as
    /// pages, and Develop is Portrait: phones.
    Phone,
}

impl Shell {
    /// The shell for the app's `screen` area in points at the interface
    /// `zoom` factor: Desktop wherever the docked Develop arrangement fits in
    /// some orientation ([`DevelopArrangement::can_dock`]).
    pub(crate) fn of(caps: PlatformCaps, screen: Vec2, zoom: f32) -> Self {
        if DevelopArrangement::roomy(caps, screen, zoom) {
            Self::Desktop
        } else {
            Self::Phone
        }
    }

    /// The shell for the frame `ctx` is drawing.
    pub(crate) fn current(caps: PlatformCaps, ctx: &egui::Context) -> Self {
        Self::of(caps, ctx.content_rect().size(), ctx.zoom_factor())
    }
}

/// How the Develop tab places the photo and its tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DevelopArrangement {
    /// The toolbar above, the tool rail, sidebar and mask strip docked on the
    /// right, History and Info on the left, and the photo fitted into the
    /// rest: landscape desktop windows and tablets held sideways.
    Docked,
    /// The photo fills the screen and the tools are drawn over it
    /// ([`crate::ui::develop_viewport`]): portrait screens and phones held
    /// sideways.
    Overlay,
}

impl DevelopArrangement {
    /// Shortest side, in points, from which a touch screen counts as a
    /// tablet: Android's `sw600dp` breakpoint, since a point is a
    /// density-independent pixel there.
    pub(crate) const TABLET_MIN_SHORT_SIDE: f32 = 600.0;

    /// The arrangement for the app's `screen` area in points
    /// (`Context::content_rect`) at the interface `zoom` factor. It includes
    /// the system bars, which Android's smallest width does not subtract
    /// either. The device class comes from the unscaled size
    /// ([`Self::roomy`]), so a tablet with a larger interface stays a tablet;
    /// the fit comes from the scaled one.
    pub(crate) fn of(caps: PlatformCaps, screen: Vec2, zoom: f32) -> Self {
        let landscape = ScreenLayout::from_size(screen) == ScreenLayout::Horizontal;
        if landscape && Self::roomy(caps, screen, zoom) {
            Self::Docked
        } else {
            Self::Overlay
        }
    }

    /// The arrangement for the frame `ctx` is drawing.
    pub(crate) fn current(caps: PlatformCaps, ctx: &egui::Context) -> Self {
        Self::of(caps, ctx.content_rect().size(), ctx.zoom_factor())
    }

    /// Whether the device can show the docked arrangement in some
    /// orientation: desktops and tablets, not phones.
    pub(crate) fn can_dock(caps: PlatformCaps, ctx: &egui::Context) -> bool {
        Self::roomy(caps, ctx.content_rect().size(), ctx.zoom_factor())
    }

    /// A desktop, or a touch screen whose unscaled shortest side reaches
    /// [`Self::TABLET_MIN_SHORT_SIDE`].
    fn roomy(caps: PlatformCaps, screen: Vec2, zoom: f32) -> bool {
        caps.is_desktop() || screen.min_elem() * zoom >= Self::TABLET_MIN_SHORT_SIDE
    }
}

/// The side of the window a resizable docked panel sits on
/// ([`DockedSurfaces::show_resizable_panel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelSide {
    Left,
    Right,
}

/// The docked Develop shell's surfaces. With a pointer the top bar and tool
/// rail sit on the window colour, and the photo canvas (with the filmstrip
/// below it), the left panel, the mask column and the adjustment panel are
/// rounded surfaces inset by the surface gap: 8 points at comfortable density
/// and 6 at compact (Moduwu's `card_gap`), with the matching surface radius. A
/// tablet's metrics (`Metrics::tablet`) keep the same gaps; a phone's have
/// none, so its panels are flat and edge to edge.
#[derive(Clone, Copy)]
pub(crate) struct DockedSurfaces {
    /// Space between surfaces and from the window edges, in points.
    gap: i8,
    /// Corner radius of each surface, in points.
    radius: u8,
}

impl DockedSurfaces {
    pub(crate) fn of(ctx: &egui::Context) -> Self {
        let metrics = moduwu_design::Metrics::of(ctx);
        let gap = metrics.card_gap.round() as i8;
        Self {
            gap,
            radius: if gap > 0 {
                metrics.card_radius.round() as u8
            } else {
                0
            },
        }
    }

    /// The gap between surfaces, in points.
    pub(crate) fn gap(self) -> f32 {
        f32::from(self.gap)
    }

    /// The corner radius of the surfaces, in points; 0 when flat.
    pub(crate) fn radius(self) -> u8 {
        self.radius
    }

    /// The inner margin that keeps a docked panel's contents above its lower
    /// rounded corners: the full radius, where the curve meets the straight
    /// sides. Anything drawn across the panel's width there (a scroll fade,
    /// a filled row) would otherwise square off the corners, and the scroll
    /// bar, which runs along the side, now ends where the curve begins.
    fn corner_clearance(self) -> egui::Margin {
        egui::Margin {
            bottom: i8::try_from(self.radius).unwrap_or(i8::MAX),
            ..egui::Margin::ZERO
        }
    }

    /// Whether the surfaces are inset, rather than flat panels.
    pub(crate) const fn inset(self) -> bool {
        self.gap > 0
    }

    /// Space the fitted photo keeps from the edges of its docked canvas, in
    /// points: none on a phone's flat canvas, whose edges the photo reaches.
    pub(crate) const fn photo_inset(self) -> f32 {
        if self.inset() {
            18.0
        } else {
            0.0
        }
    }

    /// Shows a resizable docked panel on `side`, with `id`, in `frame`:
    /// `sizes` sets its size limits, and its contents run in
    /// [`docked_panel_contents`]. Flat panels show egui's separator line.
    ///
    /// Returns what the contents returned, and the panel's outer width in
    /// points on the frame its new size settles after a resize drag ends.
    ///
    /// On inset surfaces egui would highlight the hovered or dragged edge
    /// along the panel's whole height, through the gap below it and past its
    /// rounded corners. Its highlight is hidden here, and the same line is
    /// drawn along the straight part of the edge only, between the corners.
    pub(crate) fn show_resizable_panel<R>(
        self,
        ui: &mut egui::Ui,
        side: PanelSide,
        id: egui::Id,
        frame: egui::Frame,
        sizes: impl FnOnce(egui::Panel) -> egui::Panel,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (R, Option<f32>) {
        // egui keeps a panel's stored size while its handle is dragged, and
        // stores the released size on the frame after the release, when the
        // handle's last response (read here, before the panel shows) reports
        // it (egui 0.36.2 containers/panel.rs, `resize_drag_in_progress`).
        let resize_id = id.with("__resize");
        let released = ui
            .ctx()
            .read_response(resize_id)
            .is_some_and(|handle| handle.drag_stopped());
        let inner = self.show_resizable_panel_frame(ui, side, id, frame, sizes, add_contents);
        if ui
            .ctx()
            .read_response(resize_id)
            .is_some_and(|handle| handle.drag_stopped())
        {
            // Run the frame that stores the released size.
            ui.ctx().request_repaint();
        }
        let released_width = released
            .then(|| egui::PanelState::load(ui.ctx(), id))
            .flatten()
            .map(|state| state.size().x);
        (inner, released_width)
    }

    fn show_resizable_panel_frame<R>(
        self,
        ui: &mut egui::Ui,
        side: PanelSide,
        id: egui::Id,
        frame: egui::Frame,
        sizes: impl FnOnce(egui::Panel) -> egui::Panel,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let panel = match side {
            PanelSide::Left => egui::Panel::left(id),
            PanelSide::Right => egui::Panel::right(id),
        };
        let panel = sizes(panel)
            .resizable(true)
            .show_separator_line(!self.inset())
            .frame(frame);
        // Only a drag resizes the panel: the keyboard passes over its handle,
        // whose id egui keeps private (egui 0.36.2 containers/panel.rs,
        // `resize_widget_id`).
        moduwu_design::pass_over_in_navigation(ui.ctx(), id.with("__resize"));
        if !self.inset() {
            return panel
                .show(ui, |ui| {
                    docked_panel_contents_above_keyboard(ui, add_contents)
                })
                .inner;
        }

        // egui paints the highlight with the parent's hovered and active
        // strokes, which are cleared for the panel only: its contents get the
        // style back.
        let style = ui.style().clone();
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.hovered.fg_stroke.width = 0.0;
        widgets.active.fg_stroke.width = 0.0;
        let shown = panel.show(ui, |ui| {
            ui.set_style(style.clone());
            docked_panel_contents_above_keyboard(ui, add_contents)
        });
        ui.set_style(style.clone());

        // The resize handle's id, which egui keeps private.
        let handle = ui.ctx().read_response(id.with("__resize"));
        let stroke = match handle {
            Some(handle) if handle.dragged() => style.visuals.widgets.active.fg_stroke,
            Some(handle) if handle.hovered() => style.visuals.widgets.hovered.fg_stroke,
            _ => return shown.inner,
        };
        // The panel's outer rect, margins included, as it is this frame.
        let outer = shown.response.rect;
        let margin = frame.outer_margin;
        let surface = egui::Rect::from_min_max(
            egui::pos2(
                outer.left() + f32::from(margin.left),
                outer.top() + f32::from(margin.top),
            ),
            egui::pos2(
                outer.right() - f32::from(margin.right),
                outer.bottom() - f32::from(margin.bottom),
            ),
        );
        // Just outside the surface's edge, where egui puts its line.
        let x = match side {
            PanelSide::Left => surface.right() + 0.5 * stroke.width,
            PanelSide::Right => surface.left() - 0.5 * stroke.width,
        };
        let radius = f32::from(self.radius);
        let straight = egui::Rangef::new(surface.top() + radius, surface.bottom() - radius);
        if straight.min < straight.max {
            ui.painter().vline(x, straight, stroke);
        }
        shown.inner
    }

    /// An inset Library or Settings surface with the same padding and radius
    /// as the editor. The caller places it beside any neighbouring column.
    pub(crate) fn destination_frame(self, ui: &egui::Ui) -> egui::Frame {
        let frame = moduwu_design::panel_frame(ui)
            .inner_margin(egui::Margin::same(panel_padding(ui.ctx()) as i8));
        if self.inset() {
            frame.corner_radius(self.radius)
        } else {
            frame
        }
    }

    /// The tool rail: on the window colour beside the inset panel.
    pub(crate) fn rail_frame(self, ui: &egui::Ui) -> egui::Frame {
        if self.inset() {
            moduwu_design::window_frame(ui)
        } else {
            moduwu_design::panel_frame(ui)
        }
    }

    /// The adjustment panel, next to the rail with the gap below it. Its
    /// contents pad themselves ([`panel_padding`]), so the scroll bar runs
    /// along the panel's edge; the bottom keeps clear of the rounded corners
    /// ([`Self::corner_clearance`]).
    pub(crate) fn panel_frame(self, ui: &egui::Ui) -> egui::Frame {
        let inner = self.corner_clearance();
        if !self.inset() {
            return moduwu_design::panel_frame(ui).inner_margin(inner);
        }
        moduwu_design::surface_frame(ui, ui.visuals().panel_fill)
            .inner_margin(inner)
            .outer_margin(egui::Margin {
                bottom: self.gap,
                ..egui::Margin::ZERO
            })
    }

    /// The left panel (History and Info), at the window's left edge with the
    /// gap beside and below it; the canvas keeps its own gap from it. Like
    /// the adjustment panel, its contents pad themselves.
    pub(crate) fn side_panel_frame(self, ui: &egui::Ui) -> egui::Frame {
        let inner = self.corner_clearance();
        if !self.inset() {
            return moduwu_design::panel_frame(ui).inner_margin(inner);
        }
        moduwu_design::surface_frame(ui, ui.visuals().panel_fill)
            .inner_margin(inner)
            .outer_margin(egui::Margin {
                left: self.gap,
                bottom: self.gap,
                ..egui::Margin::ZERO
            })
    }

    /// The docked mask column, between the canvas and the panel, with
    /// `inner` around its contents.
    pub(crate) fn column_frame(self, ui: &egui::Ui, inner: egui::Margin) -> egui::Frame {
        if !self.inset() {
            return moduwu_design::panel_frame(ui).inner_margin(inner);
        }
        moduwu_design::surface_frame(ui, ui.visuals().panel_fill)
            .inner_margin(inner)
            .outer_margin(egui::Margin {
                right: self.gap,
                bottom: self.gap,
                ..egui::Margin::ZERO
            })
    }

    /// The photo canvas in `backdrop`. While the filmstrip shows it shares
    /// the canvas surface, so the canvas keeps square lower corners.
    pub(crate) fn canvas_frame(self, backdrop: egui::Color32, filmstrip: bool) -> egui::Frame {
        egui::Frame::new()
            .fill(backdrop)
            .inner_margin(egui::Margin::ZERO)
            .corner_radius(self.canvas_corners(filmstrip))
            .outer_margin(egui::Margin {
                left: self.gap,
                right: self.gap,
                top: 0,
                bottom: if filmstrip { 0 } else { self.gap },
            })
    }

    fn canvas_corners(self, filmstrip: bool) -> egui::CornerRadius {
        let lower = if filmstrip { 0 } else { self.radius };
        egui::CornerRadius {
            nw: self.radius,
            ne: self.radius,
            sw: lower,
            se: lower,
        }
    }

    /// Covers what a zoomed photo paints outside the rounded corners of
    /// [`Self::canvas_frame`] at `canvas`, in the window's fill behind it.
    /// Painted after the photo: egui clips to rectangles only.
    pub(crate) fn round_canvas_corners(self, ui: &egui::Ui, canvas: egui::Rect, filmstrip: bool) {
        if self.radius == 0 {
            return;
        }
        // Outside the rounded outline and clipped to the canvas, the stroke
        // leaves only the corners. A radius is wide enough to fill them.
        ui.painter_at(canvas).rect_stroke(
            canvas,
            self.canvas_corners(filmstrip),
            egui::Stroke::new(f32::from(self.radius), ui.visuals().window_fill),
            egui::StrokeKind::Outside,
        );
    }

    /// The filmstrip: the lower end of the canvas surface, in `backdrop`.
    pub(crate) fn filmstrip_frame(self, backdrop: egui::Color32) -> egui::Frame {
        let radius = self.radius;
        egui::Frame::new()
            .fill(backdrop)
            .inner_margin(egui::Margin::ZERO)
            .corner_radius(egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: radius,
                se: radius,
            })
            .outer_margin(egui::Margin {
                left: self.gap,
                right: self.gap,
                top: 0,
                bottom: self.gap,
            })
    }
}

/// Space between the adjustment panel's edges and its contents, in points:
/// 14 at comfortable density, 10 at compact and 16 on phones.
pub(crate) fn panel_padding(ctx: &egui::Context) -> f32 {
    let metrics = moduwu_design::Metrics::of(ctx);
    if metrics.phone_layout {
        16.0
    } else if metrics.density.is_compact() {
        10.0
    } else {
        14.0
    }
}

/// Height of a docked panel's header row (its title or tabs): a section
/// header and 12 points, or a toolbar and 8 points on touch layouts.
pub(crate) fn panel_header_height(ctx: &egui::Context) -> f32 {
    let metrics = moduwu_design::Metrics::of(ctx);
    if metrics.touch_layout {
        metrics.toolbar_height + 8.0
    } else {
        moduwu_design::section_header_height(metrics) + 12.0
    }
}

/// The left panel's width before the user resizes it: 260 points, 232 at
/// compact density.
pub(crate) fn develop_side_panel_default_width(ctx: &egui::Context) -> f32 {
    if moduwu_design::Metrics::of(ctx).density.is_compact() {
        232.0
    } else {
        260.0
    }
}

/// The narrowest and widest the left panel gets, in points.
pub(crate) const DEVELOP_SIDE_PANEL_MIN_WIDTH: f32 = 200.0;
const DEVELOP_SIDE_PANEL_MAX_WIDTH: f32 = 400.0;
/// The photo canvas the left panel leaves at least, in points.
const DEVELOP_SIDE_PANEL_MIN_CANVAS_WIDTH: f32 = 400.0;

/// The widest the left panel may be where `room` points are left beside the
/// right-hand panels in a `window` points wide: at most 30 % of the window,
/// leaving the canvas [`DEVELOP_SIDE_PANEL_MIN_CANVAS_WIDTH`]. `None` where
/// even its narrowest would not leave that, so it gives way to the photo.
pub(crate) fn develop_side_panel_max_width(room: f32, window: f32) -> Option<f32> {
    let max = DEVELOP_SIDE_PANEL_MAX_WIDTH
        .min(window * 0.3)
        .min(room - DEVELOP_SIDE_PANEL_MIN_CANVAS_WIDTH);
    (max >= DEVELOP_SIDE_PANEL_MIN_WIDTH).then_some(max)
}

fn develop_side_panel_fits_id() -> egui::Id {
    egui::Id::new(DEVELOP_SIDE_PANEL_ID).with("fits")
}

/// Records whether the left panel fits this frame, which the top bar, drawn
/// before the panels, reads on the next ([`develop_side_panel_fits`]).
pub(crate) fn remember_develop_side_panel_fits(ctx: &egui::Context, fits: bool) {
    ctx.data_mut(|data| data.insert_temp(develop_side_panel_fits_id(), fits));
}

/// Whether the left panel fitted beside the photo last frame; its toggle
/// shows only then.
pub(crate) fn develop_side_panel_fits(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(develop_side_panel_fits_id()))
        .unwrap_or(true)
}

/// Height of a dashed add row in a panel (New preset, Add effect): 36 pt,
/// 32 at compact density and 48 on touch layouts.
pub(crate) fn add_row_height(ctx: &egui::Context) -> f32 {
    let metrics = moduwu_design::Metrics::of(ctx);
    if metrics.touch_layout {
        48.0
    } else if metrics.density.is_compact() {
        32.0
    } else {
        36.0
    }
}

/// Returns the width explicitly selected with the Develop sidebar resize handle.
///
/// `egui::Panel` also persists content-driven width changes, so this separate
/// value keeps newly revealed controls from overriding the user's choice.
pub(crate) fn develop_sidebar_user_width(
    ctx: &egui::Context,
    panel_id: egui::Id,
    default_width: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    moduwu_design::persisted_panel_width(ctx, panel_id, default_width, min_width, max_width)
}

/// Lays out a docked panel's contents so the panel keeps its size.
///
/// A row pinned to the bottom of the docked panel, below its scrolling
/// sections: `contents`, `height` tall, the panel padding from the sides and
/// above, on the panel's surface. Draw it before the scroll area, which then
/// ends above it. `id` names the panel.
///
/// `None`, without the row, while a text field is edited and the row would
/// take the room it needs, as above an on-screen keyboard on a low screen.
pub(crate) fn pinned_panel_row<R>(
    ui: &mut egui::Ui,
    id: &'static str,
    height: f32,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    let padding = panel_padding(ui.ctx());
    // The panel frame already keeps its contents clear of the rounded
    // corners ([`DockedSurfaces::corner_clearance`]); the row sits the panel
    // padding above the panel's edge, or that clearance where it is larger.
    let corner_clearance = f32::from(DockedSurfaces::of(ui.ctx()).corner_clearance().bottom);
    let bottom = (padding - corner_clearance).max(0.0);
    let height = height + padding + bottom;
    let panel = egui::Panel::bottom(id)
        .resizable(false)
        .show_separator_line(false);
    let room = ui.available_height() - height;
    if room < crate::ui::soft_keyboard::FIELD_ROOM && ui.ctx().text_edit_focused() {
        // Empty rather than left out: the ids egui numbers after it stay the
        // same, or the edited field would lose the focus.
        panel
            .exact_size(0.0)
            .frame(egui::Frame::NONE)
            .show(ui, |_| {});
        return None;
    }
    let row = panel
        .exact_size(height)
        // Unfilled: the panel's own frame paints its rounded surface, which
        // a filled row would square off at the lower corners.
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: padding.round() as i8,
            right: padding.round() as i8,
            top: padding.round() as i8,
            bottom: bottom as i8,
        }))
        .show(ui, |ui| docked_panel_contents(ui, contents));
    Some(row)
}

/// An `egui::Panel` on the right or bottom edge whose contents overflow its
/// size keeps the far edge of the contents and moves its inner edge in by the
/// overflow, so the next panel or the photo is drawn over it. The contents
/// run in a child bounded by the panel instead: an overflow is clipped at the
/// panel edge and the panel reports exactly its own rect. The child shares
/// the panel's id, so persisted widget state keeps its keys.
pub(crate) fn docked_panel_contents<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    docked_contents_in(ui, ui.max_rect(), add_contents)
}

/// [`docked_panel_contents`] for a panel with text fields, whose contents end
/// above an on-screen keyboard. The panel keeps its height.
fn docked_panel_contents_above_keyboard<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let visible = crate::ui::soft_keyboard::above_keyboard(ui.ctx(), ui.max_rect());
    docked_contents_in(ui, visible, add_contents)
}

/// Shows a docked panel's contents in the `visible` part of its rect.
fn docked_contents_in<R>(
    ui: &mut egui::Ui,
    visible: egui::Rect,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let rect = ui.max_rect();
    let mut contents = ui.new_child(
        egui::UiBuilder::new()
            .id(ui.id())
            .max_rect(visible)
            .layout(*ui.layout()),
    );
    if visible != rect {
        contents.shrink_clip_rect(visible);
    }
    let inner = add_contents(&mut contents);
    ui.expand_to_include_rect(rect);
    inner
}

/// The docked Develop panel's width before the user resizes it: 320 points
/// in Modern and 284 in Compact.
pub(crate) fn develop_sidebar_default_width(ctx: &egui::Context) -> f32 {
    if moduwu_design::Metrics::of(ctx).density.is_compact() {
        COMPACT_SIDEBAR_WIDTH
    } else {
        ScreenLayout::MIN_HORIZONTAL_SIDEBAR_WIDTH
    }
}

/// The narrowest the docked Develop panel gets: Compact's default width at
/// compact density, otherwise Moduwu's minimum.
pub(crate) fn develop_sidebar_min_width(ctx: &egui::Context) -> f32 {
    if moduwu_design::Metrics::of(ctx).density.is_compact() {
        COMPACT_SIDEBAR_WIDTH
    } else {
        ScreenLayout::MIN_HORIZONTAL_SIDEBAR_WIDTH
    }
}

/// Default and minimum width of the docked Develop panel in Compact.
const COMPACT_SIDEBAR_WIDTH: f32 = 284.0;

pub(crate) fn develop_sidebar_max_width(viewport: Vec2) -> f32 {
    (viewport.x * 0.48).clamp(
        ScreenLayout::MIN_HORIZONTAL_SIDEBAR_WIDTH,
        ScreenLayout::MAX_HORIZONTAL_SIDEBAR_WIDTH,
    )
}
