//! Tips shown below the progress of a long task in its blocking dialog,
//! where the platform keeps the app in the foreground while exports and
//! merges run (Android): something to read while waiting. The app decides
//! which tip shows (`app/background_tasks.rs`); this module holds the tips
//! and draws one.
//!
//! The text is written for touch screens, the only ones that show the dialog.
//! Each tip names a feature by the label the app gives it.

use eframe::egui::{self, Ui};
use egui_phosphor::bold;

use crate::i18n::tr;

/// One tip: a heading, a sentence or two (English text, the i18n key) and
/// the Phosphor glyph beside the heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProgressTip {
    heading: &'static str,
    text: &'static str,
    icon: &'static str,
}

const DID_YOU_KNOW: &str = "Did you know?";

const fn did_you_know(text: &'static str) -> ProgressTip {
    ProgressTip {
        heading: DID_YOU_KNOW,
        text,
        icon: bold::LIGHTBULB,
    }
}

/// Every tip, in the order they take turns.
pub(crate) const PROGRESS_TIPS: [ProgressTip; 16] = [
    ProgressTip {
        heading: "Enjoying CalibRaw?",
        text: "Share it with your friends. CalibRaw is free and open source.",
        icon: bold::HEART,
    },
    did_you_know(
        "Turn on Carousel in Export to split a photo into 2 to 6 slides for a swipeable post, one file per slide.",
    ),
    did_you_know(
        "Select two or more photos in the Library to merge them into an HDR, a focus stack or a panorama.",
    ),
    did_you_know(
        "Glow in Effects makes highlights bloom, or gives bright edges the red halo of film with its Halation style.",
    ),
    did_you_know("Replay, beside Export, turns your edit into a short video of how it came together."),
    did_you_know("Add an effect inside a mask to apply it only there, such as Glow on the sky."),
    did_you_know("Copy the edits of one photo in the Library and paste them onto others."),
    did_you_know(
        "Light Rays in Effects add shafts of light that trees and window frames cut into rays.",
    ),
    did_you_know("Save your edit as a preset to give other photos the same look in one tap."),
    did_you_know("In Carousel, drag the frame on the photo to choose which part becomes the slides."),
    did_you_know("Masks can select the subject, the sky or people for you with on-device AI."),
    did_you_know(
        "Lens Blur in Effects blurs by distance like a fast lens, with scene depth generated automatically.",
    ),
    did_you_know("Double-tap a slider to reset it."),
    did_you_know("Fog in Effects uses scene depth, so the haze thickens with distance."),
    did_you_know("Tap Compare to see the photo without your edits."),
    did_you_know("CalibRaw converts film negatives: choose Film negative in a photo's menu."),
];

/// Glyph size beside the heading, in points.
const ICON_SIZE: f32 = 16.0;

/// Draws `tip`: its glyph and heading, then its text. The text takes the
/// height of the longest tip at this width, so the dialog keeps its size
/// while the tips take turns.
pub(crate) fn show(ui: &mut Ui, tip: &ProgressTip) {
    let weak = ui.visuals().weak_text_color();
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ICON_SIZE), egui::Sense::hover());
        moduwu_design::Glyph::from(tip.icon).paint(ui.painter(), rect.center(), ICON_SIZE, weak);
        ui.label(egui::RichText::new(tr(tip.heading)).strong());
    });
    ui.add_space(moduwu_design::SPACE_XXS);
    let width = ui.available_width();
    // Weak text: the tip reads after the progress, never before it.
    let text_galley = |ui: &Ui, text: &'static str| {
        egui::WidgetText::from(egui::RichText::new(tr(text)).color(weak)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Body,
        )
    };
    let reserved = PROGRESS_TIPS
        .iter()
        .map(|tip| text_galley(ui, tip.text).size().y)
        .fold(0.0, f32::max);
    let galley = text_galley(ui, tip.text);
    ui.allocate_ui_with_layout(
        egui::vec2(width, reserved),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_height(reserved);
            ui.add(egui::Label::new(galley).selectable(false));
        },
    );
}
