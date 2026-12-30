//! The files the Text and Image effects draw, the image an Image instance
//! shows and the fonts text can be set in, and the image Camera match gives
//! the photo the look of.
//!
//! The effect cards return an [`EffectGraphicRequest`]; the handlers here open
//! the platform's picker, read the picked file on a worker and put the result
//! into the instance that asked, if it still exists. The Camera match card
//! asks the same way, and its image goes to the fit
//! (`CalibRawApp::match_reference_image`). A chosen image becomes
//! part of the edit (`GraphicImage` keeps its encoded file); an imported font
//! is copied into the `fonts` folder beside the settings file, offered for
//! every photo from then on, and loaded again at startup
//! ([`CalibRawApp::load_imported_fonts`]). An imported image is offered for
//! cropping at once ([`ImageCropDialog`]).

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::camera_look::ReferenceImage;
use crate::pipeline::graphics::{fonts, FontInfo, GraphicImage, ImageView, MAX_FONT_FILE_BYTES};
use crate::pipeline::{EffectComponent, ImageItem, MaskEffect};
use crate::ui::components::graphic_thumbnail::ReducedImage;

const FONTS_FOLDER_NAME: &str = "fonts";
/// The longest side, in pixels, of the picture the crop dialog shows.
const CROP_PICTURE_EDGE: u32 = 1536;

/// The files an effect card asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphicPickKind {
    /// The image of an Image instance.
    Image,
    /// A font file to import and set a Text block in.
    Font,
}

/// What an effect card asks for, for one of its instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphicRequest {
    /// A file for the instance.
    Pick(GraphicPickKind),
    /// The dialog that crops the instance's image.
    Crop,
}

/// A card's request for `instance` of the effect in `list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EffectGraphicRequest {
    pub(crate) list: EffectList,
    pub(crate) instance: usize,
    pub(crate) request: GraphicRequest,
}

/// Who asked for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GraphicTarget {
    /// An instance of the Text or Image effect in `list`.
    Effect {
        list: EffectList,
        instance: usize,
        kind: GraphicPickKind,
    },
    /// The Camera match card, for the image to match the photo to.
    CameraMatch,
}

impl GraphicTarget {
    fn kind(self) -> GraphicPickKind {
        match self {
            Self::Effect { kind, .. } => kind,
            Self::CameraMatch => GraphicPickKind::Image,
        }
    }
}

enum LoadedGraphic {
    Image(GraphicImage),
    Font(FontInfo),
    Reference(ReferenceImage),
}

type GraphicLoad = Result<LoadedGraphic, String>;

struct PendingGraphic {
    target: GraphicTarget,
    document: u64,
    revision: u64,
}

/// The dialog that crops the image of an Image instance.
pub(crate) struct ImageCropDialog {
    list: EffectList,
    instance: usize,
    document: u64,
    image: GraphicImage,
    /// Whether the image was just imported, so the crop is placed as the whole
    /// image would be. A later crop leaves what stays drawn where it is.
    imported: bool,
    /// The whole image, reduced to [`CROP_PICTURE_EDGE`].
    pub(crate) picture: ReducedImage,
    /// Left, top, right and bottom, 0–1 of the image.
    pub(crate) crop: [f32; 4],
    pub(crate) drag: Option<CropDragState>,
}

impl ImageCropDialog {
    pub(crate) const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

    /// The size of the whole image, in pixels.
    pub(crate) fn image_size(&self) -> [u32; 2] {
        [self.image.width(), self.image.height()]
    }

    /// What the crop keeps, in whole pixels.
    pub(crate) fn view(&self) -> ImageView {
        let size = self.image_size();
        let edges =
            std::array::from_fn(|edge| (self.crop[edge] * size[edge % 2] as f32).round() as u32);
        ImageView::new(self.image.clone(), Some(edges))
    }
}

#[derive(Default)]
pub(crate) struct EffectGraphicsState {
    /// The request whose picker is open or whose file is being read; one at a
    /// time.
    picking: Option<PendingGraphic>,
    loading: Option<mpsc::Receiver<GraphicLoad>>,
    pub(crate) crop: Option<ImageCropDialog>,
}

