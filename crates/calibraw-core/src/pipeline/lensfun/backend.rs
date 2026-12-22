//! Lens correction through the native Lensfun library.

use super::*;
use anyhow::Context;
use rayon::prelude::*;
use std::ffi::{c_char, c_int, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

mod correction;
mod database;
mod matching;
use correction::*;
use database::*;
use matching::*;

const LENSFUN_BUILD_VERSION: &str = env!("CALIBRAW_LENSFUN_BUILD_VERSION");

mod ffi {
    #![allow(
        dead_code,
        non_camel_case_types,
        non_snake_case,
        non_upper_case_globals
    )]
    include!(concat!(env!("OUT_DIR"), "/lensfun_bindings.rs"));
}

use ffi::{
    lfCamera, lfDatabase, lfLens, lfModifier, lf_db_create, lf_db_destroy, lf_db_find_cameras,
    lf_db_find_cameras_ext, lf_db_find_lenses, lf_db_get_lenses, lf_db_load, lf_db_load_path,
    lf_free, lf_mlstr_get, lf_modifier_apply_color_modification,
    lf_modifier_apply_subpixel_geometry_distortion, lf_modifier_create, lf_modifier_destroy,
    lf_modifier_enable_distortion_correction, lf_modifier_enable_scaling,
    lf_modifier_enable_tca_correction, lf_modifier_enable_vignetting_correction,
    lf_modifier_get_auto_scale,
};

const LF_NO_ERROR: ffi::lfError = ffi::LF_NO_ERROR;
const LF_SEARCH_LOOSE: c_int = ffi::LF_SEARCH_LOOSE as c_int;
const LF_SEARCH_SORT_AND_UNIQUIFY: c_int = ffi::LF_SEARCH_SORT_AND_UNIQUIFY as c_int;
const LF_MODIFY_TCA: c_int = ffi::LF_MODIFY_TCA as c_int;
const LF_MODIFY_VIGNETTING: c_int = ffi::LF_MODIFY_VIGNETTING as c_int;
const LF_MODIFY_DISTORTION: c_int = ffi::LF_MODIFY_DISTORTION as c_int;
const LF_MODIFY_GEOMETRY: c_int = ffi::LF_MODIFY_GEOMETRY as c_int;
const LF_MODIFY_SCALE: c_int = ffi::LF_MODIFY_SCALE as c_int;
const LF_CR_UNKNOWN: c_int = ffi::LF_CR_UNKNOWN as c_int;
const LF_CR_RED: c_int = ffi::LF_CR_RED as c_int;
const LF_CR_GREEN: c_int = ffi::LF_CR_GREEN as c_int;
const LF_CR_BLUE: c_int = ffi::LF_CR_BLUE as c_int;
const LF_CR_RGBA: c_int =
    LF_CR_RED | (LF_CR_GREEN << 4) | (LF_CR_BLUE << 8) | (LF_CR_UNKNOWN << 12);

pub(super) fn catalog(raw: &LoadedRaw) -> LensfunCatalog {
    match catalog_result(raw) {
        Ok(catalog) => catalog,
        Err(error) => LensfunCatalog {
            available: false,
            status: format!("Lensfun: {error:#}"),
            ..LensfunCatalog::default()
        },
    }
}

fn catalog_result(raw: &LoadedRaw) -> Result<LensfunCatalog> {
    with_database(|database| catalog_from(database, raw))
}

