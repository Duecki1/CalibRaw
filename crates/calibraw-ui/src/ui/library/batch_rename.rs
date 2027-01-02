//! Renaming photos after a template, one of the changes of the Batch edit
//! dialog: the template with its controls, and the worker that renames.
//!
//! Files of one folder that share a name, such as a RAW and its JPEG, are one
//! photo here: they get the same new name and keep their extensions.

use super::*;
use crate::export_naming::{
    render_name_template, ExportNameContext, MAX_EXPORT_NAME_TEMPLATE_CHARS,
};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{load_raw_display_metadata, RawDisplayMetadata};
use crate::sidecar::BatchEdit;
use crate::ui::soft_keyboard::add_number_field;

/// The placeholders offered; a template knows them in any case.
const PLACEHOLDERS: [&str; 6] = [
    "{OriginalName}",
    "{Number}",
    "{DateTaken}",
    "{ISO}",
    "{ShutterSpeed}",
    "{FocalLength}",
];
/// Numbers are padded with zeros to at least this many digits, so that file
/// names sort in their order.
const MIN_NUMBER_DIGITS: usize = 3;
const MAX_FIRST_NUMBER: usize = 999_999;
/// The last suffix tried for a photo that has to make room for another one.
const LAST_PARKING_SUFFIX: u32 = 9;

/// What photos are named after.
#[derive(Clone, Debug)]
pub(super) struct RenameTemplate {
    template: String,
    /// The `{Number}` of the first photo.
    first_number: usize,
}

impl Default for RenameTemplate {
    fn default() -> Self {
        Self {
            template: "{OriginalName}-{Number}".to_owned(),
            first_number: 1,
        }
    }
}

impl RenameTemplate {
    /// Whether one of `placeholders`, in lower case, is part of the template.
    fn uses(&self, placeholders: &[&str]) -> bool {
        let mut used = false;
        // An invalid template reports its error where it makes a name.
        let _ = render_name_template(&self.template, |token| {
            used |= placeholders.contains(&token);
            Some(String::new())
        });
        used
    }

    /// The name without extension of the photo `original`, the one at `index`
    /// of `photos`.
    fn stem(
        &self,
        original: &str,
        metadata: RawDisplayMetadata,
        index: usize,
        photos: usize,
    ) -> Result<String, String> {
        let last = self.first_number + photos.saturating_sub(1);
        let digits = last.to_string().len().max(MIN_NUMBER_DIGITS);
        let date_taken = date_taken(metadata.taken_seconds);
        let context = ExportNameContext::from_display_metadata(original, Some(metadata), None);
        let stem = render_name_template(&self.template, |token| match token {
            "number" => Some(format!("{:0digits$}", self.first_number + index)),
            "datetaken" => Some(date_taken.clone()),
            // Dates of an export, which a photo's name has no use for.
            "currentdate" | "editeddate" => None,
            _ => context.value(token),
        })?;
        if !self.uses(&["originalname", "number"]) {
            return Err(tr_fmt(
                "Add {number} or {original_name} to give every photo its own name.",
                &[
                    ("number", &"{Number}"),
                    ("original_name", &"{OriginalName}"),
                ],
            ));
        }
        Ok(stem)
    }
}

/// The day a photo was taken, from [`LibraryAssetMetadata::taken_seconds`]:
/// the time its camera showed, counted as if that were UTC.
fn date_taken(taken_seconds: u64) -> String {
    i64::try_from(taken_seconds)
        .ok()
        .filter(|&seconds| seconds != 0)
        .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
        .map_or_else(
            || "unknown".to_owned(),
            |time| time.strftime("%Y-%m-%d").to_string(),
        )
}