impl CalibRawApp {
    /// Reads the imported fonts. Text set in a font that fails to load is
    /// drawn in the default font.
    pub(in crate::app) fn load_imported_fonts(&self) {
        let Some(folder) = self.fonts_folder() else {
            return;
        };
        for (path, error) in fonts::load_imported_fonts(&folder) {
            log::warn!("could not load the font {}: {error}", path.display());
        }
    }

    pub(crate) fn request_effect_graphic(&mut self, request: EffectGraphicRequest) {
        let EffectGraphicRequest {
            list,
            instance,
            request,
        } = request;
        match request {
            GraphicRequest::Pick(kind) => self.open_graphic_picker(GraphicTarget::Effect {
                list,
                instance,
                kind,
            }),
            GraphicRequest::Crop => self.open_image_crop(list, instance, false),
        }
    }

    /// Opens the picker of the image to match the photo to, unless another
    /// request is open.
    pub(crate) fn choose_reference_image(&mut self) {
        self.open_graphic_picker(GraphicTarget::CameraMatch);
    }

    /// Opens the picker of the file for `target`, unless another request is
    /// open.
    fn open_graphic_picker(&mut self, target: GraphicTarget) {
        let graphics = &self.develop_ui.effect_graphics;
        if graphics.picking.is_some() || graphics.loading.is_some() {
            return;
        }
        let opened = if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = match target.kind() {
                GraphicPickKind::Image => crate::platform::FileDialog::new()
                    .add_filter(tr("Images"), &["png", "jpg", "jpeg", "tif", "tiff"]),
                GraphicPickKind::Font => crate::platform::FileDialog::new()
                    .add_filter(tr("Fonts"), &["ttf", "otf", "ttc", "otc"]),
            };
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::EffectGraphic(dialog.pick_file_on_worker())
            }));
            Ok(())
        } else {
            match target.kind() {
                GraphicPickKind::Image => self.platform.open_effect_image(),
                GraphicPickKind::Font => self.platform.open_font_file(),
            }
        };
        match opened {
            Ok(()) => {
                self.commit_edit_history_now();
                self.develop_ui.effect_graphics.picking = Some(PendingGraphic {
                    target,
                    document: self.persistence.document_generation,
                    revision: self.edit_commit_revision(),
                });
            }
            Err(error) => self.report_error(ErrorKind::EffectGraphic, error),
        }
    }

    /// Reads the file a desktop picker chose; `None` when it was cancelled.
    pub(in crate::app) fn effect_graphic_picked(&mut self, path: Option<PathBuf>) {
        match path {
            Some(path) => self.start_effect_graphic_load(move || Ok(path), || {}),
            None => self.develop_ui.effect_graphics.picking = None,
        }
    }

    /// Handles a platform picker's result, whose file it copied into a
    /// staging folder.
    pub(in crate::app) fn effect_graphic_staged(
        &mut self,
        result: crate::platform::StagedFilesResult,
    ) {
        match result {
            crate::platform::StagedFilesResult::Staged { folder, .. } => {
                let staged = folder.clone();
                self.start_effect_graphic_load(
                    move || staged_file(&staged),
                    move || {
                        if let Err(error) = std::fs::remove_dir_all(&folder) {
                            log::warn!("could not delete the picked file's folder: {error}");
                        }
                    },
                );
            }
            crate::platform::StagedFilesResult::Cancelled => {
                self.develop_ui.effect_graphics.picking = None;
            }
            crate::platform::StagedFilesResult::Failed(error) => {
                self.develop_ui.effect_graphics.picking = None;
                self.report_error(ErrorKind::EffectGraphic, error);
            }
        }
    }

    /// Reads the file `source` names on a worker, then runs `cleanup` there.
    fn start_effect_graphic_load(
        &mut self,
        source: impl FnOnce() -> Result<PathBuf, String> + Send + 'static,
        cleanup: impl FnOnce() + Send + 'static,
    ) {
        let Some(pending) = &self.develop_ui.effect_graphics.picking else {
            cleanup();
            return;
        };
        let target = pending.target;
        let fonts_folder = self.fonts_folder();
        let load = move || {
            let loaded = source().and_then(|path| match target {
                GraphicTarget::CameraMatch => ReferenceImage::load(&path)
                    .map(LoadedGraphic::Reference)
                    .map_err(|error| format!("{error:#}")),
                GraphicTarget::Effect { kind, .. } => match kind {
                    GraphicPickKind::Image => {
                        super::watermark::read_image_file(&path).map(LoadedGraphic::Image)
                    }
                    GraphicPickKind::Font => {
                        import_font_file(&path, fonts_folder.as_deref()).map(LoadedGraphic::Font)
                    }
                },
            });
            cleanup();
            loaded
        };
        self.develop_ui.effect_graphics.loading = Some(spawn_ui_worker(&self.egui_ctx, load));
    }

    /// Puts a finished file into the instance that asked for it, or matches
    /// the photo to it.
    pub(in crate::app) fn poll_effect_graphics(&mut self) {
        let graphics = &mut self.develop_ui.effect_graphics;
        let Some(receiver) = &graphics.loading else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("the file could not be read").to_owned())
            }
        };
        graphics.loading = None;
        let Some(pending) = graphics.picking.take() else {
            return;
        };
        if pending.document != self.persistence.document_generation {
            return;
        }
        let target = pending.target;
        // The indices can point to different instances after editing the stack.
        if matches!(target, GraphicTarget::Effect { .. })
            && pending.revision != self.edit_commit_revision()
        {
            return;
        }
        match (result, target) {
            (Ok(LoadedGraphic::Reference(image)), _) => self.match_reference_image(image),
            (Ok(loaded), GraphicTarget::Effect { list, instance, .. }) => {
                self.place_effect_graphic(list, instance, loaded);
            }
            (Ok(_), GraphicTarget::CameraMatch) => {}
            (Err(error), target) => {
                let message = match target.kind() {
                    GraphicPickKind::Image => {
                        tr_fmt("Could not load the image: {error}", &[("error", &error)])
                    }
                    GraphicPickKind::Font => {
                        tr_fmt("Could not import the font: {error}", &[("error", &error)])
                    }
                };
                self.report_error(ErrorKind::EffectGraphic, message);
            }
        }
    }

    /// Puts `loaded` into the instance that asked for it, if it still exists,
    /// and offers to crop a new image.
    fn place_effect_graphic(&mut self, list: EffectList, instance: usize, loaded: LoadedGraphic) {
        match loaded {
            LoadedGraphic::Image(image) => {
                let Some(item) = self.image_item_mut(list, instance) else {
                    return;
                };
                item.image = Some(image);
                item.crop = None;
                self.mark_mask_adjustments_dirty();
                self.open_image_crop(list, instance, true);
            }
            LoadedGraphic::Font(font) => {
                let block = self
                    .graphic_component_mut(list, MaskEffect::Text)
                    .and_then(|component| component.settings.text.blocks.get_mut(instance));
                if let Some(block) = block.filter(|block| block.font != font.id) {
                    block.font = font.id;
                    self.mark_mask_adjustments_dirty();
                }
            }
            LoadedGraphic::Reference(_) => {}
        }
    }

    fn graphic_component_mut(
        &mut self,
        list: EffectList,
        effect: MaskEffect,
    ) -> Option<&mut EffectComponent> {
        let stack = &mut self.masks.stack;
        let components = match list {
            EffectList::Global => &mut stack.global_effects,
            EffectList::Mask(mask) => &mut stack.masks.get_mut(mask)?.effect_components,
        };
        components
            .iter_mut()
            .find(|component| component.effect == effect)
    }

    fn image_item_mut(&mut self, list: EffectList, instance: usize) -> Option<&mut ImageItem> {
        self.graphic_component_mut(list, MaskEffect::Image)?
            .settings
            .image
            .items
            .get_mut(instance)
    }

    fn open_image_crop(&mut self, list: EffectList, instance: usize, imported: bool) {
        let Some(item) = self.image_item_mut(list, instance) else {
            return;
        };
        let (Some(image), crop) = (item.image.clone(), item.crop) else {
            return;
        };
        let size = [image.width(), image.height()];
        let crop = crop.map_or(ImageCropDialog::WHOLE, |crop| {
            std::array::from_fn(|edge| crop[edge] as f32 / size[edge % 2] as f32)
        });
        let whole = ImageView::new(image.clone(), None);
        self.develop_ui.effect_graphics.crop = Some(ImageCropDialog {
            list,
            instance,
            document: self.persistence.document_generation,
            image,
            imported,
            picture: ReducedImage::of(&self.egui_ctx, whole, CROP_PICTURE_EDGE),
            crop,
            drag: None,
        });
    }

    /// The open crop dialog, taken for the frame that shows it; closed when
    /// its instance no longer holds the image or the image cannot be shown.
    pub(crate) fn take_image_crop(&mut self) -> Option<ImageCropDialog> {
        let mut dialog = self.develop_ui.effect_graphics.crop.take()?;
        if dialog.document != self.persistence.document_generation {
            return None;
        }
        let item = self.image_item_mut(dialog.list, dialog.instance)?;
        if item.image.as_ref() != Some(&dialog.image) {
            return None;
        }
        if let Some(Err(error)) = dialog.picture.poll(&self.egui_ctx) {
            let message = tr_fmt("Could not load the image: {error}", &[("error", &error)]);
            self.report_error(ErrorKind::EffectGraphic, message);
            return None;
        }
        Some(dialog)
    }

    /// Crops the image as `dialog` shows; a crop that keeps all of it is none.
    /// What stays of an image placed before keeps its place in the photo.
    pub(crate) fn apply_image_crop(&mut self, dialog: &ImageCropDialog) {
        let [width, height] = dialog.image_size();
        let crop = Some(dialog.view().rect()).filter(|rect| *rect != [0, 0, width, height]);
        let aspect = self.preview_photo_aspect();
        let Some(item) = self.image_item_mut(dialog.list, dialog.instance) else {
            return;
        };
        if item.crop != crop {
            if dialog.imported {
                item.crop = crop;
            } else {
                item.crop_in_place(crop, aspect);
            }
            self.mark_mask_adjustments_dirty();
        }
    }

    /// The folder imported fonts are kept in, beside the settings file.
    pub(in crate::app) fn fonts_folder(&self) -> Option<PathBuf> {
        self.preferences
            .performance_settings_path
            .as_deref()
            .map(|settings| settings.with_file_name(FONTS_FOLDER_NAME))
    }
}

