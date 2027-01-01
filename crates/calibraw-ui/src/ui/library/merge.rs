use super::*;
use crate::app::{AiConsentAnswer, AiConsentCheck, AiConsentRequester, ErrorKind};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{is_camera_raw_path, LoadedRaw};
use crate::services::ai_denoise::{install_ai_denoise, AiDenoiseStatus};
use crate::ui::background_tasks::{BackgroundTaskId, BackgroundTaskView};
use anyhow::{Context, Result};
use calibraw_ai::{AiDownloads, AiFeature};
use calibraw_gpu::pipeline::panorama::ProjectionChoice;
use calibraw_gpu::pipeline::stack::StackBlend;
use calibraw_gpu::pipeline::{
    denoise_burst, merge_hdr_bracket, merge_panorama, stack_exposures, stack_focus, Development,
    MergeJob, MergeOptions, MergePhotos, MergeStep, PanoramaOptions, PhotoWork, SourceDenoiser,
};
use egui_phosphor::bold;
use moduwu_design::{Glyph, Icon};
use std::cell::OnceCell;
use std::ffi::OsString;
use std::fs::File;

/// Library actions that merge several photos into one TIFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MergeKind {
    Hdr,
    FocusStack,
    Panorama,
    LongExposure,
    StarTrails,
    BurstDenoise,
}

impl MergeKind {
    /// In the order the menus list them.
    pub(super) const ALL: [Self; 6] = [
        Self::Hdr,
        Self::FocusStack,
        Self::Panorama,
        Self::LongExposure,
        Self::StarTrails,
        Self::BurstDenoise,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Hdr => tr("HDR merge"),
            Self::FocusStack => tr("Focus stack"),
            Self::Panorama => tr("Panorama"),
            Self::LongExposure => tr("Long exposure"),
            Self::StarTrails => tr("Star trails"),
            Self::BurstDenoise => tr("Burst denoise"),
        }
    }

    pub(super) fn icon(self) -> Glyph<'static> {
        match self {
            Self::Hdr => Icon::Layers.into(),
            Self::FocusStack => Icon::FocusStack.into(),
            Self::Panorama => Icon::Panorama.into(),
            Self::LongExposure => bold::TIMER.into(),
            Self::StarTrails => bold::SHOOTING_STAR.into(),
            Self::BurstDenoise => Icon::Grain.into(),
        }
    }

    /// The tooltip of its menu entry.
    pub(super) fn help(self) -> &'static str {
        match self {
            Self::Hdr => {
                tr("Auto-align and merge RAW exposures into an editable 32-bit float TIFF")
            }
            Self::FocusStack => tr("Auto-align photos focused at different distances and combine their sharpest parts into an editable TIFF"),
            Self::Panorama => tr("Auto-align overlapping photos shot from one spot and stitch them into an editable TIFF"),
            Self::LongExposure => tr("Merge photos shot from a tripod into one long exposure, as an editable TIFF"),
            Self::StarTrails => tr("Merge night sky photos shot from a tripod into star trails, as an editable TIFF"),
            Self::BurstDenoise => tr("Auto-align RAW photos of one burst and average out their noise into an editable 32-bit float TIFF"),
        }
    }

    pub(crate) fn error_kind(self) -> ErrorKind {
        match self {
            Self::Hdr => ErrorKind::HdrMerge,
            Self::FocusStack => ErrorKind::FocusStack,
            Self::Panorama => ErrorKind::Panorama,
            Self::LongExposure => ErrorKind::LongExposure,
            Self::StarTrails => ErrorKind::StarTrails,
            Self::BurstDenoise => ErrorKind::BurstDenoise,
        }
    }

    /// Appended to the first source's file stem.
    fn file_suffix(self) -> &'static str {
        match self {
            Self::Hdr => "HDR",
            Self::FocusStack => "FocusStack",
            Self::Panorama => "Pano",
            Self::LongExposure => "LongExposure",
            Self::StarTrails => "StarTrails",
            Self::BurstDenoise => "BurstDenoise",
        }
    }

    /// Whether the dialog offers Auto-align. A panorama is always aligned: its frames are
    /// taken from different directions. Aligning on the stars would cancel their trails.
    fn offers_align(self) -> bool {
        !matches!(self, Self::Panorama | Self::StarTrails)
    }

    /// Whether the dialog offers Deghost, for merges whose photos should show the same.
    fn offers_deghost(self) -> bool {
        matches!(self, Self::Hdr | Self::BurstDenoise)
    }

    /// Whether the dialog offers AI denoise, which takes too long for the hundreds of
    /// photos a long exposure or star trails can have.
    fn offers_ai_denoise(self) -> bool {
        !matches!(self, Self::LongExposure | Self::StarTrails)
    }
}

