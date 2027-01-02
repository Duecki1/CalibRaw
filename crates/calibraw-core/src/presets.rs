//! Presets: named, reusable selections of develop settings.
//!
//! A preset keeps only the categories chosen when it was created, and never
//! data tied to the photo it came from: inpainting, hand-drawn and object
//! masks, generated mask rasters and scene depth. Applying a preset leaves
//! every category it does not include untouched and adds its masks next to
//! the photo's own.
//!
//! Presets live one per file in a folder, so they can be shared by copying
//! files and a damaged file never hides the others.

pub mod xmp;

use crate::file_ops::write_bytes_atomically;
use crate::migrations::{self, LegacyEdits};
use crate::pipeline::{
    AdjustmentGroup, ExposureParams, MaskGeometry, MaskKind, MaskStack, MAX_LOCAL_MASKS,
};
use crate::sidecar::{
    adjustment_group_is_edited, default_edit_state, transfer_edits, validate_edit_state,
    AdjustmentPasteMode, EditSelection, EditState,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const PRESET_SUFFIX: &str = ".calibraw-preset";
/// The newest schema. Bump for every incompatible change to the serialized
/// layout. Schemas 2 to 4 share the layout of schema 1; schema 2 adds the
/// Relight effect, schema 3 the LUT, perspective correction and aspect stretch
/// and schema 4 several lights or sources per effect. Schema 5 holds Relight's scene controls
/// as `relief_scale` and `light_depth` (`migrations::scene_depth_controls`).
/// Schema 6 versions Shadows and mixer Hue, schema 7 negative mixer Saturation,
/// grading Luminance and negative Dehaze (`migrations::mixer_saturation`,
/// `migrations::grading_luminance`, `migrations::negative_dehaze`). Schema 8 restores wide mixer Hue (`migrations::mixer_hue`).
/// Schema 9 orders negative Highlights and protects bright areas in added haze.
/// Schema 10 narrows Whites to the bright end of the scene.
/// Schema 11 adds the Text and Image effects.
/// Schema 12 limits Highlights at middle grey.
/// Schema 14 adds the Glow's Shape style and keeps mixer Hue from pushing the
/// colours ahead of a move. It takes the sidecars' number, which the migrations
/// of both share; schemas 13 and 15 changed sidecars alone.
/// Schema 16 adds the scale of Depth Range masks
/// (`migrations::depth_range_scale`).
/// Schema 19 adds the parametric curve, Text's width, Image's crop and their
/// blend modes; schemas 17 and 18 changed sidecars alone.
/// Schema 20 adds the Surface effect.
/// Presets use the oldest schema that holds them
/// (`migrations::older_readers`).
pub const PRESET_SCHEMA_VERSION: u32 = 20;
pub const DEFAULT_PRESET_GROUP: &str = "User Presets";
pub const MAX_PRESET_NAME_CHARS: usize = 64;
/// Largest preset read or written, including any embedded overlay images.
pub const MAX_PRESET_BYTES: u64 = 4 * 1024 * 1024;

const PRESET_FORMAT: &str = "CalibRaw preset";
const MAX_PRESET_FILES: usize = 4096;
const MAX_FILE_STEM_CHARS: usize = 48;

#[derive(Debug)]
pub enum PresetError {
    Io(std::io::Error),
    Invalid(String),
    Unsupported(String),
    TooLarge(u64),
}

impl fmt::Display for PresetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Invalid(message) | Self::Unsupported(message) => formatter.write_str(message),
            Self::TooLarge(bytes) => write!(
                formatter,
                "preset file is {bytes} bytes; the limit is {MAX_PRESET_BYTES} bytes"
            ),
        }
    }
}

impl std::error::Error for PresetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Invalid(_) | Self::Unsupported(_) | Self::TooLarge(_) => None,
        }
    }
}

