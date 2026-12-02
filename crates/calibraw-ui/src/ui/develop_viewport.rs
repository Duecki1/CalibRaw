//! The overlay Develop layout of phones: the photo fills the screen and the
//! tools are drawn over it.

use crate::app::CalibRawApp;
use crate::i18n::tr;
use crate::ui::sidebar::{ContextBar, MaskListOnPhoto, Sidebar};
use crate::ui::top_bar::TopBar;
use eframe::egui::{self, Rect, Sense, Ui};
use moduwu_design::ScreenLayout;
use serde::{Deserialize, Serialize};

/// Height of the handle strip of a sheet without a section header.
const HANDLE_STRIP_HEIGHT: f32 = 16.0;
/// Height of the handle's zone at the top of a pinned section header
/// ([`Sidebar::sheet_has_section_header`]).
const HANDLE_ZONE_HEIGHT: f32 = 10.0;
/// The photo height a sheet at its tall stop leaves below the top bar,
/// where the screen has room for it.
const MIN_PHOTO_HEIGHT: f32 = 160.0;
/// The slider rows the half stop shows below the sheet's header.
const HALF_STOP_ROWS: f32 = 5.0;
/// Height of a one-line slider row on touch layouts.
const SLIDER_ROW_HEIGHT: f32 = 48.0;
/// The largest share of the screen height the half stop takes.
const HALF_STOP_MAX_SHARE: f32 = 0.34;
/// How long the sheet takes to settle at a stop, in seconds.
const STOP_ANIMATION: f32 = 0.15;
/// How far ahead, in seconds, a released drag's speed carries the sheet when
/// choosing the stop it settles at.
const FLING_LOOKAHEAD: f32 = 0.15;
/// Compare's size over the photo, and its inset from the photo's corner.
const COMPARE_SIZE: egui::Vec2 = egui::vec2(104.0, 34.0);
const COMPARE_INSET: f32 = 12.0;

/// The stop an open sheet rests at, kept with the Develop preferences
/// (`develop_sheet_stop`, Half where missing); a closed sidebar
/// ([`crate::app::DevelopUiState::sidebar_open`]) folds it to its collapsed
/// stop, which shows the handle and the tab's selector. Serde names are
/// persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SheetStop {
    #[default]
    Half,
    Tall,
}

/// The top of the sheet above its scrolling controls: the handle, and either
/// the pinned section header it shares its zone with or the tab's selector.
#[derive(Clone, Copy, Debug)]
struct SheetTop {
    /// The handle's zone: a strip of its own without a header.
    handle: f32,
    /// The pinned section header's height, if the tool shows one.
    header: Option<f32>,
    /// The selector's height ([`ContextBar`]); 0 without one.
    selector: f32,
}

impl SheetTop {
    fn of(app: &CalibRawApp, ctx: &egui::Context, bar: Option<ContextBar>) -> Self {
        let header = Sidebar::sheet_has_section_header(app)
            .then(|| moduwu_design::section_header_height(moduwu_design::Metrics::of(ctx)));
        Self {
            handle: if header.is_some() {
                HANDLE_ZONE_HEIGHT
            } else {
                HANDLE_STRIP_HEIGHT
            },
            header,
            selector: bar.map_or(0.0, |bar| bar.height(ctx)),
        }
    }

    /// Height of the part a drag or tap moves the sheet by: the handle's
    /// zone and the header; the header's controls keep their taps.
    fn grip(self) -> f32 {
        self.handle + self.header.unwrap_or(0.0)
    }

    /// Height above the scrolling controls.
    fn height(self) -> f32 {
        self.grip() + self.selector
    }
}

/// The heights of the sheet's stops, from the top of its handle to the
/// bars below it, in points.
#[derive(Clone, Copy, Debug)]
struct SheetStops {
    collapsed: f32,
    half: f32,
    tall: f32,
}

impl SheetStops {
    /// The stops for a sheet whose top may rise `room` points above the bars
    /// on a screen `screen_height` tall. The collapsed stop shows the handle
    /// strip and the tab's selector; the half stop the sheet's `top` and
    /// [`HALF_STOP_ROWS`] slider rows, at most [`HALF_STOP_MAX_SHARE`] of the
    /// screen.
    fn new(room: f32, screen_height: f32, top: SheetTop) -> Self {
        let collapsed = (HANDLE_STRIP_HEIGHT + top.selector).min(room).max(0.0);
        let tall = (room - MIN_PHOTO_HEIGHT).max(collapsed);
        let half = (top.height() + HALF_STOP_ROWS * SLIDER_ROW_HEIGHT)
            .min(screen_height * HALF_STOP_MAX_SHARE)
            .round()
            .clamp(collapsed, tall);
        Self {
            collapsed,
            half,
            tall,
        }
    }

