//! The batch edit: settings the Library changes on many photos at once. Unlike
//! copied edits and presets it needs no photo to take them from, and it can
//! change a setting relative to each photo's own, or have each photo correct
//! its own lens.
use super::{EditSelection, EditState, LensEditState, LensSource};
use crate::pipeline::effect_params::adjustment;
use crate::pipeline::effect_params::FloatParamSpec;
use crate::pipeline::{
    AdjustmentGroupSet, DenoiseQuality, LensfunCorrections, Treatment, WhiteBalance,
};

/// What a batch edit changes. `None`, and a [`ToneShift`] of zero, leave each
/// photo's own setting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatchEdit {
    pub ai_denoise: Option<BatchAiDenoise>,
    pub noise_reduction: Option<BatchNoiseReduction>,
    pub hot_pixel_removal: Option<bool>,
    pub lens: Option<BatchLens>,
    pub tone: ToneShift,
    pub white_balance: Option<WhiteBalance>,
    pub treatment: Option<Treatment>,
    pub rotation: Option<BatchRotation>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BatchAiDenoise {
    Off,
    /// On at `amount` ([`ExposureParams::ai_denoise_amount`]).
    ///
    /// [`ExposureParams::ai_denoise_amount`]: crate::pipeline::ExposureParams::ai_denoise_amount
    On {
        amount: f32,
    },
}

/// The whole noise reduction, so that a photo which was never opened takes no
/// part of it from its own defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BatchNoiseReduction {
    /// [`ExposureParams::luminance_denoise`], in `[0, 100]`.
    ///
    /// [`ExposureParams::luminance_denoise`]: crate::pipeline::ExposureParams::luminance_denoise
    pub luminance: f32,
    /// [`ExposureParams::chroma_denoise`], in `[0, 1]`.
    ///
    /// [`ExposureParams::chroma_denoise`]: crate::pipeline::ExposureParams::chroma_denoise
    pub color: f32,
    /// [`ExposureParams::denoise_detail`], in `[0, 100]`.
    ///
    /// [`ExposureParams::denoise_detail`]: crate::pipeline::ExposureParams::denoise_detail
    pub detail: f32,
    pub quality: DenoiseQuality,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BatchLens {
    Off,
    /// Each photo's own correction: the profile, built-in or hand-set one it
    /// has, otherwise its automatic one ([`LensSource::Automatic`]).
    On {
        corrections: LensfunCorrections,
        /// [`ExposureParams::chromatic_aberration`], in `[0, 100]`, which
        /// renders only while the lens is corrected.
        ///
        /// [`ExposureParams::chromatic_aberration`]: crate::pipeline::ExposureParams::chromatic_aberration
        chromatic_aberration: Option<f32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchRotation {
    Clockwise,
    CounterClockwise,
    Half,
}

/// Amounts added to each photo's own settings, in their units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToneShift {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub vibrance: f32,
    pub saturation: f32,
}

impl BatchEdit {
    /// Whether the edit leaves every photo as it is.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The categories the edit may change.
    pub fn selection(&self) -> EditSelection {
        EditSelection {
            adjustment_groups: AdjustmentGroupSet::ALL,
            geometry: self.rotation.is_some(),
            lens_correction: self.lens.is_some(),
            ..EditSelection::default()
        }
    }

    /// Changes `edits`. A photo without `sensor_data`
    /// ([`PixelLayout::Mosaic`]), such as a JPEG, keeps its settings for AI
    /// denoise and hot pixels, which have nothing to work on there.
    ///
    /// [`PixelLayout::Mosaic`]: crate::pipeline::PixelLayout::Mosaic
    pub fn apply_to(&self, edits: &mut EditState, sensor_data: bool) {
        let exposure = &mut edits.exposure;
        match self.ai_denoise.filter(|_| sensor_data) {
            Some(BatchAiDenoise::On { amount }) => {
                exposure.ai_denoise_enabled = true;
                exposure.ai_denoise_amount = amount;
            }
            Some(BatchAiDenoise::Off) => exposure.ai_denoise_enabled = false,
            None => {}
        }
        if let Some(noise_reduction) = self.noise_reduction {
            exposure.luminance_denoise = noise_reduction.luminance;
            exposure.chroma_denoise = noise_reduction.color;
            exposure.denoise_detail = noise_reduction.detail;
            exposure.denoise_quality = noise_reduction.quality;
            // Nothing is left for the photo's own defaults to set, which
            // would also have left a rendered photo unsharpened
            // (`LoadedRaw::apply_adaptive_detail_defaults`).
            if std::mem::take(&mut exposure.detail_pending) && !sensor_data {
                exposure.sharpen_amount = 0.0;
            }
        }
        if let Some(remove) = self.hot_pixel_removal.filter(|_| sensor_data) {
            exposure.hot_pixel_removal = remove;
        }
        let tone = self.tone;
        let add = |value: &mut f32, shift: f32, spec: FloatParamSpec| {
            if shift != 0.0 {
                *value = spec.clamp(*value + shift);
            }
        };
        add(&mut exposure.exposure, tone.exposure, adjustment::EXPOSURE);
        add(&mut exposure.contrast, tone.contrast, adjustment::CONTRAST);
        add(
            &mut exposure.highlights,
            tone.highlights,
            adjustment::HIGHLIGHTS,
        );
        add(&mut exposure.shadows, tone.shadows, adjustment::SHADOWS);
        add(&mut exposure.whites, tone.whites, adjustment::WHITES);
        add(&mut exposure.blacks, tone.blacks, adjustment::BLACKS);
        add(&mut exposure.vibrance, tone.vibrance, adjustment::VIBRANCE);
        add(
            &mut exposure.saturation,
            tone.saturation,
            adjustment::SATURATION,
        );
        if let Some(white_balance) = self.white_balance {
            exposure.white_balance = white_balance;
            edits.local_white_balance = None;
        }
        if let Some(treatment) = self.treatment {
            exposure.treatment = treatment;
        }
        match self.rotation {
            Some(BatchRotation::Clockwise) => edits.geometry.rotate_quarter_turn(true),
            Some(BatchRotation::CounterClockwise) => edits.geometry.rotate_quarter_turn(false),
            Some(BatchRotation::Half) => {
                edits.geometry.rotate_quarter_turn(true);
                edits.geometry.rotate_quarter_turn(true);
            }
            None => {}
        }
        if let Some(lens) = self.lens {
            if let BatchLens::On {
                chromatic_aberration: Some(amount),
                ..
            } = lens
            {
                exposure.chromatic_aberration = amount;
            }
            let corrected = lens.apply_to(edits.lens.clone());
            if edits.lens != corrected {
                edits.lens = corrected;
                edits.ai_masks_need_update |= !edits.masks.content_dependencies().is_empty();
            }
        }
    }
}

impl BatchLens {
    fn apply_to(self, lens: LensEditState) -> LensEditState {
        let Self::On { corrections, .. } = self else {
            return LensEditState {
                enabled: false,
                ..lens
            };
        };
        match lens.source {
            // It has its own amounts instead of the two corrections.
            LensSource::Manual(_) => LensEditState {
                enabled: true,
                ..lens
            },
            // It corrects only geometry.
            LensSource::Embedded if corrections.geometry => LensEditState {
                enabled: true,
                ..lens
            },
            LensSource::Profile if !lens.model.is_empty() => LensEditState {
                enabled: true,
                geometry: corrections.geometry,
                vignetting: corrections.vignetting,
                ..lens
            },
            LensSource::Embedded | LensSource::Profile | LensSource::Automatic => {
                LensEditState::automatic(true, corrections)
            }
        }
    }
}
