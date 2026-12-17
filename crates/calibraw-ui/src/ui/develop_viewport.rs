//! The overlay Develop layout of phones: the photo fills the screen and the
//! tools are drawn over it.

use crate::app::{canvas_gesture, CalibRawApp, SidebarTab};
use crate::i18n::tr;
use crate::ui::sidebar::{ContextBar, Sidebar};
use crate::ui::top_bar::TopBar;
use eframe::egui::{self, Color32, ColorImage, Rect, Sense, TextureHandle, TextureOptions, Ui};
use moduwu_design::ScreenLayout;
use serde::{Deserialize, Serialize};

/// Height of the handle strip at the top of the sheet, and of the floating
/// mask list's.
pub(crate) const HANDLE_STRIP_HEIGHT: f32 = 16.0;
/// The photo height the tallest sheet leaves below the top bar, where the
/// screen has room for it.
const MIN_PHOTO_HEIGHT: f32 = 160.0;
/// The slider rows Edit's automatic height shows below its header: few, to
/// leave the photo room. Every tab's sheet reaches at least as high as that
/// one.
const AUTO_ROWS: f32 = 3.0;
/// Height of a one-line slider row on touch layouts.
const SLIDER_ROW_HEIGHT: f32 = 48.0;
/// The largest share of the screen height Edit's automatic height takes.
const AUTO_MAX_SHARE: f32 = 0.34;
/// How long the sheet takes to reach the height it rests at, in seconds.
pub(crate) const SETTLE_ANIMATION: f32 = 0.15;
/// How far ahead, in seconds, a released drag's speed carries the sheet when
/// deciding whether it folds, and the pointer that moved the floating mask
/// list when deciding its corner.
pub(crate) const FLING_LOOKAHEAD: f32 = 0.15;
/// How near the open tab's automatic height, in points, a drag is released
/// to return the sheet to automatic sizing.
const AUTO_CATCH: f32 = 16.0;
/// How far below the Portrait top bar its shade reaches, in points.
const SHADE_TAIL: f32 = 32.0;
/// The sheet's opacity at its top edge. Over its see-through depth
/// ([`see_through_depth`]) it becomes opaque, so a photo placed under that
/// part shows through.
const SHEET_TOP_OPACITY: f32 = 0.75;
/// The share of the sheet's height its fade to opaque takes.
const SEE_THROUGH_SHARE: f32 = 0.5;
/// Texels in the texture of the sheet's fill ([`sheet_fill_texture`]).
const SHEET_FILL_TEXELS: usize = 32;
/// Compare's size over the photo, and its inset from the photo's corner.
const COMPARE_SIZE: egui::Vec2 = egui::vec2(104.0, 34.0);
const COMPARE_INSET: f32 = 12.0;

/// How tall the open sheet is, kept with the Develop preferences
/// (`develop_sheet_size`, Auto where missing); a closed sidebar
/// ([`crate::app::DevelopUiState::sidebar_open`]) folds it to its handle and
/// the tab's selector. Serde names are persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SheetSize {
    /// Each tab's own height ([`crate::ui::sheet_reveal`]). A drag released
    /// within [`AUTO_CATCH`] of it returns here.
    #[default]
    Auto,
    /// Where a drag left the sheet's top: its height above the bottom of the
    /// Develop area, the bars below the sheet included, as a share of that
    /// area's height. The top stays put in tools with and without context
    /// tabs, and keeps its place on a rotated or resized screen.
    Custom(f32),
}

/// The top of the sheet above its scrolling controls: the handle strip, and
/// the tab's selector. Section headers scroll with the controls.
#[derive(Clone, Copy, Debug)]
struct SheetTop {
    /// The selector's height ([`ContextBar`]); 0 without one.
    selector: f32,
    /// What the selector adds to Edit's automatic height
    /// ([`ContextBar::keeps_auto_rows`]).
    added: f32,
}

impl SheetTop {
    fn of(ctx: &egui::Context, app: &CalibRawApp, bar: Option<ContextBar>) -> Self {
        let selector = bar.map_or(0.0, |bar| bar.height(ctx, app));
        Self {
            selector,
            added: if bar.is_some_and(ContextBar::keeps_auto_rows) {
                selector
            } else {
                0.0
            },
        }
    }
}

/// The heights the sheet takes, from the top of its handle to the bars below
/// it, in points.
#[derive(Clone, Copy, Debug)]
struct SheetHeights {
    /// Folded: the handle strip and the tab's selector.
    collapsed: f32,
    /// The lowest an open sheet rests at: one slider row above `collapsed`.
    min_open: f32,
    /// The open tab's automatic height; never below `photo_auto`.
    auto: f32,
    /// Edit's automatic height, at the same height on screen in every tool:
    /// the photo is placed above it while the sheet sizes itself. Masks adds
    /// its selector, which the photo stays clear of.
    photo_auto: f32,
    /// The highest the sheet rises, leaving [`MIN_PHOTO_HEIGHT`] of photo.
    max: f32,
    /// The Develop area's height and the bars' at its bottom, which place a
    /// [`SheetSize::Custom`] height.
    screen_height: f32,
    bars: f32,
}

