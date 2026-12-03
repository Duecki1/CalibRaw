//! What each step of the edit history changed, named after the panel card or
//! tool whose settings differ from the step before it, as the History panel
//! lists them.
use super::EditSnapshot;
use crate::app::{DevelopCard, SidebarTab};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{AdjustmentGroup, CardSwitch};
use std::sync::Arc;

/// A card or tool a history step can change. The order is the order a step
/// that changed several lists them in: tools first, then the cards in their
/// default order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum EditPart {
    Crop,
    Masks,
    Retouch,
    CameraProfile,
    Light,
    ToneCurve,
    Lut,
    CameraMatch,
    Color,
    ColorGrading,
    Detail,
    Effects,
    ColorMixer,
    Calibration,
    FilmNegative,
    LensCorrections,
    /// RAW decoding settings no card owns (black point, demosaic,
    /// highlight reconstruction).
    Processing,
}

impl EditPart {
    const ALL: [Self; 17] = [
        Self::Crop,
        Self::Masks,
        Self::Retouch,
        Self::CameraProfile,
        Self::Light,
        Self::ToneCurve,
        Self::Lut,
        Self::CameraMatch,
        Self::Color,
        Self::ColorGrading,
        Self::Detail,
        Self::Effects,
        Self::ColorMixer,
        Self::Calibration,
        Self::FilmNegative,
        Self::LensCorrections,
        Self::Processing,
    ];

    const fn of_group(group: AdjustmentGroup) -> Self {
        match group {
            AdjustmentGroup::Light => Self::Light,
            AdjustmentGroup::ToneCurve => Self::ToneCurve,
            AdjustmentGroup::Color => Self::Color,
            AdjustmentGroup::ColorGrading => Self::ColorGrading,
            AdjustmentGroup::Detail => Self::Detail,
            AdjustmentGroup::Effects => Self::Effects,
            AdjustmentGroup::ColorMixer => Self::ColorMixer,
            AdjustmentGroup::Calibration => Self::Calibration,
        }
    }

    /// The tool's name, or the title of the card, as the rail and panel
    /// show them.
    fn label(self) -> &'static str {
        let card = match self {
            Self::Crop => return SidebarTab::Crop.title(),
            Self::Masks => return SidebarTab::Masks.title(),
            Self::Retouch => return SidebarTab::Inpainting.title(),
            Self::FilmNegative => return tr(crate::app::FILM_NEGATIVE_CARD_TITLE),
            Self::CameraMatch => return tr(crate::app::CAMERA_MATCH_CARD_TITLE),
            // The Edit panel, which most of these settings live beside.
            Self::Processing => return SidebarTab::Adjustments.title(),
            Self::CameraProfile => DevelopCard::CameraProfile,
            Self::Light => DevelopCard::Light,
            Self::ToneCurve => DevelopCard::ToneCurve,
            Self::Lut => DevelopCard::Lut,
            Self::Color => DevelopCard::Color,
            Self::ColorGrading => DevelopCard::ColorGrading,
            Self::Detail => DevelopCard::Detail,
            Self::Effects => DevelopCard::Effects,
            Self::ColorMixer => DevelopCard::ColorMixer,
            Self::Calibration => DevelopCard::Calibration,
            Self::LensCorrections => DevelopCard::LensCorrections,
        };
        card.label()
    }

    /// The icon of the rail tool the change was made with.
    const fn tool(self) -> SidebarTab {
        match self {
            Self::Crop => SidebarTab::Crop,
            Self::Masks => SidebarTab::Masks,
            Self::Retouch => SidebarTab::Inpainting,
            _ => SidebarTab::Adjustments,
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u8
    }
}

/// What one state of the edit history changed from the state before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditStep {
    /// The edit as the photo opened: the oldest state of its history.
    Opened,
    /// A change to the cards and tools in the set ([`EditPart`] bits); an
    /// empty set when none could be told apart.
    Changed(u32),
}

impl EditStep {
    /// The step that leads from `previous` to `next`. `next` shares
    /// `previous`'s mask stack and Retouch edits where they did not change
    /// (`EditSnapshot::capture_successor`).
    pub(super) fn between(previous: &EditSnapshot, next: &EditSnapshot) -> Self {
        let mut parts = 0;
        let mut add = |part: EditPart, changed: bool| {
            if changed {
                parts |= part.bit();
            }
        };
        let (before, after) = (&previous.exposure, &next.exposure);
        add(EditPart::Crop, previous.geometry != next.geometry);
        add(EditPart::Masks, !Arc::ptr_eq(&previous.masks, &next.masks));
        add(
            EditPart::Retouch,
            !Arc::ptr_eq(&previous.remove, &next.remove),
        );
        let mut grouped = *before;
        for group in AdjustmentGroup::ALL {
            let mut probe = *before;
            probe.copy_group_from(after, group);
            grouped.copy_group_from(after, group);
            let switch = CardSwitch::of_group(group);
            add(
                EditPart::of_group(group),
                probe != *before || before.card_on(switch) != after.card_on(switch),
            );
        }
        add(
            EditPart::CameraProfile,
            before.profile_tone_curve != after.profile_tone_curve
                || before.sigmoid != after.sigmoid,
        );
        add(
            EditPart::FilmNegative,
            before.film != after.film
                || before.card_on(CardSwitch::FilmNegative)
                    != after.card_on(CardSwitch::FilmNegative),
        );
        add(
            EditPart::Lut,
            previous.look_lut != next.look_lut
                || before.card_on(CardSwitch::Lut) != after.card_on(CardSwitch::Lut),
        );
        add(
            EditPart::CameraMatch,
            previous.camera_match != next.camera_match
                || before.card_on(CardSwitch::CameraMatch)
                    != after.card_on(CardSwitch::CameraMatch),
        );
        add(
            EditPart::LensCorrections,
            before.chromatic_aberration != after.chromatic_aberration || previous.lens != next.lens,
        );
        // What is left once the cards' settings, the switches and the
        // settings named above are taken across.
        grouped.cards_off = after.cards_off;
        grouped.profile_tone_curve = after.profile_tone_curve;
        grouped.sigmoid = after.sigmoid;
        grouped.film = after.film;
        grouped.chromatic_aberration = after.chromatic_aberration;
        add(EditPart::Processing, grouped != *after);
        Self::Changed(parts)
    }

    fn parts(self) -> impl Iterator<Item = EditPart> {
        let parts = match self {
            Self::Opened => 0,
            Self::Changed(parts) => parts,
        };
        EditPart::ALL
            .into_iter()
            .filter(move |part| parts & part.bit() != 0)
    }

    /// The step's name: "Opened", the card or tool it changed, or the first
    /// of several and how many more.
    pub(crate) fn label(self) -> String {
        if self == Self::Opened {
            return tr("Opened").to_owned();
        }
        let mut parts = self.parts();
        let Some(first) = parts.next() else {
            return SidebarTab::Adjustments.title().to_owned();
        };
        match parts.count() {
            0 => first.label().to_owned(),
            more => tr_fmt(
                "{first} and {count} more",
                &[("first", &first.label()), ("count", &more)],
            ),
        }
    }

    /// The icon of the rail tool the step was made with; a photo for
    /// [`Self::Opened`].
    pub(crate) fn glyph(self) -> &'static str {
        if self == Self::Opened {
            return egui_phosphor::bold::IMAGE;
        }
        self.parts()
            .next()
            .map_or(SidebarTab::Adjustments, EditPart::tool)
            .glyph()
            .glyph()
    }
}
