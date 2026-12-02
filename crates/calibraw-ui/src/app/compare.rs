//! Compare: the edit beside its original or beside a reference photo.
//!
//! Compare is one switch (the Compare button, the Compare shortcut) that shows
//! the remembered layout ([`CompareLayout`]). What the edit is compared with
//! is the original, or a reference photo chosen from the filmstrip, kept for
//! the session while other photos open.
//!
//! - Full view with the original is the preview rendering the original in
//!   place of the edit (`PreviewState::original_toggled`), as a touch hold
//!   does.
//! - Split view and Side by side paint the original from pictures the preview
//!   graphs rendered once (`OriginalPictures`), so the edit keeps rendering
//!   beside it.
//! - A reference photo is its saved edits rendered on a worker
//!   ([`load_reference_preview`]), painted at the same zoom and centre as the
//!   open photo.
//!
//! The layout and the orientation are preferences; whether Compare is on, the
//! divider and the reference are not saved.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::ui::library::{load_reference_preview, FilmstripItem, LibraryAssetId, LibraryLocator};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The long edge a reference photo is rendered at.
const REFERENCE_PREVIEW_EDGE: u32 = 2048;
/// Held by the reference worker while it decodes and renders, so a worker
/// for a replaced reference finishes before the next one starts.
static REFERENCE_PREVIEW_SERIAL: OnceLock<Mutex<()>> = OnceLock::new();

/// How Compare shows the edit and what it is compared with. Saved by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompareLayout {
    /// The original or the reference in place of the edit.
    #[default]
    Full,
    /// One view, divided by a line the user drags: the original or the
    /// reference before it, the edit after it.
    Split,
    /// Two views that zoom and pan together: the original or the reference,
    /// then the edit.
    SideBySide,
}

impl CompareLayout {
    pub(crate) const ALL: [Self; 3] = [Self::Full, Self::Split, Self::SideBySide];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Full => tr("Full view"),
            Self::Split => tr("Split view"),
            Self::SideBySide => tr("Side by side"),
        }
    }
}

/// Which way Split view divides the photo and Side by side places its views.
/// Saved by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompareOrientation {
    /// Split view divides across the longer side of the canvas; Side by side
    /// places the views where they show the photo larger.
    #[default]
    Automatic,
    LeftRight,
    TopBottom,
}

impl CompareOrientation {
    pub(crate) const ALL: [Self; 3] = [Self::Automatic, Self::LeftRight, Self::TopBottom];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Automatic => tr("Automatic"),
            Self::LeftRight => tr("Left and right"),
            Self::TopBottom => tr("Top and bottom"),
        }
    }
}

/// Compare's state for the session.
pub(crate) struct CompareState {
    on: bool,
    /// Where Split view's divider crosses the photo in view, from its left or
    /// top edge (0) to its right or bottom edge (1).
    split: f32,
    reference: Option<ReferencePhoto>,
}

impl Default for CompareState {
    fn default() -> Self {
        Self {
            on: false,
            split: 0.5,
            reference: None,
        }
    }
}

impl CompareState {
    /// Whether Compare is on, in whichever layout.
    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    pub(crate) fn reference(&self) -> Option<&ReferencePhoto> {
        self.reference.as_ref()
    }
}

/// The photo the edit is compared with instead of its original.
pub(crate) struct ReferencePhoto {
    asset: LibraryAssetId,
    label: String,
    /// The best picture so far: the filmstrip thumbnail until the render
    /// arrives.
    picture: Option<(egui::TextureHandle, [u32; 2])>,
    receiver: Option<mpsc::Receiver<Result<RawThumbnail, String>>>,
    error: Option<String>,
}

impl ReferencePhoto {
    pub(crate) fn asset(&self) -> &LibraryAssetId {
        &self.asset
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }
}

/// What the canvas shows beside the edit, or in place of it, while Compare is
/// on, unless the preview itself shows the original (Full view).
pub(crate) struct CompareCanvas {
    pub(crate) layout: CompareLayout,
    pub(crate) orientation: CompareOrientation,
    /// See [`CompareState::split`].
    pub(crate) split: f32,
    pub(crate) other: CompareOther,
}