/// What the dialog of one kind of merge chose, which opens it again until CalibRaw quits.
/// A choice the dialog does not offer keeps its initial value.
#[derive(Clone, Copy, Debug)]
pub(super) struct MergeChoices {
    options: MergeOptions,
    panorama: PanoramaOptions,
    /// How a long exposure shows what moved.
    long_exposure: StackBlend,
    /// AI-denoise every source with Greycard before it develops.
    ai_denoise: bool,
}

impl MergeChoices {
    fn initial(kind: MergeKind) -> Self {
        Self {
            options: MergeOptions {
                // Long exposures come from a tripod, and what moves in them, or the dark of
                // a night, could only mislead the alignment.
                align: !matches!(kind, MergeKind::LongExposure | MergeKind::StarTrails),
                // Each would show as a dot among the trails.
                remove_hot_pixels: kind == MergeKind::StarTrails,
                ..MergeOptions::default()
            },
            panorama: PanoramaOptions::default(),
            long_exposure: StackBlend::Average,
            ai_denoise: false,
        }
    }
}

/// Width of the panorama projection choice.
const PROJECTION_WIDTH: f32 = 340.0;
/// Width of the choice of how a long exposure shows motion.
const MOTION_WIDTH: f32 = 220.0;

/// Whether a merge AI-denoises its sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MergeAiDenoise {
    Off,
    /// `downloads` is what the user accepted to download in the consent
    /// dialog: the Greycard models and the ONNX Runtime.
    On {
        downloads: AiDownloads,
    },
}

/// A merge the dialog confirmed.
struct MergeRequest {
    kind: MergeKind,
    choices: MergeChoices,
    ai_denoise: MergeAiDenoise,
    /// Open the result in Develop once it is saved.
    open: bool,
    assets: Vec<LibraryAsset>,
}

/// The options dialog a merge asks before it starts.
pub(super) struct MergeDialog {
    kind: MergeKind,
    assets: Vec<LibraryAsset>,
    /// Every photo is a camera RAW: only those take a lens profile, so the dialog
    /// offers lens correction for them alone.
    raw_sources: bool,
    /// The confirmed merge waits for the AI consent dialog, which asks before
    /// the models AI denoise needs are downloaded; `open` as confirmed.
    awaiting_consent: Option<bool>,
}

impl MergeDialog {
    /// Whether the AI consent dialog is in front of it and owes it an answer.
    pub(super) fn awaits_consent(&self) -> bool {
        self.awaiting_consent.is_some()
    }
}

/// How the merge dialog was closed.
enum MergeDialogChoice {
    Cancel,
    /// Start the merge, and open its result in Develop once it is saved when
    /// `open` is set.
    Merge {
        open: bool,
    },
}

/// Asks for the options of a `kind` merge of `assets`; [`show_dialog`] starts
/// it once they are confirmed.
pub(super) fn ask(app: &mut CalibRawApp, kind: MergeKind, assets: Vec<LibraryAsset>) {
    if assets.len() >= 2 {
        let raw_sources = assets
            .iter()
            .all(|asset| is_camera_raw_path(Path::new(&asset.display_name)));
        app.library.merge_dialog = Some(MergeDialog {
            kind,
            assets,
            raw_sources,
            awaiting_consent: None,
        });
    }
}