    fn open(self, stop: SheetStop) -> f32 {
        match stop {
            SheetStop::Half => self.half,
            SheetStop::Tall => self.tall,
        }
    }

    /// The stop nearest `height`: `None` for the collapsed one.
    fn nearest(self, height: f32) -> Option<SheetStop> {
        [
            (self.collapsed, None),
            (self.half, Some(SheetStop::Half)),
            (self.tall, Some(SheetStop::Tall)),
        ]
        .into_iter()
        .min_by(|(a, _), (b, _)| (a - height).abs().total_cmp(&(b - height).abs()))
        .and_then(|(_, stop)| stop)
    }
}

/// The canvas owns the entire safe area. Tool surfaces never participate in
/// its width/scale calculation, and gestures only start in the exposed image.
///
/// From the bottom: the tool navigation and, in Edit and Masks, their tabs
/// ([`Sidebar::show_portrait_bars`]); above them the tool sheet, which stacks
/// its handle, the tab's selector ([`ContextBar`]) and the tab's controls.
/// The sheet rests at a collapsed, a half and a tall stop. The photo shows
/// between the top bar and the sheet, with Compare at its lower left.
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
    let sheet_top = SheetTop::of(app, &context, bar);
    let stops = SheetStops::new(bars.top() - top.bottom(), canvas.height(), sheet_top);

    let height_id = egui::Id::new("portrait-tool-sheet-height");
    let target = if app.develop_ui.sidebar_open {
        stops.open(app.preferences.develop_sheet_stop)
    } else {
        stops.collapsed
    };
    let dragged = context.data(|data| data.get_temp::<f32>(height_id.with("drag")));
    let height = match dragged {
        Some(height) => context.animate_value_with_time(height_id, height, 0.0),
        None => context.animate_value_with_time(height_id, target, STOP_ANIMATION),
    };
    let sheet = Rect::from_min_max(
        egui::pos2(canvas.left(), bars.top() - height),
        bars.right_top(),
    );
    let exposed = Rect::from_min_max(
        egui::pos2(canvas.left(), top.bottom().min(sheet.top())),
        egui::pos2(canvas.right(), sheet.top()),
    );
    let list = Sidebar::portrait_mask_strip_rect(app, exposed);
    let compare = compare_rect(exposed, Sidebar::shows_mask_list(app));
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    crate::ui::preview::remember_mask_list(&context, list);
    if let Some(rect) = list {
        Sidebar::show_mask_list_on_photo(&context, app, frame, rect, MaskListOnPhoto::BottomStrip);
    }
    Sidebar::show_ai_update_on_photo(&context, app, frame, exposed);

    show_top_controls(&context, top, app, frame);
    show_sheet(
        &context,
        app,
        frame,
        SheetLayout {
            rect: sheet,
            top: sheet_top,
            bar,
            stops,
        },
        height_id,
    );
    egui::Area::new(egui::Id::new("portrait-tool-bars"))
        .order(egui::Order::Middle)
        .fixed_pos(bars.min)
        .movable(false)
        .constrain(false)
        .show(&context, |ui| {
            ui.set_min_size(bars.size());
            ui.set_max_size(bars.size());
            ui.set_clip_rect(bars);
            Sidebar::show_portrait_bars(ui, app);
        });

    app.show_preview(ui, frame, Some(photo_area(exposed, list)));
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
}

/// Where the tool sheet is and what it shows above its controls.
#[derive(Clone, Copy)]
struct SheetLayout {
    rect: Rect,
    top: SheetTop,
    bar: Option<ContextBar>,
    stops: SheetStops,
}

/// The height of the Portrait top bar. On touch layouts Export takes a 48 pt
/// row, which fills the bar.
pub(crate) fn portrait_top_bar_height(ctx: &egui::Context) -> f32 {
    moduwu_design::Metrics::of(ctx).toolbar_height + 8.0
}

