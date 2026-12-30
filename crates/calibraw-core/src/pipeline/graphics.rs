//! Text and images drawn over the photo, by the Text and Image effects
//! (`masks::effects::{text, image}`) and the export watermark.
//!
//! Everything here is independent of resolution: the fonts ([`fonts`]), text
//! laid out in units of its font size ([`TextLayout`]) and its coverage at any
//! size, and the images ([`GraphicImage`]). Each renderer turns them into
//! pixels at the size it draws them (calibraw-gpu's graphics atlas, the
//! watermark).

mod blend;
mod content;
mod coverage;
pub mod fonts;
mod image;
mod image_view;
mod text;

pub use blend::BlendMode;
pub use content::{text_layout, GraphicContent};
pub use coverage::Coverage;
pub use fonts::{FontId, FontInfo, MAX_FONT_FILE_BYTES};
pub use image::{GraphicImage, GraphicImageError};
pub use image_view::{ImagePixels, ImageView};
pub use text::{TextAlign, TextLayout, MAX_TEXT_CHARS, MAX_TEXT_LINES};