/// The open merge dialog: one switch per option, each starting from the
/// choice of the previous merge of its kind. A merge with AI denoise first passes the AI
/// consent dialog, which asks when Greycard or the ONNX Runtime must be
/// downloaded; declining it returns to this dialog.
pub(super) fn show_dialog(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let Some(dialog) = &app.library.merge_dialog else {
        return;
    };
    if let Some(open) = dialog.awaiting_consent {
        match app.take_ai_consent_answer(AiConsentRequester::Merge) {
            Some(AiConsentAnswer::Accepted { downloads }) => {
                confirm(app, frame, open, MergeAiDenoise::On { downloads }, ui.ctx());
                return;
            }
            Some(AiConsentAnswer::Declined) => {
                if let Some(dialog) = &mut app.library.merge_dialog {
                    dialog.awaiting_consent = None;
                }
            }
            None => {}
        }
    }
    let Some(dialog) = &app.library.merge_dialog else {
        return;
    };
    let kind = dialog.kind;
    let raw_sources = dialog.raw_sources;
    let choices = app
        .library
        .merge_choices
        .entry(kind)
        .or_insert_with(|| MergeChoices::initial(kind));
    let mut choice = None;
    moduwu_design::Dialog::new("library-merge-options", kind.title()).show_with_footer(
        ui.ctx(),
        |ui| {
            let options = &mut choices.options;
            if raw_sources {
                moduwu_design::toggle_row(ui, &mut options.lens_correction, tr("Lens correction"));
            }
            if kind == MergeKind::Panorama {
                moduwu_design::form_row(ui, tr("Projection"), PROJECTION_WIDTH, |ui, width| {
                    moduwu_design::segmented_control(
                        ui,
                        &mut choices.panorama.projection,
                        &[
                            (ProjectionChoice::Auto, tr("Auto")),
                            (ProjectionChoice::Spherical, tr("Spherical")),
                            (ProjectionChoice::Cylindrical, tr("Cylindrical")),
                            (ProjectionChoice::Perspective, tr("Perspective")),
                        ],
                        width,
                    );
                });
            }
            if kind == MergeKind::LongExposure {
                moduwu_design::form_row(ui, tr("Motion"), MOTION_WIDTH, |ui, width| {
                    moduwu_design::segmented_control(
                        ui,
                        &mut choices.long_exposure,
                        &[
                            (StackBlend::Average, tr("Smooth")),
                            (StackBlend::Brightest, tr("Light trails")),
                        ],
                        width,
                    );
                });
            }
            if kind.offers_align() {
                moduwu_design::toggle_row(ui, &mut options.align, tr("Auto-align"));
            }
            if kind.offers_deghost() {
                moduwu_design::toggle_with_help(
                    ui,
                    &mut options.reject_motion,
                    tr("Deghost"),
                    tr("Leaves out a frame where something moved between the shots."),
                );
            }
            moduwu_design::toggle_row(ui, &mut options.remove_hot_pixels, tr("Remove hot pixels"));
            moduwu_design::toggle_row(ui, &mut options.denoise, tr("Noise reduction"));
            if kind.offers_ai_denoise() {
                moduwu_design::toggle_row(ui, &mut choices.ai_denoise, tr("AI denoise"));
            }
        },
        |ui| {
            if moduwu_design::primary_action_button(ui, tr("Merge")).clicked() {
                choice = Some(MergeDialogChoice::Merge { open: false });
            }
            if moduwu_design::secondary_button(ui, tr("Merge and open")).clicked() {
                choice = Some(MergeDialogChoice::Merge { open: true });
            }
            if moduwu_design::secondary_button(ui, tr("Cancel")).clicked() {
                choice = Some(MergeDialogChoice::Cancel);
            }
            // Enter also flips a focused switch, so it does not confirm.
            if choice.is_none()
                && moduwu_design::dialog_keyboard_action(
                    ui,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    false,
                ) == moduwu_design::DialogAction::Cancel
            {
                choice = Some(MergeDialogChoice::Cancel);
            }
        },
    );
    let ai_denoise = choices.ai_denoise;
    match choice {
        None => {}
        Some(MergeDialogChoice::Cancel) => app.library.merge_dialog = None,
        Some(MergeDialogChoice::Merge { open }) if !ai_denoise => {
            confirm(app, frame, open, MergeAiDenoise::Off, ui.ctx());
        }
        Some(MergeDialogChoice::Merge { open }) => {
            match app.request_ai_consent(AiFeature::Denoise, AiConsentRequester::Merge) {
                AiConsentCheck::Ready => {
                    let ai_denoise = MergeAiDenoise::On {
                        downloads: AiDownloads::NONE,
                    };
                    confirm(app, frame, open, ai_denoise, ui.ctx());
                }
                AiConsentCheck::Asking => {
                    if let Some(dialog) = &mut app.library.merge_dialog {
                        dialog.awaiting_consent = Some(open);
                    }
                }
                // Reported; the dialog stays open to turn AI denoise off.
                AiConsentCheck::Unavailable => {}
            }
        }
    }
}

