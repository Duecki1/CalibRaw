use super::{egui, float_param_slider, Ui};
use crate::app::CalibRawApp;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::effect_params::FloatParamSpec;
use crate::pipeline::{GeometryTransform, LensGeometryMap};
use crate::ui::preview::SourceProjection;
use std::sync::Arc;

/// Keep the detail sliders full-width even in narrow portrait cards.
pub(super) fn effect_details(ui: &mut Ui, label: &str, body: impl FnOnce(&mut Ui) -> bool) -> bool {
    effect_details_with_help(ui, label, None, body)
}

/// [`effect_details`] with `help` as its heading's tooltip, for sections
/// whose sliders need explaining: dragged controls take no tooltip.
pub(super) fn effect_details_with_help(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    body: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    ui.add_space(moduwu_design::SPACE_XS);
    let section = egui::CollapsingHeader::new(label)
        .default_open(false)
        .show_unindented(ui, body);
    if let Some(help) = help {
        section.header_response.on_hover_text(help);
    }
    section.body_returned.unwrap_or(false)
}

/// A random-pattern seed: a Shuffle button and the exact number, so a look
/// can be reproduced. Neighbouring seeds give unrelated patterns, so a slider
/// position would mean nothing.
pub(super) fn pattern_seed(ui: &mut Ui, value: &mut f32, spec: FloatParamSpec) -> bool {
    let mut changed = false;
    moduwu_design::property_row(ui, tr(spec.label), |ui| {
        changed |= ui
            .add(
                moduwu_design::NumberField::new(value, spec.range())
                    .speed(spec.step)
                    .decimals(spec.decimals),
            )
            .changed();
        let shuffle = moduwu_design::secondary_button(
            ui,
            format!("{}  {}", egui_phosphor::bold::SHUFFLE, tr("Shuffle")),
        );
        if shuffle
            .on_hover_text(
                spec.tooltip
                    .map(tr)
                    .unwrap_or(tr("Choose a different random pattern.")),
            )
            .clicked()
        {
            *value = shuffled_pattern(*value, spec, shuffle_entropy());
            changed = true;
        }
    });
    changed
}

fn shuffle_entropy() -> u64 {
    use std::hash::BuildHasher;
    // Each RandomState is seeded randomly; hashing the time adds variation.
    std::collections::hash_map::RandomState::new().hash_one(std::time::SystemTime::now())
}

/// A whole-number seed in the spec's range chosen from `entropy`, never the
/// current one, so every Shuffle visibly changes the pattern.
fn shuffled_pattern(current: f32, spec: FloatParamSpec, entropy: u64) -> f32 {
    let count = ((spec.max - spec.min).round().max(0.0) as u64) + 1;
    let first = entropy % count;
    let candidate = |index: u64| spec.min + index as f32;
    if count > 1 && candidate(first) == current.round() {
        candidate((first + 1) % count)
    } else {
        candidate(first)
    }
}

/// Which frame an effect's 0–100% position is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PositionSpace {
    /// The full, uncropped source image.
    Source,
    /// The developed output, after crop and rotation.
    Output,
}

/// The developed image as the preview shows it (crop, rotation, lens
/// correction). Position pads take its shape and place their marker where the
/// effect lands in the preview.
#[derive(Clone)]
pub(crate) struct EffectFrame {
    pub(super) geometry: GeometryTransform,
    lens: Option<Arc<LensGeometryMap>>,
    source_width: u32,
    source_height: u32,
    photo: Option<egui::TextureId>,
}

impl EffectFrame {
    pub(crate) fn of(app: &CalibRawApp) -> Self {
        let raw = app.develop.loaded_raw.as_ref();
        Self {
            geometry: app.develop.geometry,
            lens: raw.and_then(|raw| raw.lens_geometry.clone()),
            source_width: raw.map_or(3000, |raw| raw.width),
            source_height: raw.map_or(2000, |raw| raw.height),
            photo: app.preview_base_pipeline().map(|preview| preview.texture()),
        }
    }

    pub(super) fn output_aspect(&self) -> f32 {
        let (width, height) = self
            .geometry
            .crop_pixel_dimensions(self.source_width, self.source_height);
        width as f32 / height.max(1) as f32
    }