/// Where the photo is placed while the sheet moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhotoPlacement {
    /// Above Edit's automatic height ([`SheetHeights::photo_auto`]) while the
    /// sheet sizes itself, so switching between tabs without a selector of
    /// their own does not move the photo; a taller tab's sheet covers the
    /// photo's lower edge instead. Above a custom height.
    AboveEditHeight,
    /// Above the sheet wherever it is: Crop fits the whole photo above it.
    AboveSheet,
}

impl SheetHeights {
    /// The heights for a sheet whose top may rise `room` points above the
    /// `bars` tall bars, at the bottom of a Develop area `screen_height`
    /// tall, with `top` above its controls.
    ///
    /// Edit's automatic height shows a `header` tall section header and
    /// [`AUTO_ROWS`] slider rows, at most [`AUTO_MAX_SHARE`] of the screen;
    /// a tool whose bars lack Edit's tabs adds their height, `missing_tabs`,
    /// so its sheet's top stays where it is in Edit, and a mask selector adds
    /// its own, so those rows show under it. A tab whose controls ask
    /// for more (`revealed`, [`crate::ui::sheet_reveal`]) rises until they
    /// show, short of the tallest sheet.
    fn new(
        room: f32,
        screen_height: f32,
        bars: f32,
        top: SheetTop,
        header: f32,
        missing_tabs: f32,
        revealed: Option<f32>,
    ) -> Self {
        let collapsed = (HANDLE_STRIP_HEIGHT + top.selector).min(room).max(0.0);
        let max = (room - MIN_PHOTO_HEIGHT).max(collapsed);
        let edit = (HANDLE_STRIP_HEIGHT + header + AUTO_ROWS * SLIDER_ROW_HEIGHT)
            .min(screen_height * AUTO_MAX_SHARE);
        let photo_auto = (edit + missing_tabs + top.added)
            .round()
            .clamp(collapsed, max);
        let auto = revealed.map_or(photo_auto, |controls| {
            (HANDLE_STRIP_HEIGHT + top.selector + controls)
                .round()
                .clamp(photo_auto, max)
        });
        Self {
            collapsed,
            min_open: (collapsed + SLIDER_ROW_HEIGHT).min(max),
            auto,
            photo_auto,
            max,
            screen_height,
            bars,
        }
    }

    /// The height of a sheet open at `size`.
    fn open(self, size: SheetSize) -> f32 {
        match size {
            SheetSize::Auto => self.auto,
            SheetSize::Custom(share) => {
                // The share is finite: `released` divides by a positive
                // height, and JSON settings cannot hold NaN.
                let reach = share.clamp(0.0, 1.0) * self.screen_height;
                (reach - self.bars).clamp(self.min_open, self.max)
            }
        }
    }

    /// The sheet height, at rest at `size` (`None` while folded), that the
    /// photo is placed above.
    fn photo_rest(self, size: Option<SheetSize>, placement: PhotoPlacement) -> f32 {
        match (size, placement) {
            (None, _) => self.collapsed,
            (Some(SheetSize::Auto), PhotoPlacement::AboveEditHeight) => self.photo_auto,
            (Some(size), _) => self.open(size),
        }
    }

    /// The sheet height the photo is placed above while the sheet, last left
    /// at `size`, is dragged to `height`. While the sheet sizes itself the
    /// photo moves between the heights in step with the sheet, so it stays
    /// where it rests when the drag starts or ends at the automatic height;
    /// otherwise it follows the sheet.
    fn photo_dragged(self, height: f32, placement: PhotoPlacement, size: SheetSize) -> f32 {
        if placement == PhotoPlacement::AboveSheet || matches!(size, SheetSize::Custom(_)) {
            return height;
        }
        let (from, to) = if height <= self.auto {
            (self.collapsed..=self.auto, self.collapsed..=self.photo_auto)
        } else {
            (self.auto..=self.max, self.photo_auto..=self.max)
        };
        if from.end() - from.start() < 1.0 {
            return *to.end();
        }
        egui::remap_clamp(height, from, to)
    }

    /// Whether a drag released at `height` returns the sheet to automatic
    /// sizing.
    fn catches(self, height: f32) -> bool {
        (height - self.auto).abs() <= AUTO_CATCH
    }