/// Closes the dialog and starts its merge with the chosen options.
fn confirm(
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
    open: bool,
    ai_denoise: MergeAiDenoise,
    context: &egui::Context,
) {
    let Some(dialog) = app.library.merge_dialog.take() else {
        return;
    };
    let Some(mut choices) = app.library.merge_choices.get(&dialog.kind).copied() else {
        return;
    };
    // The remembered choice stays for the next RAW merge.
    choices.options.lens_correction &= dialog.raw_sources;
    let request = MergeRequest {
        kind: dialog.kind,
        choices,
        ai_denoise,
        open,
        assets: dialog.assets,
    };
    start(app, frame, request, context);
}

/// A saved merge.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SavedMerge {
    /// The saved file's name.
    pub(crate) name: String,
    /// Where it was saved: beside the first source, or in the media library.
    pub(crate) photo: SidecarTarget,
    /// Open it in Develop, as the user asked.
    pub(crate) open: bool,
    /// Lens correction was asked for but no profile matched, so the merge is
    /// not lens corrected.
    pub(crate) lens_uncorrected: bool,
    /// A panorama was reduced below its frames' resolution to stay within the
    /// largest photo CalibRaw opens.
    pub(crate) reduced: bool,
    /// Photos that could not be aligned and are not in the merge.
    pub(crate) left_out: usize,
}

pub(super) struct MergeTask {
    kind: MergeKind,
    receiver: mpsc::Receiver<Result<SavedMerge, String>>,
    progress: Arc<Mutex<String>>,
    cancelled: Arc<AtomicBool>,
}

