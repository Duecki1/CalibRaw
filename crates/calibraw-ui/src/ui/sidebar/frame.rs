//! The Export panel's frame group: the switch, the shape of the border and
//! its colour. The preview shows the frame while the panel is open
//! (`ui::preview::tools::frame`).

use crate::app::{FrameAction, FrameConfig, FrameStyle, FrameView, FramedFile};
use crate::i18n::tr;
use crate::pipeline::{FrameColor, FrameShape, FrameSides};
use crate::ui::components::adjustment_slider::{fraction_percent_slider, AdjustmentSlider};
use eframe::egui::{self, Ui};

const STYLE_WIDTH: f32 = 220.0;

/// The sides' presets; their names say what they look like.
const SIDE_PRESETS: [(FrameSides, &str); 3] = [
    (FrameSides::INSTANT, "Instant"),
    (FrameSides::GALLERY, "Gallery"),
    (FrameSides::CINEMA, "Cinema"),
];

pub(super) fn frame_card(ui: &mut Ui, view: FrameView) -> Option<FrameAction> {
    let mut action = None;
    let mut enabled = view.enabled;
    ui.push_id("export-frame", |ui| {
        // A carousel's slides have no frame.
        let response = ui.add_enabled_ui(!view.carousel, |ui| {
            super::export::export_group(
                ui,
                tr("Frame"),
                None,
                Some(super::export::GroupSwitch::new(&mut enabled)),
                |ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_SM;
                        let edited = frame_controls(ui, view);
                        if edited != view.config {
                            action = Some(FrameAction::Configure(edited));
                        }
                    });
                },
            )
        });
        response
            .response
            .on_disabled_hover_text(tr("Carousel slides are exported without a frame."));
    });
    if enabled != view.enabled {
        action = Some(FrameAction::SetEnabled(enabled));
    }
    action
}

/// The style, its values, the colour and the file's size; returns the config
/// they leave.
fn frame_controls(ui: &mut Ui, view: FrameView) -> FrameConfig {
    let mut config = view.config;
    moduwu_design::form_row(ui, tr("Style"), STYLE_WIDTH, |ui, width| {
        moduwu_design::segmented_control(
            ui,
            &mut config.style,
            &[
                (FrameStyle::Even, tr("Even")),
                (FrameStyle::Sides, tr("Sides")),
                (FrameStyle::Ratio, tr("Aspect")),
            ],
            width,
        );
    });

    let width_slider = |ui: &mut Ui, label: &str, value: &mut f32, reset: f32| {
        AdjustmentSlider::new(label, value, FrameShape::WIDTH_RANGE)
            .id_salt(label)
            .suffix(" %")
            .decimals(1)
            .step(0.5)
            .reset_to(reset)
            .show(ui);
    };
    match config.style {
        FrameStyle::Even => {
            width_slider(
                ui,
                tr("Width"),
                &mut config.width,
                FrameShape::DEFAULT_WIDTH,
            );
        }
        FrameStyle::Sides => {
            moduwu_design::action_row(ui, |ui| {
                for (preset, label) in SIDE_PRESETS {
                    if moduwu_design::chip(ui, tr(label), config.sides == preset).clicked() {
                        config.sides = preset;
                    }
                }
            });
            let sides = &mut config.sides;
            let reset = FrameSides::INSTANT;
            width_slider(ui, tr("Top"), &mut sides.top, reset.top);
            width_slider(ui, tr("Bottom"), &mut sides.bottom, reset.bottom);
            width_slider(ui, tr("Left"), &mut sides.left, reset.left);
            width_slider(ui, tr("Right"), &mut sides.right, reset.right);
        }
        FrameStyle::Ratio => {
            config.ratio = super::carousel::ratio_picker(ui, "frame-ratio", config.ratio);
            width_slider(
                ui,
                tr("Width"),
                &mut config.border,
                FrameShape::DEFAULT_WIDTH,
            );
            fraction_percent_slider(
                ui,
                tr("Position"),
                "frame-position",
                &mut config.position,
                0.0..=1.0,
                FrameShape::DEFAULT_POSITION,
            );
        }
    }

    config.color = color_controls(ui, config.color);

    let status = match view.file {
        FramedFile::Unknown => None,
        FramedFile::Size(width, height) => Some(format!("{width} × {height} px")),
        FramedFile::TooLarge => Some(tr("This frame cannot be exported at this size.").to_owned()),
    };
    if let Some(status) = status {
        ui.label(
            egui::RichText::new(status)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
    config
}

/// White and Black as chips, then any colour from the picker.
fn color_controls(ui: &mut Ui, current: FrameColor) -> FrameColor {
    let mut color = current;
    moduwu_design::action_row(ui, |ui| {
        for (preset, label) in [(FrameColor::WHITE, "White"), (FrameColor::BLACK, "Black")] {
            if moduwu_design::chip(ui, tr(label), current == preset).clicked() {
                color = preset;
            }
        }
    });
    let mut rgb = color.srgb().map(|channel| f32::from(channel) / 255.0);
    if crate::ui::components::color_picker::sidebar_color_picker(
        ui,
        "frame-color",
        &mut rgb,
        tr("Color"),
        tr("Color"),
    ) {
        color = FrameColor::from_srgb(rgb.map(|channel| (channel * 255.0).round() as u8));
    }
    color
}
