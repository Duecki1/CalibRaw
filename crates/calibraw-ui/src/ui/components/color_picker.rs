use crate::i18n::tr;
use eframe::egui::{
    self, Color32, FontId, Mesh, Pos2, Response, Sense, Shape, Stroke, StrokeKind, Ui,
};

const PICKER_HEIGHT: f32 = 112.0;
const HUE_STRIP_WIDTH: f32 = 22.0;
const PICKER_GAP: f32 = 8.0;
const PLANE_SEGMENTS_X: usize = 24;
const PLANE_SEGMENTS_Y: usize = 12;
const HUE_SEGMENTS: usize = 36;
const SWATCH_WIDTH: f32 = 108.0;

#[derive(Clone, Copy)]
struct PickerState {
    expanded: bool,
    hue: f32,
}

/// A compact, reusable RGB color picker designed to live directly in sidebar
/// cards. The swatch toggles an inline saturation/value plane and hue strip;
/// no popup or modal is created.
pub(crate) fn sidebar_color_picker(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    color: &mut [f32; 3],
    label: &str,
    tooltip: &str,
) -> bool {
    let picker_id = ui.make_persistent_id(id_salt);
    let (color_hue, mut saturation, mut value) = rgb_to_hsv(*color);
    let mut state = ui
        .data(|data| data.get_temp::<PickerState>(picker_id))
        .unwrap_or(PickerState {
            expanded: false,
            hue: color_hue,
        });

    // Hue is undefined for grayscale colors. Preserve the last meaningful hue
    // so increasing saturation from gray produces a predictable color.
    if saturation > 1e-5 {
        state.hue = color_hue;
    }

    let swatch = moduwu_design::property_row(ui, label, |ui| {
        color_swatch_button(ui, display_color(*color), state.expanded)
    });
    let hex = color_hex(display_color(*color));
    swatch.inner.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label);
        info.current_text_value = Some(hex.clone());
        info
    });
    swatch.response.on_hover_text(tooltip);
    if swatch.inner.clicked() {
        state.expanded = !state.expanded;
    }

    let mut changed = false;
    if state.expanded {
        ui.push_id(picker_id.with("inline-picker"), |ui| {
            let frame = egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .inner_margin(egui::Margin::same(moduwu_design::SPACE_SM as i8))
                .corner_radius(6.0)
                .stroke(Stroke::new(
                    1.0,
                    ui.visuals().widgets.noninteractive.bg_stroke.color,
                ));

            frame.show(ui, |ui| {
                let width = ui.available_width().max(1.0);
                let strip_width = HUE_STRIP_WIDTH.min((width * 0.12).max(1.0));
                let gap = PICKER_GAP.min(width * 0.06);
                let plane_width = (width - strip_width - gap).max(1.0);

                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, PICKER_HEIGHT), Sense::hover());
                let plane =
                    egui::Rect::from_min_size(rect.min, egui::vec2(plane_width, rect.height()));
                let hue_strip = egui::Rect::from_min_max(
                    egui::pos2(rect.right() - strip_width, rect.top()),
                    rect.max,
                );

                let plane_response = ui.interact(
                    plane,
                    ui.id().with("saturation-value"),
                    Sense::click_and_drag(),
                );
                if pointer_is_operating(&plane_response) {
                    if let Some(pointer) = plane_response.interact_pointer_pos() {
                        let next_saturation =
                            ((pointer.x - plane.left()) / plane.width()).clamp(0.0, 1.0);
                        let next_value =
                            (1.0 - (pointer.y - plane.top()) / plane.height()).clamp(0.0, 1.0);
                        if (saturation - next_saturation).abs() > f32::EPSILON
                            || (value - next_value).abs() > f32::EPSILON
                        {
                            saturation = next_saturation;
                            value = next_value;
                            changed = true;
                        }
                    }
                }

                let hue_response =
                    ui.interact(hue_strip, ui.id().with("hue"), Sense::click_and_drag());
                if pointer_is_operating(&hue_response) {
                    if let Some(pointer) = hue_response.interact_pointer_pos() {
                        let next_hue =
                            ((pointer.y - hue_strip.top()) / hue_strip.height()).clamp(0.0, 1.0);
                        if (state.hue - next_hue).abs() > f32::EPSILON {
                            state.hue = next_hue;
                            changed = true;
                        }
                    }
                }

                let (saturation_steps, value_steps) = plane_keys(ui, &plane_response);
                if saturation_steps != 0 || value_steps != 0 {
                    saturation = (saturation + saturation_steps as f32 * KEY_STEP).clamp(0.0, 1.0);
                    value = (value + value_steps as f32 * KEY_STEP).clamp(0.0, 1.0);
                    changed = true;
                }
                plane_response.widget_info(|| {
                    let label = format!("{} / {}", tr("Saturation"), tr("Brightness"));
                    let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Other, true, label);
                    info.current_text_value =
                        Some(format!("{:.0}%, {:.0}%", saturation * 100.0, value * 100.0));
                    info
                });
                if let Some(next_hue) = hue_keys(ui, &hue_response, state.hue) {
                    if (state.hue - next_hue).abs() > f32::EPSILON {
                        state.hue = next_hue;
                        changed = true;
                    }
                }

                paint_saturation_value_plane(ui, plane, state.hue, saturation, value);
                paint_hue_strip(ui, hue_strip, state.hue);
                for (focused, rect) in [
                    (plane_response.has_focus(), plane),
                    (hue_response.has_focus(), hue_strip),
                ] {
                    if focused {
                        ui.painter().rect_stroke(
                            rect.expand(2.0),
                            4.0,
                            ui.visuals().selection.stroke,
                            StrokeKind::Outside,
                        );
                    }
                }
            });
        });
    }

    if changed {
        *color = hsv_to_rgb(state.hue, saturation, value);
    }
    ui.data_mut(|data| data.insert_temp(picker_id, state));
    changed
}