/// The files a platform picker staged in `folder`, in the order they were
/// picked. Android's `StagedFileImporter.stageFiles` names each staged file
/// `<index>-<picked name>`, the name with `/`, `\` and NUL replaced by `-`
/// and cut to its last 120 characters; [`staged_file_name`] undoes the prefix.
pub(super) fn staged_files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map_err(|error| {
            tr_fmt(
                "could not read the picked file: {error}",
                &[("error", &error)],
            )
        })?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_file())
        .collect();
    files.sort_by_cached_key(|path| {
        path.file_name().and_then(|name| {
            name.to_string_lossy()
                .split_once('-')?
                .0
                .parse::<u32>()
                .ok()
        })
    });
    Ok(files)
}

/// What an import says about the `left_out` picked files a platform picker
/// did not stage, as one pick takes only so many.
pub(super) fn left_out_message(left_out: usize) -> Option<String> {
    match left_out {
        0 => None,
        1 => Some(tr("1 file was left out, as too many were picked at once.").to_owned()),
        _ => Some(tr_fmt(
            "{count} files were left out, as too many were picked at once.",
            &[("count", &left_out)],
        )),
    }
}

/// The only file a platform picker staged in `folder`.
pub(super) fn staged_file(folder: &Path) -> Result<PathBuf, String> {
    staged_files(folder)?
        .into_iter()
        .next()
        .ok_or_else(|| tr("the picked file could not be read").to_owned())
}

/// The name a file of [`staged_files`] was picked as: its file name without
/// the `<index>-` prefix staging adds.
pub(super) fn staged_file_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.split_once('-') {
        Some((index, picked))
            if !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            picked.to_owned()
        }
        _ => name,
    }
}

/// Copies the font at `path` into `folder`, so it stays available after the
/// original moves.
fn import_font_file(path: &Path, folder: Option<&Path>) -> Result<FontInfo, String> {
    let folder = folder.ok_or_else(|| tr("there is no folder to keep fonts in").to_owned())?;
    let size = std::fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if size > MAX_FONT_FILE_BYTES {
        return Err(tr_fmt(
            "the font is larger than {megabytes} MB",
            &[("megabytes", &(MAX_FONT_FILE_BYTES / (1024 * 1024)))],
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    fonts::import_font(folder, bytes).map_err(|error| error.to_string())
}