/// The controls of `template` and what it names the first of `assets`. Returns
/// whether it can name them.
pub(super) fn show_rename_controls(
    ui: &mut Ui,
    template: &mut RenameTemplate,
    assets: &[LibraryAsset],
) -> bool {
    let Some(first) = assets.first() else {
        return false;
    };
    ui.add(
        moduwu_design::singleline_text_edit(&mut template.template)
            .id_salt("library-rename-template")
            .char_limit(MAX_EXPORT_NAME_TEMPLATE_CHARS)
            .desired_width(f32::INFINITY)
            .hint_text(tr("File name")),
    );
    ui.horizontal_wrapped(|ui| {
        for placeholder in PLACEHOLDERS {
            if moduwu_design::chip(ui, placeholder, false).clicked() {
                template.template.push_str(placeholder);
            }
        }
    });
    if template.uses(&["number"]) {
        moduwu_design::property_row(ui, tr("First number"), |ui| {
            add_number_field(
                ui,
                moduwu_design::NumberField::new(&mut template.first_number, 0..=MAX_FIRST_NUMBER)
                    .id_salt("library-rename-first-number"),
            );
        });
    }
    let photos = assets.iter().map(pair_key).collect::<HashSet<_>>().len();
    let (original, extension) = split_name(&first.display_name);
    let stem = template.stem(original, known_metadata(first), 0, photos);
    // The dialog's columns would spread the letters of a line that wraps.
    ui.vertical(|ui| match &stem {
        Ok(stem) => ui.weak(format!("{} → {stem}{extension}", first.display_name)),
        Err(error) => ui.colored_label(ui.visuals().error_fg_color, error),
    });
    stem.is_ok()
}

/// A file name's stem, and its extension with the dot.
fn split_name(name: &str) -> (&str, &str) {
    name.rfind('.')
        .filter(|&dot| dot > 0)
        .map_or((name, ""), |dot| name.split_at(dot))
}

/// What the library has read of the photo's capture settings so far.
fn known_metadata(asset: &LibraryAsset) -> RawDisplayMetadata {
    let metadata = &asset.metadata;
    RawDisplayMetadata {
        iso_speed: metadata.iso_speed,
        shutter_seconds: metadata.shutter_seconds,
        focal_length: metadata.focal_length,
        taken_seconds: metadata.taken_seconds,
        ..RawDisplayMetadata::default()
    }
}

/// The photo's capture settings, read from its file where the library has not
/// done that yet.
fn capture_metadata(asset: &LibraryAsset, platform: &dyn Platform) -> RawDisplayMetadata {
    let known = known_metadata(asset);
    if known.taken_seconds != 0 || known.iso_speed > 0.0 {
        return known;
    }
    let read = match &asset.locator {
        SidecarTarget::Desktop(photo) => {
            load_raw_display_metadata(photo.path()).map_err(|error| format!("{error:#}"))
        }
        SidecarTarget::Android(photo) => {
            platform.load_library_display_metadata(&photo.raw_uri, &photo.display_name)
        }
    };
    read.unwrap_or_else(|error| {
        log::warn!(
            "could not read what to name {} after: {error}",
            asset.display_name
        );
        known
    })
}

/// A [`pair_key`]: the folder, and the name in lower case, by which some file
/// systems tell files apart.
type NameKey = (String, String);

/// The files that share a folder and a name, and so their new name.
struct RenamedPhoto {
    /// Of the name the files have now.
    key: NameKey,
    /// At least the one it was made for.
    files: Vec<RenamedFile>,
}

struct RenamedFile {
    asset: LibraryAsset,
    /// Where the file is now.
    target: SidecarTarget,
}

impl RenamedPhoto {
    /// The photos `assets` are versions or files of, in their order.
    fn all(assets: &[LibraryAsset]) -> Vec<Self> {
        let mut photos: Vec<Self> = Vec::new();
        let mut by_key = HashMap::new();
        let mut files = HashSet::new();
        for asset in assets {
            let target = asset.locator.with_copy(None);
            if !files.insert(LibraryAssetId::from(&target)) {
                continue;
            }
            let key = pair_key(asset);
            let index = *by_key.entry(key.clone()).or_insert(photos.len());
            if index == photos.len() {
                photos.push(Self {
                    key,
                    files: Vec::new(),
                });
            }
            photos[index].files.push(RenamedFile {
                asset: asset.clone(),
                target,
            });
        }
        photos
    }