/// The tool sheet: its handle, which drags it between its stops and folds or
/// unfolds it when tapped, the pinned section header or the tab's selector
/// `bar`, and the tab's controls. The handle shares its zone with the
/// section header, whose title area drags and taps like the handle. A
/// released drag settles at the stop its speed points to.
fn show_sheet(
    context: &egui::Context,
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
    layout: SheetLayout,
    height_id: egui::Id,
) {
    let SheetLayout {
        rect: sheet,
        top,
        bar,
        ..
    } = layout;
    egui::Area::new(egui::Id::new("portrait-tool-sheet"))
        .order(egui::Order::Middle)
        .fixed_pos(sheet.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            ui.set_min_size(sheet.size());
            ui.set_max_size(sheet.size());
            ui.set_clip_rect(sheet);
            let radius = moduwu_design::Metrics::of(context).card_radius;
            ui.painter().rect_filled(
                sheet,
                egui::CornerRadius {
                    nw: radius as u8,
                    ne: radius as u8,
                    sw: 0,
                    se: 0,
                },
                ui.visuals().panel_fill,
            );
            // Added before the header, whose controls then keep their taps.
            let handle = Rect::from_min_size(sheet.min, egui::vec2(sheet.width(), top.grip()));
            let response = ui
                .interact(handle, height_id, Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    if app.develop_ui.sidebar_open {
                        tr("Collapse tools")
                    } else {
                        tr("Expand tools")
                    },
                )
            });
            let handle_zone = egui::pos2(sheet.center().x, sheet.top() + top.handle * 0.5);
            ui.painter().rect_filled(
                Rect::from_center_size(handle_zone, egui::vec2(36.0, 4.0)),
                2.0,
                ui.visuals().weak_text_color(),
            );
            if let Some(header) = top.header {
                let rows =
                    egui::Rangef::new(sheet.top() + top.handle, sheet.top() + top.handle + header);
                Sidebar::offer_sheet_header(
                    context,
                    rows,
                    sheet,
                    !app.preferences.show_develop_navigation_labels,
                );
            }

            let mut content_top = handle.bottom();
            if let Some(bar) = bar {
                let rect = Rect::from_min_size(
                    egui::pos2(sheet.left(), content_top),
                    egui::vec2(sheet.width(), bar.height(context)),
                )
                .intersect(sheet);
                let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                bar_ui.set_clip_rect(rect);
                Sidebar::show_context_bar(&mut bar_ui, app, bar);
                content_top = rect.bottom();
            }
            // Shown at the collapsed stop too, with no height: the controls
            // place the floating curve and the brush's quick controls.
            let content_top = content_top.clamp(sheet.top(), sheet.bottom());
            let content = Rect::from_min_max(egui::pos2(sheet.left(), content_top), sheet.max);
            let mut content_ui = ui.new_child(on_painted_surface(content, ui.visuals().panel_fill));
            content_ui.set_clip_rect(content);
            Sidebar::show(&mut content_ui, app, ScreenLayout::Vertical, frame);
            let (_, header_tapped) = Sidebar::withdraw_sheet_header(context);
            drag_sheet(context, app, &response, header_tapped, layout, height_id);
        });
}

/// A child `Ui` in `rect` on a surface already painted in `fill`. egui takes
/// the colour its scroll areas fade into from the frames around them, which a
/// painter fill is not; without one the fade is transparent. Paints nothing.
fn on_painted_surface(rect: Rect, fill: egui::Color32) -> egui::UiBuilder {
    egui::UiBuilder::new()
        .max_rect(rect)
        .ui_stack_info(egui::UiStackInfo::default().with_frame(egui::Frame::NONE.fill(fill)))
}

/// Moves the sheet with a drag on its `handle`, and settles it when the drag
/// is released or the handle, or the pinned header's title area
/// (`header_tapped`), tapped.
fn drag_sheet(
    context: &egui::Context,
    app: &mut CalibRawApp,
    handle: &egui::Response,
    header_tapped: bool,
    layout: SheetLayout,
    height_id: egui::Id,
) {
    let SheetLayout {
        rect: sheet, stops, ..
    } = layout;
    let drag_id = height_id.with("drag");
    // Where the drag took hold, below the sheet's top, so the sheet moves
    // with the finger wherever in the handle or header it is held.
    let grab_id = height_id.with("grab");
    if handle.drag_started() {
        if let Some(pointer) = handle.interact_pointer_pos() {
            context.data_mut(|data| data.insert_temp(grab_id, pointer.y - sheet.top()));
        }
    }
    if handle.dragged() {
        if let Some(pointer) = handle.interact_pointer_pos() {
            let grab = context
                .data(|data| data.get_temp::<f32>(grab_id))
                .unwrap_or(0.0);
            let height = (sheet.bottom() - pointer.y + grab).clamp(stops.collapsed, stops.tall);
            context.data_mut(|data| data.insert_temp(drag_id, height));
        }
    }
    if handle.drag_stopped() {
        context.data_mut(|data| data.remove_temp::<f32>(grab_id));
        let released = context.data_mut(|data| data.remove_temp::<f32>(drag_id));
        if let Some(height) = released {
            let speed = context.input(|input| input.pointer.velocity().y);
            settle(app, stops.nearest(height - speed * FLING_LOOKAHEAD));
        }
    } else if handle.clicked() || header_tapped {
        let unfold = !app.develop_ui.sidebar_open;
        settle(app, unfold.then_some(app.preferences.develop_sheet_stop));
    }
}