fn start(
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
    request: MergeRequest,
    context: &egui::Context,
) {
    let MergeRequest {
        kind,
        choices,
        ai_denoise,
        open,
        assets,
    } = request;
    if assets.len() < 2
        || local_action_in_progress(app)
        || app.library_batch_export_progress().is_some()
    {
        return;
    }
    let Some(render_state) = frame.wgpu_render_state() else {
        app.report_error(
            kind.error_kind(),
            tr_fmt(
                "{title} requires GPU rendering.",
                &[("title", &kind.title())],
            ),
        );
        return;
    };
    let device = render_state.device.clone();
    let queue = render_state.queue.clone();
    let ai_denoise_quality = app.ai.ai_denoise_quality;
    let prewarm = app.export.gpu_prewarm.clone();
    let platform = Arc::clone(&app.library.platform);
    let (sender, receiver) = mpsc::channel();
    let progress = Arc::new(Mutex::new(tr("Preparing…").to_owned()));
    let cancelled = Arc::new(AtomicBool::new(false));
    let task = MergeTask {
        kind,
        receiver,
        progress: Arc::clone(&progress),
        cancelled: Arc::clone(&cancelled),
    };
    let repaint = context.clone();
    let worker = std::thread::Builder::new()
        .name("raw-merge".to_owned())
        .spawn(move || {
            let report = |message: String| {
                if let Ok(mut status) = progress.lock() {
                    *status = message;
                }
                repaint.request_repaint();
                !cancelled.load(Ordering::Relaxed)
            };
            // The result is not saved beside the RAW: the merge corrects and
            // white balances each source its own way, so a saved result would
            // not match the photo's edit, and restoring one deletes it.
            let downloads = match ai_denoise {
                MergeAiDenoise::On { downloads } => downloads,
                MergeAiDenoise::Off => AiDownloads::NONE,
            };
            let mut denoise_source = |raw: &Arc<LoadedRaw>| -> Result<()> {
                // Greycard has no model for monochrome sensors: their sources
                // merge without AI denoise.
                if raw.is_monochrome_sensor() {
                    return Ok(());
                }
                install_ai_denoise(
                    raw,
                    None,
                    downloads,
                    ai_denoise_quality,
                    &cancelled,
                    |status| match status {
                        AiDenoiseStatus::Downloading(download) => {
                            report(format!(
                                "{} ({:.1} / {:.1} MB)",
                                tr("Downloading verified Greycard model package"),
                                download.downloaded as f64 / 1_000_000.0,
                                download.total as f64 / 1_000_000.0,
                            ));
                        }
                        AiDenoiseStatus::Denoising { completed, total } if total > 0 => {
                            report(tr_fmt(
                                "Applying AI denoise: tile {completed}/{total}",
                                &[("completed", &completed), ("total", &total)],
                            ));
                        }
                        AiDenoiseStatus::Denoising { .. } => {}
                    },
                )
                .map_err(anyhow::Error::msg)
            };
            let denoise = (ai_denoise != MergeAiDenoise::Off)
                .then_some(&mut denoise_source as &mut SourceDenoiser);
            let result = (|| -> Result<SavedMerge> {
                let photos = StagedPhotos::new(&assets, &*platform);
                let progress = |step| report(step_text(step));
                let job = MergeJob {
                    device: &device,
                    queue: &queue,
                    photos: &photos,
                    options: choices.options,
                    denoise,
                    program_prewarm: prewarm,
                };
                let save = |write: &dyn Fn(&mut File) -> Result<()>| {
                    anyhow::ensure!(!cancelled.load(Ordering::Relaxed), tr("Merge cancelled"));
                    report(tr("Saving TIFF…").to_owned());
                    // Named after the first photo as the library sorts them.
                    let source = &assets[0];
                    save_merged(
                        write,
                        source,
                        photos.folder_of(source)?,
                        kind,
                        &*platform,
                        &cancelled,
                    )
                };
                let merged = match kind {
                    MergeKind::Hdr => merge_hdr_bracket(job, progress),
                    MergeKind::FocusStack => stack_focus(job, progress),
                    MergeKind::LongExposure => {
                        stack_exposures(job, choices.long_exposure, progress)
                    }
                    MergeKind::StarTrails => stack_exposures(job, StackBlend::Brightest, progress),
                    MergeKind::BurstDenoise => denoise_burst(job, progress),
                    MergeKind::Panorama => {
                        let master = merge_panorama(job, choices.panorama, None, progress)?;
                        // Compositing runs while the file is written.
                        let (name, photo) = save(&|file| master.write_tiff(file, progress))?;
                        return Ok(SavedMerge {
                            name,
                            photo,
                            open,
                            lens_uncorrected: choices.options.lens_correction
                                && !master.lens_corrected(),
                            reduced: master.reduced(),
                            left_out: 0,
                        });
                    }
                }?;
                let (name, photo) = save(&|file| merged.write_tiff(file))?;
                Ok(SavedMerge {
                    name,
                    photo,
                    open,
                    lens_uncorrected: choices.options.lens_correction && !merged.lens_corrected,
                    reduced: false,
                    left_out: merged.left_out,
                })
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
            repaint.request_repaint();
        });
    match worker {
        Ok(_) => app.library.merge = Some(task),
        Err(error) => app.report_error(
            kind.error_kind(),
            tr_fmt(
                "Could not start {title}: {error}",
                &[("title", &kind.title()), ("error", &error)],
            ),
        ),
    }
}

/// What the task indicator shows while a merge takes `step`.
fn step_text(step: MergeStep) -> String {
    let (number, count, work) = match step {
        MergeStep::Photo {
            number,
            count,
            work,
        } => (number, count, work),
        MergeStep::AligningPhotos => return tr("Aligning photos…").to_owned(),
        MergeStep::Blending { part, parts } => {
            return tr_fmt(
                "Blending part {part}/{parts}",
                &[("part", &part), ("parts", &parts)],
            )
        }
        MergeStep::Finishing => return tr("Finishing the merge…").to_owned(),
    };
    let photo: [(&str, &dyn std::fmt::Display); 2] = [("index", &number), ("count", &count)];
    match work {
        PhotoWork::Reading => tr_fmt("Reading photo {index}/{count}", &photo),
        PhotoWork::FindingHotPixels => {
            tr_fmt("Finding hot pixels in photo {index}/{count}", &photo)
        }
        PhotoWork::Correcting => tr_fmt("Correcting photo {index}/{count}", &photo),
        PhotoWork::AiDenoising => tr("Applying AI denoise").to_owned(),
        PhotoWork::Developing(development) => {
            let phase = tr_fmt("Developing photo {index}/{count}", &photo);
            match development {
                Development::Developed(percent) => format!("{phase} ({percent:.0}%)"),
                Development::WaitingForGpu(waited) => {
                    let waiting = tr_fmt(
                        "waiting for the GPU ({seconds} s)",
                        &[("seconds", &waited.as_secs())],
                    );
                    tr_fmt(
                        "{phase}: {waiting}",
                        &[("phase", &phase), ("waiting", &waiting)],
                    )
                }
            }
        }
        PhotoWork::FindingFeatures => tr_fmt("Finding details in photo {index}/{count}", &photo),
        PhotoWork::Aligning => tr_fmt("Aligning photo {index}/{count}", &photo),
        PhotoWork::Merging => tr_fmt("Merging photo {index}/{count}", &photo),
    }
}

/// The photos of a merge as the files it reads: folder photos themselves, and copies of
/// media-library photos, each made when the merge opens the photo and deleted when it is
/// done with it.
struct StagedPhotos<'a> {
    /// In the order the merge takes them: that of their file names. The names of the copies
    /// are random.
    assets: Vec<&'a LibraryAsset>,
    platform: &'a dyn Platform,
    /// Where the copies are made, once there was one.
    copies: OnceCell<PathBuf>,
}

impl<'a> StagedPhotos<'a> {
    fn new(assets: &'a [LibraryAsset], platform: &'a dyn Platform) -> Self {
        let mut assets: Vec<_> = assets.iter().collect();
        assets.sort_by_key(|asset| (asset.desktop_path(), asset.display_name.as_str()));
        Self {
            assets,
            platform,
            copies: OnceCell::new(),
        }
    }

    /// Where to write a file for `source`: its own folder, or that of the copies.
    fn folder_of(&self, source: &'a LibraryAsset) -> Result<&Path> {
        match source.desktop_path() {
            Some(path) => path.parent(),
            None => self.copies.get().map(PathBuf::as_path),
        }
        .context(tr("Merge source has no parent folder"))
    }
}

/// A photo [`StagedPhotos`] opened.
struct StagedPhoto(MaterializedLibraryAsset);

impl AsRef<Path> for StagedPhoto {
    fn as_ref(&self) -> &Path {
        self.0.photo.path()
    }
}

impl MergePhotos for StagedPhotos<'_> {
    fn count(&self) -> usize {
        self.assets.len()
    }

    fn identity(&self, index: usize) -> Result<OsString> {
        Ok(match &self.assets[index].locator {
            SidecarTarget::Desktop(photo) => fs::canonicalize(photo.path())?.into_os_string(),
            SidecarTarget::Android(photo) => photo.raw_uri.clone().into(),
        })
    }

    fn open(&self, index: usize) -> Result<Box<dyn AsRef<Path> + '_>> {
        let photo = StagedPhoto(
            materialize_library_asset(self.assets[index], self.platform)
                .map_err(anyhow::Error::msg)?,
        );
        if let Some(folder) = photo.as_ref().parent() {
            self.copies.get_or_init(|| folder.to_path_buf());
        }
        Ok(Box::new(photo))
    }
}

