use crate::file_ops::write_atomically;
use crate::luts::LookLut;
use crate::pipeline::camera_look::CameraMatch;
use crate::pipeline::remove::RemovePatchSidecarCache;
use crate::pipeline::{
    lensfun_catalog, CardSwitch, DisparityMap, ExposureParams, GeometryTransform, LensCorrection,
    LensfunCorrections, LensfunLens, LoadedRaw, ManualLensCorrection, MaskGeometry, MaskImage,
    MaskKind, MaskStack, RemoveEditState, SceneCamera, SceneDepth, SceneNormalEncoding,
    SceneNormals, SubjectRefinement, WhiteBalance, MAX_LOCAL_MASKS, MAX_MASK_COMPONENTS,
    MAX_PATH_POINTS, REMOVE_MAX_PATCHES_PER_STROKE, REMOVE_MAX_STROKES,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod conflict;
mod edit_fingerprint;
mod files;
mod hex_u64;
mod history;
mod mask_assets;
pub mod package;
mod remove_assets;
mod size_limits;
mod snapshots;
mod virtual_copy;
pub mod xmp_review;
use crate::migrations::{self, LegacyEdits};
pub use conflict::{conflict_copy_suffix, KnownEdits, StoredEdits};
use edit_fingerprint::Fnv1a;
pub use edit_fingerprint::{EditFingerprint, SidecarStart};
pub use files::*;
pub use history::{History, StoredHistory, MAX_HISTORY_STEPS};
pub(crate) use mask_assets::decode_mask_png;
use mask_assets::*;
use remove_assets::*;
pub use size_limits::*;
pub use snapshots::{
    decode_replaced_sidecar, encode_save, EncodedSave, OpenPhoto, RefusedSnapshot, ReplacedSidecar,
    SnapshotChange, SnapshotId, SnapshotInfo, SnapshotRefusal, Snapshots, MAX_SNAPSHOTS,
};
pub use virtual_copy::{
    create_virtual_copy, photo_versions, raw_companion_paths, version_suffix, virtual_copies,
    LibraryPhoto, PhotoFile, VirtualCopy,
};

// The newest schema of the "CalibRaw edit sidecar" format. Bump this for every incompatible
// serialized layout change; pre-release AuRaw sidecars use a different format discriminator.
// Schemas 2 to 4 share the layout of schema 1. Schema 2 adds the Relight effect and manual lens
// correction, schema 3 the LUT, perspective correction and aspect stretch, schema 4 several
// lights or sources per effect and the scene normals. Schema 5 stores scene depth as `SceneDepth` (`SidecarSceneDepth`), which schemas 1
// to 4 held as an 8-bit map (`migrations::scene_depth_layout`). Schema 6 versions the Shadows and mixer Hue responses,
// schema 7 the responses of negative mixer Saturation, grading Luminance and negative Dehaze
// (`migrations::mixer_saturation`, `migrations::grading_luminance`, `migrations::negative_dehaze`).
// Schema 8 restores wide mixer Hue (`migrations::mixer_hue`).
// Schema 9 orders negative Highlights and protects bright areas in added haze.
// Schema 10 narrows Whites to the bright end of the scene.
// Schema 11 adds the Text and Image effects.
// Schema 12 limits Highlights at middle grey.
// Schema 13 stores per-photo Camera Match white-balance gains.
// Schema 14 adds the Glow's Shape style and keeps mixer Hue from pushing the colours ahead of a
// move (`migrations::mixer_hue`).
// Schema 15 adds octahedral `SceneNormals` (`normals_encoding`) and marks older scene-depth
// sidecars as needing an AI update (`migrations::scene_depth_model`); `normals_version` tells
// normals development builds saved from today's (`migrations::scene_depth_normals`).
// Schema 16 adds the scale of Depth Range masks (`migrations::depth_range_scale`).
// Schema 17 adds the snapshots (`snapshots`).
// Schema 18 adds the image a Camera match look is fitted to in place of the embedded preview.
// Schema 19 adds the parametric curve, Text's width, Image's crop and their blend modes.
// Schema 20 adds the Surface effect.
// Schema 21 adds the spatial mixed-light white-balance map (`local_white_balance`).
// Schema 22 adds the exposure a Camera match look gives the corners.
// Schema 23 adds per-photo undo and redo. Older editors would drop them on save.
// A sidecar uses the oldest schema that holds its edits, and at least 17 with snapshots
// (`migrations::older_readers`).
pub const SIDECAR_SCHEMA_VERSION: u32 = 23;
/// Mixed into a developed thumbnail's saved fingerprint. Changing it renders
/// every edited thumbnail again, so a rendering change that is slight at
/// thumbnail size, or limited to some photos, keeps it and decides per photo
/// instead (`thumbnail_cache::rendered_as_in_1_6`).
const DEVELOPED_THUMBNAIL_CACHE_VERSION_SALT: u64 = 0x4155_5241_5700_000c;
/// The salt 1.6 saved developed thumbnails with.
///
/// migration: remove in v1.9.0, with `thumbnail_cache::rendered_as_in_1_6`.
const DEVELOPED_THUMBNAIL_1_6_SALT: u64 = 0x4155_5241_5700_0008;
pub const SIDECAR_SUFFIX: &str = ".calibraw";

/// How a developed thumbnail's saved fingerprint relates to the photo's
/// sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevelopedThumbnailStamp {
    /// Saved by this version from the sidecar as it is.
    Current,
    /// Saved by 1.6 from the sidecar as it is. Keep it, saved again with
    /// [`developed_thumbnail_fingerprint_line`], only while
    /// `thumbnail_cache::rendered_as_in_1_6` holds for the photo.
    ///
    /// migration: remove in v1.9.0, with `DEVELOPED_THUMBNAIL_1_6_SALT`.
    From1_6,
    /// Made from other edits, or unreadable.
    Stale,
}