impl From<std::io::Error> for PresetError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, PresetError> {
    Err(PresetError::Invalid(message.into()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    name: String,
    group: String,
    selection: EditSelection,
    edits: EditState,
}

impl Preset {
    /// Captures the `selection` categories of `edits` as a preset.
    ///
    /// An empty `group` files the preset under [`DEFAULT_PRESET_GROUP`].
    pub fn new(
        name: &str,
        group: &str,
        selection: EditSelection,
        edits: &EditState,
    ) -> Result<Self, PresetError> {
        Self::captured(name, group, selection, edits, true)
    }

    /// Captures a preset translated from an XMP preset.
    ///
    /// Unlike [`Self::new`], the selection may be empty: an XMP whose settings
    /// CalibRaw cannot translate yet stays listed as a placeholder until a
    /// newer version can translate it.
    pub(crate) fn from_xmp(
        name: &str,
        group: &str,
        selection: EditSelection,
        edits: &EditState,
    ) -> Result<Self, PresetError> {
        Self::captured(name, group, selection, edits, false)
    }

    fn captured(
        name: &str,
        group: &str,
        selection: EditSelection,
        edits: &EditState,
        require_selection: bool,
    ) -> Result<Self, PresetError> {
        let name = normalize_name(name)?;
        let group = normalize_group(group)?;
        if require_selection && selection.is_empty() {
            return invalid("a preset must include at least one setting");
        }
        let mut captured = default_edit_state();
        transfer_edits(&mut captured, edits, selection, AdjustmentPasteMode::Merge);
        captured.masks = Arc::new(portable_masks(&captured.masks));
        captured.subject_refinement = None;
        captured.ai_masks_need_update = false;
        Ok(Self {
            name,
            group,
            selection,
            edits: captured,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    pub fn selection(&self) -> EditSelection {
        self.selection
    }

    /// The captured settings. Categories outside [`Self::selection`] hold defaults.
    pub fn edits(&self) -> &EditState {
        &self.edits
    }

    /// The same preset under a different name or group.
    pub fn renamed(&self, name: &str, group: &str) -> Result<Self, PresetError> {
        Ok(Self {
            name: normalize_name(name)?,
            group: normalize_group(group)?,
            ..self.clone()
        })
    }

    /// Whether this preset would be listed as `name` in `group`. Names are
    /// compared the way they are shown, so case and surrounding spaces do not
    /// make two presets distinct.
    pub fn is_named(&self, name: &str, group: &str) -> bool {
        let group = match normalize_group(group) {
            Ok(group) => group,
            Err(_) => return false,
        };
        self.name.to_lowercase() == name.trim().to_lowercase()
            && self.group.to_lowercase() == group.to_lowercase()
    }

    /// Applies the preset to `destination`.
    ///
    /// Included settings overwrite the destination's, the global effects of
    /// the Effects group too. Masks are added after the destination's own
    /// instead of replacing them. Masks that depend on image content set
    /// `ai_masks_need_update`.
    pub fn apply_to(&self, destination: &mut EditState) {
        let without_masks = EditSelection {
            masks: false,
            ai_masks: false,
            ..self.selection
        };
        transfer_edits(
            destination,
            &self.edits,
            without_masks,
            AdjustmentPasteMode::Merge,
        );

        let preset_masks = &self.edits.masks;
        let added_effects = self.added_global_effects();
        if preset_masks.masks.is_empty() && added_effects.is_empty() {
            return;
        }
        let masks = Arc::make_mut(&mut destination.masks);
        masks.masks.extend(preset_masks.masks.iter().cloned());
        masks.global_effects.extend(added_effects.iter().cloned());
        destination.ai_masks_need_update |=
            !preset_masks.content_dependencies().is_empty() || masks.scene_depth_missing();
    }

    /// Global effects added next to the photo's own: those of a preset saved
    /// while global effects belonged to the masks category. A preset with the
    /// Effects group replaces the photo's global effects instead.
    ///
    /// migration: remove in v2.0.0, with the matching step in
    /// [`Self::decode`]. Listed in `crate::migrations`.
    fn added_global_effects(&self) -> &[crate::pipeline::EffectComponent] {
        if self
            .selection
            .adjustment_groups
            .contains(AdjustmentGroup::Effects)
        {
            &[]
        } else {
            &self.edits.masks.global_effects
        }
    }

    /// The part of the preset an export can apply to a photo as it was
    /// decoded: everything but the camera profile and lens correction, which
    /// need the photo decoded again, and AI masks, which need AI models run.
    /// `None` when nothing else is left.
    pub fn for_export(&self) -> Option<Self> {
        let selection = EditSelection {
            camera_profile: false,
            lens_correction: false,
            ai_masks: false,
            ..self.selection
        };
        if selection.is_empty() {
            return None;
        }
        let mut preset = self.clone();
        preset.selection = selection;
        preset.edits.camera_profile = None;
        preset.edits.lens = crate::sidecar::LensEditState::default();
        preset.edits.subject_refinement = None;
        let masks = Arc::make_mut(&mut preset.edits.masks);
        masks.subject_refinement = Default::default();
        for mask in &mut masks.masks {
            mask.components
                .retain(|component| crate::sidecar::is_manual_mask_kind(component.kind));
        }
        masks.masks.retain(|mask| !mask.components.is_empty());
        Some(preset)
    }

    // A hover preview shows the part of a preset that renders without reloading
    // the photo or running AI models: the adjustment groups, plus masks and
    // effects placed by hand. Camera profile, lens correction, geometry, RAW
    // processing, AI denoise, AI masks and the LUT only take effect when the
    // preset is applied.

    /// Applies the preset's adjustment groups to `exposure` for a hover preview.
    pub fn preview_adjustments_on(&self, exposure: &mut ExposureParams) {
        let ai_denoise_enabled = exposure.ai_denoise_enabled;
        for group in self.selection.adjustment_groups.iter() {
            exposure.copy_group_from(&self.edits.exposure, group);
        }
        exposure.ai_denoise_enabled = ai_denoise_enabled;
    }

    /// Applies the preset's hand-placed masks and global effects to `masks` for
    /// a hover preview, as [`Self::apply_to`] would. Masks with any AI
    /// component are left out. The photo keeps its own global effects when the
    /// preset's need a scene depth this photo does not have yet.
    pub fn preview_masks_on(&self, masks: &mut MaskStack) {
        let preset_masks = &self.edits.masks;
        if self.selection.masks {
            masks.masks.extend(
                preset_masks
                    .masks
                    .iter()
                    .filter(|mask| {
                        mask.components
                            .iter()
                            .all(|component| crate::sidecar::is_manual_mask_kind(component.kind))
                    })
                    .cloned(),
            );
            masks.masks.truncate(MAX_LOCAL_MASKS);
        }

        let mut effects = if self
            .selection
            .adjustment_groups
            .contains(AdjustmentGroup::Effects)
        {
            preset_masks.global_effects.clone()
        } else {
            let mut effects = masks.global_effects.clone();
            effects.extend(self.added_global_effects().iter().cloned());
            effects
        };
        let depth_was_missing = masks.scene_depth_missing();
        std::mem::swap(&mut masks.global_effects, &mut effects);
        if !depth_was_missing && masks.scene_depth_missing() {
            masks.global_effects = effects;
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, PresetError> {
        if self.selection.is_empty() {
            return invalid("a preset must include at least one setting");
        }
        let schema_version = migrations::older_readers::schema_version(&self.edits);
        let mut edits = self.edits.clone();
        migrations::mixer_hue::leave_out_wide(&mut edits, schema_version);
        let document = PresetDocument {
            format: PRESET_FORMAT.to_owned(),
            schema_version,
            name: self.name.clone(),
            group: self.group.clone(),
            selection: self.selection,
            edits,
        };
        let bytes = serde_json::to_vec_pretty(&document)
            .map_err(|error| PresetError::Invalid(format!("could not encode preset: {error}")))?;
        if bytes.len() as u64 > MAX_PRESET_BYTES {
            return Err(PresetError::TooLarge(bytes.len() as u64));
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PresetError> {
        if bytes.len() as u64 > MAX_PRESET_BYTES {
            return Err(PresetError::TooLarge(bytes.len() as u64));
        }
        let header: PresetHeader = serde_json::from_slice(bytes)
            .map_err(|error| PresetError::Invalid(format!("invalid preset JSON: {error}")))?;
        if header.format != PRESET_FORMAT {
            return invalid("not a CalibRaw preset");
        }
        // Keep each future schema's decoder and migration in its own arm so an
        // older layout is never read as the current one by accident. Schemas 1
        // to 4 share one layout.
        let mut document = match header.schema_version {
            migrations::older_readers::V1_SCHEMA_VERSION
            | migrations::older_readers::V2_SCHEMA_VERSION
            | migrations::older_readers::V3_SCHEMA_VERSION
            | migrations::older_readers::V4_SCHEMA_VERSION
            | migrations::older_readers::V5_SCHEMA_VERSION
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
            | PRESET_SCHEMA_VERSION => {
                serde_json::from_slice::<PresetDocument>(bytes).map_err(|error| {
                    PresetError::Invalid(format!("invalid preset JSON: {error}"))
                })?
            }
            version if version > PRESET_SCHEMA_VERSION => {
                return Err(PresetError::Unsupported(format!(
                    "preset schema {version} is newer than supported schema {PRESET_SCHEMA_VERSION}; update CalibRaw to use it"
                )))
            }
            version => {
                return Err(PresetError::Unsupported(format!(
                    "preset schema {version} has no migration path to supported schema {PRESET_SCHEMA_VERSION}"
                )))
            }
        };

        let legacy_profile_tone_curve = header.edits.profile_tone_curve();
        let legacy_scene_rendering = header.edits.scene_rendering();
        // Only a preset with the Effects group carried Effects-card sliders.
        let legacy = if document
            .selection
            .adjustment_groups
            .contains(AdjustmentGroup::Effects)
        {
            header.edits
        } else {
            header.edits.without_global()
        };
        migrations::migrate_edits(&mut document.edits, legacy, header.schema_version);
        // The RAW processing settings hold both choices.
        let raw_processing = document.selection.raw_processing;
        legacy_profile_tone_curve.migrate(&mut document.edits.exposure, raw_processing);
        legacy_scene_rendering.migrate(&mut document.edits.exposure, raw_processing);

        // Rebuild through `new` so a hand-edited file gets the same filtering
        // as a preset created in the app.
        let mut preset = Self::new(
            &document.name,
            &document.group,
            document.selection,
            &document.edits,
        )?;
        // migration: remove in v2.0.0, with `added_global_effects`. Presets
        // saved while global effects belonged to the masks category, up to
        // v1.2, keep them and add them next to the photo's own.
        if document.selection.masks
            && !document
                .selection
                .adjustment_groups
                .contains(AdjustmentGroup::Effects)
        {
            Arc::make_mut(&mut preset.edits.masks).global_effects =
                document.edits.masks.global_effects.clone();
        }
        validate_edit_state(&preset.edits)
            .map_err(|error| PresetError::Invalid(error.to_string()))?;
        preset.edits.exposure.sanitize_tone_curves();
        for mask in &mut Arc::make_mut(&mut preset.edits.masks).masks {
            mask.adjustments.sanitize_tone_curves();
        }
        Ok(preset)
    }
}

#[derive(Deserialize)]
struct PresetHeader {
    format: String,
    schema_version: u32,
    /// Collected in the same pass that reads the header.
    #[serde(default)]
    edits: LegacyEdits,
}

#[derive(Deserialize, Serialize)]
struct PresetDocument {
    format: String,
    schema_version: u32,
    name: String,
    #[serde(default)]
    group: String,
    selection: EditSelection,
    edits: EditState,
}

fn normalize_name(name: &str) -> Result<String, PresetError> {
    let name = name.trim();
    if name.is_empty() {
        return invalid("enter a preset name");
    }
    validate_label(name, "preset name")?;
    Ok(name.to_owned())
}

/// The group a preset is filed under: `group` validated, or [`DEFAULT_PRESET_GROUP`]
/// when it is empty.
fn normalize_group(group: &str) -> Result<String, PresetError> {
    if group.trim().is_empty() {
        return Ok(DEFAULT_PRESET_GROUP.to_owned());
    }
    validate_group_name(group)
}

/// Checks a group name typed by the user and returns it trimmed.
pub fn validate_group_name(name: &str) -> Result<String, PresetError> {
    let name = name.trim();
    if name.is_empty() {
        return invalid("enter a group name");
    }
    validate_label(name, "group name")?;
    Ok(name.to_owned())
}

fn validate_label(label: &str, kind: &str) -> Result<(), PresetError> {
    if label.chars().count() > MAX_PRESET_NAME_CHARS {
        return invalid(format!(
            "the {kind} is longer than {MAX_PRESET_NAME_CHARS} characters"
        ));
    }
    if label.chars().any(char::is_control) {
        return invalid(format!("the {kind} contains control characters"));
    }
    Ok(())
}

/// Whether a mask component can be reproduced on another photo. Brush, path,
/// object and people components follow the content of the photo they were
/// drawn on.
pub fn is_portable_mask_kind(kind: MaskKind) -> bool {
    !matches!(
        kind,
        MaskKind::Brush | MaskKind::Path | MaskKind::Object | MaskKind::Person
    )
}

/// The masks of `masks` that a preset can carry: portable components only,
/// with every raster generated from the source photo removed.
pub fn portable_masks(masks: &MaskStack) -> MaskStack {
    let mut portable = MaskStack {
        masks: masks.masks.clone(),
        global_effects: masks.global_effects.clone(),
        ..MaskStack::default()
    };
    portable.masks.retain_mut(|mask| {
        mask.components
            .retain(|component| is_portable_mask_kind(component.kind));
        for component in &mut mask.components {
            match &mut component.geometry {
                MaskGeometry::Ai { mask, .. } => *mask = None,
                MaskGeometry::DepthRange { depth, source, .. } => {
                    *depth = None;
                    *source = None;
                }
                MaskGeometry::LuminanceRange { source, .. }
                | MaskGeometry::ColorRange { source, .. } => *source = None,
                _ => {}
            }
        }
        !mask.components.is_empty()
    });
    portable
}

/// The categories a new preset from `edits` should include by default: every
/// edited adjustment group, a chosen camera profile, a LUT and any portable masks.
/// Geometry, lens correction and RAW processing are photo-specific and left out.
pub fn suggested_selection(edits: &EditState) -> EditSelection {
    let portable = portable_masks(&edits.masks);
    let has_manual = portable
        .masks
        .iter()
        .flat_map(|mask| &mask.components)
        .any(|component| crate::sidecar::is_manual_mask_kind(component.kind));
    let has_ai = portable
        .masks
        .iter()
        .flat_map(|mask| &mask.components)
        .any(|component| !crate::sidecar::is_manual_mask_kind(component.kind));
    EditSelection {
        adjustment_groups: crate::pipeline::AdjustmentGroup::ALL
            .into_iter()
            .filter(|group| adjustment_group_is_edited(edits, *group))
            .collect(),
        camera_profile: edits.camera_profile.is_some(),
        lut: edits.look_lut.is_some(),
        masks: has_manual,
        ai_masks: has_ai,
        ..EditSelection::default()
    }
}

/// A preset and the file it was read from or saved to.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredPreset {
    pub path: PathBuf,
    pub preset: Preset,
}

#[derive(Debug, Default)]
pub struct PresetFolderContents {
    /// Sorted by group, then name.
    pub presets: Vec<StoredPreset>,
    /// Every group, including empty ones, sorted by name. Groups only named
    /// by a preset are included too.
    pub groups: Vec<String>,
    /// One message per file that could not be read.
    pub failures: Vec<String>,
}

/// Reads every preset in `folder`. A missing folder holds no presets.
pub fn load_preset_folder(folder: &Path) -> Result<PresetFolderContents, PresetError> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PresetFolderContents::default())
        }
        Err(error) => return Err(error.into()),
    };
    let mut contents = PresetFolderContents::default();
    for entry in entries.take(MAX_PRESET_FILES) {
        let path = entry?.path();
        if !is_preset_file(&path) {
            continue;
        }
        let label = path.file_name().unwrap_or_default().to_string_lossy();
        match read_preset_file_for_load(&path) {
            Ok(preset) => contents.presets.push(StoredPreset { path, preset }),
            Err(error) => contents.failures.push(format!("{label}: {error}")),
        }
    }
    contents.presets.sort_by_cached_key(|stored| {
        (
            stored.preset.group.to_lowercase(),
            stored.preset.name.to_lowercase(),
        )
    });
    let stored_groups = read_group_list(folder).unwrap_or_else(|error| {
        contents.failures.push(format!("{GROUPS_FILE}: {error}"));
        Vec::new()
    });
    contents.groups = merge_groups(
        stored_groups.into_iter().chain(
            contents
                .presets
                .iter()
                .map(|stored| stored.preset.group.clone()),
        ),
    );
    Ok(contents)
}

// Groups are stored in a list next to the presets so that a group exists,
// empty or not, until it is deleted. Each preset also names its group, so a
// preset copied in from elsewhere brings its group along.

const GROUPS_FILE: &str = "groups.json";
const GROUPS_FORMAT: &str = "CalibRaw preset groups";
/// Bump for every incompatible change to the group list layout.
const GROUPS_SCHEMA_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
struct GroupsDocument {
    format: String,
    schema_version: u32,
    groups: Vec<String>,
}

/// What happens to the presets of a deleted group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletedGroupPresets {
    /// Keep them under [`DEFAULT_PRESET_GROUP`].
    MoveToDefaultGroup,
    Delete,
}

/// The group in `groups` that `name` refers to. Group names are compared
/// the way they are shown, ignoring case.
pub fn find_group<'g>(groups: &'g [String], name: &str) -> Option<&'g str> {
    groups
        .iter()
        .find(|group| same_group_name(group, name))
        .map(String::as_str)
}

/// Whether two group names mean the same group: equal ignoring case and surrounding
/// spaces.
fn same_group_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// Unique group names, sorted. The first spelling of a name wins.
fn merge_groups(groups: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    for group in groups {
        if find_group(&merged, &group).is_none() {
            merged.push(group);
        }
    }
    merged.sort_by_cached_key(|group| group.to_lowercase());
    merged
}

fn read_group_list(folder: &Path) -> Result<Vec<String>, PresetError> {
    let bytes = match std::fs::read(folder.join(GROUPS_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    if bytes.len() as u64 > MAX_PRESET_BYTES {
        return Err(PresetError::TooLarge(bytes.len() as u64));
    }
    let document: GroupsDocument = serde_json::from_slice(&bytes)
        .map_err(|error| PresetError::Invalid(format!("invalid group list: {error}")))?;
    if document.format != GROUPS_FORMAT {
        return invalid("not a CalibRaw preset group list");
    }
    if document.schema_version != GROUPS_SCHEMA_VERSION {
        return Err(PresetError::Unsupported(format!(
            "group list schema {} is not supported",
            document.schema_version
        )));
    }
    document
        .groups
        .iter()
        .map(|group| validate_group_name(group))
        .collect()
}

fn write_group_list(folder: &Path, groups: Vec<String>) -> Result<(), PresetError> {
    let document = GroupsDocument {
        format: GROUPS_FORMAT.to_owned(),
        schema_version: GROUPS_SCHEMA_VERSION,
        groups: merge_groups(groups),
    };
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| PresetError::Invalid(format!("could not encode groups: {error}")))?;
    write_bytes_atomically(&folder.join(GROUPS_FILE), &bytes)?;
    Ok(())
}

/// Adds a group to `folder` and returns its name. When a group with that
/// name exists, ignoring case, nothing changes and its name is returned.
pub fn create_group(folder: &Path, name: &str) -> Result<String, PresetError> {
    let name = validate_group_name(name)?;
    let contents = load_preset_folder(folder)?;
    if let Some(existing) = find_group(&contents.groups, &name) {
        return Ok(existing.to_owned());
    }
    let mut groups = contents.groups;
    groups.push(name.clone());
    write_group_list(folder, groups)?;
    Ok(name)
}

/// Renames a group and moves its presets along. Returns the new name.
pub fn rename_group(folder: &Path, old: &str, new: &str) -> Result<String, PresetError> {
    let new = validate_group_name(new)?;
    let contents = load_preset_folder(folder)?;
    let Some(old) = find_group(&contents.groups, old).map(str::to_owned) else {
        return invalid(format!("the group “{}” no longer exists", old.trim()));
    };
    if let Some(existing) = find_group(&contents.groups, &new) {
        if existing != old {
            return invalid(format!("a group named “{existing}” already exists"));
        }
    }
    for stored in &contents.presets {
        if same_group_name(&old, stored.preset.group()) {
            let renamed = stored.preset.renamed(stored.preset.name(), &new)?;
            write_preset_file(&stored.path, &renamed)?;
        }
    }
    let groups = contents
        .groups
        .into_iter()
        .map(|group| if group == old { new.clone() } else { group })
        .collect();
    write_group_list(folder, groups)?;
    Ok(new)
}

/// Deletes a group, and either deletes its presets or moves them to
/// [`DEFAULT_PRESET_GROUP`].
pub fn delete_group(
    folder: &Path,
    name: &str,
    presets: DeletedGroupPresets,
) -> Result<(), PresetError> {
    let contents = load_preset_folder(folder)?;
    let Some(group) = find_group(&contents.groups, name).map(str::to_owned) else {
        return Ok(());
    };
    let moves_to_itself = same_group_name(&group, DEFAULT_PRESET_GROUP);
    if presets == DeletedGroupPresets::MoveToDefaultGroup && moves_to_itself {
        return invalid(format!(
            "presets cannot be moved out of “{DEFAULT_PRESET_GROUP}” into itself"
        ));
    }
    let mut moved_any = false;
    for stored in &contents.presets {
        if !same_group_name(&group, stored.preset.group()) {
            continue;
        }
        match presets {
            DeletedGroupPresets::Delete => std::fs::remove_file(&stored.path)?,
            DeletedGroupPresets::MoveToDefaultGroup => {
                let moved = stored.preset.renamed(stored.preset.name(), "")?;
                write_preset_file(&stored.path, &moved)?;
                moved_any = true;
            }
        }
    }
    let mut groups: Vec<String> = contents
        .groups
        .into_iter()
        .filter(|existing| *existing != group)
        .collect();
    if moved_any {
        groups.push(DEFAULT_PRESET_GROUP.to_owned());
    }
    write_group_list(folder, groups)
}

/// Whether `path` names a preset file in the preset folder: a native
/// `.calibraw-preset` or an `.xmp` preset.
pub fn is_preset_file(path: &Path) -> bool {
    is_native_preset_file(path) || (!is_hidden(path) && xmp::is_xmp_preset_file(path))
}

/// Whether `path` names a native CalibRaw preset file.
pub fn is_native_preset_file(path: &Path) -> bool {
    !is_hidden(path)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(PRESET_SUFFIX))
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_none_or(|name| name.starts_with('.'))
}

/// Reads a native CalibRaw preset from `path`.
pub fn read_preset_file(path: &Path) -> Result<Preset, PresetError> {
    Preset::decode(&read_preset_bytes(path)?)
}

fn read_preset_file_for_load(path: &Path) -> Result<Preset, PresetError> {
    if xmp::is_xmp_preset_file(path) {
        xmp::read_xmp_preset_file(path).map(|(import, _)| import.preset)
    } else {
        read_preset_file(path)
    }
}

pub(crate) fn read_preset_bytes(path: &Path) -> Result<Vec<u8>, PresetError> {
    let file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    if length > MAX_PRESET_BYTES {
        return Err(PresetError::TooLarge(length));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(MAX_PRESET_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Writes `preset` to `path`, replacing any file there. A native preset is
/// encoded as JSON; an XMP preset keeps its settings and only has its name
/// and group labels rewritten.
pub fn write_preset_file(path: &Path, preset: &Preset) -> Result<(), PresetError> {
    export_preset_file(path, path, preset)
}

/// Saves `preset` as a new native preset file in `folder` and returns its
/// path. The file name is derived from the group and name and never replaces
/// another file.
pub fn save_new_preset(folder: &Path, preset: &Preset) -> Result<PathBuf, PresetError> {
    let path = unused_preset_path(folder, preset, PRESET_SUFFIX)?;
    write_bytes_atomically(&path, &preset.encode()?)?;
    Ok(path)
}

/// Saves a copy of the XMP preset `source` in `folder` and returns its path.
/// The copy has the preset's current name and group, and never replaces
/// another file.
pub fn save_new_xmp_preset(
    folder: &Path,
    preset: &Preset,
    source: &[u8],
) -> Result<PathBuf, PresetError> {
    let path = unused_preset_path(folder, preset, xmp::XMP_PRESET_SUFFIX)?;
    let bytes = xmp::rewrite_xmp_labels(source, preset.name(), preset.group())?;
    write_bytes_atomically(&path, &bytes)?;
    Ok(path)
}

/// Copies the preset file `source` to `destination` in the same format, with
/// the preset's current name and group. An XMP preset keeps all of its
/// settings.
pub fn export_preset_file(
    source: &Path,
    destination: &Path,
    preset: &Preset,
) -> Result<(), PresetError> {
    let bytes = if xmp::is_xmp_preset_file(source) {
        xmp::rewrite_xmp_labels(&read_preset_bytes(source)?, preset.name(), preset.group())?
    } else {
        preset.encode()?
    };
    write_bytes_atomically(destination, &bytes)?;
    Ok(())
}

fn unused_preset_path(
    folder: &Path,
    preset: &Preset,
    extension: &str,
) -> Result<PathBuf, PresetError> {
    let stem = preset_file_stem(preset);
    (1..=MAX_PRESET_FILES)
        .map(|index| {
            let suffix = if index == 1 {
                extension.to_owned()
            } else {
                format!("-{index}{extension}")
            };
            folder.join(format!("{stem}{suffix}"))
        })
        .find(|path| !path.exists())
        .ok_or_else(|| PresetError::Invalid("too many presets with the same name".to_owned()))
}

fn preset_file_stem(preset: &Preset) -> String {
    let mut stem = String::new();
    for character in format!("{} {}", preset.group, preset.name).chars() {
        if character.is_alphanumeric() {
            stem.extend(character.to_lowercase());
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem: String = stem.chars().take(MAX_FILE_STEM_CHARS).collect();
    let stem = stem.trim_end_matches('-');
    if stem.is_empty() {
        "preset".to_owned()
    } else {
        stem.to_owned()
    }
}