    /// The size a drag released at `height` leaves the sheet at, `None` to
    /// fold it: where its speed would carry it, `projected`, is within half a
    /// slider row of folded; otherwise it stays where it was let go.
    fn released(self, height: f32, projected: f32) -> Option<SheetSize> {
        if projected < self.collapsed + SLIDER_ROW_HEIGHT * 0.5 {
            return None;
        }
        if self.catches(height) {
            return Some(SheetSize::Auto);
        }
        let reach = height.clamp(self.min_open, self.max) + self.bars;
        Some(SheetSize::Custom(reach / self.screen_height.max(1.0)))
    }
}

/// What lies behind the top controls' buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TopBackground {
    /// The panel colour.
    Solid,
    /// A shade that fades out downwards, with the photo showing through.
    Shade,
}

/// The canvas owns the entire safe area. Tool surfaces never participate in
/// its width/scale calculation, and gestures only start in the exposed image.
///
/// From the bottom: the tool navigation and, in Edit and Masks, their tabs
/// ([`Sidebar::show_portrait_bars`]); above them the tool sheet, which stacks
/// its handle, the tab's selector ([`ContextBar`]) and the tab's controls.
/// The sheet folds to its handle and selector, or rests open at the tab's
/// automatic height, which shows what the tab asks for
/// ([`crate::ui::sheet_reveal`]), or wherever a drag left it ([`SheetSize`]).
/// The photo shows above the sheet, with Compare at its lower left, and stays
/// where it is when a tab's automatic height differs ([`PhotoPlacement`]). It reaches under the
/// see-through top bar where nothing on it needs touching
/// and under the sheet's see-through top ([`photo_under_surfaces`]).
pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    // A phone held sideways puts the tools in a rail beside the photo.
    if app.caps().is_mobile() && ui.available_width() >= ui.available_height() {
        show_landscape(ui, app, frame);
        return;
    }
    let context = ui.ctx().clone();
    let mut canvas = ui.available_rect_before_wrap();
    // The bars and the sheet rise above an on-screen keyboard.
    canvas.max.y = canvas
        .max
        .y
        .min(moduwu_design::unobscured_content_rect(&context).bottom())
        .max(canvas.min.y);
    let top = Rect::from_min_size(
        canvas.min,
        egui::vec2(canvas.width(), portrait_top_bar_height(&context)),
    );
    let bars_height = Sidebar::portrait_bars_height(app);
    let bars = Rect::from_min_max(
        egui::pos2(canvas.left(), canvas.bottom() - bars_height),
        canvas.max,
    );
    let bar = ContextBar::of(app);
    let sheet_top = SheetTop::of(&context, app, bar);
    let heights = SheetHeights::new(
        bars.top() - top.bottom(),
        canvas.height(),
        bars_height,
        sheet_top,
        moduwu_design::section_header_height(moduwu_design::Metrics::of(&context)),
        Sidebar::portrait_missing_tabs_height(app),
        crate::ui::sheet_reveal::measured(&context),
    );

    // The sheet and the photo animate to their heights together: a tab with
    // an automatic height of its own moves the sheet, not the photo.
    let height_id = egui::Id::new("portrait-tool-sheet-height");
    let photo_id = height_id.with("photo");
    let placement = if app.ui.sidebar_tab == SidebarTab::Crop {
        PhotoPlacement::AboveSheet
    } else {
        PhotoPlacement::AboveEditHeight
    };
    let size = app.preferences.develop_sheet_size;
    let rest = sheet_open(app).then_some(size);
    let dragged = context.data(|data| data.get_temp::<f32>(height_id.with("drag")));
    // Entering Develop, from any view, places the sheet and the photo at
    // once instead of animating from where the last visit left them: for
    // the pass that draws the sheet again and the next, as the automatic
    // height is measured a pass late (`sheet_reveal::measured`). Discarded
    // passes count, so the pass before entering is a gap.
    let pass_nr = context.cumulative_pass_nr();
    let (shown_id, snap_id) = (height_id.with("shown"), height_id.with("snap-until"));
    let entered = context
        .data(|data| data.get_temp::<u64>(shown_id))
        .is_none_or(|shown| pass_nr > shown + 1);
    context.data_mut(|data| {
        data.insert_temp(shown_id, pass_nr);
        if entered {
            data.insert_temp(snap_id, pass_nr + 1);
        }
    });
    let settle = if context
        .data(|data| data.get_temp::<u64>(snap_id))
        .is_some_and(|until| pass_nr <= until)
    {
        0.0
    } else {
        SETTLE_ANIMATION
    };
    let (height, photo_reserve) = match dragged {
        Some(height) => (
            context.animate_value_with_time(height_id, height, 0.0),
            context.animate_value_with_time(
                photo_id,
                heights.photo_dragged(height, placement, size),
                0.0,
            ),
        ),
        None => (
            context.animate_value_with_time(
                height_id,
                rest.map_or(heights.collapsed, |size| heights.open(size)),
                settle,
            ),
            context.animate_value_with_time(photo_id, heights.photo_rest(rest, placement), settle),
        ),
    };
    let sheet = Rect::from_min_max(
        egui::pos2(canvas.left(), bars.top() - height),
        bars.right_top(),
    );
    let exposed = Rect::from_min_max(
        egui::pos2(canvas.left(), top.bottom().min(sheet.top())),
        egui::pos2(canvas.right(), sheet.top()),
    );
    let compare = compare_rect(exposed, Sidebar::shows_mask_list(app));
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    // Nothing floats over the photo here; forget the docked arrangement's.
    crate::ui::preview::remember_mask_list(&context, None);
    Sidebar::show_ai_update_on_photo(&context, app, frame, exposed);
    Sidebar::show_remove_draft_on_photo(&context, app, frame, exposed);

    let top_background = if transparency(app) {
        TopBackground::Shade
    } else {
        TopBackground::Solid
    };
    show_top_controls(&context, top, top_background, app, frame);
    show_sheet(
        &context,
        app,
        frame,
        SheetLayout {
            rect: sheet,
            bar,
            heights,
        },
        height_id,
    );
    egui::Area::new(egui::Id::new("portrait-tool-bars"))
        .order(egui::Order::Middle)
        .fixed_pos(bars.min)
        .movable(false)
        .constrain(false)
        .show(&context, |ui| {
            canvas_gesture::fade_surface(ui);
            ui.set_min_size(bars.size());
            ui.set_max_size(bars.size());
            ui.set_clip_rect(bars);
            Sidebar::show_portrait_bars(ui, app);
        });

    let under_surfaces = transparency(app) && photo_under_surfaces(&context, app);
    let photo_top = if under_surfaces {
        canvas.top()
    } else {
        top.bottom()
    };
    let mut photo_bottom = bars.top() - photo_reserve;
    if let (PhotoPlacement::AboveSheet, Some(compare)) = (placement, compare) {
        // Crop's corner handles stay clear of Compare, which takes taps.
        photo_bottom = photo_bottom.min(compare.top());
    }
    let mut photo = Rect::from_x_y_ranges(
        exposed.x_range(),
        photo_top.min(photo_bottom)..=photo_bottom,
    );
    if under_surfaces {
        // A photo taller than its room keeps its top edge there and takes
        // the room's width, its lower end reaching under the sheet's
        // see-through top; one that fits keeps its place.
        let overflow = photo.width() / app.preview_photo_aspect() - photo.height();
        photo.max.y += overflow.clamp(0.0, see_through_depth(height));
    }
    app.show_preview(ui, frame, Some(exposed), Some(photo));
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
}