/// The line a developed thumbnail's fingerprint file holds for a sidecar
/// whose [`render_fingerprint`] is `render_fingerprint`.
pub fn developed_thumbnail_fingerprint_line(render_fingerprint: u64) -> String {
    format!(
        "{:016x}\n",
        render_fingerprint ^ DEVELOPED_THUMBNAIL_CACHE_VERSION_SALT
    )
}

/// Classifies the fingerprint file contents `saved` for a sidecar whose
/// [`render_fingerprint`] is `render_fingerprint`.
pub fn developed_thumbnail_stamp(saved: &str, render_fingerprint: u64) -> DevelopedThumbnailStamp {
    match u64::from_str_radix(saved.trim(), 16).map(|saved| saved ^ render_fingerprint) {
        Ok(DEVELOPED_THUMBNAIL_CACHE_VERSION_SALT) => DevelopedThumbnailStamp::Current,
        Ok(DEVELOPED_THUMBNAIL_1_6_SALT) => DevelopedThumbnailStamp::From1_6,
        _ => DevelopedThumbnailStamp::Stale,
    }
}
/// The AI-denoise result saved next to a RAW. It is large derived data, so it
/// lives outside the sidecar and only while the saved edit uses AI denoise.
pub const AI_DENOISE_SUFFIX: &str = ".calibraw-denoise";
/// The people analysis kept next to a RAW, so its people masks change person
/// and parts without running a model. Derived data like the AI-denoise
/// result, kept while the saved edit has a people mask.
pub const PEOPLE_ANALYSIS_SUFFIX: &str = ".calibraw-people";
/// The XMP sidecar other photo apps keep beside a photo under its full name,
/// as darktable and digiKam do ([`xmp_review`]).
pub const XMP_SIDECAR_SUFFIX: &str = ".xmp";

/// A file kept beside a photo that native code reads and writes by path, and
/// that the app can make again when it is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoCompanion {
    AiDenoise,
    PeopleAnalysis,
}

impl PhotoCompanion {
    /// What is added to the photo's file name, on every platform.
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::AiDenoise => AI_DENOISE_SUFFIX,
            Self::PeopleAnalysis => PEOPLE_ANALYSIS_SUFFIX,
        }
    }
}
pub const DEVELOPED_THUMBNAIL_SUFFIX: &str = ".calibraw-thumb.jpg";
const DEVELOPED_THUMBNAIL_FINGERPRINT_SUFFIX: &str = ".calibraw-thumb.fingerprint";
/// Largest sidecar file read or written. Android's copy is
/// `LibraryStore.MAX_SIDECAR_BYTES`; change both together.
pub const MAX_SIDECAR_BYTES: u64 = if cfg!(target_os = "android") {
    128 * 1024 * 1024
} else {
    1024 * 1024 * 1024
};

const SIDECAR_FORMAT: &str = "CalibRaw edit sidecar";
const MAX_BRUSH_DABS: usize = 1_000_000;
const MAX_OBJECT_STROKES: usize = 4096;
const MAX_OBJECT_STROKE_POINTS: usize = 1_000_000;
const MAX_MASK_IMAGE_EDGE: u32 = 8192;
const MAX_MASK_ASSET_REFS: usize = MAX_LOCAL_MASKS * MAX_MASK_COMPONENTS;
/// Every reference's asset, plus the scene depth's disparity, sky and two
/// normal components.
const MAX_MASK_ASSETS: usize = MAX_MASK_ASSET_REFS + 4;
const MAX_REMOVE_ASSET_REFS: usize = REMOVE_MAX_STROKES * REMOVE_MAX_PATCHES_PER_STROKE;
/// Memory a sidecar may expand to when its mask and retouch assets are decoded; the
/// mask and retouch budgets are checked separately against this one value.
pub(crate) const MAX_DECODED_ASSET_BYTES: u64 = if cfg!(target_os = "android") {
    512 * 1024 * 1024
} else {
    2 * 1024 * 1024 * 1024
};
/// Longest edge, in pixels, of a stored retouch patch.
const MAX_REMOVE_PATCH_EDGE: u32 = 32_768;
/// Decoded bytes per retouch patch pixel: three `u16` scene colour channels plus one
/// `u8` alpha.
const REMOVE_PATCH_BYTES_PER_PIXEL: u64 = 3 * 2 + 1;
const MAX_EDIT_NAME_BYTES: usize = 4096;

