use crate::app::ToneCurveTab;
use crate::i18n::tr;
use crate::pipeline::{
    ExposureParams, LocalAdjustments, ParametricCurve, PointCurve, MAX_POINT_CURVE_POINTS,
};
use crate::ui::theme::{CHANNEL_BLUE, CHANNEL_GREEN, CHANNEL_RED};
use eframe::egui::{self, Color32, Pos2, Sense, Stroke, StrokeKind, Ui};

const CURVE_HEIGHT: f32 = 210.0;
const POINT_RADIUS: f32 = 5.0;
const PICK_RADIUS: f32 = 16.0;
const MIN_POINT_X_GAP: f32 = 0.005;
/// The overlay square's largest and smallest edge; below the smallest the
/// curve stays in the panel.
const OVERLAY_MAX_EDGE: f32 = 400.0;
const OVERLAY_MIN_EDGE: f32 = 140.0;
/// Space kept between the overlay and the edges of the free preview area.
const OVERLAY_INSET: f32 = 16.0;

/// Where the curve is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Surface {
    /// In the panel, on its own background.
    Panel,
    /// Over the preview without a background, as a square of this edge.
    Overlay(f32),
}

/// The curve's placement over the preview, which the editor's toggle switches.
pub(crate) struct CurveOverlay<'a> {
    /// The curve is shown over the preview instead of in the panel.
    pub(crate) enabled: &'a mut bool,
    /// The part of the preview free for it, in screen points, as last laid
    /// out; `None` before the preview has been shown.
    pub(crate) region: Option<egui::Rect>,
}

impl CurveOverlay<'_> {
    /// The square the curve takes, centred in the free region, while the
    /// overlay is on and the region has room for it.
    fn square(&self) -> Option<egui::Rect> {
        if !*self.enabled {
            return None;
        }
        let region = self.region?.shrink(OVERLAY_INSET);
        let edge = region.width().min(region.height()).min(OVERLAY_MAX_EDGE);
        (edge >= OVERLAY_MIN_EDGE)
            .then(|| egui::Rect::from_center_size(region.center(), egui::Vec2::splat(edge)))
    }
}

/// The curve point being dragged and its offset from the pointer, so it moves
/// with the pointer instead of jumping onto it.
#[derive(Clone, Copy)]
struct GrabbedPoint {
    index: usize,
    offset: [f32; 2],
}