fn catalog_from(database: &Database, raw: &LoadedRaw) -> Result<LensfunCatalog> {
    let camera = find_camera(database, &raw.camera_make, &raw.camera_model);
    let camera_label = camera
        .and_then(camera_name)
        .map(|(maker, model)| format!("{maker} {model}").trim().to_owned())
        .unwrap_or_else(|| {
            let reported = format!("{} {}", raw.camera_make, raw.camera_model)
                .trim()
                .to_owned();
            if reported.is_empty() {
                "Not reported".to_owned()
            } else {
                format!("{reported} (no Lensfun camera match)")
            }
        });

    // The picker always lists every profile: a camera that is missing or
    // misidentified must not hide the lens the user needs. The automatic match
    // prefers profiles that fit the matched camera and falls back to the whole
    // catalog only when that finds nothing, so adapted lenses, which Lensfun
    // files under their own mount, are still found. The same uniqueness checks
    // apply to both passes.
    let mut lenses = all_lenses(database);
    sort_and_deduplicate_lenses(&mut lenses);
    let auto_match = match camera {
        Some(camera) => {
            let mut compatible = compatible_lenses(database, camera);
            sort_and_deduplicate_lenses(&mut compatible);
            find_auto_lens(
                database,
                Some(camera),
                raw,
                &compatible,
                AutoMatchScope::Compatible,
            )
            .or_else(|| find_auto_lens(database, Some(camera), raw, &lenses, AutoMatchScope::All))
        }
        None => find_auto_lens(database, None, raw, &lenses, AutoMatchScope::All),
    };
    let message = if let Some(found) = &auto_match {
        format!("Auto-detected {} from RAW metadata", found.label())
    } else if raw.lens_model.trim().is_empty() {
        "The RAW file does not identify a lens. Select one manually.".to_owned()
    } else if camera.is_none() {
        format!(
            "No camera profile matched, and the lens ‘{}’ was not unambiguous. Select a profile manually.",
            raw.lens_model
        )
    } else {
        format!(
            "No Lensfun profile matched ‘{}’. Select one manually.",
            raw.lens_model
        )
    };
    let status = format!("Lensfun {LENSFUN_BUILD_VERSION}: {message}");

    Ok(LensfunCatalog {
        available: true,
        camera_label,
        camera_crop_factor: camera.and_then(camera_crop_factor).and_then(positive),
        lenses,
        auto_match,
        status,
    })
}

pub(super) fn apply(raw: &LoadedRaw, selection: &LensfunLens) -> Result<LoadedRaw> {
    let correction = with_database(|database| ConfiguredCorrection::new(database, raw, selection))?;
    let corrected = correction.apply(raw);
    // Destroying a modifier is a Lensfun call like creating one.
    let _lensfun = lock_lensfun();
    drop(correction);
    corrected
}

/// The modifiers of one correction, configured under the Lensfun lock. Applying
/// them calls only `lf_modifier_apply_*`, so it runs without the lock, on as
/// many threads as the passes use.
///
/// Lensfun keeps profiles of the same name for different sensor sizes, and each
/// has calibrations of its own: one can hold the distortion and another the
/// vignetting. So each part comes from the first profile, in Lensfun's
/// preference order, that supplies it, whatever else is corrected.
struct ConfiguredCorrection {
    /// Lateral chromatic aberration, which resamples the pixels.
    tca: Option<Modifier>,
    vignetting: Option<Modifier>,
    /// Distortion and auto-scale, which become a geometry map applied later.
    geometry: Option<Modifier>,
}

impl ConfiguredCorrection {
    fn new(database: &Database, raw: &LoadedRaw, selection: &LensfunLens) -> Result<Self> {
        let camera = find_camera(database, &raw.camera_make, &raw.camera_model);
        let lenses = find_selected_lenses(database, camera, selection);
        if lenses.is_empty() {
            return Err(anyhow!("Lensfun has no profile for {}", selection.label()));
        }
        let requested = selection.corrections;
        if !requested.geometry && !requested.vignetting {
            return Err(anyhow!("no lens correction type is selected"));
        }

        // Lensfun rescales every calibration to the camera's crop factor. An
        // unknown camera's is taken from the profile, so there one profile has
        // to supply all parts: they would disagree on the sensor size.
        let camera_crop = camera.and_then(camera_crop_factor).and_then(positive);
        let candidates: Vec<(&[*const lfLens], f32)> = match camera_crop {
            Some(crop) => vec![(lenses.as_slice(), crop)],
            None => lenses
                .chunks(1)
                .map(|lens| (lens, profile_crop(lens[0])))
                .collect(),
        };
        let mut partial = None;
        for (profiles, crop) in candidates {
            let Some(correction) = Self::from_profiles(raw, profiles, crop, requested)? else {
                continue;
            };
            if correction.supplies(requested) {
                return Ok(correction);
            }
            partial.get_or_insert(correction);
        }
        partial.ok_or_else(|| {
            anyhow!(
                "the selected Lensfun profile contains no applicable data for the chosen corrections"
            )
        })
    }