/// What the edit is compared with on the canvas.
pub(crate) enum CompareOther {
    /// The original, as the preview graphs rendered it ([`OriginalPictures`]).
    Original,
    Reference {
        label: String,
        /// The picture and its size in pixels; `None` until one is loaded.
        picture: Option<(egui::TextureId, [u32; 2])>,
        /// A sharper picture is still being rendered.
        loading: bool,
        error: Option<String>,
    },
}

impl CalibRawApp {
    /// Switches Compare on in the remembered layout, or off.
    pub(crate) fn toggle_compare(&mut self) {
        self.set_compare(!self.compare.on);
    }

    pub(crate) fn set_compare(&mut self, on: bool) {
        self.compare.on = on;
        self.sync_compare_original_toggle();
    }

    /// Remembers `layout` and shows Compare in it.
    pub(crate) fn set_compare_layout(&mut self, layout: CompareLayout) {
        if self.preferences.compare_layout != layout {
            self.preferences.compare_layout = layout;
            self.persist_performance_settings();
        }
        self.set_compare(true);
    }

    /// A layout shortcut (Lightroom's Before/After keys): shows Compare in
    /// `layout`, also remembering `orientation` when one is given, or
    /// switches Compare off when it already shows them.
    pub(crate) fn toggle_compare_layout(
        &mut self,
        layout: CompareLayout,
        orientation: Option<CompareOrientation>,
    ) {
        let showing = self.compare.on
            && self.preferences.compare_layout == layout
            && orientation
                .is_none_or(|orientation| self.preferences.compare_orientation == orientation);
        if showing {
            self.set_compare(false);
            return;
        }
        if let Some(orientation) = orientation {
            self.set_compare_orientation(orientation);
        }
        self.set_compare_layout(layout);
    }