/// The editor of `curve`, over the faint line of the `parametric` curve
/// before it. With `touch` in the panel, a drag that begins away from
/// every point is left to the scroll area around the editor, so the panel
/// scrolls; over the preview the editor keeps it, so the photo does not pan.
fn tone_curve_editor(
    ui: &mut Ui,
    curve: &mut PointCurve,
    curve_color: Color32,
    touch: bool,
    surface: Surface,
    parametric: ParametricCurve,
) -> bool {
    curve.sanitize();
    let size = match surface {
        Surface::Panel => egui::vec2(ui.available_width().max(1.0), CURVE_HEIGHT),
        Surface::Overlay(edge) => egui::Vec2::splat(edge),
    };
    let area_sense = if touch && surface == Surface::Panel {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (rect, area) = ui.allocate_exact_size(size, area_sense);
    // Each point takes drags that begin within the radius a drag picks it
    // from. Its taps count as taps on the curve: a widget that takes drags
    // also takes the clicks on it, so the area beneath would miss them. The
    // keyboard reaches the points through the area, so they take no focus.
    let area_id = area.id;
    let focused = area.has_focus();
    let key_point = area_id.with("key-point");
    let mut selected = ui
        .data(|data| data.get_temp::<usize>(key_point))
        .unwrap_or(0)
        .min(curve.len as usize - 1);
    let mut changed = false;
    if focused {
        changed |= curve_keys(ui, curve, &mut selected);
        ui.data_mut(|data| data.insert_temp(key_point, selected));
    }
    let [input, output] = curve.points[selected].map(|value| (value * 255.0).round());
    area.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), tr("Tone curve"));
        info.current_text_value = Some(format!(
            "{} / {}: {input:.0}, {output:.0}",
            selected + 1,
            curve.len
        ));
        info
    });
    let response = (0..curve.len as usize).fold(area, |response, index| {
        let hit = egui::Rect::from_center_size(
            curve_to_screen(rect, curve.points[index]),
            egui::Vec2::splat(PICK_RADIUS * 4.0),
        )
        .intersect(rect);
        response.union(ui.interact(
            hit,
            area_id.with(("curve-point", index)),
            Sense::CLICK | Sense::DRAG,
        ))
    });
    let painter = ui.painter_at(rect);
    let overlay_painter = ui.painter().with_clip_rect(ui.clip_rect());
    let visuals = ui.visuals();
    // Over the photo the lines are light and the curves have a dark outline, so
    // all read on any image without a background hiding it.
    let (frame, grid, diagonal, parametric_color) = match surface {
        Surface::Panel => {
            painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
            (
                visuals.widgets.noninteractive.bg_stroke.color,
                visuals.faint_bg_color,
                visuals.weak_text_color(),
                visuals.weak_text_color(),
            )
        }
        Surface::Overlay(_) => (
            Color32::from_white_alpha(90),
            Color32::from_white_alpha(40),
            Color32::from_white_alpha(60),
            Color32::from_white_alpha(170),
        ),
    };
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0, frame), StrokeKind::Inside);

    // The columns are where the parametric curve's regions meet: quarters,
    // like the rows, until its splits move.
    for (step, split) in (1..4).zip(parametric.splits) {
        let x = egui::lerp(rect.left()..=rect.right(), split / 100.0);
        let y = egui::lerp(rect.bottom()..=rect.top(), step as f32 / 4.0);
        let grid = Stroke::new(1.0, grid);
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid,
        );
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid,
        );
    }

    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.top()),
        ],
        Stroke::new(1.0, diagonal),
    );

    let draw_curve = |curve: &PointCurve, stroke: Stroke| {
        let line: Vec<Pos2> = (0..=128)
            .map(|sample| {
                let x = sample as f32 / 128.0;
                curve_to_screen(rect, [x, sample_curve(curve, x)])
            })
            .collect();
        if matches!(surface, Surface::Overlay(_)) {
            overlay_painter.add(egui::Shape::line(
                line.clone(),
                Stroke::new(4.0, Color32::from_black_alpha(110)),
            ));
        }
        for segment in line.windows(2) {
            overlay_painter.line_segment([segment[0], segment[1]], stroke);
        }
    };
    if !parametric.is_identity() {
        let stroke = Stroke::new(1.5, parametric_color);
        draw_curve(&parametric.point_curve(), stroke);
    }
    draw_curve(curve, Stroke::new(2.0, curve_color));

    for point in curve.points.iter().take(curve.len as usize) {
        let center = curve_to_screen(rect, *point);
        overlay_painter.circle_filled(center, POINT_RADIUS, Color32::WHITE);
        overlay_painter.circle_stroke(center, POINT_RADIUS, Stroke::new(1.5, curve_color));
    }
    if focused {
        let focus = ui.visuals().selection.stroke;
        painter.rect_stroke(rect, 4.0, focus, StrokeKind::Inside);
        let center = curve_to_screen(rect, curve.points[selected]);
        overlay_painter.circle_stroke(center, POINT_RADIUS + 3.0, focus);
    }

    // The point is chosen where the press began and kept for the whole drag.
    // Re-picking the nearest point each frame dropped it whenever the pointer
    // outran it (e.g. while it was pinned at an edge or a neighbor) or
    // switched to a neighbor passed on the way.
    let drag_id = response.id.with("dragged-point");
    if response.drag_started() {
        let grabbed = ui
            .input(|input| input.pointer.press_origin())
            .and_then(|origin| {
                let index = nearest_point(curve, rect, origin, PICK_RADIUS * 2.0)?;
                let pointer = screen_to_curve(rect, origin);
                let point = curve.points[index];
                Some(GrabbedPoint {
                    index,
                    offset: [point[0] - pointer[0], point[1] - pointer[1]],
                })
            });
        ui.data_mut(|data| match grabbed {
            Some(grabbed) => {
                data.insert_temp(drag_id, grabbed);
            }
            None => {
                data.remove::<GrabbedPoint>(drag_id);
            }
        });
    }
    let grabbed = response
        .dragged()
        .then(|| ui.data(|data| data.get_temp::<GrabbedPoint>(drag_id)))
        .flatten()
        .filter(|grabbed| grabbed.index < curve.len as usize);
    if let (Some(pointer), Some(GrabbedPoint { index, offset })) =
        (response.interact_pointer_pos(), grabbed)
    {
        let pointer = screen_to_curve(rect, pointer);
        let mut normalized = [pointer[0] + offset[0], pointer[1] + offset[1]];
        let len = curve.len as usize;
        let min_x = if index == 0 {
            0.0
        } else {
            curve.points[index - 1][0] + MIN_POINT_X_GAP
        };
        let max_x = if index + 1 == len {
            1.0
        } else {
            curve.points[index + 1][0] - MIN_POINT_X_GAP
        };
        normalized[0] = normalized[0].clamp(min_x, max_x.max(min_x));
        normalized[1] = normalized[1].clamp(0.0, 1.0);
        if curve.points[index] != normalized {
            curve.points[index] = normalized;
            changed = true;
        }
    }
    if response.drag_stopped() {
        ui.data_mut(|data| data.remove::<GrabbedPoint>(drag_id));
    }

    // Touch adds points with a double tap, so a single tap can select one.
    if !touch && response.clicked() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let point = screen_to_curve(rect, pointer);
            changed |= insert_point(curve, point);
        }
    }

    if touch && moduwu_design::double_tapped(&response) {
        if let Some(pointer) = response.interact_pointer_pos() {
            let point = screen_to_curve(rect, pointer);
            changed |= insert_point(curve, point);
        }
    }

    if response.secondary_clicked() {
        if let Some(pointer) = response.interact_pointer_pos() {
            if let Some(index) = nearest_point(curve, rect, pointer, PICK_RADIUS) {
                changed |= remove_point(curve, index);
            }
        }
    }

    curve.sanitize();
    changed
}