/// Whose edits are meant: a photo's own or a virtual copy's, by where they are
/// kept.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SidecarTarget {
    /// Beside the photo file.
    Desktop(PhotoFile),
    /// With a photo in Android's media library, reached through the platform.
    Android(LibraryPhoto),
}

impl SidecarTarget {
    /// The virtual copy, or `None` for the photo's own edits.
    pub const fn copy(&self) -> Option<VirtualCopy> {
        match self {
            Self::Desktop(photo) => photo.copy(),
            Self::Android(photo) => photo.copy,
        }
    }

    /// The version `copy` of the same photo file.
    pub fn with_copy(&self, copy: Option<VirtualCopy>) -> Self {
        match self {
            Self::Desktop(photo) => Self::Desktop(PhotoFile::new(photo.path(), copy)),
            Self::Android(photo) => Self::Android(LibraryPhoto {
                copy,
                ..photo.clone()
            }),
        }
    }

    /// Whether `other` is a version of the same photo file.
    pub fn same_file(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Desktop(photo), Self::Desktop(other)) => photo.path() == other.path(),
            (Self::Android(photo), Self::Android(other)) => {
                photo.raw_uri == other.raw_uri && photo.display_name == other.display_name
            }
            _ => false,
        }
    }

    /// The photo's file name.
    pub fn file_name(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Desktop(photo) => photo
                .path()
                .file_name()
                .unwrap_or(photo.path().as_os_str())
                .to_string_lossy(),
            Self::Android(photo) => photo.display_name.as_str().into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct LensEditState {
    pub enabled: bool,
    pub maker: String,
    pub model: String,
    /// Apply the profile's distortion, scale and lateral chromatic aberration
    /// data. Sidecars written before this option existed apply everything.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub geometry: bool,
    /// Apply the profile's vignetting data.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub vignetting: bool,
    /// What is applied: the profile above, or instead of it, which stays
    /// selected for switching back, hand-set or built-in corrections.
    #[serde(flatten)]
    pub source: LensSource,
}

/// What the Lens Corrections card applies while it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(from = "LensSourceFields", into = "LensSourceFields")]
pub enum LensSource {
    /// The selected Lensfun profile.
    #[default]
    Profile,
    /// Hand-set corrections.
    Manual(ManualLensCorrection),
    /// The correction the photo carries ([`LoadedRaw::embedded_lens_warp`]).
    /// A photo without one, such as one an edit was pasted to, takes the
    /// profile.
    Embedded,
    /// The correction a first open gives the photo: the one it carries when
    /// geometry is corrected, otherwise the profile matched to it. The Library
    /// leaves the choice so on photos it edits without reading them; opening
    /// the photo replaces it with what was chosen.
    Automatic,
}

/// How a [`LensSource`] is stored: the `manual` field sidecars have always
/// had, and `embedded` and `automatic`, written only when set. A file with
/// several, which CalibRaw never writes, keeps the first. Versions that do not
/// know `automatic` read it as a profile without a name.
#[derive(Default, Deserialize, Serialize)]
struct LensSourceFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manual: Option<ManualLensCorrection>,
    #[serde(default, skip_serializing_if = "is_false")]
    embedded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    automatic: bool,
}

impl From<LensSourceFields> for LensSource {
    fn from(fields: LensSourceFields) -> Self {
        match fields {
            LensSourceFields {
                manual: Some(manual),
                ..
            } => Self::Manual(manual),
            LensSourceFields { embedded: true, .. } => Self::Embedded,
            LensSourceFields {
                automatic: true, ..
            } => Self::Automatic,
            LensSourceFields { .. } => Self::Profile,
        }
    }
}

impl From<LensSource> for LensSourceFields {
    fn from(source: LensSource) -> Self {
        match source {
            LensSource::Profile => Self::default(),
            LensSource::Manual(manual) => Self {
                manual: Some(manual),
                ..Self::default()
            },
            LensSource::Embedded => Self {
                embedded: true,
                ..Self::default()
            },
            LensSource::Automatic => Self {
                automatic: true,
                ..Self::default()
            },
        }
    }
}

impl Default for LensEditState {
    fn default() -> Self {
        Self {
            enabled: false,
            maker: String::new(),
            model: String::new(),
            geometry: true,
            vignetting: true,
            source: LensSource::Profile,
        }
    }
}

impl LensEditState {
    /// The lens edit of a photo that has not been opened
    /// ([`LensSource::Automatic`]), under the automatic correction `enabled`
    /// with `corrections`.
    pub fn automatic(enabled: bool, corrections: LensfunCorrections) -> Self {
        Self {
            enabled,
            geometry: corrections.geometry,
            vignetting: corrections.vignetting,
            source: LensSource::Automatic,
            ..Self::default()
        }
    }

    pub fn corrections(&self) -> LensfunCorrections {
        LensfunCorrections {
            geometry: self.geometry,
            vignetting: self.vignetting,
        }
    }

