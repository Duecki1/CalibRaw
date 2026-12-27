use super::*;
use crate::photo_label::photo_label;
use crate::sidecar::SidecarTarget;

impl CalibRawApp {
    /// Drops every decoded RAW, for settings that change what decodes produce,
    /// and stops a prefetch still decoding with the old settings.
    pub(in crate::app) fn clear_decoded_raws(&mut self) {
        self.cancel_neighbour_prefetch();
        self.develop.decoded_raws.clear();
    }

    pub(in crate::app) fn new_image_exposure(&self) -> ExposureParams {
        let previous = self.develop.exposure;
        let mut exposure = ExposureParams::scene_referred_default();

        exposure.highlight_clip = previous.highlight_clip;
        exposure.highlight_reconstruction = previous.highlight_reconstruction;
        exposure.demosaic_mode = previous.demosaic_mode;
        exposure.dual_threshold = previous.dual_threshold;
        exposure.frequency_chroma = previous.frequency_chroma;
        exposure
    }

    /// Shows the thumbnail of `photo` while it opens: the Library's, or for a
    /// folder photo the Library has none of, one cached on disk.
    pub(in crate::app) fn prepare_develop_loading_thumbnail(&mut self, photo: &SidecarTarget) {
        const LOADING_THUMBNAIL_EDGE: u32 = 512;

        self.develop_ui.loading_thumbnail.clear();
        self.ui.adaptive_preview_backdrop = crate::ui::theme::CANVAS_BACKDROP;
        self.develop_ui.loading_thumbnail.photo = Some(photo.clone());
        let context = self.egui_ctx.clone();
        if self.show_library_loading_thumbnail(photo, &context) {
            return;
        }
        let SidecarTarget::Desktop(file) = photo.clone() else {
            return;
        };

        let repaint = self.egui_ctx.clone();
        let (sender, receiver) = mpsc::channel();
        match std::thread::Builder::new()
            .name("calibraw-loading-thumbnail".to_owned())
            .spawn(move || {
                let result = crate::ui::library::load_desktop_cached_thumbnail(
                    &file,
                    LOADING_THUMBNAIL_EDGE,
                );
                let _ = sender.send(result);
                repaint.request_repaint();
            }) {
            Ok(_) => self.develop_ui.loading_thumbnail.receiver = Some(receiver),
            Err(error) => log::warn!("could not start loading-thumbnail worker: {error}"),
        }
    }

    /// Whether the Library had a thumbnail of `photo` to show while it opens.
    fn show_library_loading_thumbnail(
        &mut self,
        photo: &SidecarTarget,
        context: &egui::Context,
    ) -> bool {
        let Some((texture, size, adaptive_backdrop)) =
            self.library.loading_thumbnail(photo, context)
        else {
            return false;
        };
        self.develop_ui.loading_thumbnail.texture = Some(texture);
        self.develop_ui.loading_thumbnail.texture_size = Some(size);
        if let Some(color) = adaptive_backdrop {
            self.ui.adaptive_preview_backdrop = color;
        }
        true
    }

    pub(crate) fn refresh_develop_loading_thumbnail(&mut self, context: &egui::Context) {
        let Some(photo) = self.develop_ui.loading_thumbnail.photo.clone() else {
            return;
        };

        self.library.poll(context);
        if self.develop_ui.loading_thumbnail.texture.is_none() {
            self.show_library_loading_thumbnail(&photo, context);
        }

        let event = self
            .develop_ui
            .loading_thumbnail
            .receiver
            .as_ref()
            .and_then(|receiver| match receiver.try_recv() {
                Ok(event) => Some(Ok(event)),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(())),
            });
        let Some(event) = event else {
            return;
        };
        self.develop_ui.loading_thumbnail.receiver = None;

        let Ok(result) = event else {
            return;
        };
        if self.develop_ui.loading_thumbnail.texture.is_some() {
            return;
        }
        match result {
            Ok(Some(thumbnail)) => {
                self.ui.adaptive_preview_backdrop =
                    crate::ui::theme::adaptive_backdrop_from_rgba(&thumbnail.rgba);
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [thumbnail.width as usize, thumbnail.height as usize],
                    &thumbnail.rgba,
                );
                self.develop_ui.loading_thumbnail.texture = Some(context.load_texture(
                    format!("develop-loading-thumbnail-{}", photo_label(&photo)),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
                self.develop_ui.loading_thumbnail.texture_size =
                    Some([thumbnail.width, thumbnail.height]);
            }
            Ok(None) => {}
            Err(error) => log::warn!(
                "could not load cached thumbnail for {}: {error}",
                photo_label(&photo)
            ),
        }
    }
}