/// Rests the sheet at `stop`, which is remembered, or folds it at `None`.
fn settle(app: &mut CalibRawApp, stop: Option<SheetStop>) {
    app.develop_ui.sidebar_open = stop.is_some();
    if let Some(stop) = stop {
        app.set_develop_sheet_stop(stop);
    }
}

/// The part of `exposed` the photo is fitted into: above the mask `strip`,
/// whose height is reserved as the sheet's is, so it covers none of the
/// photo.
fn photo_area(exposed: Rect, strip: Option<Rect>) -> Rect {
    match strip {
        Some(strip) => Rect::from_min_max(
            exposed.min,
            egui::pos2(exposed.right(), strip.top().max(exposed.top())),
        ),
        None => exposed,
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
        Sidebar::PORTRAIT_MASK_STRIP_HEIGHT + hit_height + 12.0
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
            let response = compare_button(ui, rect, app.compare.is_on(), label);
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
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
) {
    egui::Area::new(egui::Id::new("portrait-top-controls"))
        .order(egui::Order::Middle)
        .fixed_pos(top.min)
        .movable(false)
        .constrain(false)
        .show(context, |ui| {
            ui.set_min_size(top.size());
            ui.set_max_size(top.size());
            ui.set_clip_rect(top);
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                // No vertical margin: a row taller than the space left
                // grows downward and takes the later buttons off centre.
                .inner_margin(egui::Margin::symmetric(moduwu_design::SPACE_SM as i8, 0))
                .show(ui, |ui| TopBar::show_portrait(ui, app, frame));
        });
}

fn show_landscape(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let canvas = ui.available_rect_before_wrap();
    let context = ui.ctx().clone();
    let top = Rect::from_min_size(
        canvas.min,
        egui::vec2(canvas.width(), portrait_top_bar_height(ui.ctx())),
    );
    show_top_controls(&context, top, app, frame);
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
            ui.set_min_size(rail.size());
            ui.set_max_size(rail.size());
            ui.set_clip_rect(rail);
            ui.painter().rect_filled(rail, 0.0, ui.visuals().panel_fill);
            Sidebar::show_android_landscape_primary_tabs(ui, app);
        });
    let exposed = Rect::from_min_max(egui::pos2(canvas.left(), top.bottom()), tools.left_bottom());
    let list = Sidebar::portrait_mask_strip_rect(app, exposed);
    let compare = compare_rect(exposed, Sidebar::shows_mask_list(app));
    crate::ui::preview::remember_exposed_canvas(&context, exposed);
    crate::ui::preview::remember_photo_control(&context, compare);
    crate::ui::preview::remember_mask_list(&context, list);
    if let Some(rect) = list {
        Sidebar::show_mask_list_on_photo(&context, app, frame, rect, MaskListOnPhoto::BottomStrip);
    }
    Sidebar::show_ai_update_on_photo(&context, app, frame, exposed);
    if app.develop_ui.sidebar_open {
        egui::Area::new(egui::Id::new("landscape-overlay-tools"))
            .order(egui::Order::Middle)
            .fixed_pos(tools.min)
            .movable(false)
            .constrain(false)
            .show(&context, |ui| {
                ui.set_min_size(tools.size());
                ui.set_max_size(tools.size());
                ui.set_clip_rect(tools);
                ui.painter()
                    .rect_filled(tools, 0.0, ui.visuals().panel_fill.gamma_multiply(0.97));
                let surface = on_painted_surface(tools.shrink(8.0), ui.visuals().panel_fill);
                let mut content = ui.new_child(surface);
                Sidebar::show(&mut content, app, ScreenLayout::Horizontal, frame);
            });
    }
    app.show_preview(ui, frame, Some(photo_area(exposed, list)));
    if let Some(compare) = compare {
        show_compare(&context, app, compare);
    }
}
