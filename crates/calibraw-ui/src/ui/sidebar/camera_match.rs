//! The Develop card of the look fitted to the camera's own JPEG preview or to
//! an image the user chose: what the photo is matched to, the look's amount
//! and its removal.

use super::adjustment_cards::{CardAction, CardState};
use super::*;
use crate::app::{CameraMatchCard, MatchSource, CAMERA_MATCH_CARD_TITLE};
use crate::i18n::tr;
use crate::pipeline::camera_look::CameraLook;
use crate::pipeline::graphics::ImageView;
use crate::ui::components::graphic_thumbnail::image_choice;

/// What the Camera match card asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CameraMatchAction {
    /// Match the photo to what this tab stands for, or open the tab to choose
    /// it.
    Source(MatchSource),
    /// Pick the image to match the photo to.
    ChooseImage,
    /// 0–1.
    Amount(f32),
    Remove,
    /// Flip the card's switch.
    Toggle,
    /// The default amount, switched on.
    Reset,
}

impl Sidebar {
    /// The Camera match card showing `card`, switched `on`.
    pub(super) fn show_camera_match(
        ui: &mut Ui,
        card: &CameraMatchCard,
        on: bool,
        foldable: bool,
    ) -> Option<CameraMatchAction> {
        let mut action = None;
        // Reset restores the default amount.
        let modified = card
            .amount
            .is_some_and(|amount| amount != CameraLook::DEFAULT_AMOUNT);
        let state = CardState::new(on, modified);
        let header =
            Self::adjustment_card(ui, CAMERA_MATCH_CARD_TITLE, false, foldable, state, |ui| {
                let mut source = card.source;
                let options = [
                    (MatchSource::EmbeddedJpeg, tr("Embedded JPEG")),
                    (MatchSource::CustomImage, tr("Custom image")),
                ];
                let width = ui.available_width();
                if moduwu_design::segmented_control(ui, &mut source, &options, width).changed() {
                    action = Some(CameraMatchAction::Source(source));
                }
                ui.add_space(moduwu_design::SPACE_SM);
                if card.source == MatchSource::CustomImage {
                    let picture = card
                        .image
                        .as_ref()
                        .map(|image| ImageView::new(image.picture().clone(), None));
                    // The size of the kept copy is not the chosen file's.
                    if image_choice(ui, picture.as_ref(), |_, _| {}) {
                        action = Some(CameraMatchAction::ChooseImage);
                    }
                    if card.image_offered && card.image.is_some() {
                        ui.add_space(moduwu_design::SPACE_SM);
                        if moduwu_design::labelled_icon_button(
                            ui,
                            moduwu_design::ButtonKind::Secondary,
                            Some(moduwu_design::Icon::Check),
                            tr("Apply"),
                            Some(ui.available_width()),
                        )
                        .clicked()
                        {
                            action = Some(CameraMatchAction::Source(MatchSource::CustomImage));
                        }
                    }
                    ui.add_space(moduwu_design::SPACE_SM);
                }
                if let Some(amount) = card.amount {
                    let mut percent = amount * 100.0;
                    if AdjustmentSlider::new(tr("Amount"), &mut percent, 0.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .reset_to(CameraLook::DEFAULT_AMOUNT * 100.0)
                        .show(ui)
                    {
                        action = Some(CameraMatchAction::Amount(percent / 100.0));
                    }
                }
                if moduwu_design::labelled_icon_button(
                    ui,
                    moduwu_design::ButtonKind::Secondary,
                    Some(moduwu_design::Icon::Trash),
                    tr("Remove"),
                    Some(ui.available_width()),
                )
                .clicked()
                {
                    action = Some(CameraMatchAction::Remove);
                }
            });
        match header {
            CardAction::None => {}
            CardAction::Toggle => action = Some(CameraMatchAction::Toggle),
            CardAction::Reset => action = Some(CameraMatchAction::Reset),
        }
        action
    }
}