/// What an arrow moves a point by: one level of 255, the scale the curve's
/// values are read in.
const KEY_STEP: f32 = 1.0 / 255.0;

/// The keys of the focused curve, whose point `selected` they act on: ← and
/// → choose the previous and next point, ↑ and ↓ move it up and down, Shift
/// with ← and → moves it sideways within its neighbours, Insert or + adds a
/// point halfway to the next on the curve, and Delete or Backspace removes it
/// unless it is an end point. Returns whether the curve changed.
fn curve_keys(ui: &Ui, curve: &mut PointCurve, selected: &mut usize) -> bool {
    use egui::{Key, Modifiers};
    let (sideways, choose, lift, insert, delete) = ui.input_mut(|input| {
        let mut count = |modifiers, key| input.count_and_consume_key(modifiers, key) as i32;
        // `consume_key` ignores an extra Shift, so Shift's moves go first.
        let sideways =
            count(Modifiers::SHIFT, Key::ArrowRight) - count(Modifiers::SHIFT, Key::ArrowLeft);
        let choose =
            count(Modifiers::NONE, Key::ArrowRight) - count(Modifiers::NONE, Key::ArrowLeft);
        let lift = count(Modifiers::NONE, Key::ArrowUp) - count(Modifiers::NONE, Key::ArrowDown);
        let insert = count(Modifiers::NONE, Key::Insert) + count(Modifiers::NONE, Key::Plus) > 0;
        let delete =
            count(Modifiers::NONE, Key::Delete) + count(Modifiers::NONE, Key::Backspace) > 0;
        (sideways, choose, lift, insert, delete)
    });
    let len = curve.len as usize;
    let before = curve.points;
    *selected = (*selected as i32 + choose).clamp(0, len as i32 - 1) as usize;
    let index = *selected;
    if sideways != 0 || lift != 0 {
        let min_x = if index == 0 {
            0.0
        } else {
            curve.points[index - 1][0] + MIN_POINT_X_GAP
        };
        let max_x = if index + 1 == len {
            1.0
        } else {
            curve.points[index + 1][0] - MIN_POINT_X_GAP
        };
        let [x, y] = curve.points[index];
        curve.points[index] = [
            (x + sideways as f32 * KEY_STEP).clamp(min_x, max_x.max(min_x)),
            (y + lift as f32 * KEY_STEP).clamp(0.0, 1.0),
        ];
    }
    let mut changed = curve.points != before;
    if insert {
        let next = (index + 1).min(len - 1);
        let previous = next - 1;
        let x = 0.5 * (curve.points[previous][0] + curve.points[next][0]);
        if insert_point(curve, [x, sample_curve(curve, x)]) {
            *selected = next;
            changed = true;
        }
    }
    if delete && remove_point(curve, index) {
        *selected = index - 1;
        changed = true;
    }
    changed
}

