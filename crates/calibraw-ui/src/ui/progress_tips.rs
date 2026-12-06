//! Tips shown below the progress of a task in its dialog, or in the desktop
//! task indicator's dropdown: something to read while waiting. The app picks
//! which tip shows (`app/progress_tips.rs`); this module holds the tips and
//! draws one.
//!
//! Each tip names a feature by the label the app gives it. Where the wording
//! depends on the device (tap or click, where Replay sits), a tip carries one
//! text per device and [`TipDevice`] picks it.

use eframe::egui::{self, Ui};
use egui_phosphor::bold;

use crate::i18n::tr;

/// One tip: a heading, a sentence or two (English text, the i18n key) and
/// the Phosphor glyph beside the heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProgressTip {
    heading: &'static str,
    text: TipText,
    icon: &'static str,
}

/// A tip's sentence, as the device it shows on needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipText {
    Any(&'static str),
    /// Tapped on touch layouts, clicked elsewhere.
    Input {
        touch: &'static str,
        pointer: &'static str,
    },
    /// Where storage is a media library (Android), or folders.
    Storage {
        media_library: &'static str,
        folders: &'static str,
    },
}

/// What the wording of a tip depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TipDevice {
    /// The layout is for fingers (`Metrics::touch_layout`).
    pub(crate) touch: bool,
    /// Photos live in folders rather than a media library
    /// (`PlatformCaps::has_folders`).
    pub(crate) folders: bool,
}

/// A tip as it shows on one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProgressTipView {
    pub(crate) tip: &'static ProgressTip,
    pub(crate) device: TipDevice,
}

impl ProgressTip {
    /// The sentence's English text, the i18n key, for `device`.
    fn text(&self, device: TipDevice) -> &'static str {
        match self.text {
            TipText::Any(text) => text,
            TipText::Input { touch, pointer } => {
                if device.touch {
                    touch
                } else {
                    pointer
                }
            }
            TipText::Storage {
                media_library,
                folders,
            } => {
                if device.folders {
                    folders
                } else {
                    media_library
                }
            }
        }
    }
}

const DID_YOU_KNOW: &str = "Did you know?";

const fn did_you_know(text: TipText) -> ProgressTip {
    ProgressTip {
        heading: DID_YOU_KNOW,
        text,
        icon: bold::LIGHTBULB,
    }
}

/// Every tip, in the order they take turns.
pub(crate) const PROGRESS_TIPS: [ProgressTip; 23] = [
    ProgressTip {
        heading: "Enjoying CalibRaw?",
        text: TipText::Any("Share it with your friends. CalibRaw is free and open source."),
        icon: bold::HEART,
    },
    did_you_know(TipText::Any(
        "Turn on Carousel in Export to split a photo into 2 to 6 slides for a swipeable post, one file per slide.",
    )),
    did_you_know(TipText::Any(
        "Select two or more photos in the Library to merge them into an HDR, a focus stack or a panorama.",
    )),
    did_you_know(TipText::Any(
        "Glow in Effects makes highlights bloom, or gives bright edges the red halo of film with its Halation style.",
    )),
    did_you_know(TipText::Storage {
        media_library:
            "Replay, beside Export, turns your edit into a short video of how it came together.",
        folders: "Create Edit Replay, in the Export panel's ⋯ menu, turns your edit into a short video of how it came together.",
    }),
    did_you_know(TipText::Any(
        "Add an effect inside a mask to apply it only there, such as Glow on the sky.",
    )),
    did_you_know(TipText::Any(
        "Copy the edits of one photo in the Library and paste them onto others.",
    )),
    did_you_know(TipText::Any(
        "Light Rays in Effects add shafts of light that trees and window frames cut into rays.",
    )),
    did_you_know(TipText::Input {
        touch: "Save your edit as a preset to give other photos the same look in one tap.",
        pointer: "Save your edit as a preset to give other photos the same look in one click.",
    }),
    did_you_know(TipText::Any(
        "In Carousel, drag the frame on the photo to choose which part becomes the slides.",
    )),
    did_you_know(TipText::Any(
        "Masks can select the subject, the sky or people for you with on-device AI.",
    )),
    did_you_know(TipText::Any(
        "On a Subject mask, choose Refine to paint in missing parts of the subject or subtract what doesn't belong.",
    )),
    did_you_know(TipText::Any(
        "Choose Compare with this photo in a filmstrip photo's menu to see your edit beside another photo at the same zoom, and match a look.",
    )),
    did_you_know(TipText::Any(
        "Press J to mark blown highlights in red and crushed shadows in blue.",
    )),
    did_you_know(TipText::Any(
        "Alt/Option-drag a point of a Freeform mask to pull out handles and curve its edge.",
    )),
    did_you_know(TipText::Any(
        "Edit in…, in the Export panel, renders your edit and opens it in another editor. Add editors in Settings.",
    )),
    did_you_know(TipText::Any(
        "Name your exports in Settings with placeholders such as {OriginalName}, {ISO}, {ShutterSpeed}, {FocalLength} and {EditedDate}.",
    )),
    did_you_know(TipText::Any(
        "Refine is not only a brush: switch its tool to Object, Path, Radial or Linear to fix a Subject mask's edge with a shape.",
    )),
    did_you_know(TipText::Any(
        "Lens Blur in Effects blurs by distance like a fast lens, with scene depth generated automatically.",
    )),
    did_you_know(TipText::Input {
        touch: "Double-tap a slider to reset it.",
        pointer: "Double-click a slider to reset it.",
    }),
    did_you_know(TipText::Any(
        "Fog in Effects uses scene depth, so the haze thickens with distance.",
    )),
    did_you_know(TipText::Input {
        touch: "Tap Compare to see the photo without your edits.",
        pointer: "Click Compare to see the photo without your edits.",
    }),
    did_you_know(TipText::Any(
        "CalibRaw converts film negatives: choose Film negative in a photo's menu.",
    )),
];

/// Glyph size beside the heading, in points.
const ICON_SIZE: f32 = 16.0;

/// Draws the tip: its glyph and heading, then its text. The text takes the
/// height of the longest tip at this width, so a dialog keeps its size while
/// the tips take turns.
pub(crate) fn show(ui: &mut Ui, view: ProgressTipView) {
    let ProgressTipView { tip, device } = view;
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
        .map(|tip| text_galley(ui, tip.text(device)).size().y)
        .fold(0.0, f32::max);
    let galley = text_galley(ui, tip.text(device));
    ui.allocate_ui_with_layout(
        egui::vec2(width, reserved),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_height(reserved);
            ui.add(egui::Label::new(galley).selectable(false));
        },
    );
}
