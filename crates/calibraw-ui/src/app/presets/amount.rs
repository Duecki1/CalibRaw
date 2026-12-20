//! The amount used for preset hover previews and applications: how far a
//! preset's adjustments and LUT move the photo from where it was before. The
//! last applied preset keeps its own amount while its edit is unchanged, so
//! the panel can keep adjusting it. Saved edits keep the faded settings,
//! never the preset or its amount.
use super::*;
use crate::luts::LookLut;
use crate::pipeline::{AdjustmentGroupSet, LoadedRaw};
use crate::sidecar::EditState as SidecarEditState;

/// How far a preset moves the photo from where it was: 0–1, shown as
/// 0–100 %. Every amount in the app passes through [`Self::new`], so the
/// range holds without further checks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PresetAmount(f32);

impl PresetAmount {
    pub(crate) const FULL: Self = Self(1.0);

    /// `amount` limited to 0–1; a value that is not a number counts as full.
    pub(crate) fn new(amount: f32) -> Self {
        if amount.is_nan() {
            Self::FULL
        } else {
            Self(amount.clamp(0.0, 1.0))
        }
    }

    pub(crate) fn get(self) -> f32 {
        self.0
    }

    pub(in crate::app) fn is_full(self) -> bool {
        self.0 >= 1.0
    }
}

/// A preset transfer's two ends: the edit it started from and the edit it
/// gives at full strength. Any amount lies between them, so keeping both lets
/// the amount change later.
pub(in crate::app) struct PresetEndpoints {
    pub(in crate::app) before: SidecarEditState,
    pub(in crate::app) full: SidecarEditState,
}

/// The settings a preset's amount fades.
#[derive(Clone, Debug, PartialEq)]
struct FadedSettings {
    exposure: ExposureParams,
    look_lut: Option<LookLut>,
}

impl FadedSettings {
    fn from_edit(edit: &SidecarEditState) -> Self {
        Self {
            exposure: edit.exposure,
            look_lut: edit.look_lut.clone(),
        }
    }
}

pub(crate) struct AppliedPreset {
    groups: AdjustmentGroupSet,
    fades_lut: bool,
    document_generation: u64,
    before: FadedSettings,
    applied: FadedSettings,
    /// What the amount gave the photo.
    produced: FadedSettings,
}

impl CalibRawApp {
    fn faded_settings(&self) -> FadedSettings {
        FadedSettings {
            exposure: self.develop.exposure,
            look_lut: self.develop.look_lut.clone(),
        }
    }

    /// Lets the Presets panel change the amount of `preset`, which was just
    /// applied between `endpoints`.
    pub(in crate::app) fn begin_preset_amount(
        &mut self,
        preset: &Preset,
        endpoints: &PresetEndpoints,
    ) {
        let selection = preset.selection();
        self.presets.applied =
            (!selection.adjustment_groups.is_empty() || selection.lut).then(|| AppliedPreset {
                groups: selection.adjustment_groups,
                fades_lut: selection.lut,
                document_generation: self.persistence.document_generation,
                before: FadedSettings::from_edit(&endpoints.before),
                applied: FadedSettings::from_edit(&endpoints.full),
                produced: self.faded_settings(),
            });
    }

    /// The applied preset whose amount can still change, while the edit is
    /// what its amount produced.
    fn current_applied_preset(&self) -> Option<&AppliedPreset> {
        self.presets.applied.as_ref().filter(|applied| {
            applied.document_generation == self.persistence.document_generation
                && applied.produced == self.faded_settings()
        })
    }

    /// The amount used for preset hover previews and applications.
    pub(crate) fn preset_amount(&self) -> PresetAmount {
        self.preferences.preset_amount
    }

    /// Sets the amount for preset previews and applications. If the current
    /// edit is still the last applied preset's result, fades that edit too.
    /// The setting is saved once the slider is released ([`Self::poll_preset_amount`]).
    pub(crate) fn set_preset_amount(&mut self, amount: PresetAmount) {
        if self.preferences.preset_amount == amount {
            return;
        }
        self.preferences.preset_amount = amount;
        self.preferences.preset_amount_unsaved = true;
        self.set_applied_preset_amount(amount);
        if self.previewed_preset().is_some() {
            crate::app::preview_visibility::PreviewVisibility::refresh_projection(&self.egui_ctx);
        }
        self.egui_ctx.request_repaint();
    }

    /// Saves a changed amount once the pointer is released, so a slider drag
    /// is not saved every frame.
    pub(in crate::app) fn poll_preset_amount(&mut self) {
        if self.preferences.preset_amount_unsaved
            && !self.egui_ctx.input(|input| input.pointer.any_down())
        {
            self.preferences.preset_amount_unsaved = false;
            self.persist_performance_settings();
        }
    }

    /// Fades the applied preset's adjustments and LUT to `amount` of their
    /// effect, as an edit of the photo, while the edit is still what the
    /// preset's amount produced.
    fn set_applied_preset_amount(&mut self, amount: PresetAmount) {
        let Some(applied) = self.current_applied_preset() else {
            return;
        };
        let exposure = applied.applied.exposure.faded_from(
            &applied.before.exposure,
            applied.groups,
            amount.get(),
            self.develop.loaded_raw.as_deref(),
        );
        let look_lut = if applied.fades_lut {
            faded_look(
                applied.before.look_lut.as_ref(),
                applied.applied.look_lut.as_ref(),
                amount.get(),
            )
        } else {
            self.develop.look_lut.clone()
        };
        if exposure != self.develop.exposure {
            self.develop.exposure = exposure;
            self.mark_pipeline_dirty();
        }
        if look_lut != self.develop.look_lut {
            self.install_look_lut(look_lut);
            self.note_edit_changed();
        }
        let produced = self.faded_settings();
        if let Some(applied) = self.presets.applied.as_mut() {
            applied.produced = produced;
        }
    }
}

/// The edit `preset` gives at `amount`: its adjustments and LUT faded between
/// `endpoints`, every other category as the full transfer left it. `raw` is
/// the photo, when it is open, whose as-shot white balance a faded custom one
/// needs.
pub(in crate::app) fn fade_preset_edits(
    preset: &Preset,
    endpoints: &PresetEndpoints,
    amount: PresetAmount,
    raw: Option<&LoadedRaw>,
) -> SidecarEditState {
    let PresetEndpoints { before, full } = endpoints;
    let selection = preset.selection();
    let mut faded = full.clone();
    if selection.adjustment_groups.is_empty() && !selection.lut {
        return faded;
    }
    faded.exposure = full.exposure.faded_from(
        &before.exposure,
        selection.adjustment_groups,
        amount.get(),
        raw,
    );
    if selection.lut {
        faded.look_lut = faded_look(
            before.look_lut.as_ref(),
            full.look_lut.as_ref(),
            amount.get(),
        );
    }
    faded
}

/// The LUT of an applied preset at `amount`: the same LUT moves its amount
/// from `before`'s, another LUT grows from none. A preset without a LUT
/// keeps none.
fn faded_look(before: Option<&LookLut>, applied: Option<&LookLut>, amount: f32) -> Option<LookLut> {
    let applied = applied?;
    let from = before
        .filter(|before| before.id == applied.id)
        .map_or(0.0, |before| before.amount);
    Some(LookLut {
        amount: if amount >= 1.0 {
            applied.amount
        } else {
            from + (applied.amount - from) * amount
        },
        ..applied.clone()
    })
}