/// What an arrow changes in the plane or on the hue strip: a hundredth of
/// saturation or brightness, or of the hue's turn (3.6°).
const KEY_STEP: f32 = 0.01;

/// Keeps `keys`' arrows from moving the focus away from the focused
/// `response`, as a focus lock filter does only from the frame after it is
/// set.
fn keep_arrows(ui: &Ui, response: &Response, horizontal: bool) {
    use egui::Key;
    let keys: &[Key] = if horizontal {
        &[
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ]
    } else {
        &[Key::ArrowUp, Key::ArrowDown]
    };
    let arrow = ui.input(|input| keys.iter().any(|key| input.key_pressed(*key)));
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            response.id,
            egui::EventFilter {
                horizontal_arrows: horizontal,
                vertical_arrows: true,
                ..Default::default()
            },
        );
        if arrow {
            memory.move_focus(egui::FocusDirection::None);
        }
    });
}

/// The steps of saturation (← and →) and brightness (↓ and ↑) pressed on the
/// focused saturation and brightness plane.
fn plane_keys(ui: &mut Ui, response: &Response) -> (i32, i32) {
    use egui::{Key, Modifiers};
    if !response.has_focus() {
        return (0, 0);
    }
    keep_arrows(ui, response, true);
    ui.input_mut(|input| {
        let mut count = |key| input.count_and_consume_key(Modifiers::NONE, key) as i32;
        (
            count(Key::ArrowRight) - count(Key::ArrowLeft),
            count(Key::ArrowUp) - count(Key::ArrowDown),
        )
    })
}

/// The hue strip as a slider of degrees for assistive technologies, and the
/// hue (0..=1) its keys and actions set. ↓ and ↑ move the marker as they
/// point: the strip runs from 0 at its top to a whole turn at its bottom.
fn hue_keys(ui: &mut Ui, response: &Response, hue: f32) -> Option<f32> {
    use egui::accesskit::{Action, ActionData};
    use egui::{Key, Modifiers};
    let mut steps = 0_i32;
    if response.has_focus() {
        keep_arrows(ui, response, false);
        steps += ui.input_mut(|input| {
            let mut count = |key| input.count_and_consume_key(Modifiers::NONE, key) as i32;
            count(Key::ArrowDown) - count(Key::ArrowUp)
        });
    }
    let id = response.id;
    let set_degrees = ui.input(|input| {
        steps += input.num_accesskit_action_requests(id, Action::Increment) as i32;
        steps -= input.num_accesskit_action_requests(id, Action::Decrement) as i32;
        input
            .accesskit_action_requests(id, Action::SetValue)
            .filter_map(|request| match request.data {
                Some(ActionData::NumericValue(degrees)) => Some(degrees as f32),
                _ => None,
            })
            .last()
    });
    let degrees = f64::from(hue * 360.0);
    response.widget_info(|| egui::WidgetInfo::slider(true, degrees, tr("Hue")));
    ui.ctx().accesskit_node_builder(id, |builder| {
        builder.set_min_numeric_value(0.0);
        builder.set_max_numeric_value(360.0);
        builder.set_numeric_value_step(f64::from(KEY_STEP * 360.0));
        builder.add_action(Action::SetValue);
        builder.add_action(Action::Increment);
        builder.add_action(Action::Decrement);
    });
    if let Some(degrees) = set_degrees {
        return Some((degrees / 360.0).clamp(0.0, 1.0));
    }
    (steps != 0).then(|| (hue + steps as f32 * KEY_STEP).clamp(0.0, 1.0))
}

