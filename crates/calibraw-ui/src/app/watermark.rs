//! The export watermark: a line of text or an image placed over every export
//! while it is on.
//!
//! The Export panel's card and the preview return [`WatermarkAction`]s: the
//! card chooses text or an image, edits the text or sets the image, and sets
//! the opacity; the watermark is dragged into place and sized on the preview
//! while that panel is open. The handlers here change the state. Text names
//! capture details by their tokens ([`CaptureDetail`]), which every export
//! fills in from its own photo ([`fill_capture_details`]) and the preview from
//! the open one. The chosen image is kept as `watermark.png` beside the
//! settings file, and the rest is saved with the settings, so the watermark
//! is reused for other photos and batch exports. It is not part of any
//! photo's edit.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::performance_settings::SavedWatermark;
use crate::pipeline::effect_params::text::COLOR as TEXT_COLOR;
use crate::pipeline::graphics::{
    text_layout, FontId, GraphicContent, GraphicImage, MAX_TEXT_CHARS,
};
use crate::pipeline::{
    ExportSettings, ExportWatermark, LoadedRaw, WatermarkContent, WatermarkOpacity,
    WatermarkPlacement, WatermarkShape,
};
use crate::ui::capture_format::CaptureDetail;

/// Largest image file accepted as a watermark.
const MAX_WATERMARK_FILE_BYTES: u64 = 64 * 1024 * 1024;
const WATERMARK_FILE_NAME: &str = "watermark.png";
/// The preview's raster of the text: its longer side at most this many
/// pixels, and its font size at most [`PREVIEW_TEXT_MAX_EM`]. Mipmaps keep it
/// smooth where the preview draws it smaller.
const PREVIEW_TEXT_EDGE: f32 = 2048.0;
const PREVIEW_TEXT_MAX_EM: f32 = 512.0;

type WatermarkLoad = Result<GraphicImage, String>;

/// What the watermark draws. Saved in the settings by these names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WatermarkKind {
    #[default]
    Text,
    Image,
}

impl WatermarkKind {
    pub(crate) const ALL: [Self; 2] = [Self::Text, Self::Image];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Image",
        }
    }
}

/// A text watermark, as the card edits it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WatermarkText {
    /// Up to [`MAX_TEXT_CHARS`], with [`CaptureDetail`] tokens.
    pub(crate) text: String,
    pub(crate) font: FontId,
    /// sRGB, as the colour picker gives it.
    pub(crate) color: [f32; 3],
}

impl WatermarkText {
    /// Keeps the text and colour within what the card can set.
    fn new(text: String, font: FontId, color: [f32; 3]) -> Self {
        let color = if color.iter().all(|channel| channel.is_finite()) {
            TEXT_COLOR.clamp(color)
        } else {
            TEXT_COLOR.default
        };
        Self {
            text: text.chars().take(MAX_TEXT_CHARS).collect(),
            font,
            color,
        }
    }
}

impl Default for WatermarkText {
    fn default() -> Self {
        Self {
            text: String::new(),
            font: FontId::default(),
            color: TEXT_COLOR.default,
        }
    }
}

pub(crate) struct WatermarkState {
    enabled: bool,
    kind: WatermarkKind,
    /// The position both kinds share, and the image's size.
    placement: WatermarkPlacement,
    /// Text's font size (`WatermarkShape::Text`), kept apart from the
    /// image's, whose size measures its longer side.
    text_size: f32,
    opacity: WatermarkOpacity,
    text: WatermarkText,
    /// The text as the preview shows it, filled in from the open photo.
    text_preview: Option<TextPreview>,
    image: Option<GraphicImage>,
    /// The image, uploaded for the preview.
    texture: Option<egui::TextureHandle>,
    loading: Option<PendingWatermarkLoad>,
    /// The placement, opacity or text changed since the settings were last
    /// saved.
    unsaved: bool,
}

/// The preview's text: white coverage the preview tints with the colour.
struct TextPreview {
    /// `GraphicContent::key` of the laid-out text it shows.
    key: u64,
    texture: egui::TextureHandle,
    /// Width and height in em.
    em: [f32; 2],
}

struct PendingWatermarkLoad {
    receiver: mpsc::Receiver<WatermarkLoad>,
    origin: LoadOrigin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadOrigin {
    /// The saved image, read at start-up. Failing turns an image watermark
    /// off.
    Saved,
    /// A newly chosen image. Succeeding turns the image watermark on.
    Chosen,
}

/// What the Export panel's card and the preview show.
#[derive(Clone, Copy)]
pub(crate) struct WatermarkView<'a> {
    pub(crate) enabled: bool,
    pub(crate) kind: WatermarkKind,
    pub(crate) placement: WatermarkPlacement,
    pub(crate) opacity: WatermarkOpacity,
    pub(crate) loading: bool,
    pub(crate) text: &'a WatermarkText,
    /// The uploaded image and its size in pixels.
    pub(crate) image: Option<(egui::TextureId, [u32; 2])>,
    mark: Option<WatermarkMark>,
}

