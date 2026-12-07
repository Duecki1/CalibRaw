//! The Export panel's carousel card: the switch, the slide count and shape, and the stencil's
//! size. The stencil is dragged into place on the preview (`ui::preview::tools::carousel`).

use crate::app::{CarouselAction, CarouselView};
use crate::i18n::tr;
use crate::pipeline::{Carousel, OutputRatio};
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use eframe::egui::{self, Ui};

/// The values of [`Carousel::SLIDES`].
const SLIDE_COUNTS: [(u8, &str); 5] = [(2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6")];
const SLIDE_COUNT_WIDTH: f32 = 220.0;
/// Ratios are numbers and stay as they are.
const PRESET_RATIOS: [(OutputRatio, &str); 3] = [
    (OutputRatio::FourFive, "4:5"),
    (OutputRatio::ThreeFour, "3:4"),
    (OutputRatio::Square, "1:1"),
];

pub(super) fn carousel_card(ui: &mut Ui, view: CarouselView) -> Option<CarouselAction> {
    let mut action = None;
    let mut enabled = view.enabled;
    super::export::export_group(
        ui,
        tr("Carousel"),
        Some(tr("Drag the frame on the photo to place it.")),
        Some(super::export::GroupSwitch::new(&mut enabled)),
        |ui| {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_SM;

                let mut slides = view.carousel.slides();
                moduwu_design::form_row(ui, tr("Slides"), SLIDE_COUNT_WIDTH, |ui, width| {
                    moduwu_design::segmented_control(ui, &mut slides, &SLIDE_COUNTS, width);
                });
                let ratio = ratio_picker(ui, "carousel-custom-ratio", view.carousel.ratio());
                let mut size = view.carousel.size();
                // A slider's id comes from its label, which the watermark's size slider shares.
                ui.push_id("carousel-size", |ui| {
                    AdjustmentSlider::new(tr("Size"), &mut size, Carousel::SIZE_RANGE)
                        .id_salt("Size (%)")
                        .suffix(" %")
                        .decimals(0)
                        .step(1.0)
                        .reset_to(Carousel::LARGEST_SIZE)
                        .show(ui);
                });
                let edited = view
                    .carousel
                    .with_slides(slides)
                    .with_ratio(ratio)
                    .with_size(size);
                if edited != view.carousel {
                    action = Some(CarouselAction::Configure(edited));
                }

                let status = match view.layout {
                    Some(layout) => {
                        let (width, height) = layout.slide_size();
                        format!("{} × {width} × {height} px", layout.slides())
                    }
                    None => tr("These slides cannot be exported at this size.").to_owned(),
                };
                ui.label(
                    egui::RichText::new(status)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            });
        },
    );
    if enabled != view.enabled {
        action = Some(CarouselAction::SetEnabled(enabled));
    }
    action
}

/// Ratio chips and the terms of a custom ratio, whose fields' ids start with
/// `id_prefix`. The frame's Aspect style shares it.
pub(super) fn ratio_picker(ui: &mut Ui, id_prefix: &str, current: OutputRatio) -> OutputRatio {
    let mut ratio = current;
    let custom = matches!(current, OutputRatio::Custom { .. });
    moduwu_design::action_row(ui, |ui| {
        for (preset, label) in PRESET_RATIOS {
            if moduwu_design::chip(ui, label, current == preset).clicked() {
                ratio = preset;
            }
        }
        if moduwu_design::chip(ui, tr("Custom"), custom).clicked() && !custom {
            let (width, height) = current.terms();
            ratio = OutputRatio::Custom { width, height };
        }
    });
    if let OutputRatio::Custom {
        mut width,
        mut height,
    } = ratio
    {
        let terms = 1..=OutputRatio::MAX_TERM;
        ui.horizontal(|ui| {
            ui.add(
                moduwu_design::NumberField::new(&mut width, terms.clone())
                    .commit_on_finish(true)
                    .id_salt(format!("{id_prefix}-width")),
            );
            ui.label("×");
            ui.add(
                moduwu_design::NumberField::new(&mut height, terms)
                    .commit_on_finish(true)
                    .id_salt(format!("{id_prefix}-height")),
            );
        });
        ratio = OutputRatio::Custom { width, height };
    }
    ratio
}