/// Whether the photo is placed under the Portrait top bar and the sheet's
/// see-through top as well. Only while nothing on it is touched: a photo that
/// fits that taller area cannot be panned, so whatever lies under them would
/// be out of reach. Compare keeps the placement, so the original shows where
/// the edit did; its labels stay below the bar.
fn photo_under_surfaces(context: &egui::Context, app: &CalibRawApp) -> bool {
    matches!(
        app.ui.sidebar_tab,
        SidebarTab::Adjustments | SidebarTab::Presets | SidebarTab::Info
    ) && app.develop_ui.area_picker.is_none()
        && !app.develop_ui.point_color.picker_active
        && app
            .effect_handles(ScreenLayout::Vertical, |effect| {
                crate::ui::sidebar::effect_card_open(context, effect)
            })
            .is_empty()
}

/// Where the tool sheet is and what it shows above its controls.
#[derive(Clone, Copy)]
struct SheetLayout {
    rect: Rect,
    bar: Option<ContextBar>,
    heights: SheetHeights,
}

/// The height of the Portrait top bar. On touch layouts Export takes a 48 pt
/// row, which fills the bar.
pub(crate) fn portrait_top_bar_height(ctx: &egui::Context) -> f32 {
    moduwu_design::Metrics::of(ctx).toolbar_height + 8.0
}