/// What the preview draws of the watermark.
#[derive(Clone, Copy)]
pub(crate) struct WatermarkMark {
    pub(crate) texture: egui::TextureId,
    pub(crate) shape: WatermarkShape,
    /// Multiplies the texture: the text's colour, white for an image.
    pub(crate) tint: egui::Color32,
}

impl WatermarkView<'_> {
    /// What the preview draws while the watermark is on: the image, or the
    /// text while it has glyphs.
    pub(crate) fn shown_mark(&self) -> Option<WatermarkMark> {
        self.mark.filter(|_| self.enabled)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WatermarkAction {
    SetEnabled(bool),
    SetKind(WatermarkKind),
    ChooseImage,
    EditText(WatermarkText),
    Place(WatermarkPlacement),
    SetOpacity(WatermarkOpacity),
}

impl WatermarkState {
    pub(in crate::app) fn new(saved: SavedWatermark) -> Self {
        let placement = WatermarkPlacement::new(saved.anchor, saved.offset, saved.size);
        Self {
            enabled: saved.enabled,
            kind: saved.kind,
            placement,
            text_size: placement.with_size(saved.text_size).size(),
            opacity: WatermarkOpacity::new(saved.opacity),
            text: WatermarkText::new(saved.text, saved.font, saved.text_color),
            text_preview: None,
            image: None,
            texture: None,
            loading: None,
            unsaved: false,
        }
    }

    pub(in crate::app) fn saved(&self) -> SavedWatermark {
        SavedWatermark {
            enabled: self.enabled,
            kind: self.kind,
            anchor: self.placement.anchor(),
            offset: self.placement.offset(),
            size: self.placement.size(),
            opacity: self.opacity.percent(),
            text_size: self.text_size,
            text: self.text.text.clone(),
            font: self.text.font.clone(),
            text_color: self.text.color,
            margin: None,
        }
    }

    /// Where the watermark of the chosen kind sits, at its size.
    fn placement(&self) -> WatermarkPlacement {
        match self.kind {
            WatermarkKind::Image => self.placement,
            WatermarkKind::Text => self.placement.with_size(self.text_size),
        }
    }

    pub(crate) fn view(&self) -> WatermarkView<'_> {
        let image = self
            .image
            .as_ref()
            .zip(self.texture.as_ref())
            .map(|(image, texture)| (texture.id(), [image.width(), image.height()]));
        let mark = match self.kind {
            WatermarkKind::Image => image.map(|(texture, size)| WatermarkMark {
                texture,
                shape: WatermarkShape::Image(size),
                tint: egui::Color32::WHITE,
            }),
            WatermarkKind::Text => self.text_preview.as_ref().map(|preview| {
                let [red, green, blue] = self
                    .text
                    .color
                    .map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
                WatermarkMark {
                    texture: preview.texture.id(),
                    shape: WatermarkShape::Text(preview.em),
                    tint: egui::Color32::from_rgb(red, green, blue),
                }
            }),
        };
        WatermarkView {
            enabled: self.enabled,
            kind: self.kind,
            placement: self.placement(),
            opacity: self.opacity,
            loading: self.loading.is_some(),
            text: &self.text,
            image,
            mark,
        }
    }

    /// `settings` with the watermark an export draws, if it is on and has
    /// something to draw. Its text still holds the capture-detail tokens,
    /// which [`fill_capture_details`] fills in for each photo.
    pub(in crate::app) fn export_settings(&self, settings: &ExportSettings) -> ExportSettings {
        let content = match self.kind {
            WatermarkKind::Image => self.image.clone().map(WatermarkContent::Image),
            WatermarkKind::Text => {
                (!self.text.text.trim().is_empty()).then(|| WatermarkContent::Text {
                    text: self.text.text.clone(),
                    font: self.text.font.clone(),
                    color: self.text.color,
                })
            }
        };
        let watermark = content
            .filter(|_| self.enabled)
            .map(|content| ExportWatermark {
                content,
                placement: self.placement(),
                opacity: self.opacity,
            });
        ExportSettings {
            watermark,
            ..settings.clone()
        }
    }

    /// Lays out and uploads the text the preview shows, filled in from
    /// `raw`, the open photo, when it changed.
    fn update_text_preview(&mut self, ctx: &egui::Context, raw: Option<&LoadedRaw>) {
        if self.kind != WatermarkKind::Text || !self.enabled {
            return;
        }
        let text = match raw {
            Some(raw) => CaptureDetail::fill(&self.text.text, raw),
            None => self.text.text.clone(),
        };
        let layout = text_layout(&text, &self.text.font, WatermarkContent::TEXT_ALIGN, 0.0);
        let em_size = layout.size_em();
        if em_size.iter().any(|edge| *edge <= 0.0) {
            self.text_preview = None;
            return;
        }
        let key = GraphicContent::Text(Arc::clone(&layout)).key();
        if self
            .text_preview
            .as_ref()
            .is_some_and(|preview| preview.key == key)
        {
            return;
        }
        let em = (PREVIEW_TEXT_EDGE / em_size[0].max(em_size[1])).min(PREVIEW_TEXT_MAX_EM);
        let coverage = layout.rasterize(em);
        let pixels = coverage
            .values()
            .iter()
            .map(|value| egui::Color32::from_white_alpha((value * 255.0).round() as u8))
            .collect();
        let texture = ctx.load_texture(
            "export-watermark-text",
            egui::ColorImage::new(
                [coverage.width() as usize, coverage.height() as usize],
                pixels,
            ),
            egui::TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..egui::TextureOptions::LINEAR
            },
        );
        self.text_preview = Some(TextPreview {
            key,
            texture,
            em: em_size,
        });
    }
}