    pub(crate) fn set_compare_orientation(&mut self, orientation: CompareOrientation) {
        if self.preferences.compare_orientation == orientation {
            return;
        }
        self.preferences.compare_orientation = orientation;
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    /// Moves Split view's divider; see [`CompareState::split`].
    pub(crate) fn set_compare_split(&mut self, split: f32) {
        self.compare.split = split.clamp(0.0, 1.0);
        self.egui_ctx.request_repaint();
    }

    /// Compares the edit with the filmstrip photo `item`, side by side unless
    /// Split view is chosen, as Full view would hide the edit.
    pub(crate) fn compare_with_photo(&mut self, item: &FilmstripItem) {
        let photo = match &item.asset.locator {
            LibraryLocator::Desktop(path) => EditedPhoto::File(path.clone()),
            LibraryLocator::Android { uri } => EditedPhoto::MediaLibrary {
                uri: uri.clone(),
                display_name: item.asset.display_name.clone(),
            },
        };
        let mut reference = ReferencePhoto {
            asset: item.asset.id.clone(),
            label: item.asset.display_name.clone(),
            picture: item.texture.clone().zip(item.thumbnail_size),
            receiver: None,
            error: None,
        };
        match self.spawn_reference_render(photo) {
            Ok(receiver) => reference.receiver = Some(receiver),
            Err(error) => {
                reference.error = Some(error.clone());
                self.report_error(ErrorKind::Preview, error);
            }
        }
        self.compare.reference = Some(reference);
        if self.preferences.compare_layout == CompareLayout::Full {
            self.set_compare_layout(CompareLayout::SideBySide);
        } else {
            self.set_compare(true);
        }
    }

    /// Compares with the original again.
    pub(crate) fn clear_compare_reference(&mut self) {
        // A worker still rendering it finds its receiver gone.
        self.compare.reference = None;
        self.sync_compare_original_toggle();
    }

    /// What the canvas paints for Compare this frame; `None` while Compare
    /// is off or the preview itself shows the original.
    pub(crate) fn compare_canvas(&self) -> Option<CompareCanvas> {
        if !self.compare.on {
            return None;
        }
        let layout = self.preferences.compare_layout;
        let other = match &self.compare.reference {
            Some(reference) => CompareOther::Reference {
                label: reference.label.clone(),
                picture: reference
                    .picture
                    .as_ref()
                    .map(|(texture, size)| (texture.id(), *size)),
                loading: reference.receiver.is_some(),
                error: reference.error.clone(),
            },
            None if layout == CompareLayout::Full => return None,
            None => CompareOther::Original,
        };
        Some(CompareCanvas {
            layout,
            orientation: self.preferences.compare_orientation,
            split: self.compare.split,
            other,
        })
    }

    /// Whether the canvas paints the original beside the edit (Split view or
    /// Side by side without a reference), from [`OriginalPictures`].
    pub(crate) fn compare_paints_original(&self) -> bool {
        self.compare.on
            && self.compare.reference.is_none()
            && self.preferences.compare_layout != CompareLayout::Full
    }

    /// A new photo switches Compare off, unless it compares with a
    /// reference, which is there to compare photo after photo with.
    pub(in crate::app) fn compare_new_document(&mut self) {
        if self.compare.reference.is_none() {
            self.compare.on = false;
        }
    }

    /// Takes the reference worker's render once it arrives.
    pub(in crate::app) fn poll_compare_reference(&mut self) {
        let Some(reference) = self.compare.reference.as_mut() else {
            return;
        };
        let Some(receiver) = reference.receiver.as_ref() else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("The reference photo worker stopped unexpectedly.").to_owned())
            }
        };
        reference.receiver = None;
        match result {
            Ok(thumbnail) => {
                let size = [thumbnail.width, thumbnail.height];
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [thumbnail.width as usize, thumbnail.height as usize],
                    &thumbnail.rgba,
                );
                let texture = self.egui_ctx.load_texture(
                    "develop-compare-reference",
                    image,
                    egui::TextureOptions::LINEAR,
                );
                reference.picture = Some((texture, size));
                reference.error = None;
            }
            Err(error) => {
                reference.error = Some(error.clone());
                self.report_error(ErrorKind::Preview, error);
            }
        }
        self.egui_ctx.request_repaint();
    }

    /// Full view without a reference is the preview rendering the original.
    fn sync_compare_original_toggle(&mut self) {
        let full_original = self.compare.on
            && self.compare.reference.is_none()
            && self.preferences.compare_layout == CompareLayout::Full;
        if self.preview.original_toggled != full_original {
            self.preview.original_toggled = full_original;
            self.refresh_original_preview();
        }
        self.egui_ctx.request_repaint();
    }

    /// Renders `photo`'s saved edits on a worker for the reference.
    fn spawn_reference_render(
        &self,
        photo: EditedPhoto,
    ) -> Result<mpsc::Receiver<Result<RawThumbnail, String>>, String> {
        let (sender, receiver) = mpsc::channel();
        let decode_gate = self.library.decode_gate();
        let gpu = self.library.saved_edits_gpu().cloned();
        let settings = self.saved_edits_settings();
        let platform = Arc::clone(&self.platform);
        let repaint = self.egui_ctx.clone();
        std::thread::Builder::new()
            .name("calibraw-reference-preview".to_owned())
            .spawn(move || {
                let serial = REFERENCE_PREVIEW_SERIAL.get_or_init(|| Mutex::new(()));
                // The lock guards no data, so a poisoned one is usable.
                let _serial = serial.lock().unwrap_or_else(PoisonError::into_inner);
                let result = load_reference_preview(
                    &photo,
                    REFERENCE_PREVIEW_EDGE,
                    gpu.as_ref().map(|gpu| (gpu, &settings)),
                    &*platform,
                    &decode_gate,
                );
                // A replaced reference dropped its receiver.
                let _ = sender.send(result);
                repaint.request_repaint();
            })
            .map(|_| receiver)
            .map_err(|error| {
                tr_fmt(
                    "Could not start the reference photo worker: {error}",
                    &[("error", &error)],
                )
            })
    }
}
