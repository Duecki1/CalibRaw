//! The overlay Develop layout of phones: the photo fills the screen and the
//! tools are drawn over it.

use crate::app::{canvas_gesture, CalibRawApp, SidebarTab};
use crate::i18n::tr;
use crate::ui::guide::motion::{Clock, Spring};
use crate::ui::photo_flight;
use crate::ui::preview::PhotoArea;
use crate::ui::sheet_reveal::Revealed;
use crate::ui::sidebar::{ContextBar, Sidebar};
use crate::ui::soft_keyboard::{above_keyboard, FIELD_ROOM};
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
/// Space around the tools beside the photo on a sideways screen.
const TOOLS_MARGIN: f32 = 8.0;
/// Height of a one-line slider row on touch layouts.
const SLIDER_ROW_HEIGHT: f32 = 48.0;
/// The largest share of the screen height Edit's automatic height takes.
const AUTO_MAX_SHARE: f32 = 0.34;
/// The largest share of the screen height a tab with more controls rises to by
/// itself: on a 360 × 800 pt phone it leaves a 3:2 photo clear.
const REVEAL_MAX_SHARE: f32 = 0.38;
/// How long the floating mask list takes to reach its corner, in seconds.
pub(crate) const SETTLE_ANIMATION: f32 = 0.15;
/// Stiffness of the springs that take the sheet and the photo to where they
/// rest, in about a quarter of a second.
pub(crate) const SETTLE_STIFFNESS: f32 = 26.0;
/// Stiffness with which the photo follows a dragged sheet: a few frames
/// behind at most, without a jump where the drag takes hold.
const FOLLOW_STIFFNESS: f32 = 90.0;
/// How near, in points, the sheet comes to where it rests to be there.
const SETTLED: f32 = 0.2;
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
/// Compare's height over the photo, the width it has at least, and its inset
/// from the photo's corner.
const COMPARE_HEIGHT: f32 = 34.0;
const COMPARE_MIN_WIDTH: f32 = 104.0;
const COMPARE_INSET: f32 = 12.0;
/// Space at each end of Compare, its icon, and the space from that to its
/// label.
const COMPARE_PADDING: f32 = 12.0;
const COMPARE_ICON: f32 = 16.0;
const COMPARE_ICON_GAP: f32 = 7.0;
const COMPARE_FONT: egui::FontId = egui::FontId::proportional(13.0);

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
    /// The handle alone.
    const NONE: Self = Self {
        selector: 0.0,
        added: 0.0,
    };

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
    /// The open tab's automatic height; its top is never below Edit's.
    auto: f32,
    /// The highest the sheet rises, leaving [`MIN_PHOTO_HEIGHT`] of photo.
    max: f32,
    /// The Develop area's height and the bars' at its bottom, which place a
    /// [`SheetSize::Custom`] height. A height and the bars' together are the
    /// sheet's reach: where its top is, above the bottom of the area.
    screen_height: f32,
    bars: f32,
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
    /// show, at most to [`REVEAL_MAX_SHARE`] and the context tabs it lacks, or
    /// short of the tallest sheet for those that must show whole.
    fn new(
        room: f32,
        screen_height: f32,
        bars: f32,
        top: SheetTop,
        header: f32,
        missing_tabs: f32,
        revealed: Option<Revealed>,
    ) -> Self {
        let collapsed = (HANDLE_STRIP_HEIGHT + top.selector).min(room).max(0.0);
        let max = (room - MIN_PHOTO_HEIGHT).max(collapsed);
        let edit = (HANDLE_STRIP_HEIGHT + header + AUTO_ROWS * SLIDER_ROW_HEIGHT)
            .min(screen_height * AUTO_MAX_SHARE);
        let edit_auto = (edit + missing_tabs + top.added)
            .round()
            .clamp(collapsed, max);
        let auto = revealed.map_or(edit_auto, |revealed| {
            let above = HANDLE_STRIP_HEIGHT + top.selector;
            (above + revealed.controls)
                .min(screen_height * REVEAL_MAX_SHARE + missing_tabs)
                .max(above + revealed.whole)
                .round()
                .clamp(edit_auto, max)
        });
        Self {
            collapsed,
            min_open: (collapsed + SLIDER_ROW_HEIGHT).min(max),
            auto,
            max,
            screen_height,
            bars,
        }
    }

    /// These heights with a keyboard under the sheet: open, it shows a field
    /// and the space around it at least, as far as the `room` above the bars
    /// goes, and the photo gets what is left.
    fn with_field_room(self, room: f32) -> Self {
        let least = (self.collapsed + FIELD_ROOM).min(room).max(self.collapsed);
        Self {
            min_open: self.min_open.max(least),
            auto: self.auto.max(least),
            max: self.max.max(least),
            ..self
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

    /// The reach of a sheet at rest at `size`, `None` while folded.
    fn reach(self, size: Option<SheetSize>) -> f32 {
        self.bars + size.map_or(self.collapsed, |size| self.open(size))
    }

    /// The reach the photo, placed above a sheet of these heights, is above
    /// while the open tab's `sheet`, last left at `size`, is dragged to
    /// `height`. The photo moves between the two's folded, open and tallest
    /// heights in step, so it stays where it rests when the drag starts or
    /// ends at one of them.
    fn follow(self, sheet: Self, height: f32, size: SheetSize) -> f32 {
        let stops = |heights: Self| [heights.collapsed, heights.open(size), heights.max];
        let (from, to) = (stops(sheet), stops(self));
        let above = usize::from(height > from[1]);
        let (from, to) = (from[above]..=from[above + 1], to[above]..=to[above + 1]);
        let height = if from.end() - from.start() < 1.0 {
            *to.end()
        } else {
            egui::remap_clamp(height, from, to)
        };
        self.bars + height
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

/// The sheet and the photo on their way to where they rest. Both are reaches,
/// measured from the bottom of the Develop area rather than from the bars,
/// which change height with the tool, or from an on-screen keyboard: the
/// sheet's top moves on from where it is when a tool brings or drops its tabs
/// and when the keyboard opens or closes.
#[derive(Clone, Copy)]
struct SheetMotion {
    sheet: Spring,
    photo: Spring,
    tab: SidebarTab,
    /// The pass and frame this is of.
    pass: u64,
    frame: u64,
    /// The last pass that places both at once.
    snap_until: u64,
    /// How much taller the sheet is than where it rests.
    sheet_excess: f32,
}

impl SheetMotion {
    /// The motion of this pass, towards the `sheet` and `photo` reaches of
    /// the open `tab`. A `dragged` sheet is where the finger has it.
    fn advance(
        ctx: &egui::Context,
        id: egui::Id,
        tab: SidebarTab,
        [sheet, photo]: [f32; 2],
        dragged: bool,
    ) -> Self {
        let (pass, frame) = (ctx.cumulative_pass_nr(), ctx.cumulative_frame_nr());
        let last = ctx.data(|data| data.get_temp::<Self>(id));
        // Entering Develop, from any view, places the sheet and the photo at
        // once instead of animating from where the last visit left them: for
        // the pass that draws the sheet again and the next, as the automatic
        // height is measured a pass late (`sheet_reveal::measured`). Discarded
        // passes count, so the pass before entering is a gap.
        let mut motion = last.filter(|last| pass <= last.pass + 1).unwrap_or(Self {
            sheet: Spring::at(sheet),
            photo: Spring::at(photo),
            tab,
            pass,
            frame,
            snap_until: pass + 1,
            sheet_excess: 0.0,
        });
        let switched = std::mem::replace(&mut motion.tab, tab) != tab;
        // A pass egui runs again does not move the sheet twice.
        let moves = std::mem::replace(&mut motion.frame, frame) != frame;
        motion.pass = pass;
        if pass <= motion.snap_until {
            motion.sheet = Spring::at(sheet);
            motion.photo = Spring::at(photo);
        } else if dragged {
            motion.sheet = Spring::at(sheet);
            if moves {
                let clock = Clock::of(ctx);
                settle_spring(&mut motion.photo, photo, FOLLOW_STIFFNESS, clock);
            }
        } else if switched {
            // The automatic height is still the last tab's: both wait a pass
            // for the open one's instead of setting out the wrong way.
            ctx.request_repaint();
        } else if moves {
            let clock = Clock::of(ctx);
            settle_spring(&mut motion.sheet, sheet, SETTLE_STIFFNESS, clock);
            settle_spring(&mut motion.photo, photo, SETTLE_STIFFNESS, clock);
        }
        motion.sheet_excess = (motion.sheet.value() - sheet).max(0.0);
        if motion.sheet.value() != sheet || motion.photo.value() != photo {
            ctx.request_repaint();
        }
        ctx.data_mut(|data| data.insert_temp(id, motion));
        motion
    }
}

fn sheet_height_id() -> egui::Id {
    egui::Id::new("portrait-tool-sheet-height")
}

fn sheet_motion_id() -> egui::Id {
    sheet_height_id().with("motion")
}

/// How much taller the Portrait sheet drawn in this pass is than the height it
/// is on its way to.
pub(crate) fn sheet_excess(ctx: &egui::Context) -> f32 {
    ctx.data(|data| data.get_temp::<SheetMotion>(sheet_motion_id()))
        .map_or(0.0, |motion| motion.sheet_excess)
}

/// Steps `spring` towards `target`, and rests it there once it is as good as
/// there ([`SETTLED`]).
fn settle_spring(spring: &mut Spring, target: f32, stiffness: f32, clock: Clock) {
    spring.step(target, stiffness, clock);
    if (spring.value() - target).abs() < SETTLED {
        *spring = Spring::at(target);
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
/// The photo shows above the sheet, with Compare at its lower left. It is
/// placed above the sheet Edit has at this size, whichever tool is open, so
/// it stays where it is when the tool changes: a taller tool's sheet covers
/// its lower edge instead. Only Crop and Export fit the whole photo above
/// their own sheet ([`SidebarTab::fits_whole_photo`]). The photo reaches under the see-through top bar and the sheet's
/// see-through top ([`transparency`]); a tool that works on it can pan its
/// ends clear of them ([`PhotoArea::reach`]). A swipe across the fitted
/// photo or the tool bar opens the previous or next photo
/// ([`crate::ui::swipe`]).
pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    // A phone held sideways puts the tools in a rail beside the photo.
    if app.caps().is_mobile() && ui.available_width() >= ui.available_height() {
        show_landscape(ui, app, frame);
        return;
    }
    let context = ui.ctx().clone();
    let screen = ui.available_rect_before_wrap();
    // The bars and the sheet rise above an on-screen keyboard.
    let canvas = above_keyboard(&context, screen);
    let covered = screen.bottom() - canvas.bottom();
    let top = Rect::from_min_size(
        canvas.min,
        egui::vec2(canvas.width(), portrait_top_bar_height(&context)),
    );
    let bars_height = Sidebar::portrait_bars_height(app);
    let edit_bars = Sidebar::portrait_edit_bars_height(app);
    let bar = ContextBar::of(app);
    let sheet_heights = |bars, sheet_top, revealed| {
        SheetHeights::new(
            canvas.bottom() - bars - top.bottom(),
            canvas.height(),
            bars,
            sheet_top,
            moduwu_design::section_header_height(moduwu_design::Metrics::of(&context)),
            edit_bars - bars,
            revealed,
        )
    };
    let mut heights = sheet_heights(
        bars_height,
        SheetTop::of(&context, app, bar),
        crate::ui::sheet_reveal::measured(&context),
    );
    if covered > 0.0 {
        heights = heights.with_field_room(canvas.bottom() - bars_height - top.bottom());
    }
    let whole_photo = app.ui.sidebar_tab.fits_whole_photo();
    let photo_heights = if whole_photo {
        heights
    } else {
        sheet_heights(edit_bars, SheetTop::NONE, None)
    };

    let height_id = sheet_height_id();
    let size = app.preferences.develop_sheet_size;
    let dragged = context.data(|data| data.get_temp::<f32>(height_id.with("drag")));
    let reaches = match dragged {
        Some(height) => [
            bars_height + height,
            photo_heights.follow(heights, height, size),
        ],
        // A sheet folded for a new mask leaves the photo where it is.
        None => [
            heights.reach(sheet_open(app).then_some(size)),
            photo_heights.reach(app.develop_ui.sidebar_open.then_some(size)),
        ],
    };
    let motion = SheetMotion::advance(
        &context,
        sheet_motion_id(),
        app.ui.sidebar_tab,
        reaches.map(|reach| reach + covered),
        dragged.is_some(),
    );
    // A keyboard that just opened may cover more than they reached.
    let [reach, photo_reach] =
        [motion.sheet, motion.photo].map(|reach| (reach.value() - covered).max(0.0));
    // The sheet keeps its handle above the bars: under a folded one the tabs
    // slide out from behind the tools as it rises to make room for them.
    let bars_shown = bars_height
        .min(reach - HANDLE_STRIP_HEIGHT)
        .max(Sidebar::portrait_tool_bar_height(app));
    let bars = Rect::from_min_max(
        egui::pos2(canvas.left(), canvas.bottom() - bars_shown),
        canvas.max,
    );
    let sheet = Rect::from_min_max(
        egui::pos2(canvas.left(), (canvas.bottom() - reach).min(bars.top())),
        bars.right_top(),
    );
    let exposed = Rect::from_min_max(
        egui::pos2(canvas.left(), top.bottom().min(sheet.top())),
        egui::pos2(canvas.right(), sheet.top()),
    );
    let compare = compare_rect(&context, app, exposed);
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    // Nothing floats over the photo here; forget the docked arrangement's.
    crate::ui::preview::remember_mask_list(&context, None);
    let area = Sidebar::overlay_photo_area(exposed);
    Sidebar::show_ai_update_on_photo(&context, app, frame, area);
    Sidebar::show_remove_draft_on_photo(&context, app, frame, area);

    // With a photo from the Library the sheet and the bars rise together from
    // below the area. Only they move: the photo's place is the one at rest.
    let below = egui::vec2(0.0, (1.0 - photo_flight::entrance(&context)) * reach);
    let (sheet, bars) = (sheet.translate(below), bars.translate(below));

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
    let bar_swipe = egui::Area::new(egui::Id::new("portrait-tool-bars"))
        .order(egui::Order::Middle)
        .fixed_pos(bars.min)
        .movable(false)
        .constrain(false)
        .show(&context, |ui| {
            canvas_gesture::fade_surface(ui);
            ui.set_min_size(bars.size());
            ui.set_max_size(bars.size());
            ui.set_clip_rect(bars);
            Sidebar::show_portrait_bars(ui, app, frame)
        })
        .inner;

    // Crop's handles take the whole photo clear of the bars, and Export
    // shows it the same way.
    let under_surfaces = transparency(app) && !whole_photo;
    let photo_top = if under_surfaces {
        canvas.top()
    } else {
        top.bottom()
    };
    let mut photo_bottom = canvas.bottom() - photo_reach;
    if let (true, Some(compare)) = (whole_photo, compare) {
        // Crop's corner handles stay clear of Compare, which takes taps.
        photo_bottom = photo_bottom.min(compare.top());
    }
    let mut photo = Rect::from_x_y_ranges(
        exposed.x_range(),
        photo_top.min(photo_bottom)..=photo_bottom,
    );
    if under_surfaces {
        // A photo taller than its room keeps its top edge there and takes
        // the room's width, its lower end reaching under the see-through top
        // of Edit's sheet; one that fits keeps its place.
        let overflow = photo.width() / app.preview_photo_aspect() - photo.height();
        photo.max.y += overflow.clamp(0.0, see_through_depth(photo_reach - edit_bars));
    }
    let area = if whole_photo {
        PhotoArea::clear(photo)
    } else {
        PhotoArea {
            fit: photo,
            open: photo.union(exposed),
            reach: if photo_is_touched(&context, app) {
                exposed
            } else {
                photo
            },
            // What the tallest sheet leaves.
            kept: Rect::from_min_size(
                egui::pos2(canvas.left(), top.bottom()),
                egui::vec2(canvas.width(), MIN_PHOTO_HEIGHT),
            ),
        }
    };
    let photo_swipe = app.show_preview(ui, frame, Some(exposed), Some(area));
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
    // Once the photo's frame is drawn: opening the next one closes it.
    if let Some(swipe) = photo_swipe.or(bar_swipe) {
        crate::ui::develop::open_adjacent_photo(&context, app, swipe.forward(), frame);
    }
}

/// Whether the open tool works on the photo itself, so that all of it has to
/// be in reach: what the bar and the sheet cover can then be panned clear of
/// them. Elsewhere a photo that fits its area stays where it is.
fn photo_is_touched(context: &egui::Context, app: &CalibRawApp) -> bool {
    !matches!(
        app.ui.sidebar_tab,
        SidebarTab::Adjustments | SidebarTab::Presets | SidebarTab::Info | SidebarTab::History
    ) || app.develop_ui.area_picker.is_some()
        || app.develop_ui.point_color.picker_active
        || !app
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
/// shade and the sheet's top, which the photo is placed under in every tool
/// but Crop. The Transparency setting; without it the
/// bars are solid and the photo stays clear of them.
pub(crate) fn transparency(app: &CalibRawApp) -> bool {
    app.preferences.portrait_transparency
}

/// [`moduwu_design::ScrollFade::show_faded`] for the sheet's controls over
/// its see-through top: their lower edge fades into the colour behind them
/// as usual, but controls scrolled up are cut off at the top, where a fade in
/// the panel colour would cover what shows through. It brings the focused
/// control into view when asked to, as Moduwu's faded areas do.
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
        scroll_to_requested_focus(ui);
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

/// Scrolls the focused control into view if
/// [`moduwu_design::request_scroll_into_view`] asked for it and `ui`, the
/// content of a scroll area that has not ended yet, holds it.
fn scroll_to_requested_focus(ui: &Ui) {
    let Some(focused) = ui.memory(|memory| memory.focused()) else {
        return;
    };
    let rect = ui.ctx().viewport(|viewport| {
        let widget = viewport.this_pass.widgets.get(focused)?;
        (widget.layer_id == ui.layer_id()).then_some(widget.rect)
    });
    if let Some(rect) = rect.filter(|rect| ui.min_rect().contains_rect(*rect)) {
        let clear_of_fades = rect.expand(moduwu_design::SCROLL_FADE_REACH);
        moduwu_design::scroll_into_view_on_draw(ui, focused, clear_of_fades);
    }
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

/// What Compare over the photo reads: "Original" while it shows the original
/// in place of the edit, and "Reference" while it shows the reference there.
fn compare_label(app: &CalibRawApp) -> &'static str {
    if app.preview.original_toggled {
        tr("Original")
    } else if app.compare.is_on()
        && app.compare.reference().is_some()
        && app.preferences.compare_layout == crate::app::CompareLayout::Full
    {
        tr("Reference")
    } else {
        tr("Compare")
    }
}

/// The width Compare takes over the photo: room for its label, and for the
/// one a tap switches to, so that the button keeps its size.
fn compare_width(context: &egui::Context, app: &CalibRawApp) -> f32 {
    let text = context.fonts_mut(|fonts| {
        [tr("Compare"), tr("Original"), compare_label(app)]
            .into_iter()
            .map(|label| {
                fonts
                    .layout_no_wrap(label.to_owned(), COMPARE_FONT, Color32::PLACEHOLDER)
                    .size()
                    .x
            })
            .fold(0.0, f32::max)
    });
    (2.0 * COMPARE_PADDING + COMPARE_ICON + COMPARE_ICON_GAP + text)
        .ceil()
        .max(COMPARE_MIN_WIDTH)
}

/// Compare sits in the upper right in Masks and the lower left in other tools.
fn compare_rect(context: &egui::Context, app: &CalibRawApp, exposed: Rect) -> Option<Rect> {
    let masks = Sidebar::shows_mask_list(app);
    let hit_height = 48.0;
    let room = exposed.width() - 2.0 * COMPARE_INSET;
    let required_height = if masks {
        hit_height + 12.0
    } else {
        2.0 * (COMPARE_HEIGHT + 2.0 * COMPARE_INSET)
    };
    if room < COMPARE_MIN_WIDTH || exposed.height() < required_height {
        return None;
    }
    let width = compare_width(context, app).min(room);
    let min = if masks {
        egui::pos2(exposed.right() - COMPARE_INSET - width, exposed.top() + 4.0)
    } else {
        egui::pos2(
            exposed.left() + COMPARE_INSET,
            exposed.bottom() - COMPARE_INSET - (hit_height + COMPARE_HEIGHT) * 0.5,
        )
    };
    Some(Rect::from_min_size(min, egui::vec2(width, hit_height)))
}

/// Compare over the photo: a tap switches Compare on or off in the chosen
/// layout ([`compare_label`]). A long press opens Compare's menu. A hold on
/// the photo still shows the original only while held.
fn show_compare(context: &egui::Context, app: &mut CalibRawApp, rect: Rect) {
    if app.preview.gpu_pipeline.is_none() {
        return;
    }
    let label = compare_label(app);
    egui::Area::new(egui::Id::new("portrait-compare"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            canvas_gesture::fade_surface(ui);
            photo_flight::fade_in(ui);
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
/// dark translucent button with its icon and white `label` centred in it, and
/// a selection fill while on.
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
    let rect = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), COMPARE_HEIGHT));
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
    let beside = COMPARE_ICON + COMPARE_ICON_GAP;
    let text = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width() - 2.0 * COMPARE_PADDING - beside,
        COMPARE_FONT,
    );
    let left = rect.center().x - (beside + text.size().x) * 0.5;
    let icon = Rect::from_min_size(
        egui::pos2(left, rect.center().y - COMPARE_ICON * 0.5),
        egui::Vec2::splat(COMPARE_ICON),
    );
    moduwu_design::paint_icon(
        painter,
        moduwu_design::pixel_box(icon, ui.pixels_per_point()),
        moduwu_design::Icon::Compare,
        egui::Color32::WHITE,
    );
    painter.galley(
        egui::pos2(left + beside, rect.center().y - text.size().y * 0.5),
        text,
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
            photo_flight::fade_in(ui);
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
    let mut rail = Rect::from_min_max(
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
    let mut tools = Rect::from_min_max(
        egui::pos2(rail.left() - tools_width, top.bottom()),
        rail.left_bottom(),
    );
    // An on-screen keyboard leaves a low screen too little for a field below
    // the panel's header: the tools and their rail then rise over the top bar.
    let keyboard_open = above_keyboard(&context, canvas) != canvas;
    let header_and_field = crate::ui::layout::panel_header_height(&context) + FIELD_ROOM;
    let over_top_bar = keyboard_open
        && app.develop_ui.sidebar_open
        && above_keyboard(&context, tools).height() < header_and_field + 2.0 * TOOLS_MARGIN;
    if over_top_bar {
        rail.min.y = canvas.top();
        tools.min.y = canvas.top();
    }
    egui::Area::new(egui::Id::new("landscape-overlay-tool-rail"))
        .order(egui::Order::Middle)
        .fixed_pos(rail.min)
        .movable(false)
        .constrain(false)
        .show(&context, |ui| {
            canvas_gesture::fade_surface(ui);
            photo_flight::fade_in(ui);
            ui.set_min_size(rail.size());
            ui.set_max_size(rail.size());
            ui.set_clip_rect(rail);
            ui.painter().rect_filled(rail, 0.0, ui.visuals().panel_fill);
            Sidebar::show_android_landscape_primary_tabs(ui, app);
        });
    let exposed = Rect::from_min_max(egui::pos2(canvas.left(), top.bottom()), tools.left_bottom());
    let compare = compare_rect(&context, app, exposed);
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    // Nothing floats over the photo here; forget the docked arrangement's.
    crate::ui::preview::remember_mask_list(&context, None);
    let area = Sidebar::overlay_photo_area(exposed);
    Sidebar::show_ai_update_on_photo(&context, app, frame, area);
    Sidebar::show_remove_draft_on_photo(&context, app, frame, area);
    if app.develop_ui.sidebar_open {
        egui::Area::new(egui::Id::new("landscape-overlay-tools"))
            .order(egui::Order::Middle)
            .fixed_pos(tools.min)
            .movable(false)
            .constrain(false)
            .show(&context, |ui| {
                canvas_gesture::fade_surface(ui);
                photo_flight::fade_in(ui);
                ui.set_min_size(tools.size());
                ui.set_max_size(tools.size());
                ui.set_clip_rect(tools);
                let opacity = if over_top_bar { 1.0 } else { 0.97 };
                ui.painter().rect_filled(
                    tools,
                    0.0,
                    ui.visuals().panel_fill.gamma_multiply(opacity),
                );
                let tools = above_keyboard(ui.ctx(), tools);
                ui.set_clip_rect(tools);
                let mut body = tools.shrink(TOOLS_MARGIN);
                // The side sheet starts with the mask selector, which spans
                // its width as it does the sheet's.
                if let Some(bar @ ContextBar::MaskSelector) = ContextBar::of(app) {
                    let mut height = bar.height(ui.ctx(), app);
                    // Without height rather than left out, as the ids of the
                    // fields below must not change.
                    if keyboard_open && body.height() - height < header_and_field {
                        height = 0.0;
                    }
                    let rect = Rect::from_x_y_ranges(
                        tools.x_range(),
                        body.top()..=(body.top() + height).min(body.bottom()),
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
    // As in Portrait, Crop's handles and Export's frame stay clear of Compare,
    // which takes taps, and so of the angle wheel beside it.
    let photo = compare
        .filter(|_| app.ui.sidebar_tab.fits_whole_photo())
        .map(|compare| PhotoArea::clear(exposed.with_max_y(compare.top())));
    let swipe = app.show_preview(ui, frame, Some(exposed), photo);
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
    // Once the photo's frame is drawn, as in Portrait.
    crate::ui::develop::follow_touch_swipe(&context, app, swipe, frame);
}