fn color_swatch_button(ui: &mut Ui, color: Color32, expanded: bool) -> Response {
    let desired_size = egui::vec2(
        SWATCH_WIDTH,
        moduwu_design::Metrics::of(ui.ctx()).control_height,
    );
    let (rect, response) = ui.allocate_exact_size(desired_size, Sense::click());
    let interaction = moduwu_design::interaction_visuals(ui, &response, expanded);
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 5.0, interaction.weak_fill);
    painter.rect_stroke(rect, 5.0, interaction.stroke, StrokeKind::Inside);

    let circle_center = egui::pos2(rect.left() + 15.0, rect.center().y);
    painter.circle_filled(circle_center, 7.0, color);
    painter.circle_stroke(
        circle_center,
        7.0,
        Stroke::new(1.0, Color32::from_white_alpha(110)),
    );

    painter.text(
        egui::pos2(rect.left() + 29.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        color_hex(color),
        FontId::monospace(11.0),
        interaction.foreground,
    );
    painter.text(
        egui::pos2(rect.right() - 10.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        if expanded {
            egui_phosphor::bold::CARET_UP
        } else {
            egui_phosphor::bold::CARET_DOWN
        },
        FontId::proportional(12.0),
        interaction.foreground,
    );
    response
}

fn paint_saturation_value_plane(ui: &Ui, rect: egui::Rect, hue: f32, saturation: f32, value: f32) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    painter.add(Shape::mesh(saturation_value_mesh(rect, hue)));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        StrokeKind::Inside,
    );

    let marker = egui::pos2(
        egui::lerp(rect.left()..=rect.right(), saturation),
        egui::lerp(rect.bottom()..=rect.top(), value),
    );
    painter.circle_stroke(marker, 6.0, Stroke::new(3.0, Color32::BLACK));
    painter.circle_stroke(marker, 6.0, Stroke::new(1.5, Color32::WHITE));
}

fn paint_hue_strip(ui: &Ui, rect: egui::Rect, hue: f32) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    painter.add(Shape::mesh(hue_mesh(rect)));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        StrokeKind::Inside,
    );

    let y = egui::lerp(rect.top()..=rect.bottom(), hue);
    let marker = [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)];
    painter.line_segment(marker, Stroke::new(4.0, Color32::BLACK));
    painter.line_segment(marker, Stroke::new(2.0, Color32::WHITE));
}

fn pointer_is_operating(response: &Response) -> bool {
    response.clicked() || response.dragged() || response.is_pointer_button_down_on()
}

fn saturation_value_mesh(rect: egui::Rect, hue: f32) -> Mesh {
    let mut mesh = Mesh::default();
    for row in 0..=PLANE_SEGMENTS_Y {
        let y = row as f32 / PLANE_SEGMENTS_Y as f32;
        let value = 1.0 - y;
        for column in 0..=PLANE_SEGMENTS_X {
            let saturation = column as f32 / PLANE_SEGMENTS_X as f32;
            mesh.colored_vertex(
                Pos2::new(
                    egui::lerp(rect.left()..=rect.right(), saturation),
                    egui::lerp(rect.top()..=rect.bottom(), y),
                ),
                hsv_display_color(hue, saturation, value),
            );
        }
    }

    let stride = PLANE_SEGMENTS_X + 1;
    for row in 0..PLANE_SEGMENTS_Y {
        for column in 0..PLANE_SEGMENTS_X {
            let a = (row * stride + column) as u32;
            let b = a + 1;
            let c = a + stride as u32;
            let d = c + 1;
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

fn hue_mesh(rect: egui::Rect) -> Mesh {
    let mut mesh = Mesh::default();
    for segment in 0..=HUE_SEGMENTS {
        let hue = segment as f32 / HUE_SEGMENTS as f32;
        let y = egui::lerp(rect.top()..=rect.bottom(), hue);
        let color = hsv_display_color(hue, 1.0, 1.0);
        mesh.colored_vertex(Pos2::new(rect.left(), y), color);
        mesh.colored_vertex(Pos2::new(rect.right(), y), color);
        if segment < HUE_SEGMENTS {
            let index = (segment * 2) as u32;
            mesh.indices.extend_from_slice(&[
                index,
                index + 1,
                index + 2,
                index + 1,
                index + 3,
                index + 2,
            ]);
        }
    }
    mesh
}

// Mask-effect colors are stored as sRGB-encoded 0..1 values. Keep the
// picker in that same domain: egui::ecolor::hsv_from_rgb/rgb_from_hsv operate
// on linear RGB, which would apply an unintended extra transfer function when
// the shader later converts the picker color from sRGB to working Rec.2020.
fn rgb_to_hsv(rgb: [f32; 3]) -> (f32, f32, f32) {
    let r = rgb[0].clamp(0.0, 1.0);
    let g = rgb[1].clamp(0.0, 1.0);
    let b = rgb[2].clamp(0.0, 1.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == r {
        ((g - b) / delta / 6.0).rem_euclid(1.0)
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    let saturation = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue, saturation, max)
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> [f32; 3] {
    let hue = hue.rem_euclid(1.0) * 6.0;
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let chroma = value * saturation;
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match hue.floor() as i32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = value - chroma;
    [r1 + m, g1 + m, b1 + m]
}

fn hsv_display_color(hue: f32, saturation: f32, value: f32) -> Color32 {
    display_color(hsv_to_rgb(hue, saturation, value))
}

fn display_color(rgb: [f32; 3]) -> Color32 {
    fn channel(value: f32) -> u8 {
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    }
    Color32::from_rgb(channel(rgb[0]), channel(rgb[1]), channel(rgb[2]))
}

fn color_hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}