fn curve_to_screen(rect: egui::Rect, point: [f32; 2]) -> Pos2 {
    Pos2::new(
        egui::lerp(rect.left()..=rect.right(), point[0]),
        egui::lerp(rect.bottom()..=rect.top(), point[1]),
    )
}

fn screen_to_curve(rect: egui::Rect, point: Pos2) -> [f32; 2] {
    [
        ((point.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
        ((rect.bottom() - point.y) / rect.height()).clamp(0.0, 1.0),
    ]
}

fn nearest_point(
    curve: &PointCurve,
    rect: egui::Rect,
    pointer: Pos2,
    radius: f32,
) -> Option<usize> {
    curve
        .points
        .iter()
        .take(curve.len as usize)
        .enumerate()
        .map(|(index, point)| (index, curve_to_screen(rect, *point).distance(pointer)))
        .filter(|(_, distance)| *distance <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn insert_point(curve: &mut PointCurve, point: [f32; 2]) -> bool {
    let len = curve.len as usize;
    if len >= MAX_POINT_CURVE_POINTS
        || point[0] <= curve.points[0][0] + MIN_POINT_X_GAP
        || point[0] >= curve.points[len - 1][0] - MIN_POINT_X_GAP
    {
        return false;
    }
    if curve.points[..len]
        .iter()
        .any(|existing| (existing[0] - point[0]).abs() < 0.015)
    {
        return false;
    }

    let insert_at = curve.points[..len]
        .iter()
        .position(|existing| existing[0] > point[0])
        .unwrap_or(len - 1);
    for index in (insert_at..len).rev() {
        curve.points[index + 1] = curve.points[index];
    }
    curve.points[insert_at] = [point[0], point[1].clamp(0.0, 1.0)];
    curve.len += 1;
    true
}

fn remove_point(curve: &mut PointCurve, index: usize) -> bool {
    let len = curve.len as usize;
    if index == 0 || index + 1 == len || len <= 2 {
        return false;
    }
    for current in index..len - 1 {
        curve.points[current] = curve.points[current + 1];
    }
    curve.points[len - 1] = [1.0, 1.0];
    curve.len -= 1;
    true
}

fn sample_curve(curve: &PointCurve, input: f32) -> f32 {
    let len = curve.len.clamp(2, MAX_POINT_CURVE_POINTS as u32) as usize;
    let x = input.clamp(0.0, 1.0);
    let mut segment = len - 2;
    for index in 0..len - 1 {
        if x <= curve.points[index + 1][0] {
            segment = index;
            break;
        }
    }

    let p0 = curve.points[segment];
    let p1 = curve.points[segment + 1];
    let width = (p1[0] - p0[0]).max(1e-5);
    let t = ((x - p0[0]) / width).clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let m0 = tangent(curve, segment, len) * width;
    let m1 = tangent(curve, segment + 1, len) * width;
    let y = (2.0 * t3 - 3.0 * t2 + 1.0) * p0[1]
        + (t3 - 2.0 * t2 + t) * m0
        + (-2.0 * t3 + 3.0 * t2) * p1[1]
        + (t3 - t2) * m1;
    y.clamp(p0[1].min(p1[1]), p0[1].max(p1[1]))
}

fn tangent(curve: &PointCurve, index: usize, len: usize) -> f32 {
    if index == 0 {
        return secant(curve.points[0], curve.points[1]);
    }
    if index + 1 >= len {
        return secant(curve.points[len - 2], curve.points[len - 1]);
    }
    let previous = secant(curve.points[index - 1], curve.points[index]);
    let next = secant(curve.points[index], curve.points[index + 1]);
    if previous * next <= 0.0 {
        0.0
    } else {
        2.0 * previous * next / (previous + next)
    }
}

fn secant(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[1] - a[1]) / (b[0] - a[0]).max(1e-5)
}

pub(crate) struct ToneCurveChannels<'a> {
    pub rgb: &'a mut PointCurve,
    pub red: &'a mut PointCurve,
    pub green: &'a mut PointCurve,
    pub blue: &'a mut PointCurve,
    /// Drawn behind the curves, which apply after it. Masks have none, which
    /// is one at rest.
    parametric: ParametricCurve,
}

impl<'a> ToneCurveChannels<'a> {
    /// The photo's curves.
    pub(crate) fn of_photo(exposure: &'a mut ExposureParams) -> Self {
        Self {
            rgb: &mut exposure.tone_curve,
            red: &mut exposure.tone_curve_red,
            green: &mut exposure.tone_curve_green,
            blue: &mut exposure.tone_curve_blue,
            parametric: exposure.parametric_curve,
        }
    }

    /// A mask's curves.
    pub(crate) fn of_mask(adjustments: &'a mut LocalAdjustments) -> Self {
        Self {
            rgb: &mut adjustments.tone_curve,
            red: &mut adjustments.tone_curve_red,
            green: &mut adjustments.tone_curve_green,
            blue: &mut adjustments.tone_curve_blue,
            parametric: ParametricCurve::default(),
        }
    }

    /// The curve of the channel `tab` shows.
    pub(crate) fn channel(&mut self, tab: ToneCurveTab) -> &mut PointCurve {
        match tab {
            ToneCurveTab::Rgb => self.rgb,
            ToneCurveTab::Red => self.red,
            ToneCurveTab::Green => self.green,
            ToneCurveTab::Blue => self.blue,
        }
    }
}

pub(crate) fn tone_curve_channel_editor(
    ui: &mut Ui,
    mut curves: ToneCurveChannels<'_>,
    selected_tab: &mut ToneCurveTab,
    min_segment_width: f32,
    overlay: CurveOverlay<'_>,
) -> bool {
    let mut changed = false;
    // Touch puts the channel tabs in a rail beside the curve.
    let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
    // Touch has no hover: until the shown curve has a point of its own, the
    // panel states the gestures under the channel row, where it covers
    // neither the photo nor the curve over it.
    let shown_points = curves.channel(*selected_tab).len;
    let gesture_hint = |ui: &mut Ui| {
        if touch && shown_points <= 2 {
            ui.label(
                egui::RichText::new(tr(
                    "Double-tap to add a point. Long-press a point to remove it.",
                ))
                .small()
                .color(ui.visuals().weak_text_color()),
            );
            ui.add_space(6.0);
        }
    };

    if let Some(square) = overlay.square() {
        // Only the controls stay in the panel; the curve is over the photo.
        changed |= channel_row(
            ui,
            &mut curves,
            selected_tab,
            min_segment_width,
            overlay.enabled,
        );
        gesture_hint(ui);
        let parametric = curves.parametric;
        let (curve, color) = selected_tone_curve(curves, *selected_tab, Color32::WHITE);
        egui::Area::new(ui.id().with("tone-curve-overlay"))
            .order(egui::Order::Middle)
            .fixed_pos(square.min)
            .movable(false)
            .constrain(false)
            // A switched-off card disables its panel controls; the curve too.
            .enabled(ui.is_enabled())
            .show(ui.ctx(), |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                let surface = Surface::Overlay(square.width());
                changed |= tone_curve_editor(ui, curve, color, touch, surface, parametric);
            });
    } else {
        changed |= channel_row(
            ui,
            &mut curves,
            selected_tab,
            min_segment_width,
            overlay.enabled,
        );
        gesture_hint(ui);
        let parametric = curves.parametric;
        let (curve, color) =
            selected_tone_curve(curves, *selected_tab, ui.visuals().strong_text_color());
        changed |= tone_curve_editor(ui, curve, color, touch, Surface::Panel, parametric);
        // A curve in the panel shows whole at the Portrait sheet's automatic
        // height.
        crate::ui::sheet_reveal::reveal_whole(ui, ui.min_rect().bottom());
    }

    changed
}

/// The channel as one segmented choice, then the reset and placement
/// buttons, and a small gap before the curve.
fn channel_row(
    ui: &mut Ui,
    curves: &mut ToneCurveChannels<'_>,
    selected_tab: &mut ToneCurveTab,
    min_segment_width: f32,
    overlay: &mut bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - 2.0 * (channel_button_edge(ui) + spacing))
            .max(min_segment_width * 4.0);
        let options = [
            (ToneCurveTab::Rgb, tr("RGB")),
            (ToneCurveTab::Red, tr("Red")),
            (ToneCurveTab::Green, tr("Green")),
            (ToneCurveTab::Blue, tr("Blue")),
        ];
        moduwu_design::segmented_control(ui, selected_tab, &options, width)
            .on_hover_text(tone_curve_description(*selected_tab));
        changed |= reset_button(ui, curves, *selected_tab);
        overlay_toggle(ui, overlay);
    });
    ui.add_space(6.0);
    changed
}

