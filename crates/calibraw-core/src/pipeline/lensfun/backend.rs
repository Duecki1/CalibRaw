//! Lens correction through the native Lensfun library.

use super::*;
use anyhow::Context;
use rayon::prelude::*;
use std::ffi::{c_char, c_int, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

mod cfa_sampling;
mod correction;
mod database;
mod matching;
use cfa_sampling::*;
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
struct ConfiguredCorrection {
    /// Vignetting and TCA, which act on the mosaic.
    early: Modifier,
    early_flags: c_int,
    /// Distortion and auto-scale, which become a geometry map applied later.
    geometry: Option<(Modifier, c_int)>,
}

impl ConfiguredCorrection {
    fn new(database: &Database, raw: &LoadedRaw, selection: &LensfunLens) -> Result<Self> {
        let camera = find_camera(database, &raw.camera_make, &raw.camera_model);
        let lenses = find_selected_lenses(database, camera, selection);
        if lenses.is_empty() {
            return Err(anyhow!("Lensfun has no profile for {}", selection.label()));
        }
        // A same-named profile for another crop may carry the corrections
        // this one lacks, so try later profiles before giving up.
        let mut fallback = None;
        let mut first_error = None;
        for lens in lenses {
            match Self::for_lens(camera, raw, selection, lens) {
                Ok(correction) if correction.has_requested(&selection.corrections) => {
                    return Ok(correction);
                }
                Ok(correction) => {
                    fallback.get_or_insert(correction);
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Some(correction) = fallback {
            return Ok(correction);
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Err(anyhow!(
            "the selected Lensfun profile contains no applicable data for the chosen corrections"
        ))
    }

    fn for_lens(
        camera: Option<*const lfCamera>,
        raw: &LoadedRaw,
        selection: &LensfunLens,
        lens: *const lfLens,
    ) -> Result<Self> {
        let lens_fields =
            lens_fields(lens).ok_or_else(|| anyhow!("Lensfun returned a null lens profile"))?;
        let crop = camera
            .and_then(camera_crop_factor)
            .and_then(positive)
            .or_else(|| positive(lens_fields.crop_factor))
            .unwrap_or(1.0);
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
        let aperture = positive(raw.aperture).unwrap_or(8.0);
        let distance = positive(raw.focus_distance).unwrap_or(1000.0);

        let LensfunCorrections {
            geometry: geometry_requested,
            vignetting: vignetting_requested,
        } = selection.corrections;
        if !geometry_requested && !vignetting_requested {
            return Err(anyhow!("no lens correction type is selected"));
        }
        let config = |requested_flags| ModifierConfig {
            crop,
            dimensions: [width, height],
            focal,
            aperture,
            distance,
            requested_flags,
        };

        // TCA is part of the geometry option. A monochrome sensor records
        // no colours to separate, so it has none, as darktable treats it.
        let mut early_requested = 0;
        if geometry_requested && raw.cfa_kind != crate::pipeline::CfaKind::Monochrome {
            early_requested |= LF_MODIFY_TCA;
        }
        if vignetting_requested {
            early_requested |= LF_MODIFY_VIGNETTING;
        }
        let (early, early_flags) = initialize_modifier(lens, config(early_requested))?;

        let mut geometry = None;
        if geometry_requested {
            let (modifier, mut flags) = initialize_modifier(lens, config(LF_MODIFY_DISTORTION))?;
            let (scale_probe_modifier, scale_probe_flags) =
                initialize_modifier(lens, config(LF_MODIFY_TCA | LF_MODIFY_DISTORTION))?;
            if scale_probe_flags & (LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_TCA) != 0
            {
                let scale = unsafe { lf_modifier_get_auto_scale(scale_probe_modifier.0, 0) };
                if scale.is_finite() && scale > 0.0 {
                    flags = unsafe { lf_modifier_enable_scaling(modifier.0, scale) };
                }
            }
            geometry = Some((modifier, flags));
        }

        let geometry_flags = geometry.as_ref().map_or(0, |(_, flags)| *flags);
        if early_flags & (LF_MODIFY_TCA | LF_MODIFY_VIGNETTING) == 0
            && geometry_flags & (LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_SCALE) == 0
        {
            return Err(anyhow!(
                "the selected Lensfun profile contains no applicable data for the chosen corrections"
            ));
        }
        Ok(Self {
            early,
            early_flags,
            geometry,
        })
    }

    fn has_requested(&self, corrections: &LensfunCorrections) -> bool {
        let vignetting = !corrections.vignetting || self.early_flags & LF_MODIFY_VIGNETTING != 0;
        let geometry = !corrections.geometry
            || self.early_flags & LF_MODIFY_TCA != 0
            || self.geometry.as_ref().is_some_and(|(_, flags)| {
                flags & (LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_SCALE) != 0
            });
        vignetting && geometry
    }

    fn apply(&self, raw: &LoadedRaw) -> Result<LoadedRaw> {
        let lens_geometry = match &self.geometry {
            Some((modifier, flags)) => build_lens_geometry_map(raw, modifier, *flags)?,
            None => None,
        };
        if self.early_flags & (LF_MODIFY_TCA | LF_MODIFY_VIGNETTING) == 0 {
            let mut corrected = raw.clone();
            corrected.lens_geometry = lens_geometry;
            return Ok(corrected);
        }
        correct_mosaic(raw, &self.early, self.early_flags, lens_geometry)
    }
}