    fn projection(&self, canvas: egui::Rect) -> SourceProjection<'_> {
        SourceProjection::new(
            canvas,
            self.geometry,
            self.lens.as_deref(),
            self.source_width,
            self.source_height,
        )
    }

    /// Where `position` (percent of `space`) appears on a pad drawn in `canvas`.
    fn position_on_pad(
        &self,
        space: PositionSpace,
        canvas: egui::Rect,
        position: [f32; 2],
    ) -> egui::Pos2 {
        let uv = [position[0] / 100.0, position[1] / 100.0];
        match space {
            PositionSpace::Output => egui::pos2(
                egui::lerp(canvas.x_range(), uv[0]),
                egui::lerp(canvas.y_range(), uv[1]),
            ),
            PositionSpace::Source => self.projection(canvas).to_screen(uv),
        }
    }

    /// The position (percent of `space`) under `point` on a pad drawn in `canvas`.
    fn pad_to_position(
        &self,
        space: PositionSpace,
        canvas: egui::Rect,
        point: egui::Pos2,
    ) -> [f32; 2] {
        let uv = match space {
            PositionSpace::Output => [
                (point.x - canvas.left()) / canvas.width().max(1.0),
                (point.y - canvas.top()) / canvas.height().max(1.0),
            ],
            PositionSpace::Source => self.projection(canvas).to_source(point),
        };
        [uv[0] * 100.0, uv[1] * 100.0]
    }
}

pub(super) fn effect_position(
    ui: &mut Ui,
    label: &str,
    position: &mut [f32; 2],
    specs: [FloatParamSpec; 2],
    frame: &EffectFrame,
    space: PositionSpace,
) -> bool {
    ui.push_id(label, |ui| {
        let heading = ui.label(label);
        let mut changed = position_pad(ui, label, position, specs, frame, space);
        let coordinates = tr_fmt(
            "{label}: {x}%, {y}%\nDrag to position. Arrow keys move 1%; Shift moves 10%.\nDouble-click to reset. Use Precise position to enter coordinates.",
            &[("label", &label), ("x", &format!("{:.1}", position[0])), ("y", &format!("{:.1}", position[1]))],
        );
        let space_help = match space {
            PositionSpace::Source => {
                tr("Percent of the full, uncropped image: left/top is 0, right/bottom is 100.")
            }
            PositionSpace::Output => {
                tr("Percent of the cropped image: left/top is 0, right/bottom is 100.")
            }
        };
        heading.on_hover_text(format!("{coordinates}\n\n{space_help}"));
        changed |= effect_details(ui, tr("Precise position"), |ui| {
            float_param_slider(ui, &mut position[0], specs[0])
                | float_param_slider(ui, &mut position[1], specs[1])
        });
        changed
    })
    .inner
}

/// The largest rectangle of `aspect` (width / height) centered in `area`.
pub(super) fn fit_aspect(area: egui::Rect, aspect: f32) -> egui::Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    };
    let size = if area.width() > area.height() * aspect {
        egui::vec2(area.height() * aspect, area.height())
    } else {
        egui::vec2(area.width(), area.width() / aspect)
    };
    egui::Rect::from_center_size(area.center(), size)
}