/// Saves the TIFF `write` produces as `{stem}-{suffix}.tif` for `source`: beside a folder
/// photo, or into the media library for a media-library photo. It is written in `folder`
/// first. Returns the saved file name and where it is.
fn save_merged(
    write: &dyn Fn(&mut File) -> Result<()>,
    source: &LibraryAsset,
    folder: &Path,
    kind: MergeKind,
    platform: &dyn Platform,
    cancelled: &AtomicBool,
) -> Result<(String, SidecarTarget)> {
    let mut temporary = tempfile::Builder::new()
        .prefix(".calibraw-merge-")
        .suffix(".tmp")
        .tempfile_in(calibraw_core::file_ops::staging_directory(folder))?;
    write(temporary.as_file_mut())?;
    calibraw_core::file_ops::sync_file(temporary.as_file())?;
    anyhow::ensure!(!cancelled.load(Ordering::Relaxed), tr("Merge cancelled"));
    match &source.locator {
        SidecarTarget::Desktop(photo) => {
            let saved = save_unique(temporary, photo.path(), kind.file_suffix())?;
            let name = saved
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| saved.display().to_string());
            Ok((name, SidecarTarget::Desktop(PhotoFile::original(saved))))
        }
        // The library picks a free name; the staged copy is deleted when dropped.
        SidecarTarget::Android(_) => {
            let stem = Path::new(&source.display_name)
                .file_stem()
                .context(tr("Merge source has no file name"))?
                .to_string_lossy();
            let name = format!("{}-{}.tif", stem, kind.file_suffix());
            let imported = platform
                .import_local_library_document(temporary.path(), &name)
                .map_err(anyhow::Error::msg)?;
            let photo = LibraryPhoto {
                raw_uri: imported.uri,
                display_name: imported.display_name.clone(),
                copy: None,
            };
            Ok((imported.display_name, SidecarTarget::Android(photo)))
        }
    }
}