/// Edge of the reset and placement buttons beside the channel choice.
fn channel_button_edge(ui: &Ui) -> f32 {
    moduwu_design::reset_button_edge(moduwu_design::Metrics::of(ui.ctx()))
}

fn reset_button(
    ui: &mut Ui,
    curves: &mut ToneCurveChannels<'_>,
    selected_tab: ToneCurveTab,
) -> bool {
    let clicked = moduwu_design::reset_button(ui, tr("Reset the selected tone curve")).clicked();
    if clicked {
        curves.channel(selected_tab).reset();
    }
    clicked
}

/// The Copy and Paste rows of the Tone Curve card's ⋯ menu, which act on
/// the channel shown. Copy puts `shown`, that channel's curve, in `copied`,
/// the session's copied curve: it outlives the photo and the mask, so a curve
/// moves between channels, between the photo's and a mask's curves, and to
/// other photos. The menu is a popup on desktop layouts and a sheet on touch
/// ones ([`moduwu_design::dropdown_menu`]). Returns whether Paste was chosen,
/// which the card applies with [`paste_tone_curve`] once its body is drawn,
/// as the header is drawn before the body that holds the curves.
pub(crate) fn tone_curve_clipboard_items(
    ui: &mut Ui,
    shown: PointCurve,
    copied: &mut Option<PointCurve>,
) -> bool {
    let copy = moduwu_design::MenuItem::new(tr("Copy curve")).icon(moduwu_design::Icon::Copy);
    if ui.add(copy).clicked() {
        *copied = Some(shown);
        ui.close();
    }
    let paste = moduwu_design::MenuItem::new(tr("Paste curve")).icon(moduwu_design::Icon::Paste);
    let pasted = ui
        .add_enabled(copied.is_some(), paste)
        .on_disabled_hover_text(tr("Copy a curve first"))
        .clicked();
    if pasted {
        ui.close();
    }
    pasted
}