/// The tool sheet: its handle, which drags it to any height and folds or
/// unfolds it when tapped, the tab's selector `bar`, and the tab's controls,
/// section headers included. The handle brightens while a release would
/// return the sheet to the tab's automatic height.
fn show_sheet(
    context: &egui::Context,
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
    layout: SheetLayout,
    height_id: egui::Id,
) {
    let SheetLayout {
        rect: sheet, bar, ..
    } = layout;
    egui::Area::new(egui::Id::new("portrait-tool-sheet"))
        .order(egui::Order::Middle)
        .fixed_pos(sheet.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            canvas_gesture::fade_surface(ui);
            ui.set_min_size(sheet.size());
            ui.set_max_size(sheet.size());
            ui.set_clip_rect(sheet);
            let photo = crate::ui::preview::painted_photo(context);
            ui.painter()
                .add(sheet_fill(ui, sheet, photo, transparency(app)));
            let handle =
                Rect::from_min_size(sheet.min, egui::vec2(sheet.width(), HANDLE_STRIP_HEIGHT));
            let response = ui
                .interact(handle, height_id, Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    if sheet_open(app) {
                        tr("Collapse tools")
                    } else {
                        tr("Expand tools")
                    },
                )
            });
            let catching = context
                .data(|data| data.get_temp::<f32>(height_id.with("drag")))
                .is_some_and(|height| layout.heights.catches(height));
            paint_handle_pill(ui.painter(), handle, catching, ui.visuals());
            let mut content_top = handle.bottom();
            if let Some(bar) = bar {
                let rect = Rect::from_min_size(
                    egui::pos2(sheet.left(), content_top),
                    egui::vec2(sheet.width(), bar.height(context, app)),
                )
                .intersect(sheet);
                let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                bar_ui.set_clip_rect(rect);
                Sidebar::show_context_bar(&mut bar_ui, app, frame, bar);
                content_top = rect.bottom();
            }
            // Shown folded too, with no height: the controls
            // place the floating curve and the brush's quick controls.
            let content_top = content_top.clamp(sheet.top(), sheet.bottom());
            let content = Rect::from_min_max(egui::pos2(sheet.left(), content_top), sheet.max);
            let mut content_ui = ui.new_child(on_painted_surface(content, ui.visuals().panel_fill));
            content_ui.set_clip_rect(content);
            Sidebar::show(&mut content_ui, app, ScreenLayout::Vertical, frame);
            crate::ui::sheet_reveal::finish(context);
            drag_sheet(context, app, &response, layout, height_id);
        });
}

/// How far down a sheet `height` points tall fades to opaque: half of
/// it, and at least its handle strip.
fn see_through_depth(height: f32) -> f32 {
    (height * SEE_THROUGH_SHARE).max(HANDLE_STRIP_HEIGHT)
}

/// The sheet's fill: the panel colour with rounded upper corners. While the
/// sheet is see-through ([`transparency`]), it is at [`SHEET_TOP_OPACITY`]
/// along its top edge and opaque from its see-through depth down, or from
/// where the `photo` under it ends, whose edge would otherwise show through
/// as a line with the empty canvas below it. One rounded rect sampled from
/// [`sheet_fill_texture`], whose last texel repeats below the fade (the
/// texture clamps), so the corners keep their antialiased curve through it.
fn sheet_fill(ui: &Ui, sheet: Rect, photo: Option<Rect>, see_through: bool) -> egui::Shape {
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius as u8;
    let corners = egui::CornerRadius {
        nw: radius,
        ne: radius,
        sw: 0,
        se: 0,
    };
    let fill = egui::epaint::RectShape::filled(sheet, corners, ui.visuals().panel_fill);
    if !see_through {
        return fill.into();
    }
    let mut depth = see_through_depth(sheet.height());
    if let Some(photo) = photo.filter(|photo| photo.bottom() > sheet.top()) {
        depth = depth.min(photo.bottom() - sheet.top());
    }
    let uv = Rect::from_min_max(
        egui::pos2(0.0, 0.0),
        egui::pos2(1.0, sheet.height() / depth),
    );
    fill.with_texture(sheet_fill_texture(ui.ctx()).id(), uv)
        .into()
}

/// Whether Portrait's surfaces let the photo show through: the top bar's
/// shade and the sheet's top, which the photo is placed under where it can
/// be ([`photo_under_surfaces`]). The Transparency setting; without it the
/// bars are solid and the photo stays clear of them.
pub(crate) fn transparency(app: &CalibRawApp) -> bool {
    app.preferences.portrait_transparency
}

/// [`moduwu_design::ScrollFade::show_faded`] for the sheet's controls over
/// its see-through top: their lower edge fades into the colour behind them
/// as usual, but controls scrolled up are cut off at the top, where a fade in
/// the panel colour would cover what shows through.
pub(crate) fn show_without_top_fade<R>(
    area: egui::ScrollArea,
    ui: &mut Ui,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    // A slot after the content, under the bars the area paints as it ends,
    // filled in once the content's size is known, as Moduwu's fades are.
    let mut slot = None;
    let output = area.show(ui, |ui| {
        let inner = add_contents(ui);
        let painter = ui.painter().clone();
        slot = Some((
            painter.add(egui::Shape::Noop),
            painter,
            ui.stack().bg_color(),
        ));
        inner
    });
    if let Some((index, painter, background)) = slot {
        let rect = output.inner_rect;
        let hidden = output.content_size.y - rect.height() - output.state.offset.y;
        if hidden > 0.0 && background != Color32::TRANSPARENT {
            let band =
                rect.with_min_y(rect.bottom() - hidden.min(moduwu_design::SCROLL_FADE_REACH));
            painter.set(
                index,
                moduwu_design::edge_shade(band, egui::Direction::BottomUp, background),
            );
        }
    }
    output
}