/// Moves `temporary` to `{stem}-{suffix}.tif` beside `source`, or the first free
/// `{stem}-{suffix}-N.tif`, never replacing a file.
fn save_unique(temporary: tempfile::NamedTempFile, source: &Path, suffix: &str) -> Result<PathBuf> {
    let parent = source
        .parent()
        .context(tr("Merge source has no parent folder"))?;
    let stem = source
        .file_stem()
        .context(tr("Merge source has no file name"))?;
    // Closes the file before it moves. The path is still removed on drop, so a
    // failed save leaves nothing behind.
    let temporary = temporary.into_temp_path();
    for number in 0..10_000 {
        let mut name = stem.to_os_string();
        name.push(if number == 0 {
            format!("-{}.tif", suffix)
        } else {
            format!("-{}-{}.tif", suffix, number)
        });
        let path = parent.join(name);
        // Not `persist_noclobber`: its exclusive rename fails with `ENOTSUP` on
        // SMB shares on macOS, where this falls back to checking the name.
        match calibraw_core::file_ops::move_file_without_replacing(&temporary, &path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).context(tr("save merged master")),
        }
    }
    anyhow::bail!(tr("Could not find an unused output name"))
}

#[cfg(test)]
mod save_unique_tests {
    use super::*;
    use std::io::Write as _;