/// `watermark`'s text with the capture details of `raw`, the photo it is
/// exported over, filled in.
pub(in crate::app) fn fill_capture_details(
    watermark: &mut Option<ExportWatermark>,
    raw: &LoadedRaw,
) {
    if let Some(ExportWatermark {
        content: WatermarkContent::Text { text, .. },
        ..
    }) = watermark
    {
        *text = CaptureDetail::fill(text, raw);
    }
}

impl CalibRawApp {
    /// Reads the saved watermark image on a worker, also behind a text
    /// watermark, so choosing Image shows it again. An image watermark
    /// without its image, as one never chosen, is off and becomes text.
    pub(in crate::app) fn load_saved_watermark(&mut self) {
        let Some(path) = self.watermark_path().filter(|path| path.is_file()) else {
            let watermark = &mut self.export.watermark;
            if watermark.kind == WatermarkKind::Image {
                watermark.enabled = false;
                watermark.kind = WatermarkKind::Text;
            }
            return;
        };
        self.start_watermark_load(LoadOrigin::Saved, move || read_image_file(&path));
    }

    pub(crate) fn apply_watermark_action(&mut self, action: WatermarkAction) {
        let watermark = &mut self.export.watermark;
        match action {
            WatermarkAction::SetEnabled(true)
                if watermark.kind == WatermarkKind::Image && watermark.image.is_none() =>
            {
                self.choose_watermark_image();
            }
            WatermarkAction::SetEnabled(enabled) => {
                if watermark.enabled != enabled {
                    watermark.enabled = enabled;
                    self.persist_performance_settings();
                }
            }
            WatermarkAction::SetKind(kind) => {
                if watermark.kind != kind {
                    watermark.kind = kind;
                    self.persist_performance_settings();
                }
            }
            WatermarkAction::ChooseImage => self.choose_watermark_image(),
            WatermarkAction::EditText(text) => {
                let text = WatermarkText::new(text.text, text.font, text.color);
                if watermark.text != text {
                    watermark.text = text;
                    watermark.unsaved = true;
                    self.egui_ctx.request_repaint();
                }
            }
            WatermarkAction::Place(placement) => {
                if watermark.placement() != placement {
                    // The size is the chosen kind's; the position is shared.
                    match watermark.kind {
                        WatermarkKind::Image => watermark.placement = placement,
                        WatermarkKind::Text => {
                            watermark.text_size = placement.size();
                            watermark.placement = placement.with_size(watermark.placement.size());
                        }
                    }
                    watermark.unsaved = true;
                    // `poll_watermark` saves it on a frame after the drag or
                    // slider is released.
                    self.egui_ctx.request_repaint();
                }
            }
            WatermarkAction::SetOpacity(opacity) => {
                if watermark.opacity != opacity {
                    watermark.opacity = opacity;
                    watermark.unsaved = true;
                    self.egui_ctx.request_repaint();
                }
            }
        }
    }