/// A column of white texels whose alpha eases from [`SHEET_TOP_OPACITY`] to
/// opaque along smoothstep, which meets the opaque part without a visible
/// edge. Uploaded once per context and kept in temporary memory.
fn sheet_fill_texture(ctx: &egui::Context) -> TextureHandle {
    let id = egui::Id::new("calibraw-portrait-sheet-fill");
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let pixels = (0..SHEET_FILL_TEXELS)
        .map(|texel| {
            // At the texel's centre, which linear sampling interpolates from.
            let t = (texel as f32 + 0.5) / SHEET_FILL_TEXELS as f32;
            let eased = t * t * (3.0 - 2.0 * t);
            let opacity = SHEET_TOP_OPACITY + (1.0 - SHEET_TOP_OPACITY) * eased;
            Color32::from_white_alpha((opacity * 255.0).round() as u8)
        })
        .collect();
    let image = ColorImage::new([1, SHEET_FILL_TEXELS], pixels);
    let texture = ctx.load_texture("portrait-sheet-fill", image, TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

/// A child `Ui` in `rect` on a surface already painted in `fill`. egui takes
/// the colour its scroll areas fade into from the frames around them, which a
/// painter fill is not; without one the fade is transparent. Paints nothing.
fn on_painted_surface(rect: Rect, fill: egui::Color32) -> egui::UiBuilder {
    egui::UiBuilder::new()
        .max_rect(rect)
        .ui_stack_info(egui::UiStackInfo::default().with_frame(egui::Frame::NONE.fill(fill)))
}

/// The pill centred in a handle `strip`, strong while the drag it starts is
/// `active`.
pub(crate) fn paint_handle_pill(
    painter: &egui::Painter,
    strip: Rect,
    active: bool,
    visuals: &egui::Visuals,
) {
    painter.rect_filled(
        Rect::from_center_size(strip.center(), egui::vec2(36.0, 4.0)),
        2.0,
        if active {
            visuals.strong_text_color()
        } else {
            visuals.weak_text_color()
        },
    );
}

/// Moves the sheet with a drag on its `handle`, and settles it where the drag
/// is released ([`SheetHeights::released`]), or folds or unfolds it when the
/// handle is tapped. A long press or a secondary click on the handle opens it
/// at the tab's automatic height.
fn drag_sheet(
    context: &egui::Context,
    app: &mut CalibRawApp,
    handle: &egui::Response,
    layout: SheetLayout,
    height_id: egui::Id,
) {
    let SheetLayout {
        rect: sheet,
        heights,
        ..
    } = layout;
    let drag_id = height_id.with("drag");
    // Where the drag took hold, below the sheet's top, so the sheet moves
    // with the finger wherever in the handle it is held.
    let grab_id = height_id.with("grab");
    let hold = moduwu_design::touch_hold(context);
    if hold.suppress_tap {
        // A press that became a long press moves nothing until it lifts:
        // egui starts a drag once a still finger outlasts its click time,
        // which would pin the sheet under the finger again.
        if hold.long_press_at.is_some() && handle.is_pointer_button_down_on() {
            app.masks.stop_awaiting_draw();
            settle(app, Some(SheetSize::Auto));
        }
        context.data_mut(|data| {
            data.remove_temp::<f32>(grab_id);
            data.remove_temp::<f32>(drag_id);
        });
        return;
    }
    if handle.drag_started() {
        // The drag takes the sheet from where it shows, folded for a new
        // mask too; its release decides where it rests.
        app.masks.stop_awaiting_draw();
        if let Some(pointer) = handle.interact_pointer_pos() {
            context.data_mut(|data| data.insert_temp(grab_id, pointer.y - sheet.top()));
        }
    }
    if handle.dragged() {
        if let Some(pointer) = handle.interact_pointer_pos() {
            let grab = context
                .data(|data| data.get_temp::<f32>(grab_id))
                .unwrap_or(0.0);
            let height = (sheet.bottom() - pointer.y + grab).clamp(heights.collapsed, heights.max);
            context.data_mut(|data| data.insert_temp(drag_id, height));
        }
    }
    if handle.drag_stopped() {
        context.data_mut(|data| data.remove_temp::<f32>(grab_id));
        let released = context.data_mut(|data| data.remove_temp::<f32>(drag_id));
        if let Some(height) = released {
            let speed = context.input(|input| input.pointer.velocity().y);
            settle(
                app,
                heights.released(height, height - speed * FLING_LOOKAHEAD),
            );
        }
        return;
    }
    if handle.secondary_clicked() {
        app.masks.stop_awaiting_draw();
        settle(app, Some(SheetSize::Auto));
    } else if handle.clicked() {
        let unfold = !sheet_open(app);
        app.masks.stop_awaiting_draw();
        settle(app, unfold.then_some(app.preferences.develop_sheet_size));
    }
}

/// Whether the sheet is open: the sidebar is, and no new mask waits to be
/// drawn ([`crate::app::AwaitingDraw`]), which folds it while the photo is
/// drawn on.
fn sheet_open(app: &CalibRawApp) -> bool {
    app.develop_ui.sidebar_open && !app.masks.awaits_draw()
}

/// Rests the sheet open at `size`, which is remembered, or folds it at `None`.
fn settle(app: &mut CalibRawApp, size: Option<SheetSize>) {
    app.develop_ui.sidebar_open = size.is_some();
    if let Some(size) = size {
        app.set_develop_sheet_size(size);
    }
}

/// Compare sits in the upper right in Masks and the lower left in other tools.
fn compare_rect(exposed: Rect, masks: bool) -> Option<Rect> {
    let hit_height = 48.0;
    let rect = Rect::from_min_size(
        if masks {
            egui::pos2(
                exposed.right() - COMPARE_INSET - COMPARE_SIZE.x,
                exposed.top() + 4.0,
            )
        } else {
            egui::pos2(
                exposed.left() + COMPARE_INSET,
                exposed.bottom() - COMPARE_INSET - (hit_height + COMPARE_SIZE.y) * 0.5,
            )
        },
        egui::vec2(COMPARE_SIZE.x, hit_height),
    );
    let required_height = if masks {
        hit_height + 12.0
    } else {
        2.0 * (COMPARE_SIZE.y + 2.0 * COMPARE_INSET)
    };
    (exposed.width() >= COMPARE_SIZE.x + 2.0 * COMPARE_INSET && exposed.height() >= required_height)
        .then_some(rect)
}

/// Compare over the photo: a tap switches Compare on or off in the chosen
/// layout, and the button reads "Original" while it shows the original in
/// place of the edit. A long press opens Compare's menu. A hold on the photo
/// still shows the original only while held.
fn show_compare(context: &egui::Context, app: &mut CalibRawApp, rect: Rect) {
    if app.preview.gpu_pipeline.is_none() {
        return;
    }
    let label = if app.preview.original_toggled {
        tr("Original")
    } else if app.compare.is_on()
        && app.compare.reference().is_some()
        && app.preferences.compare_layout == crate::app::CompareLayout::Full
    {
        tr("Reference")
    } else {
        tr("Compare")
    };
    egui::Area::new(egui::Id::new("portrait-compare"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            canvas_gesture::fade_surface(ui);
            let response = compare_button(ui, rect, app.compare.is_on(), label);
            crate::ui::guide::anchors::mark(ui, crate::ui::guide::Anchor::Compare, response.rect);
            if response.clicked() {
                app.toggle_compare();
            }
            moduwu_design::context_menu(&response, |ui| {
                moduwu_design::menu_title(ui, tr("Compare"));
                crate::ui::compare::compare_menu_rows(ui, app);
            });
        });
}

/// Compare as a toggle painted over the photo in `rect`, on while `on`: a
/// dark translucent button with white text and a selection fill while on.
fn compare_button(ui: &mut Ui, rect: Rect, on: bool, label: &str) -> egui::Response {
    const SURFACE: egui::Color32 = egui::Color32::from_black_alpha(150);
    let response = ui.allocate_rect(rect, Sense::click()).on_hover_text(if on {
        tr("Show edited preview")
    } else {
        tr("Show original preview")
    });
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label));
    let fill = if on {
        ui.visuals().selection.bg_fill
    } else if response.is_pointer_button_down_on() {
        egui::Color32::from_black_alpha(190)
    } else {
        SURFACE
    };
    let rect = Rect::from_center_size(rect.center(), COMPARE_SIZE);
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    let painter = ui.painter();
    painter.rect_filled(rect, radius, fill);
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            radius + 2.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    // A 16 pt icon 12 pt from the start, the label 35 pt from it.
    moduwu_design::paint_icon(
        painter,
        Rect::from_min_size(
            rect.left_center() + egui::vec2(12.0, -8.0),
            egui::Vec2::splat(16.0),
        ),
        moduwu_design::Icon::Compare,
        egui::Color32::WHITE,
    );
    painter.text(
        rect.left_center() + egui::vec2(35.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        egui::Color32::WHITE,
    );
    response
}

fn show_top_controls(
    context: &egui::Context,
    top: Rect,
    background: TopBackground,
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
) {
    egui::Area::new(egui::Id::new("portrait-top-controls"))
        .order(egui::Order::Middle)
        .fixed_pos(top.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            canvas_gesture::fade_surface(ui);
            ui.set_min_size(top.size());
            ui.set_max_size(top.size());
            let fill = match background {
                TopBackground::Solid => {
                    ui.set_clip_rect(top);
                    ui.visuals().panel_fill
                }
                TopBackground::Shade => {
                    paint_top_shade(ui, top);
                    egui::Color32::TRANSPARENT
                }
            };
            egui::Frame::new()
                .fill(fill)
                // No vertical margin: a row taller than the space left
                // grows downward and takes the later buttons off centre.
                .inner_margin(egui::Margin::symmetric(moduwu_design::SPACE_SM as i8, 0))
                .show(ui, |ui| TopBar::show_portrait(ui, app, frame));
        });
}