    fn staged(directory: &Path, contents: &[u8]) -> tempfile::NamedTempFile {
        let mut temporary = tempfile::Builder::new()
            .prefix(".calibraw-merge-")
            .suffix(".tmp")
            .tempfile_in(directory)
            .expect("create staged merge");
        temporary.write_all(contents).expect("write staged merge");
        temporary
    }

    #[test]
    fn takes_the_first_free_name_without_replacing_earlier_merges() {
        let directory = tempfile::tempdir().expect("create directory");
        let source = directory.path().join("IMG_1.CR3");

        let first = save_unique(staged(directory.path(), b"first"), &source, "HDR")
            .expect("save first merge");
        let second = save_unique(staged(directory.path(), b"second"), &source, "HDR")
            .expect("save second merge");

        assert_eq!(first, directory.path().join("IMG_1-HDR.tif"));
        assert_eq!(second, directory.path().join("IMG_1-HDR-1.tif"));
        assert_eq!(fs::read(&first).expect("read first merge"), b"first");
        assert_eq!(fs::read(&second).expect("read second merge"), b"second");
    }

    #[test]
    fn leaves_no_staging_file_behind() {
        let directory = tempfile::tempdir().expect("create directory");
        let source = directory.path().join("IMG_1.CR3");

        save_unique(staged(directory.path(), b"merged"), &source, "FocusStack")
            .expect("save merge");

        let names: Vec<_> = fs::read_dir(directory.path())
            .expect("list directory")
            .map(|entry| entry.expect("read entry").file_name())
            .collect();
        assert_eq!(names, ["IMG_1-FocusStack.tif"]);
    }
}

/// How a merge ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MergeOutcome {
    Saved(SavedMerge),
    Cancelled,
    Failed(String),
}

impl LibraryState {
    /// Whether a merge is running. The caller decides
    /// what a running merge means; its detail lives in [`Self::merge_task`].
    pub(crate) fn merge_running(&self) -> bool {
        self.merge.is_some()
    }

    /// Takes the result of a finished merge. A saved merge also refreshes the
    /// library so the new TIFF appears.
    pub(crate) fn poll_merge(
        &mut self,
        context: &egui::Context,
    ) -> Option<(MergeKind, MergeOutcome)> {
        let task = self.merge.as_ref()?;
        let cancelled = task.cancelled.load(Ordering::Relaxed);
        let outcome = match task.receiver.try_recv() {
            Ok(Ok(saved)) => MergeOutcome::Saved(saved),
            Ok(Err(_)) if cancelled => MergeOutcome::Cancelled,
            Ok(Err(error)) => MergeOutcome::Failed(error),
            Err(mpsc::TryRecvError::Disconnected) => MergeOutcome::Failed(tr_fmt(
                "{title} stopped unexpectedly.",
                &[("title", &task.kind.title())],
            )),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        let kind = task.kind;
        self.merge = None;
        if matches!(outcome, MergeOutcome::Saved(_)) {
            self.refresh(context);
        }
        Some((kind, outcome))
    }

    /// The running merge for the toolbar task indicator.
    pub(crate) fn merge_task(&self) -> Option<BackgroundTaskView> {
        let task = self.merge.as_ref()?;
        let detail = task
            .progress
            .lock()
            .map(|progress| progress.clone())
            .unwrap_or_default();
        Some(BackgroundTaskView {
            id: BackgroundTaskId::Merge,
            title: task.kind.title().to_owned(),
            detail,
            progress: None,
            steps: None,
            tiles: None,
            cancelling: task.cancelled.load(Ordering::Relaxed),
        })
    }

    pub(crate) fn cancel_merge(&self) {
        if let Some(task) = &self.merge {
            task.cancelled.store(true, Ordering::Relaxed);
        }
    }
}