    fn choose_watermark_image(&mut self) {
        if self.export.watermark.loading.is_some() {
            return;
        }
        if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = crate::platform::FileDialog::new()
                .add_filter(tr("Images"), &["png", "jpg", "jpeg", "tif", "tiff"]);
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::WatermarkImage(dialog.pick_file_on_worker())
            }));
        } else if let Err(error) = self.platform.open_watermark_image() {
            self.report_error(ErrorKind::Watermark, error);
        }
    }

    /// Imports the image at `source` as the watermark and turns it on.
    pub(in crate::app) fn import_watermark_image(&mut self, source: PathBuf) {
        let destination = self.watermark_path();
        self.start_watermark_load(LoadOrigin::Chosen, move || {
            import_watermark(&source, destination.as_deref())
        });
    }

    /// Imports the image a platform picker copied into `folder`, then
    /// deletes the folder.
    pub(in crate::app) fn import_staged_watermark_image(&mut self, folder: PathBuf) {
        let destination = self.watermark_path();
        self.start_watermark_load(LoadOrigin::Chosen, move || {
            let imported = super::effect_graphics::staged_file(&folder)
                .and_then(|source| import_watermark(&source, destination.as_deref()));
            if let Err(error) = std::fs::remove_dir_all(&folder) {
                log::warn!("could not delete the watermark import folder: {error}");
            }
            imported
        });
    }

    /// Runs `load` on a worker; [`Self::poll_watermark`] installs its result.
    fn start_watermark_load(
        &mut self,
        origin: LoadOrigin,
        load: impl FnOnce() -> WatermarkLoad + Send + 'static,
    ) {
        self.export.watermark.loading = Some(PendingWatermarkLoad {
            receiver: spawn_ui_worker(&self.egui_ctx, load),
            origin,
        });
    }

    /// Installs a finished image load, updates the preview's text and saves
    /// a changed placement, opacity or text once the pointer is released, so
    /// a drag is not saved every frame.
    pub(in crate::app) fn poll_watermark(&mut self) {
        let finished = self.export.watermark.loading.as_ref().and_then(|pending| {
            match pending.receiver.try_recv() {
                Ok(result) => Some((pending.origin, result)),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    pending.origin,
                    Err(tr("the watermark worker stopped unexpectedly").to_owned()),
                )),
            }
        });
        if let Some((origin, result)) = finished {
            self.export.watermark.loading = None;
            self.finish_watermark_load(origin, result);
        }

        self.export
            .watermark
            .update_text_preview(&self.egui_ctx, self.develop.loaded_raw.as_deref());
        let watermark = &mut self.export.watermark;
        if watermark.unsaved && !self.egui_ctx.input(|input| input.pointer.any_down()) {
            watermark.unsaved = false;
            self.persist_performance_settings();
        }
    }

    fn finish_watermark_load(&mut self, origin: LoadOrigin, result: WatermarkLoad) {
        let result = result.and_then(|image| {
            let rgba = image.rgba().map_err(|error| error.to_string())?;
            Ok((image, rgba))
        });
        match result {
            Ok((image, rgba)) => {
                let texture = self.egui_ctx.load_texture(
                    "export-watermark",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        &rgba,
                    ),
                    egui::TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..egui::TextureOptions::LINEAR
                    },
                );
                let watermark = &mut self.export.watermark;
                watermark.image = Some(image);
                watermark.texture = Some(texture);
                if origin == LoadOrigin::Chosen {
                    watermark.enabled = true;
                    watermark.kind = WatermarkKind::Image;
                    self.persist_performance_settings();
                }
            }
            Err(error) => {
                let watermark = &mut self.export.watermark;
                if origin == LoadOrigin::Saved && watermark.kind == WatermarkKind::Image {
                    watermark.enabled = false;
                }
                self.report_error(
                    ErrorKind::Watermark,
                    tr_fmt(
                        "Could not load the watermark image: {error}",
                        &[("error", &error)],
                    ),
                );
            }
        }
    }

    fn watermark_path(&self) -> Option<PathBuf> {
        self.preferences
            .performance_settings_path
            .as_deref()
            .map(|settings| settings.with_file_name(WATERMARK_FILE_NAME))
    }
}

/// Reads the image file at `path`, as the watermark or an Image effect's
/// picture.
pub(super) fn read_image_file(path: &Path) -> WatermarkLoad {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if size > MAX_WATERMARK_FILE_BYTES {
        return Err(tr_fmt(
            "the image is larger than {megabytes} MB",
            &[("megabytes", &(MAX_WATERMARK_FILE_BYTES / (1024 * 1024)))],
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    GraphicImage::import(&bytes).map_err(|error| error.to_string())
}

/// Reads `source` and keeps it at `destination` as PNG, so the image
/// survives the original being moved or its access being revoked.
fn import_watermark(source: &Path, destination: Option<&Path>) -> WatermarkLoad {
    use image::ImageEncoder;
    let image = read_image_file(source)?;
    if let Some(destination) = destination {
        let rgba = image.rgba().map_err(|error| error.to_string())?;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &rgba,
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|error| {
                tr_fmt(
                    "could not encode the watermark: {error}",
                    &[("error", &error)],
                )
            })?;
        calibraw_core::file_ops::write_bytes_atomically(destination, &png).map_err(|error| {
            tr_fmt(
                "could not save the watermark: {error}",
                &[("error", &error)],
            )
        })?;
    }
    Ok(image)
}