/// Shades the photo behind the top controls in `bar` so they stay readable
/// on any photo. Paints only; the controls' area still takes the bar's input.
///
/// The shade starts opaque at the top edge, meeting the status bar's panel
/// without a seam, and clears along [`moduwu_design::edge_shade`]'s curve at
/// `SHADE_TAIL` below the bar.
fn paint_top_shade(ui: &mut Ui, bar: Rect) {
    let shaded = bar.with_max_y(bar.bottom() + SHADE_TAIL);
    ui.set_clip_rect(shaded);
    let panel = ui.visuals().panel_fill;
    ui.painter().add(moduwu_design::edge_shade(
        shaded,
        egui::Direction::TopDown,
        panel,
    ));
}

fn show_landscape(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let canvas = ui.available_rect_before_wrap();
    let context = ui.ctx().clone();
    let top = Rect::from_min_size(
        canvas.min,
        egui::vec2(canvas.width(), portrait_top_bar_height(ui.ctx())),
    );
    show_top_controls(&context, top, TopBackground::Solid, app, frame);
    let rail_width = Sidebar::ANDROID_LANDSCAPE_TOOL_RAIL_WIDTH;
    let rail = Rect::from_min_max(
        egui::pos2(canvas.right() - rail_width, top.bottom()),
        canvas.max,
    );
    let tools_width = if app.develop_ui.sidebar_open {
        ScreenLayout::Horizontal
            .sidebar_default_size(canvas.size())
            .min(canvas.width() * 0.48)
    } else {
        0.0
    };
    let tools = Rect::from_min_max(
        egui::pos2(rail.left() - tools_width, top.bottom()),
        rail.left_bottom(),
    );
    egui::Area::new(egui::Id::new("landscape-overlay-tool-rail"))
        .order(egui::Order::Middle)
        .fixed_pos(rail.min)
        .movable(false)
        .constrain(false)
        .show(&context, |ui| {
            canvas_gesture::fade_surface(ui);
            ui.set_min_size(rail.size());
            ui.set_max_size(rail.size());
            ui.set_clip_rect(rail);
            ui.painter().rect_filled(rail, 0.0, ui.visuals().panel_fill);
            Sidebar::show_android_landscape_primary_tabs(ui, app);
        });
    let exposed = Rect::from_min_max(egui::pos2(canvas.left(), top.bottom()), tools.left_bottom());
    let compare = compare_rect(exposed, Sidebar::shows_mask_list(app));
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    // Nothing floats over the photo here; forget the docked arrangement's.
    crate::ui::preview::remember_mask_list(&context, None);
    Sidebar::show_ai_update_on_photo(&context, app, frame, exposed);
    Sidebar::show_remove_draft_on_photo(&context, app, frame, exposed);
    if app.develop_ui.sidebar_open {
        egui::Area::new(egui::Id::new("landscape-overlay-tools"))
            .order(egui::Order::Middle)
            .fixed_pos(tools.min)
            .movable(false)
            .constrain(false)
            .show(&context, |ui| {
                canvas_gesture::fade_surface(ui);
                ui.set_min_size(tools.size());
                ui.set_max_size(tools.size());
                ui.set_clip_rect(tools);
                ui.painter()
                    .rect_filled(tools, 0.0, ui.visuals().panel_fill.gamma_multiply(0.97));
                let mut body = tools.shrink(8.0);
                // The side sheet starts with the mask selector, which spans
                // its width as it does the sheet's.
                if let Some(bar @ ContextBar::MaskSelector) = ContextBar::of(app) {
                    let rect = Rect::from_x_y_ranges(
                        tools.x_range(),
                        body.top()..=(body.top() + bar.height(ui.ctx(), app)).min(body.bottom()),
                    );
                    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    bar_ui.set_clip_rect(rect);
                    Sidebar::show_context_bar(&mut bar_ui, app, frame, bar);
                    body.min.y = rect.bottom();
                }
                let surface = on_painted_surface(body, ui.visuals().panel_fill);
                let mut content = ui.new_child(surface);
                Sidebar::show(&mut content, app, ScreenLayout::Horizontal, frame);
            });
    }
    app.show_preview(ui, frame, Some(exposed), None);
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
}