    /// The name it had before the batch.
    fn original_stem(&self) -> &str {
        split_name(&self.files[0].asset.display_name).0
    }

    /// The name of its first file now.
    fn file_name(&self) -> String {
        self.files[0].target.file_name().into_owned()
    }

    fn is_named(&self, stem: &str) -> bool {
        self.files
            .iter()
            .all(|file| split_name(&file.target.file_name()).0 == stem)
    }

    /// Names all its files `stem`, or none.
    fn rename(&mut self, stem: &str, platform: &dyn Platform) -> Result<(), String> {
        let previous: Vec<_> = self
            .files
            .iter()
            .map(|file| file.target.file_name().into_owned())
            .collect();
        for (index, name) in previous.iter().enumerate() {
            let name = format!("{stem}{}", split_name(name).1);
            match rename_photo_file(&self.files[index].target, &name, platform) {
                Ok(renamed) => self.files[index].target = renamed,
                Err(error) => {
                    for (file, name) in self.files[..index].iter_mut().zip(&previous) {
                        match rename_photo_file(&file.target, name, platform) {
                            Ok(restored) => file.target = restored,
                            Err(error) => log::warn!("could not restore the name {name}: {error}"),
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

/// The photos to rename, and which names photos have meanwhile.
struct RenameBatch {
    photos: Vec<RenamedPhoto>,
    /// Which of `photos` has each name.
    holders: HashMap<NameKey, usize>,
    /// [`LibraryState::names_of_others`]
    others: HashMap<NameKey, String>,
    platform: Arc<dyn Platform>,
}

impl RenameBatch {
    fn new(
        photos: Vec<RenamedPhoto>,
        others: HashMap<NameKey, String>,
        platform: Arc<dyn Platform>,
    ) -> Self {
        let holders = photos
            .iter()
            .enumerate()
            .map(|(index, photo)| (photo.key.clone(), index))
            .collect();
        Self {
            photos,
            holders,
            others,
            platform,
        }
    }

    /// Names all files of the photo `index` `stem`, or none. It refuses the
    /// name of another photo, whatever that one's extension: the two would
    /// count as one photo and share an XMP sidecar.
    fn rename(&mut self, index: usize, stem: &str) -> Result<(), String> {
        let photo = &self.photos[index];
        let key = (photo.key.0.clone(), stem.to_lowercase());
        let in_batch = self.holders.get(&key).filter(|&&other| other != index);
        let holder = if let Some(&other) = in_batch {
            Some(self.photos[other].file_name())
        } else if key == pair_key(&photo.files[0].asset) {
            // It had the name before, perhaps with files outside the batch.
            None
        } else {
            self.others.get(&key).cloned()
        };
        if let Some(holder) = holder {
            return Err(tr_fmt(
                "{destination_raw} already exists.",
                &[("destination_raw", &holder)],
            ));
        }
        let photo = &mut self.photos[index];
        photo.rename(stem, &*self.platform)?;
        let before = std::mem::replace(&mut photo.key, key.clone());
        self.holders.remove(&before);
        self.holders.insert(key, index);
        Ok(())
    }
}

/// Gives the photo file `target` and what belongs to it the `name`. Returns
/// where it is then.
fn rename_photo_file(
    target: &SidecarTarget,
    name: &str,
    platform: &dyn Platform,
) -> Result<SidecarTarget, String> {
    if target.file_name() == name {
        return Ok(target.clone());
    }
    match target {
        SidecarTarget::Desktop(photo) => rename_raw_bundle(photo.path(), name)
            .map(|renamed| SidecarTarget::Desktop(PhotoFile::original(renamed))),
        SidecarTarget::Android(photo) => platform
            .rename_library_document(&photo.raw_uri, &photo.display_name, name)
            .map(|raw_uri| {
                SidecarTarget::Android(LibraryPhoto {
                    raw_uri,
                    display_name: name.to_owned(),
                    copy: None,
                })
            }),
    }
}

/// One photo to rename, by its index.
struct RenameStep {
    photo: usize,
    /// The photo that holds its new name and gets its own only later, because
    /// their names go round in a circle. Often the photo itself, when its name
    /// only changes case.
    make_room: Option<usize>,
}

/// The order in which every name is free before another photo takes it. `names`
/// holds the [`RenamedPhoto::key`] of each photo, now and then.
fn rename_order(names: &[[NameKey; 2]]) -> Vec<RenameStep> {
    let holders: HashMap<_, _> = names
        .iter()
        .enumerate()
        .map(|(index, [now, _])| (now, index))
        .collect();
    // The start of the chain each photo was placed in.
    let mut placed = vec![None; names.len()];
    let mut order = Vec::with_capacity(names.len());
    for start in 0..names.len() {
        // Each photo waits for the next one, which holds its new name.
        let mut chain = Vec::new();
        let mut next = Some(start);
        while let Some(index) = next.filter(|&index| placed[index].is_none()) {
            placed[index] = Some(start);
            chain.push(index);
            next = holders.get(&names[index][1]).copied();
        }
        let mut make_room = next.filter(|&index| placed[index] == Some(start));
        order.extend(chain.into_iter().rev().map(|photo| RenameStep {
            photo,
            make_room: make_room.take(),
        }));
    }
    order
}

#[derive(Default)]
struct RenameOutcome {
    /// Where each renamed photo file is now.
    renamed: HashMap<LibraryAssetId, SidecarTarget>,
    completed: usize,
    failures: Vec<String>,
    /// The person stopped it, perhaps after the last photo.
    cancelled: bool,
}

/// Renames the photos of `batch` after `template` until `steps` are cancelled.
/// A photo whose new name another one has keeps its own, or the one it made
/// room under where its own is taken by then.
fn rename_photos(
    mut batch: RenameBatch,
    template: &RenameTemplate,
    steps: &JobSteps,
) -> RenameOutcome {
    let mut outcome = RenameOutcome::default();
    let from_capture = template.uses(&["datetaken", "iso", "shutterspeed", "focallength"]);
    let count = batch.photos.len();
    let mut stems = Vec::with_capacity(count);
    for (index, photo) in batch.photos.iter().enumerate() {
        if steps.cancelled() {
            outcome.cancelled = true;
            return outcome;
        }
        let metadata = if from_capture {
            capture_metadata(&photo.files[0].asset, &*batch.platform)
        } else {
            RawDisplayMetadata::default()
        };
        match template.stem(photo.original_stem(), metadata, index, count) {
            Ok(stem) => stems.push(stem),
            Err(error) => {
                outcome.failures.push(error);
                return outcome;
            }
        }
    }

    let names: Vec<_> = batch
        .photos
        .iter()
        .zip(&stems)
        .map(|(photo, stem)| {
            let new = (photo.key.0.clone(), stem.to_lowercase());
            [photo.key.clone(), new]
        })
        .collect();
    let used: HashSet<_> = names.iter().flatten().map(|(_, stem)| stem).collect();
    let mut parked = None;
    for step in steps.each(rename_order(&names)) {
        let circle = step
            .make_room
            .filter(|&other| !batch.photos[other].is_named(&stems[other]));
        if let Some(other) = circle {
            let stem = &stems[other];
            let found_room = (2..=LAST_PARKING_SUFFIX)
                .map(|suffix| format!("{stem}-{suffix}"))
                // The batch may need the name itself.
                .filter(|name| !used.contains(&name.to_lowercase()))
                .any(|name| batch.rename(other, &name).is_ok());
            parked = found_room.then_some(other);
        }
        parked = parked.filter(|&other| other != step.photo);
        outcome.rename(&mut batch, step.photo, &stems[step.photo]);
    }
    outcome.cancelled = steps.cancelled();
    // Its turn never came, but its new name may be free already.
    if let Some(other) = parked {
        outcome.rename(&mut batch, other, &stems[other]);
    }
    outcome.renamed = batch
        .photos
        .into_iter()
        .flat_map(|photo| photo.files)
        .map(|file| {
            (
                LibraryAssetId::from(&file.asset.locator.with_copy(None)),
                file.target,
            )
        })
        .collect();
    outcome
}

impl RenameOutcome {
    fn rename(&mut self, batch: &mut RenameBatch, index: usize, stem: &str) {
        let Err(error) = batch.rename(index, stem) else {
            self.completed += 1;
            return;
        };
        let photo = &batch.photos[index];
        if photo.file_name() != photo.files[0].asset.display_name {
            // It made room for another photo, which may not have moved there.
            let original = photo.original_stem().to_owned();
            if let Err(error) = batch.rename(index, &original) {
                log::debug!("a photo keeps the name it made room under: {error}");
            }
        }
        let photo = &batch.photos[index];
        let name = &photo.files[0].asset.display_name;
        let now = photo.file_name();
        self.failures.push(if now == *name {
            format!("{name}: {error}")
        } else {
            format!("{name} → {now}: {error}")
        });
    }

    /// `photo` under the name it has now.
    fn follow(&self, photo: &SidecarTarget) -> SidecarTarget {
        self.renamed
            .get(&LibraryAssetId::from(&photo.with_copy(None)))
            .map_or_else(|| photo.clone(), |renamed| renamed.with_copy(photo.copy()))
    }

    fn status(&self, total: usize) -> String {
        let completed = &self.completed;
        let mut details = self.failures.clone();
        note_cancelled(&mut details, self.cancelled);
        if !details.is_empty() {
            let details = details.join(" · ");
            tr_fmt(
                "Renamed {completed} of {total} photos. {details}",
                &[
                    ("completed", completed),
                    ("total", &total),
                    ("details", &details),
                ],
            )
        } else if *completed == 1 {
            tr_fmt("Renamed {count} photo.", &[("count", completed)])
        } else {
            tr_fmt("Renamed {count} photos.", &[("count", completed)])
        }
    }
}

/// Renames the photos of `assets` after `template`, then applies `edit` to
/// `assets`. A JPEG the library hides behind its RAW is renamed with it. The
/// open photo is closed for that and opened again.
pub(super) fn start_batch_rename(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    template: RenameTemplate,
    edit: BatchEdit,
) {
    let mut files = assets.clone();
    files.extend(app.library.hidden_companions_of(&assets));
    let others = app.library.names_of_others(&files);
    let photos = RenamedPhoto::all(&files);
    let open = photos
        .iter()
        .flat_map(|photo| &photo.files)
        .find_map(|file| app.close_open_version_of(&file.target));
    if open.is_some() {
        app.develop.current_path = None;
    }
    let total = photos.len();
    let batch = RenameBatch::new(photos, others, Arc::clone(&app.library.platform));
    app.start_library_steps(
        LibraryJob::Rename,
        total,
        move |steps| rename_photos(batch, &template, steps),
        move |app, frame, ctx, outcome| {
            let follow = |asset: &LibraryAsset| {
                renamed_library_asset(asset, &outcome.follow(&asset.locator))
            };
            if let Some(clipboard) = app.library.image_clipboard.as_mut() {
                for copied in &mut clipboard.assets {
                    *copied = follow(copied);
                }
            }
            app.library.clear_selection();
            app.library.refresh(ctx);
            app.library.report(outcome.status(total));
            let open = open.map(|photo| outcome.follow(&photo));
            if !outcome.cancelled && !edit.is_empty() {
                let assets = assets.iter().map(follow).collect();
                start_transfer_then_open(app, assets, LibraryTransfer::Batch(edit), open, frame);
            } else if let Some(photo) = open {
                app.reopen_photo(photo, frame);
            }
        },
    );
}