/// The pad shows the developed image at its aspect ratio, with a bounded
/// height so tall photos still leave room for the other controls. Precise controls retain the full parameter
/// ranges, including off-image origins, without clamping them just because
/// the pad is drawn.
fn position_pad(
    ui: &mut Ui,
    label: &str,
    position: &mut [f32; 2],
    specs: [FloatParamSpec; 2],
    frame: &EffectFrame,
    space: PositionSpace,
) -> bool {
    let width = ui.available_width().max(1.0);
    let aspect = frame.output_aspect();
    let height = (width / aspect).clamp(88.0, 140.0);
    let (id, rect) = ui.allocate_space(egui::vec2(width, height));
    let canvas = fit_aspect(rect, aspect);
    let mut response = ui.interact(canvas, id, egui::Sense::click_and_drag());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), label));
    let clamp_to_specs = |value: [f32; 2]| {
        [
            value[0].clamp(specs[0].min, specs[0].max),
            value[1].clamp(specs[1].min, specs[1].max),
        ]
    };
    let before = *position;
    if moduwu_design::double_tapped(&response) {
        *position = [specs[0].default, specs[1].default];
    } else if response.clicked() || response.dragged() {
        response.request_focus();
        if response.dragged() {
            moduwu_design::lock_slider_scroll(ui.ctx(), response.id);
        }
        if let Some(pointer) = response.interact_pointer_pos() {
            *position = clamp_to_specs(frame.pad_to_position(space, canvas, canvas.clamp(pointer)));
        }
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if response.has_focus() && ui.is_enabled() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let (step, offset) = ui.input_mut(|input| {
            let step = if input.modifiers.shift { 0.1 } else { 0.01 };
            let modifiers = input.modifiers;
            let mut axis = |negative, positive| {
                let positive = input.consume_key(modifiers, positive);
                let negative = input.consume_key(modifiers, negative);
                f32::from(i8::from(positive) - i8::from(negative))
            };
            (
                step,
                egui::vec2(
                    axis(egui::Key::ArrowLeft, egui::Key::ArrowRight),
                    axis(egui::Key::ArrowUp, egui::Key::ArrowDown),
                ),
            )
        });
        // Arrows move the marker across the pad as drawn, whichever way the
        // crop rotates the underlying image.
        if offset != egui::Vec2::ZERO {
            let marker = frame.position_on_pad(space, canvas, *position);
            let moved = marker + offset * canvas.size() * step;
            // Snap away float noise so stepping lands on whole percents.
            let snapped = frame
                .pad_to_position(space, canvas, moved)
                .map(|value| (value * 100.0).round() / 100.0);
            *position = clamp_to_specs(snapped);
        }
    }
    let changed = *position != before;
    if changed {
        response.mark_changed();
    }
    let visuals = ui.visuals();
    let painter = ui.painter_at(canvas);
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    painter.rect_filled(canvas, radius, visuals.faint_bg_color);
    if let Some(photo) = frame.photo {
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        painter.add(
            egui::epaint::RectShape::filled(canvas, radius, egui::Color32::from_gray(162))
                .with_texture(photo, uv),
        );
    }
    let outline = if response.has_focus() {
        egui::Stroke::new(1.5, moduwu_design::selection_outline(visuals))
    } else {
        ui.style().interact(&response).bg_stroke
    };
    painter.rect_stroke(canvas, radius, outline, egui::StrokeKind::Inside);
    let grid_stroke = egui::Stroke::new(
        1.0,
        if frame.photo.is_some() {
            egui::Color32::from_white_alpha(90)
        } else {
            moduwu_design::divider_color(visuals)
        },
    );
    for fraction in [1.0 / 3.0, 2.0 / 3.0] {
        let x = egui::lerp(canvas.x_range(), fraction);
        let y = egui::lerp(canvas.y_range(), fraction);
        painter.line_segment(
            [egui::pos2(x, canvas.top()), egui::pos2(x, canvas.bottom())],
            grid_stroke,
        );
        painter.line_segment(
            [egui::pos2(canvas.left(), y), egui::pos2(canvas.right(), y)],
            grid_stroke,
        );
    }
    let marker = frame.position_on_pad(space, canvas, *position);
    let marker_inside = canvas.expand(0.5).contains(marker);
    let marker = if marker_inside {
        marker
    } else {
        canvas
            .shrink(8.0_f32.min(canvas.width() * 0.25))
            .clamp(marker)
    };
    painter.circle_filled(marker, 7.0, egui::Color32::from_black_alpha(184));
    painter.circle_stroke(marker, 6.0, egui::Stroke::new(1.5, egui::Color32::WHITE));
    painter.line_segment(
        [marker - egui::vec2(3.0, 0.0), marker + egui::vec2(3.0, 0.0)],
        egui::Stroke::new(1.0, egui::Color32::WHITE),
    );
    painter.line_segment(
        [marker - egui::vec2(0.0, 3.0), marker + egui::vec2(0.0, 3.0)],
        egui::Stroke::new(1.0, egui::Color32::WHITE),
    );
    if !marker_inside {
        painter.text(
            canvas.center(),
            egui::Align2::CENTER_CENTER,
            tr("Position outside frame"),
            egui::TextStyle::Small.resolve(ui.style()),
            ui.visuals().text_color(),
        );
    }
    changed
}
