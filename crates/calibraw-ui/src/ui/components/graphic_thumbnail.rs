//! A small preview of an image the user chose, beside the button that
//! replaces it: the export watermark's, each Image effect picture's and the
//! one Camera match gives the photo the look of.

use crate::app::spawn_ui_worker;
use crate::i18n::tr;
use crate::pipeline::graphics::{GraphicImageError, ImageView};
use eframe::egui::{self, mutex::Mutex, Ui};
use std::sync::{mpsc, Arc};

/// The box a thumbnail is fitted into, in control heights: twice as wide as
/// tall.
const BOX: egui::Vec2 = egui::vec2(4.0, 2.0);
/// The longest side, in pixels, of [`image_choice`]'s picture: enough for the
/// box on a high-density screen.
const THUMBNAIL_EDGE: u32 = 512;

/// `texture`, showing an image of `size` pixels, fitted into the thumbnail's
/// box, or its place while it loads; `alt_text` names it for assistive
/// technology.
pub(crate) fn graphic_thumbnail(
    ui: &mut Ui,
    texture: Option<egui::TextureId>,
    size: [u32; 2],
    alt_text: &str,
) {
    let bounds = BOX * moduwu_design::Metrics::of(ui.ctx()).control_height;
    let image = egui::vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    let fitted = image * (bounds.x / image.x).min(bounds.y / image.y);
    match texture {
        Some(texture) => {
            ui.add(egui::Image::new((texture, fitted)).alt_text(alt_text));
        }
        None => {
            ui.allocate_space(fitted);
        }
    }
}

/// Choose image, or `picture` beside Replace image with `details` below the
/// button; whether the button was clicked.
pub(crate) fn image_choice(
    ui: &mut Ui,
    picture: Option<&ImageView>,
    details: impl FnOnce(&mut Ui, &ImageView),
) -> bool {
    let choose = |ui: &mut Ui, label| {
        moduwu_design::labelled_icon_button(
            ui,
            moduwu_design::ButtonKind::Secondary,
            Some(moduwu_design::Icon::Image),
            label,
            None,
        )
        .clicked()
    };
    let Some(picture) = picture else {
        return choose(ui, tr("Choose image"));
    };
    ui.horizontal(|ui| {
        view_thumbnail(ui, picture);
        ui.vertical(|ui| {
            let clicked = choose(ui, tr("Replace image"));
            details(ui, picture);
            clicked
        })
        .inner
    })
    .inner
}

/// The size of `image` in pixels, on one line.
pub(crate) fn image_size_label(ui: &mut Ui, image: &ImageView) {
    let size = format!("{} × {}", image.width(), image.height());
    ui.add(egui::Label::new(egui::RichText::new(size).weak()).extend());
}

/// The thumbnail of `image`, kept until this place in the UI shows another
/// image or crop.
fn view_thumbnail(ui: &mut Ui, image: &ImageView) {
    type Held = Arc<Mutex<(u64, ReducedImage)>>;
    let id = ui.id().with("thumbnail");
    let held = ui
        .data(|data| data.get_temp::<Held>(id))
        .filter(|held| held.lock().0 == image.id())
        .unwrap_or_else(|| {
            let reduced = ReducedImage::of(ui.ctx(), image.clone(), THUMBNAIL_EDGE);
            let held = Held::new(Mutex::new((image.id(), reduced)));
            ui.data_mut(|data| data.insert_temp(id, held.clone()));
            held
        });
    let texture = match held.lock().1.poll(ui.ctx()) {
        Some(Ok(texture)) => Some(texture.id()),
        Some(Err(_)) | None => None,
    };
    let size = [image.width(), image.height()];
    graphic_thumbnail(ui, texture, size, tr("Image"));
}

/// The texture of an image reduced on a worker, as an image may have far more
/// pixels than the UI thread can go through in a frame.
pub(crate) enum ReducedImage {
    Loading(mpsc::Receiver<Result<egui::ColorImage, GraphicImageError>>),
    Done(Result<egui::TextureHandle, String>),
}

impl ReducedImage {
    /// `image` for a texture of at most `edge` pixels a side.
    pub(crate) fn of(ctx: &egui::Context, image: ImageView, edge: u32) -> Self {
        Self::Loading(spawn_ui_worker(ctx, move || reduced(&image, edge)))
    }

    /// The texture, or why there is none, once the worker is done.
    pub(crate) fn poll(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<Result<&egui::TextureHandle, &str>> {
        if let Self::Loading(receiver) = self {
            let loaded = match receiver.try_recv() {
                Ok(loaded) => loaded.map_err(|error| error.to_string()),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(tr("the file could not be read").to_owned())
                }
            };
            *self = Self::Done(loaded.map(|image| {
                ctx.load_texture("reduced-image", image, egui::TextureOptions::LINEAR)
            }));
        }
        match self {
            Self::Loading(_) => None,
            Self::Done(loaded) => Some(loaded.as_ref().map_err(String::as_str)),
        }
    }
}

fn reduced(image: &ImageView, edge: u32) -> Result<egui::ColorImage, GraphicImageError> {
    let whole = image.image();
    let rgba = whole.rgba()?;
    // Reads the decoded pixels in place; only the reduced copy is allocated.
    let pixels = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
        whole.width(),
        whole.height(),
        &rgba[..],
    )
    .expect("a decoded image holds all its pixels");
    let [left, top, ..] = image.rect();
    let size = [image.width(), image.height()];
    let kept = image::imageops::crop_imm(&pixels, left, top, size[0], size[1]);
    let scale = (edge as f32 / size[0].max(size[1]) as f32).min(1.0);
    let [width, height] = size.map(|side| ((side as f32 * scale).round() as u32).max(1));
    let reduced = image::imageops::thumbnail(&*kept, width, height);
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        reduced.as_raw(),
    ))
}
