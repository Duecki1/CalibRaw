//! Validation of mask effect settings against their controls' specs.

use super::*;
use crate::pipeline::graphics::fonts::MAX_FONT_ID_BYTES;
use crate::pipeline::graphics::{MAX_TEXT_CHARS, MAX_TEXT_LINES};
use crate::pipeline::{
    EffectControl, EffectControls, MaskEffect, MaskEffectSettings, MaskStack, TextEffectSettings,
};

/// Checks every effect's settings, whichever effect the slot shows: each
/// value must be finite and within its control's range.
pub(super) fn validate_effect_settings(settings: &MaskEffectSettings) -> Result<(), SidecarError> {
    // Controls lend their values mutably, for the cards; validation reads a copy.
    validate_text_blocks(&settings.text)?;
    let mut settings = settings.clone();
    for (effect, controls) in settings.all_controls() {
        validate_effect_controls(effect, &controls)?;
    }
    Ok(())
}

/// Checks what Text's controls do not hold: each block's text and font. An
/// Image's file was checked as it decoded (`GraphicImage::from_encoded`).
fn validate_text_blocks(settings: &TextEffectSettings) -> Result<(), SidecarError> {
    for block in settings.blocks.as_slice() {
        if block.text.chars().count() > MAX_TEXT_CHARS
            || block.text.split('\n').count() > MAX_TEXT_LINES
        {
            return invalid("Text mask effect holds too much text");
        }
        let font = block.font.as_str();
        let well_formed = !font.is_empty()
            && font.len() <= MAX_FONT_ID_BYTES
            && font
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !well_formed {
            return invalid("Text mask effect names an invalid font");
        }
    }
    Ok(())
}

/// Checks that the crops of the Image effects' images in `stack` lie in them
/// and that the images decode, all together, within the memory its other
/// assets may take ([`MAX_DECODED_ASSET_BYTES`]).
pub(super) fn validate_graphic_images(stack: &MaskStack) -> Result<(), SidecarError> {
    let settings = stack
        .global_effects
        .iter()
        .map(|component| &component.settings)
        .chain(stack.masks.iter().flat_map(|mask| {
            std::iter::once(&mask.effect_settings).chain(
                mask.effect_components
                    .iter()
                    .map(|component| &component.settings),
            )
        }));
    let mut decoded = 0u64;
    for settings in settings {
        for item in settings.image.items.as_slice() {
            if let Some(image) = &item.image {
                decoded = decoded.saturating_add(image.decoded_bytes());
                let [left, top, right, bottom] =
                    item.crop.unwrap_or([0, 0, image.width(), image.height()]);
                if left >= right
                    || top >= bottom
                    || right > image.width()
                    || bottom > image.height()
                {
                    return invalid("Image mask effect has an invalid crop");
                }
            }
        }
    }
    if decoded > MAX_DECODED_ASSET_BYTES {
        return invalid("Image mask effects exceed the decoded image memory safety limit");
    }
    Ok(())
}

fn validate_effect_controls(
    effect: MaskEffect,
    controls: &EffectControls<'_>,
) -> Result<(), SidecarError> {
    let finite = controls.all().all(|control| match control {
        EffectControl::Slider(value, _)
        | EffectControl::Angle(value, _)
        | EffectControl::Seed(value, _) => value.is_finite(),
        EffectControl::Color(color, _) => color.iter().all(|channel| channel.is_finite()),
        EffectControl::Position(position, _) => position.iter().all(|value| value.is_finite()),
        EffectControl::Toggle(..) => true,
    });
    if !finite {
        return invalid(&format!(
            "{} mask effect contains a non-finite value",
            effect.label()
        ));
    }
    let bounded_value = |value: f32, spec: crate::pipeline::effect_params::FloatParamSpec| {
        bounded(
            &format!("{} {}", effect.label(), spec.label),
            value,
            spec.min,
            spec.max,
        )
    };
    for control in controls.all() {
        match control {
            EffectControl::Slider(value, spec)
            | EffectControl::Angle(value, spec)
            | EffectControl::Seed(value, spec) => bounded_value(**value, *spec)?,
            EffectControl::Position(position, specs) => {
                for (value, spec) in position.iter().zip(specs) {
                    bounded_value(*value, *spec)?;
                }
            }
            EffectControl::Color(..) | EffectControl::Toggle(..) => {}
        }
    }
    for control in controls.all() {
        if let EffectControl::Color(color, spec) = control {
            for channel in color.iter() {
                bounded(
                    &format!("{} {} channel", effect.label(), spec.label),
                    *channel,
                    spec.min,
                    spec.max,
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn validate_curves(
    curves: &[&crate::pipeline::PointCurve],
    label: &str,
) -> Result<(), SidecarError> {
    for curve in curves {
        if !(2..=crate::pipeline::MAX_POINT_CURVE_POINTS as u32).contains(&curve.len) {
            return invalid("tone curve point count is invalid");
        }
        for point in curve.points {
            finite(label, &point)?;
        }
    }
    Ok(())
}