/// Puts `copied` on the curve of channel `tab`. Returns whether it changed.
pub(crate) fn paste_tone_curve(
    mut curves: ToneCurveChannels<'_>,
    tab: ToneCurveTab,
    mut copied: PointCurve,
) -> bool {
    copied.sanitize();
    let curve = curves.channel(tab);
    let changed = *curve != copied;
    *curve = copied;
    changed
}

/// Switches the curve between the panel and the preview.
fn overlay_toggle(ui: &mut Ui, overlay: &mut bool) {
    let icon = if *overlay {
        moduwu_design::Icon::Dock
    } else {
        moduwu_design::Icon::PopOut
    };
    if moduwu_design::ghost_icon_toggle_button(
        ui,
        icon,
        *overlay,
        egui::Vec2::splat(channel_button_edge(ui)),
        tr("Curve over the photo"),
    )
    .clicked()
    {
        *overlay = !*overlay;
    }
}

fn selected_tone_curve(
    curves: ToneCurveChannels<'_>,
    selected_tab: ToneCurveTab,
    rgb_color: Color32,
) -> (&mut PointCurve, Color32) {
    match selected_tab {
        ToneCurveTab::Rgb => (curves.rgb, rgb_color),
        ToneCurveTab::Red => (curves.red, CHANNEL_RED),
        ToneCurveTab::Green => (curves.green, CHANNEL_GREEN),
        ToneCurveTab::Blue => (curves.blue, CHANNEL_BLUE),
    }
}

fn tone_curve_description(tab: ToneCurveTab) -> &'static str {
    match tab {
        ToneCurveTab::Rgb => tr("Composite luminance curve"),
        ToneCurveTab::Red => tr("Red channel curve"),
        ToneCurveTab::Green => tr("Green channel curve"),
        ToneCurveTab::Blue => tr("Blue channel curve"),
    }
}