    /// The correction this edit applies to `raw`, if any. A profile missing
    /// from `raw`'s catalog is still requested by name, and an edit without a
    /// lens name uses the catalog's automatic match. Without a Lensfun
    /// database no profile is requested, as the editor shows the photo
    /// (`LensCorrectionState::requested_correction`).
    pub fn requested_correction(&self, raw: &LoadedRaw) -> Option<LensCorrection> {
        if !self.enabled {
            return None;
        }
        match self.source {
            LensSource::Manual(manual) => {
                return (!manual.is_identity()).then_some(LensCorrection::Manual(manual));
            }
            LensSource::Embedded if raw.embedded_lens_warp.is_some() => {
                return Some(LensCorrection::Embedded);
            }
            // The built-in correction corrects only geometry.
            LensSource::Automatic if self.geometry && raw.embedded_lens_warp.is_some() => {
                return Some(LensCorrection::Embedded);
            }
            LensSource::Embedded | LensSource::Automatic | LensSource::Profile => {}
        }
        let catalog = lensfun_catalog(raw);
        if !catalog.available {
            log::warn!(
                "skipping the lens profile {} {}: {}",
                self.maker,
                self.model,
                catalog.status
            );
            return None;
        }
        let lens = catalog
            .lenses
            .into_iter()
            .find(|lens| lens.maker == self.maker && lens.model == self.model)
            .or_else(|| {
                (!self.maker.is_empty() || !self.model.is_empty()).then(|| LensfunLens {
                    maker: self.maker.clone(),
                    model: self.model.clone(),
                    ..LensfunLens::default()
                })
            })
            .or(catalog.auto_match)?;
        Some(LensCorrection::Profile(LensfunLens {
            corrections: self.corrections(),
            ..lens
        }))
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct EditState {
    #[serde(serialize_with = "migrations::older_readers::serialize_exposure")]
    pub exposure: ExposureParams,
    #[serde(default)]
    pub geometry: GeometryTransform,
    /// The saved form of a `CameraProfileChoice`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_profile: Option<PathBuf>,
    /// `camera_profile` is the one new photos start with, which the Library
    /// gave the photo without reading it, so it may not fit the photo's
    /// camera. Opening the photo then takes the automatic profile as a first
    /// open does, without reporting it, and settles the choice. Left out of
    /// files once it is settled, which stay as they were.
    #[serde(default, skip_serializing_if = "is_false")]
    pub camera_profile_unchecked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_lut: Option<LookLut>,
    /// Camera match: off, or on with the look fitted to this photo's own
    /// embedded preview or an image chosen for it, or a fit to come. Presets never change it; a paste
    /// with its category sets whether it is on and its amount
    /// (`transfer_edits`).
    #[serde(flatten)]
    pub camera_match: CameraMatch,
    /// Optional spatial white-balance residual map produced by Auto white
    /// balance on mixed-lighting scenes. Specific to this photo; presets and
    /// copied adjustments do not carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_white_balance: Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>,
    pub masks: Arc<MaskStack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject_refinement: Option<SubjectRefinement>,
    pub lens: LensEditState,
    #[serde(default, skip_serializing_if = "arc_remove_is_empty")]
    pub remove: Arc<RemoveEditState>,
    #[serde(default)]
    pub ai_masks_need_update: bool,
}

impl EditState {
    /// The edit as it renders, with every card that is switched off at rest
    /// (`pipeline::card_switches`): its settings, mask cards and subject
    /// refinement, and the LUT and camera look while their cards are off.
    /// Renderers draw this; saving, history and comparisons keep the edit.
    /// Mask sources develop the edit as stored (`ExposureParams::source_reference`),
    /// so they are made before this is taken.
    pub fn into_applied(mut self) -> Self {
        let stored = self.exposure;
        self.exposure = stored.applied(self.lens.enabled);
        if !stored.card_on(CardSwitch::Lut) {
            self.look_lut = None;
        }
        if !stored.card_on(CardSwitch::CameraMatch) {
            self.camera_match = CameraMatch::Off;
        }
        if !stored.card_on(CardSwitch::Color) {
            self.local_white_balance = None;
        }
        if self.masks.has_cards_off() {
            Arc::make_mut(&mut self.masks).apply_card_switches();
        }
        if self
            .subject_refinement
            .as_ref()
            .is_some_and(|refinement| !refinement.enabled)
        {
            self.subject_refinement = None;
        }
        self
    }
}

fn arc_remove_is_empty(remove: &Arc<RemoveEditState>) -> bool {
    remove.is_empty()
}

pub fn default_edit_state() -> EditState {
    EditState {
        exposure: ExposureParams::scene_referred_default(),
        geometry: GeometryTransform::default(),
        camera_profile: None,
        camera_profile_unchecked: false,
        look_lut: None,
        camera_match: CameraMatch::Off,
        local_white_balance: None,
        masks: Arc::new(MaskStack::default()),
        subject_refinement: None,
        lens: LensEditState::default(),
        remove: Arc::new(RemoveEditState::default()),
        ai_masks_need_update: false,
    }
}

/// The edits a reset leaves the photo with: the defaults a first open gives
/// it. With Camera match on (`camera_match`) that includes Camera match at
/// its default amount: the look `previous` holds, or a fit when the photo is
/// next open, also when `previous` kept the scene rendering of an earlier
/// version, which its look was fitted to; with it off, none.
pub fn reset_edit_state(previous: Option<&EditState>, camera_match: bool) -> EditState {
    let defaults = default_edit_state();
    let camera_match = match previous {
        _ if !camera_match => CameraMatch::Off,
        Some(edits) if edits.exposure.scene_rendering == defaults.exposure.scene_rendering => {
            edits.camera_match.clone().reset()
        }
        _ => CameraMatch::PENDING_DEFAULT,
    };
    EditState {
        camera_match,
        ..defaults
    }
}

/// Whether `edits` hold anything the user edited. The camera look is part of
/// how a photo starts, so a sidecar holding only that opens like a first
/// import that keeps it, unless the user chose the image it matches.
pub fn edit_state_has_adjustments(edits: &EditState) -> bool {
    let default = default_edit_state();
    edits.exposure != default.exposure
        || edits.geometry != default.geometry
        || edits.camera_profile != default.camera_profile
        || edits.look_lut != default.look_lut
        || edits.masks != default.masks
        || edits.subject_refinement != default.subject_refinement
        || edits.lens != default.lens
        || edits.remove != default.remove
        || edits.local_white_balance != default.local_white_balance
        || edits.camera_match.reference_image().is_some()
}

fn synchronize_subject_refinement(edits: &mut EditState) {
    let refinement = edits.subject_refinement.clone().or_else(|| {
        (!edits.masks.subject_refinement.is_empty()).then(|| edits.masks.subject_refinement.clone())
    });
    let refinement = refinement.filter(|refinement| !refinement.is_empty());
    Arc::make_mut(&mut edits.masks).subject_refinement = refinement.clone().unwrap_or_default();
    edits.subject_refinement = refinement;
}

/// Culling metadata is independent of development adjustments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhotoFlag {
    Rejected,
    #[default]
    Unflagged,
    Picked,
}

/// A photo's color label, one of the five Lightroom Classic has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorLabel {
    #[default]
    None,
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorLabel {
    /// The labels with a color, in the order apps list them.
    pub const COLORS: [Self; 5] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    /// Whether the photo has no label.
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// The color's English name; `None` for [`Self::None`].
    pub const fn english_name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Red => Some("Red"),
            Self::Yellow => Some("Yellow"),
            Self::Green => Some("Green"),
            Self::Blue => Some("Blue"),
            Self::Purple => Some("Purple"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct PhotoReview {
    pub flag: PhotoFlag,
    pub rating: u8,
    /// Left out while there is none, so a review without a label is stored as
    /// it was before labels.
    #[serde(skip_serializing_if = "ColorLabel::is_none")]
    pub label: ColorLabel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SidecarMetadata {
    pub review: PhotoReview,
    pub editing_time_ms: u64,
    /// The photo's start; `None` while the sidecar records none.
    pub start: Option<EditFingerprint>,
    /// Whether the edits differ from the photo's start.
    pub edited: bool,
    /// Which edits it holds, to tell later whether it still does.
    pub stored: StoredEdits,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct SidecarDocument {
    format: String,
    schema_version: u32,
    edits: EditState,
    #[serde(default)]
    review: PhotoReview,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    editing_time_ms: u64,
    /// The [`EditFingerprint`] of `edits`. Sidecars written before edit
    /// fingerprints have neither fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edit_fingerprint: Option<EditFingerprint>,
    /// The [`EditFingerprint`] of the photo's start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_fingerprint: Option<EditFingerprint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mask_assets: Vec<SidecarMaskAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mask_asset_refs: Vec<SidecarMaskAssetRef>,
    /// The generated masks of the subject refinement's areas, among
    /// `mask_assets`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    refine_asset_refs: Vec<SidecarRefineAssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_depth: Option<SidecarSceneDepth>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remove_assets: Vec<SidecarRemoveAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remove_asset_refs: Vec<SidecarRemoveAssetRef>,
    #[serde(default, skip_serializing_if = "Snapshots::is_empty")]
    snapshots: Snapshots,
    #[serde(default, skip_serializing_if = "StoredHistory::is_empty")]
    history: StoredHistory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_revision: Option<u64>,
}

const fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Deserialize)]
struct SidecarHeader {
    format: String,
    schema_version: u32,
    /// Collected in the same pass that reads the header.
    #[serde(default)]
    edits: LegacyEdits,
}

/// A grayscale PNG: 8-bit for masks, 16-bit for the scene disparity.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct SidecarMaskAsset {
    pub(crate) width: u32,
    pub(crate) height: u32,
    #[serde(with = "crate::base64_arc_bytes")]
    pub(crate) png: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct SidecarMaskAssetRef {
    pub(crate) mask_index: usize,
    pub(crate) component_index: usize,
    pub(crate) asset_index: usize,
}

/// The generated mask of the subject refinement's area `area_index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct SidecarRefineAssetRef {
    area_index: usize,
    asset_index: usize,
}

/// A `SceneDepth`: its images as mask assets and its camera.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct SidecarSceneDepth {
    /// The 16-bit disparity.
    disparity_asset: usize,
    sky_asset: usize,
    /// The normals' two 8-bit channels.
    normal_assets: [usize; 2],
    /// How `normal_assets` pack unit normals; absent in schemas 5 to 14
    /// (legacy XY encoding).
    #[serde(default, skip_serializing_if = "is_legacy_normal_encoding")]
    normals_encoding: SceneNormalEncoding,
    /// How octahedral normals were derived
    /// (`migrations::scene_depth_normals`).
    #[serde(
        default,
        skip_serializing_if = "migrations::scene_depth_normals::is_left_out"
    )]
    normals_version: u8,
    camera: SceneCamera,
}