    /// Takes each requested part from the first of `profiles` that supplies it,
    /// or gives `None` when they supply nothing.
    fn from_profiles(
        raw: &LoadedRaw,
        profiles: &[*const lfLens],
        crop: f32,
        requested: LensfunCorrections,
    ) -> Result<Option<Self>> {
        let first_with = |correction: c_int| -> Result<Option<(Modifier, *const lfLens)>> {
            for &lens in profiles {
                let (modifier, enabled) = modifier_for(raw, lens, crop, correction)?;
                if enabled & correction != 0 {
                    return Ok(Some((modifier, lens)));
                }
            }
            Ok(None)
        };
        let (distortion, tca) = if requested.geometry {
            (
                first_with(LF_MODIFY_DISTORTION)?,
                first_with(LF_MODIFY_TCA)?,
            )
        } else {
            (None, None)
        };
        let vignetting = if requested.vignetting {
            first_with(LF_MODIFY_VIGNETTING)?
        } else {
            None
        };
        // A lens with TCA data alone is still scaled, to hide the edges that
        // correction moves inward.
        let geometry = match distortion.as_ref().or(tca.as_ref()) {
            Some((_, lens)) => geometry_modifier(raw, *lens, crop)?,
            None => None,
        };
        if geometry.is_none() && vignetting.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            // A monochrome sensor records no colours to separate, so it has no
            // TCA, as darktable treats it.
            tca: tca
                .filter(|_| !raw.is_monochrome_sensor())
                .map(|(modifier, _)| modifier),
            vignetting: vignetting.map(|(modifier, _)| modifier),
            geometry,
        }))
    }

    /// Whether every `requested` correction has data. A profile with TCA data
    /// has a geometry part too ([`Self::from_profiles`]).
    fn supplies(&self, requested: LensfunCorrections) -> bool {
        (!requested.geometry || self.geometry.is_some())
            && (!requested.vignetting || self.vignetting.is_some())
    }

    fn apply(&self, raw: &LoadedRaw) -> Result<LoadedRaw> {
        let lens_geometry = self
            .geometry
            .as_ref()
            .map(|modifier| build_lens_geometry_map(raw, modifier))
            .transpose()?;
        if self.tca.is_none() && self.vignetting.is_none() {
            let mut corrected = raw.clone();
            corrected.lens_geometry = lens_geometry;
            return Ok(corrected);
        }
        correct_mosaic(
            raw,
            self.tca.as_ref(),
            self.vignetting.as_ref(),
            lens_geometry,
        )
    }
}

/// The crop factor `lens`'s profile was measured at.
fn profile_crop(lens: *const lfLens) -> f32 {
    lens_fields(lens)
        .and_then(|fields| positive(fields.crop_factor))
        .unwrap_or(1.0)
}

/// The distortion correction of `lens`, scaled up until no empty edges show
/// after it and the profile's TCA correction; `None` when it changes nothing.
fn geometry_modifier(raw: &LoadedRaw, lens: *const lfLens, crop: f32) -> Result<Option<Modifier>> {
    let (modifier, mut enabled) = modifier_for(raw, lens, crop, LF_MODIFY_DISTORTION)?;
    let (scale_probe, _) = modifier_for(raw, lens, crop, LF_MODIFY_TCA | LF_MODIFY_DISTORTION)?;
    // SAFETY: both modifiers are live and used by this thread alone.
    let scale = unsafe { lf_modifier_get_auto_scale(scale_probe.0, 0) };
    if scale.is_finite() && scale > 0.0 {
        enabled = unsafe { lf_modifier_enable_scaling(modifier.0, scale) };
    }
    let changes = LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_SCALE;
    Ok((enabled & changes != 0).then_some(modifier))
}

/// A modifier of `lens` for the capture `raw`, on a sensor of the crop factor
/// `crop`, with the corrections in `requested_flags`, and the flags of those
/// the profile supplies.
fn modifier_for(
    raw: &LoadedRaw,
    lens: *const lfLens,
    crop: f32,
    requested_flags: c_int,
) -> Result<(Modifier, c_int)> {
    let lens_fields =
        lens_fields(lens).ok_or_else(|| anyhow!("Lensfun returned a null lens profile"))?;
    let focal = positive(raw.focal_length).unwrap_or_else(|| {
        let min = lens_fields.min_focal;
        let max = lens_fields.max_focal;
        if min.is_finite() && max.is_finite() && min > 0.0 && max >= min {
            0.5 * (min + max)
        } else {
            min.max(1.0)
        }
    });
    let width = c_int::try_from(raw.width).context("RAW width does not fit Lensfun")?;
    let height = c_int::try_from(raw.height).context("RAW height does not fit Lensfun")?;
    initialize_modifier(
        lens,
        ModifierConfig {
            crop,
            dimensions: [width, height],
            focal,
            aperture: positive(raw.aperture).unwrap_or(8.0),
            distance: positive(raw.focus_distance).unwrap_or(1000.0),
            requested_flags,
        },
    )
}
