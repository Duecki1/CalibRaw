use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{PointColor, PointColorRange, PointColors, MAX_POINT_COLORS};
use crate::ui::components::adjustment_slider::{AdjustmentSlider, SliderGradient};
use crate::ui::components::color_picker::sidebar_color_picker;
use crate::ui::components::feathered_range::{
    self, FeatheredRange, RangeEdit, RangeHandle, RangePoints,
};
use eframe::egui::{self, Color32, Mesh, Rect, Sense, Shape, Stroke, StrokeKind, Ui};
use egui_phosphor::bold;
use moduwu_design::MenuItem;

#[derive(Clone, Debug, Default)]
pub(crate) struct PointColorUiState {
    pub(crate) selected: usize,
    pub(crate) picker_active: bool,
    pub(crate) visualize_range: bool,
}

pub(crate) fn point_color(
    ui: &mut Ui,
    colors: &mut PointColors,
    state: &mut PointColorUiState,
) -> bool {
    let before = *colors;
    state.selected = state.selected.min(colors.len().saturating_sub(1));
    if colors.len() == MAX_POINT_COLORS {
        state.picker_active = false;
    }
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        state.picker_active = false;
    }
    let mut reset = false;
    let mut delete = false;
    moduwu_design::toolbar_row(ui, |ui| {
        ui.add_enabled_ui(colors.len() < MAX_POINT_COLORS, |ui| {
            if moduwu_design::ghost_icon_toggle_button(
                ui,
                bold::EYEDROPPER,
                state.picker_active,
                moduwu_design::toolbar_icon_size(),
                tr("Sample a color from the image"),
            )
            .clicked()
            {
                state.picker_active = !state.picker_active;
            }
        });
        ui.weak(tr_fmt(
            "{count} / {max_point_colors} colors",
            &[
                ("count", &colors.len()),
                ("max_point_colors", &MAX_POINT_COLORS),
            ],
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            delete = ui
                .add_enabled_ui(!colors.is_empty(), |ui| {
                    moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::Trash,
                        moduwu_design::toolbar_icon_size(),
                        tr("Delete selected color"),
                    )
                })
                .inner
                .clicked();
            reset = ui
                .add_enabled_ui(!colors.is_empty(), |ui| {
                    moduwu_design::reset_button(ui, tr("Reset this color's adjustments and ranges"))
                })
                .inner
                .clicked();
        });
    });
    let width = ui.available_width().max(0.0);
    let gap = 4.0_f32.min(width / 16.0);
    let cell_width = ((width - gap * 7.0) / 8.0).max(0.0);
    let mut delete_all = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for index in 0..MAX_POINT_COLORS {
            // Only the colours and the cell after them, which samples
            // another, answer clicks and take the focus.
            let sense = if index <= colors.len() {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(cell_width, 30.0), sense);
            let selected = index == state.selected && index < colors.len();
            let visual = moduwu_design::interaction_visuals(ui, &response, selected);
            ui.painter().rect_filled(rect, 4.0, visual.weak_fill);
            ui.painter()
                .rect_stroke(rect, 4.0, visual.stroke, StrokeKind::Inside);
            if let Some(color) = colors.get(index) {
                let radius = (cell_width * 0.27).min(9.0);
                ui.painter()
                    .circle_filled(rect.center(), radius, rgb_color(color.sample_rgb()));
                ui.painter().circle_stroke(
                    rect.center(),
                    radius,
                    Stroke::new(1.0, Color32::from_white_alpha(100)),
                );
                response.widget_info(|| {
                    let label = format!("{} {}", tr("Color"), index + 1);
                    egui::WidgetInfo::selected(
                        egui::WidgetType::RadioButton,
                        ui.is_enabled(),
                        selected,
                        label,
                    )
                });
                if response.clicked() {
                    state.selected = index;
                }
                // As the menu's Delete color.
                if response.has_focus()
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                            || input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                    })
                {
                    state.selected = index;
                    delete = true;
                }
                moduwu_design::context_menu(&response, |ui| {
                    let reset_item =
                        MenuItem::new(tr("Reset color")).icon(moduwu_design::Icon::Reset);
                    if ui.add(reset_item).clicked() {
                        state.selected = index;
                        reset = true;
                        ui.close();
                    }
                    let delete_item = MenuItem::new(tr("Delete color"))
                        .icon(moduwu_design::Icon::Trash)
                        .destructive();
                    if ui.add(delete_item).clicked() {
                        state.selected = index;
                        delete = true;
                        ui.close();
                    }
                    let delete_all_item = MenuItem::new(tr("Delete all colors"))
                        .icon(moduwu_design::Icon::Trash)
                        .destructive();
                    if ui.add(delete_all_item).clicked() {
                        delete_all = true;
                        ui.close();
                    }
                });
            } else if index == colors.len() {
                // Exactly in the middle of the cell.
                moduwu_design::Glyph::from(moduwu_design::Icon::Plus).paint_in(
                    ui.painter(),
                    rect,
                    12.0,
                    ui.visuals().weak_text_color(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        tr("Sample another color"),
                    )
                });
                if response.on_hover_text(tr("Sample another color")).clicked() {
                    state.picker_active = true;
                }
            }
        }
    });
    if delete_all {
        colors.clear();
    } else if delete {
        colors.remove(state.selected);
    }
    state.selected = state.selected.min(colors.len().saturating_sub(1));
    if reset {
        if let Some(point) = colors.get_mut(state.selected) {
            let sample = point.sample_hsl;
            *point = PointColor::default();
            point.sample_hsl = sample;
        }
    }
    ui.add_space(moduwu_design::SPACE_XS);
    let Some(point) = colors.get_mut(state.selected) else {
        state.visualize_range = false;
        if !state.picker_active {
            ui.weak(tr("Use the eyedropper to select a color in your photo."));
        }
        return before != *colors;
    };
    ui.push_id(("point-color-controls", state.selected), |ui| {
        let mut target_rgb = point.sample_rgb();
        if sidebar_color_picker(
            ui,
            "target-color",
            &mut target_rgb,
            tr("Target color"),
            tr("Choose which color in the photo is affected"),
        ) {
            set_target_color(point, target_rgb);
        }
        let accent = rgb_color(point.sample_rgb());
        let hue = point.sample_hsl[0] * 360.0;
        AdjustmentSlider::new(tr("Hue Shift"), &mut point.hue_shift, -100.0..=100.0)
            .decimals(0)
            .step(1.0)
            .accent(accent)
            .gradient(SliderGradient::HueDegrees { start: hue - 180.0, end: hue + 180.0 })
            .show(ui);
        AdjustmentSlider::new(tr("Saturation Shift"), &mut point.saturation_shift, -100.0..=100.0)
            .decimals(0)
            .step(1.0)
            .accent(accent)
            .gradient(SliderGradient::Saturation(accent))
            .show(ui);
        AdjustmentSlider::new(tr("Luminance Shift"), &mut point.luminance_shift, -100.0..=100.0)
            .decimals(0)
            .step(1.0)
            .accent(accent)
            .gradient(SliderGradient::Luminance(accent))
            .show(ui);
        adjusted_color_readout(ui, point);
        AdjustmentSlider::new(tr("Range"), &mut point.range, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(50.0)
            .show(ui);
        let mut feather = point_color_feather(point);
        if AdjustmentSlider::new(tr("Feather"), &mut feather, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(50.0)
            .show(ui) {
            set_point_color_feather(point, feather);
        }
        moduwu_design::disclosure(ui, tr("Refine range"), tr("Refine range"), false, |ui| {
            let sample = point.sample_hsl;
            range_editor(ui, tr("Hue range"), &mut point.hue_range, sample, 0);
            range_editor(ui, tr("Saturation range"), &mut point.saturation_range, sample, 1);
            range_editor(ui, tr("Luminance range"), &mut point.luminance_range, sample, 2);
        });
        if moduwu_design::toggle_with_help(ui, &mut state.visualize_range, tr("Visualize range"), tr("Show the selected range with the same blue translucent overlay used for masks. Feathered pixels use a softer overlay. This preview is never exported."))
            .changed()
        {
        }
    });
    before != *colors
}

fn adjusted_hsl(point: &PointColor, hue: f32, saturation: f32, luminance: f32) -> [f32; 3] {
    [
        (point.sample_hsl[0] + hue / 200.0).rem_euclid(1.0),
        (point.sample_hsl[1] * (1.0 + saturation / 100.0).max(0.0)).clamp(0.0, 1.0),
        (point.sample_hsl[2] + luminance / 100.0).clamp(0.0, 1.0),
    ]
}

fn hsl_color(hsl: [f32; 3]) -> Color32 {
    let point = PointColor {
        sample_hsl: hsl,
        ..PointColor::default()
    };
    rgb_color(point.sample_rgb())
}

fn set_target_color(point: &mut PointColor, rgb: [f32; 3]) {
    point.sample_hsl = PointColor::from_srgb(rgb).sample_hsl;
}

fn adjusted_color_readout(ui: &mut Ui, point: &PointColor) {
    let color = hsl_color(adjusted_hsl(
        point,
        point.hue_shift,
        point.saturation_shift,
        point.luminance_shift,
    ));
    moduwu_design::property_row(ui, tr("Adjusted color"), |ui| {
        ui.label(
            egui::RichText::new(format!(
                "#{:02X}{:02X}{:02X}",
                color.r(),
                color.g(),
                color.b()
            ))
            .monospace(),
        );
        let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
        ui.painter().rect_filled(rect, 4.0, color);
        ui.painter().rect_stroke(
            rect,
            4.0,
            ui.visuals().widgets.noninteractive.bg_stroke,
            StrokeKind::Inside,
        );
    });
}

fn gradient(
    painter: &egui::Painter,
    rect: Rect,
    columns: usize,
    rows: usize,
    color: impl Fn(f32, f32) -> Color32,
) {
    let mut mesh = Mesh::default();
    for y in 0..=rows {
        for x in 0..=columns {
            let u = x as f32 / columns as f32;
            let v = y as f32 / rows as f32;
            mesh.colored_vertex(
                egui::pos2(egui::lerp(rect.x_range(), u), egui::lerp(rect.y_range(), v)),
                color(u, v),
            );
        }
    }
    for y in 0..rows {
        for x in 0..columns {
            let a = (y * (columns + 1) + x) as u32;
            let b = a + columns as u32 + 1;
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn range_feather(range: PointColorRange) -> f32 {
    let core_width = range.inner_max - range.inner_min;
    if !core_width.is_finite() || core_width <= f32::EPSILON {
        return 0.0;
    }
    let feather_width =
        (range.inner_min - range.min).max(0.0) + (range.max - range.inner_max).max(0.0);
    (feather_width / (2.0 * core_width)).clamp(0.0, 1.0)
}

fn point_color_feather(point: &PointColor) -> f32 {
    let feather = range_feather(point.hue_range)
        + range_feather(point.saturation_range)
        + range_feather(point.luminance_range);
    feather / 3.0 * 100.0
}

fn set_range_feather(range: &mut PointColorRange, feather: f32, limit: f32) {
    let amount = (feather / 100.0).clamp(0.0, 1.0);
    let core_width = (range.inner_max - range.inner_min).max(0.0);
    let feather_width = core_width * amount;
    range.min = (range.inner_min - feather_width).clamp(-limit, range.inner_min);
    range.max = (range.inner_max + feather_width).clamp(range.inner_max, limit);
}

fn set_point_color_feather(point: &mut PointColor, feather: f32) {
    set_range_feather(&mut point.hue_range, feather, 0.5);
    set_range_feather(&mut point.saturation_range, feather, 1.0);
    set_range_feather(&mut point.luminance_range, feather, 1.0);
}

/// A Point Color channel range on the shared feathered-range track. The
/// track spans `-limit..=limit` around the sampled value. Solid handles sit
/// where full strength starts (`inner_min`, `inner_max`) and move that edge;
/// hollow ones sit where the fade begins (`min`, `max`) and move only it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RangeTrack {
    range: PointColorRange,
    limit: f32,
    default: PointColorRange,
}

impl RangeTrack {
    fn to_track(self, value: f32) -> f32 {
        (value / self.limit + 1.0) * 0.5
    }

    fn offset_at(self, t: f32) -> f32 {
        feathered_range::round_to((t * 2.0 - 1.0) * self.limit, 4)
    }
}

impl FeatheredRange for RangeTrack {
    fn points(&self) -> RangePoints {
        RangePoints {
            fade_in: self.to_track(self.range.min),
            full_from: self.to_track(self.range.inner_min),
            full_to: self.to_track(self.range.inner_max),
            fade_out: self.to_track(self.range.max),
        }
    }

    fn set_points(&mut self, edit: RangeEdit) {
        let mut range = self.range;
        let offset_at = |t| self.offset_at(t);
        if let Some(edit) = edit.start {
            let fade = range.inner_min - range.min;
            let (inner_min, min) = edit.resolve(range.inner_min, offset_at);
            range.inner_min = inner_min;
            range.min = min.unwrap_or(inner_min - fade);
        }
        if let Some(edit) = edit.end {
            let fade = range.max - range.inner_max;
            let (inner_max, max) = edit.resolve(range.inner_max, offset_at);
            range.inner_max = inner_max;
            range.max = max.unwrap_or(inner_max + fade);
        }
        self.range = valid_range(range, self.limit, edit.end.is_some());
    }

    fn handle_text(&self, handle: RangeHandle) -> String {
        let (name, value) = match handle {
            RangeHandle::StartFeather => (tr("Fade in"), self.range.min),
            RangeHandle::Start => (tr("Full from"), self.range.inner_min),
            RangeHandle::End => (tr("Full to"), self.range.inner_max),
            RangeHandle::EndFeather => (tr("Fade out"), self.range.max),
        };
        format!("{name} {:.1}", value * 100.0)
    }

    fn weight(&self, t: f32) -> f32 {
        self.range.weight((t * 2.0 - 1.0) * self.limit)
    }

    fn reset(&mut self) {
        self.range = self.default;
    }
}

/// `range` as sidecar validation requires it: every value within
/// `-limit..=limit` and `min <= inner_min <= inner_max <= max`, exactly.
/// `PointColorRange::new` checks neither, and rounding a moved edge to the
/// stored precision, or carrying a fade from an unrounded edge of older
/// settings, can leave a value a hair outside. The edge this step changed
/// yields (`end_changed`: the inner max), so an untouched edge stays exact.
fn valid_range(range: PointColorRange, limit: f32, end_changed: bool) -> PointColorRange {
    let [min, mut inner_min, mut inner_max, max] =
        [range.min, range.inner_min, range.inner_max, range.max].map(|v| v.clamp(-limit, limit));
    if inner_min > inner_max {
        if end_changed {
            inner_max = inner_min;
        } else {
            inner_min = inner_max;
        }
    }
    PointColorRange::new(min.min(inner_min), inner_min, inner_max, max.max(inner_max))
}

fn range_editor(
    ui: &mut Ui,
    label: &str,
    range: &mut PointColorRange,
    sample: [f32; 3],
    axis: usize,
) {
    ui.push_id(label, |ui| {
        // The handles' help, on the static label so it cannot cover them.
        ui.label(label).on_hover_text(tr(
            "Solid handles move where the selection reaches full strength; hollow handles move where it starts to fade.",
        ));
        let limit = if axis == 0 { 0.5 } else { 1.0 };
        let defaults = PointColor::default();
        let default = [
            defaults.hue_range,
            defaults.saturation_range,
            defaults.luminance_range,
        ][axis];
        let mut track = RangeTrack {
            range: *range,
            limit,
            default,
        };
        let outline = ui.visuals().widgets.noninteractive.bg_stroke;
        feathered_range::feathered_range_track(ui, &mut track, label, move |painter, bar| {
            gradient(painter, bar, 80, 1, |x, _| {
                let offset = (x * 2.0 - 1.0) * limit;
                let mut hsl = sample;
                hsl[axis] = if axis == 0 {
                    (sample[axis] + offset).rem_euclid(1.0)
                } else {
                    (sample[axis] + offset).clamp(0.0, 1.0)
                };
                hsl_color(hsl)
            });
            painter.rect_stroke(bar, 2.0, outline, StrokeKind::Inside);
        });
        *range = track.range;
    });
}

fn rgb_color(rgb: [f32; 3]) -> Color32 {
    Color32::from_rgb(
        (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}