fn is_legacy_normal_encoding(encoding: &SceneNormalEncoding) -> bool {
    *encoding == SceneNormalEncoding::LegacyXy
}

struct MaskAssets {
    assets: Vec<SidecarMaskAsset>,
    references: Vec<SidecarMaskAssetRef>,
    refine_references: Vec<SidecarRefineAssetRef>,
    scene_depth: Option<SidecarSceneDepth>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum SidecarRemoveEncoding {
    Scene16f,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct SidecarRemoveAsset {
    width: u32,
    height: u32,
    encoding: SidecarRemoveEncoding,
    #[serde(with = "crate::base64_arc_bytes")]
    rgb_png: Arc<[u8]>,
    #[serde(with = "crate::base64_arc_bytes")]
    alpha_png: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct SidecarRemoveAssetRef {
    stroke_index: usize,
    patch_index: usize,
    asset_index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedSidecar {
    pub edits: EditState,
    pub review: PhotoReview,
    pub editing_time_ms: u64,
    /// The photo's start; `None` while the sidecar records none.
    pub start: Option<EditFingerprint>,
    /// Whether the edits differ from the photo's start.
    pub edited: bool,
    /// Which edits it holds, to tell later whether it still does.
    pub stored: StoredEdits,
    pub snapshots: Snapshots,
    pub history: StoredHistory,
    pub migrated: bool,
}

/// A serialized sidecar.
#[derive(Clone, Debug)]
pub struct EncodedSidecar {
    pub bytes: Vec<u8>,
    /// The edits it holds.
    pub edits: EditFingerprint,
    pub stored: StoredEdits,
    pub history_trimmed: bool,
    /// Whether its edits differ from the photo's start.
    pub edited: bool,
}

#[derive(Debug)]
pub enum SidecarError {
    Io(std::io::Error),
    Invalid(String),
    Unsupported(String),
    Platform(String),
    TooLarge(u64),
}

impl fmt::Display for SidecarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Invalid(message) | Self::Unsupported(message) | Self::Platform(message) => {
                formatter.write_str(message)
            }
            Self::TooLarge(bytes) => write!(
                formatter,
                "sidecar is {bytes} bytes; the safety limit is {MAX_SIDECAR_BYTES} bytes"
            ),
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Invalid(_) | Self::Unsupported(_) | Self::Platform(_) | Self::TooLarge(_) => None,
        }
    }
}

impl From<std::io::Error> for SidecarError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

mod batch_edit;
mod desktop;
mod transfer;

pub use batch_edit::{
    BatchAiDenoise, BatchEdit, BatchLens, BatchNoiseReduction, BatchRotation, ToneShift,
};
pub(crate) use transfer::is_manual_mask_kind;
pub use transfer::{
    adjustment_group_is_edited, transfer_edits, AdjustmentCopySettings, AdjustmentPasteMode,
    EditSelection,
};

pub use desktop::sidecar_path_for_raw;
pub use desktop::{
    ai_denoise_path_for_raw, copy_developed_thumbnail_cache, desktop_sidecar_fingerprint,
    developed_thumbnail_cache_is_fresh, developed_thumbnail_path_for_raw,
    invalidate_developed_thumbnail_cache, is_raw_companion_name, load_developed_thumbnail_cache,
    people_analysis_path_for_raw, remove_desktop_edits, save_developed_thumbnail_cache,
    xmp_sidecar_path_for_raw, RAW_COMPANION_SUFFIXES,
};
use desktop::{path_beside_raw, VERSION_SUFFIXES};

/// `edits` alone, for a photo that starts at the defaults.
pub fn encode(edits: EditState) -> Result<Vec<u8>, SidecarError> {
    encode_with_snapshots(edits, Snapshots::default())
}

fn encode_with_snapshots(edits: EditState, snapshots: Snapshots) -> Result<Vec<u8>, SidecarError> {
    let start = EditFingerprint::of_defaults()?;
    encode_with_review_and_editing_time(edits, PhotoReview::default(), 0, start, snapshots)
        .map(|encoded| encoded.bytes)
}

/// `edits` with the photo's review, editing time, `start` and `snapshots`.
pub fn encode_with_review_and_editing_time(
    edits: EditState,
    review: PhotoReview,
    editing_time_ms: u64,
    start: EditFingerprint,
    snapshots: Snapshots,
) -> Result<EncodedSidecar, SidecarError> {
    encode_document(edits, review, editing_time_ms, start, snapshots, None)
}

fn encode_document(
    mut edits: EditState,
    review: PhotoReview,
    editing_time_ms: u64,
    start: EditFingerprint,
    snapshots: Snapshots,
    history: Option<&History>,
) -> Result<EncodedSidecar, SidecarError> {
    if review.rating > 5 {
        return Err(SidecarError::Invalid(
            "rating must be between 0 and 5".to_owned(),
        ));
    }
    // Keep the original shared masks and retouch data for inheritance:
    // extracting assets below replaces both in the serialized active edit.
    let history = history.filter(|steps| !steps.undo.is_empty() || !steps.redo.is_empty());
    let current = history.map(|_| edits.clone());
    synchronize_subject_refinement(&mut edits);
    validate_edit_state(&edits)?;
    let edit_fingerprint = EditFingerprint::of(&edits)?;
    let edits_schema = migrations::older_readers::schema_version(&edits);
    let schema_version = if history.is_some() {
        SIDECAR_SCHEMA_VERSION
    } else if snapshots.is_empty() {
        edits_schema
    } else {
        edits_schema.max(migrations::older_readers::V17_SCHEMA_VERSION)
    };
    migrations::mixer_hue::leave_out_wide(&mut edits, schema_version);
    let mask_assets = extract_mask_assets(&mut edits)?;
    let (remove_assets, remove_asset_refs) = extract_remove_assets(&mut edits)?;
    let mut document = SidecarDocument {
        format: SIDECAR_FORMAT.to_owned(),
        schema_version,
        edits,
        review,
        editing_time_ms,
        edit_fingerprint: Some(edit_fingerprint),
        start_fingerprint: Some(start),
        mask_assets: mask_assets.assets,
        mask_asset_refs: mask_assets.references,
        refine_asset_refs: mask_assets.refine_references,
        scene_depth: mask_assets.scene_depth,
        remove_assets,
        remove_asset_refs,
        snapshots,
        history: StoredHistory::default(),
        history_revision: None,
    };
    let mut history_trimmed = false;
    if let Some((steps, current)) = history.zip(current) {
        let base = snapshots::serialized_bytes(&document)
            .map_err(|error| SidecarError::Invalid(error.to_string()))?;
        let room = (128 * 1024 * 1024_u64).saturating_sub(base + 128);
        (document.history, history_trimmed) =
            steps.store(&current, edit_fingerprint, room as usize);
        document.history_revision = document.history.revision();
        if document.history.is_empty() {
            let mut saved = encode_document(
                current,
                review,
                editing_time_ms,
                start,
                document.snapshots,
                None,
            )?;
            saved.history_trimmed = true;
            return Ok(saved);
        }
    }
    let mut writer = CappedVec::new(MAX_SIDECAR_BYTES);
    serde_json::to_writer(&mut writer, &document).map_err(|error| {
        if writer.limit_reached {
            SidecarError::TooLarge(MAX_SIDECAR_BYTES + 1)
        } else {
            SidecarError::Invalid(format!("could not serialize edit: {error}"))
        }
    })?;
    Ok(EncodedSidecar {
        bytes: writer.bytes,
        edits: edit_fingerprint,
        stored: StoredEdits::in_sidecar(Some(edit_fingerprint), document.history_revision),
        history_trimmed,
        edited: edit_fingerprint != start,
    })
}

/// A decoded document and, for schemas 1 to 4, where it kept scene depth.
fn decode_versioned_document(
    bytes: &[u8],
    schema_version: u32,
) -> Result<(SidecarDocument, Option<migrations::LegacySceneDepth>), SidecarError> {
    let document = || {
        serde_json::from_slice::<SidecarDocument>(bytes)
            .map_err(|error| SidecarError::Invalid(format!("invalid sidecar JSON: {error}")))
    };
    // Keep each future public schema's decoder and migration in its own match arm so an older
    // layout can never be deserialized as the current schema by accident. Schemas 1 to 4 share
    // one layout, which differs from schema 5 only in where it keeps scene depth.
    match schema_version {
        migrations::older_readers::V1_SCHEMA_VERSION
        | migrations::older_readers::V2_SCHEMA_VERSION
        | migrations::older_readers::V3_SCHEMA_VERSION
        | migrations::older_readers::V4_SCHEMA_VERSION => {
            let mut document = document()?;
            // Their layout has no `scene_depth` object.
            document.scene_depth = None;
            let legacy = serde_json::from_slice(bytes)
                .map_err(|error| SidecarError::Invalid(format!("invalid sidecar JSON: {error}")))?;
            Ok((document, Some(legacy)))
        }
        migrations::older_readers::V5_SCHEMA_VERSION
        | migrations::older_readers::V6_SCHEMA_VERSION
        | migrations::older_readers::V7_SCHEMA_VERSION
        | migrations::older_readers::V8_SCHEMA_VERSION
        | migrations::older_readers::V9_SCHEMA_VERSION
        | migrations::older_readers::V10_SCHEMA_VERSION
        | migrations::older_readers::V11_SCHEMA_VERSION
        | migrations::older_readers::V12_SCHEMA_VERSION
        | migrations::older_readers::V13_SCHEMA_VERSION
        | migrations::older_readers::V14_SCHEMA_VERSION
        | migrations::older_readers::V15_SCHEMA_VERSION
        | migrations::older_readers::V16_SCHEMA_VERSION
        | migrations::older_readers::V17_SCHEMA_VERSION
        | migrations::older_readers::V18_SCHEMA_VERSION
        | migrations::older_readers::V19_SCHEMA_VERSION
        | migrations::older_readers::V20_SCHEMA_VERSION
        | migrations::older_readers::V21_SCHEMA_VERSION
        | migrations::older_readers::V22_SCHEMA_VERSION
        | SIDECAR_SCHEMA_VERSION => Ok((document()?, None)),
        version if version > SIDECAR_SCHEMA_VERSION => Err(SidecarError::Unsupported(format!(
            "sidecar schema {version} is newer than supported schema {SIDECAR_SCHEMA_VERSION}"
        ))),
        version => Err(SidecarError::Unsupported(format!(
            "sidecar schema {version} has no migration path to supported schema {SIDECAR_SCHEMA_VERSION}"
        ))),
    }
}

pub fn decode(bytes: &[u8]) -> Result<LoadedSidecar, SidecarError> {
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(bytes.len() as u64));
    }
    let header: SidecarHeader = serde_json::from_slice(bytes)
        .map_err(|error| SidecarError::Invalid(format!("invalid sidecar JSON: {error}")))?;
    if header.format != SIDECAR_FORMAT {
        return Err(SidecarError::Invalid(
            "not a CalibRaw edit sidecar".to_owned(),
        ));
    }

    let (mut document, legacy_depth) = decode_versioned_document(bytes, header.schema_version)?;
    let legacy_profile_tone_curve = header.edits.profile_tone_curve();
    let legacy_scene_rendering = header.edits.scene_rendering();
    // Mask indices still match the serialized masks here.
    let edits_migrated =
        migrations::migrate_edits(&mut document.edits, header.edits, header.schema_version);
    // Before restoring the assets: older layouts keep depth among them.
    let legacy_depth = legacy_depth
        .map(|legacy| {
            legacy.take_scene_depth(
                &mut document.mask_assets,
                &mut document.mask_asset_refs,
                &document.edits.masks,
            )
        })
        .transpose()?
        .flatten();
    let depth_migrated = legacy_depth.is_some();
    let restored_depth = restore_mask_assets(
        &mut document.edits,
        &document.mask_assets,
        &document.mask_asset_refs,
        &document.refine_asset_refs,
        document.scene_depth.as_ref(),
    )?;
    Arc::make_mut(&mut document.edits.masks).set_scene_depth(restored_depth.depth.or(legacy_depth));
    let depth_model_migrated =
        migrations::scene_depth_model::migrate(&mut document.edits, header.schema_version);
    restore_remove_assets(
        &mut document.edits,
        &document.remove_assets,
        &document.remove_asset_refs,
    )?;

    synchronize_subject_refinement(&mut document.edits);

    validate_edit_state(&document.edits)?;
    document.edits.exposure.sanitize_tone_curves();
    for mask in &mut Arc::make_mut(&mut document.edits.masks).masks {
        mask.adjustments.sanitize_tone_curves();
    }
    validate_edit_state(&document.edits)?;

    let fingerprints = document.edit_fingerprint.zip(document.start_fingerprint);
    let edited = match fingerprints {
        Some((edits, start)) => edits != start,
        None => migrations::edit_fingerprints::edited_without_fingerprints(&document.edits)?,
    };
    let profile_tone_curve_migrated =
        legacy_profile_tone_curve.migrate(&mut document.edits.exposure, edited);
    let scene_rendering_migrated =
        legacy_scene_rendering.migrate_photo(&mut document.edits, edited);
    // Saved at its start, the photo stays there although a later release may
    // fingerprint the same edits differently, or give it other defaults: the
    // start is taken again from the edits as migrated.
    let start = match fingerprints {
        Some((_, start)) if edited => Some(start),
        Some(_) => Some(EditFingerprint::of(&document.edits)?),
        None => None,
    };
    let history_migrated = migrations::persistent_history::needs_rewrite(
        header.schema_version,
        !document.history.is_empty(),
    );
    Ok(LoadedSidecar {
        edits: document.edits,
        review: PhotoReview {
            rating: document.review.rating.min(5),
            ..document.review
        },
        editing_time_ms: document.editing_time_ms,
        start,
        edited,
        stored: StoredEdits::in_sidecar(document.edit_fingerprint, document.history_revision),
        history: document.history,
        snapshots: document.snapshots,
        migrated: history_migrated
            || depth_migrated
            || depth_model_migrated
            || restored_depth.normals_migrated
            || edits_migrated
            || profile_tone_curve_migrated
            || scene_rendering_migrated,
    })
}

mod validation;
pub(crate) use validation::{invalid, validate_image};

fn validate_scene_depth(masks: &MaskStack) -> Result<(), SidecarError> {
    if let Some(depth) = &masks.scene_depth {
        let disparity = depth.disparity();
        validate_image(
            disparity.width(),
            disparity.height(),
            disparity.values().len(),
            1,
        )?;
        for image in scene_depth_images(depth) {
            validate_image(image.width, image.height, image.pixels.len(), 1)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_edit_state(edits: &EditState) -> Result<(), SidecarError> {
    validate_scene_depth(&edits.masks)?;
    validation::validate_edit_state(edits)
}
