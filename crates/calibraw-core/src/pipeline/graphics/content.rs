//! What a Text or Image slot draws, as renderers receive it, and the cache of
//! laid-out text they share.
//!
//! Laying out a block shapes every line, which is too slow to repeat each time
//! an edit is packed for the GPU (every frame of a drag) or its handles are
//! drawn. [`text_layout`] keeps the blocks laid out last behind a lock that is
//! held only to look one up or store it, never while text is shaped.

use super::fonts::{has_font, resolve_font, FontId};
use super::image_view::ImageView;
use super::text::{TextAlign, TextLayout};
use crate::fnv;
use std::sync::{Arc, Mutex, PoisonError};

/// Blocks [`text_layout`] keeps; an edit rarely holds more.
const CACHED_LAYOUTS: usize = 16;

/// One block of text or one image, ready to draw at any size.
#[derive(Clone, Debug)]
pub enum GraphicContent {
    Text(Arc<TextLayout>),
    Image(ImageView),
}

impl GraphicContent {
    /// Identifies what is drawn: equal for the same text in the same font,
    /// alignment and width, or the same part of the same image.
    pub fn key(&self) -> u64 {
        match self {
            Self::Text(layout) => layout.key,
            Self::Image(image) => image.id(),
        }
    }

    /// The width and height of what is drawn relative to the block's size: in
    /// em for text, and with the longer side 1 for an image. Zero for text
    /// without glyphs.
    pub fn unit_extent(&self) -> [f32; 2] {
        match self {
            Self::Text(layout) => layout.size_em(),
            Self::Image(image) => {
                let longer = image.width().max(image.height()).max(1) as f32;
                [
                    image.width() as f32 / longer,
                    image.height() as f32 / longer,
                ]
            }
        }
    }

    /// The width of the block relative to its size: text that wraps may be
    /// narrower than its block.
    pub fn unit_width(&self) -> f32 {
        match self {
            Self::Text(layout) => layout.width_em(),
            Self::Image(_) => self.unit_extent()[0],
        }
    }

    /// How far right of the block's center the center of what is drawn lies,
    /// relative to the block's size.
    pub fn unit_shift(&self) -> f32 {
        match self {
            Self::Text(layout) => layout.shift_em(),
            Self::Image(_) => 0.0,
        }
    }

    /// [`Self::key`] folded to 24 bits, which a float lane holds exactly, so a
    /// change of content changes the packed slot.
    pub fn lane_key(&self) -> f32 {
        let key = self.key();
        ((key ^ (key >> 24) ^ (key >> 48)) & 0xff_ffff) as f32
    }
}

struct CachedLayout {
    text: String,
    font: FontId,
    align: TextAlign,
    width: f32,
    /// Whether the font was found, rather than replaced by the default.
    resolved: bool,
    layout: Arc<TextLayout>,
}

static LAYOUTS: Mutex<Vec<CachedLayout>> = Mutex::new(Vec::new());

/// `text` laid out in `font` with `align` and wrapped at `width`
/// ([`TextLayout::new`]), from the cache when it was laid out recently. A font
/// this device lacks sets it in the default font.
pub fn text_layout(text: &str, font: &FontId, align: TextAlign, width: f32) -> Arc<TextLayout> {
    let resolved = has_font(font);
    let matches = |entry: &CachedLayout| {
        entry.text == text
            && entry.font == *font
            && entry.align == align
            && entry.width == width
            && entry.resolved == resolved
    };
    {
        // A poisoned cache holds only complete entries.
        let mut layouts = LAYOUTS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = layouts.iter().position(matches) {
            let entry = layouts.remove(index);
            let layout = Arc::clone(&entry.layout);
            layouts.insert(0, entry);
            return layout;
        }
    }
    let mut laid_out = TextLayout::new(text, resolve_font(font), align, width);
    laid_out.key = text_key(text, font, align, width, resolved);
    let layout = Arc::new(laid_out);
    let mut layouts = LAYOUTS.lock().unwrap_or_else(PoisonError::into_inner);
    if !layouts.iter().any(matches) {
        layouts.insert(
            0,
            CachedLayout {
                text: text.to_owned(),
                font: font.clone(),
                align,
                width,
                resolved,
                layout: Arc::clone(&layout),
            },
        );
        layouts.truncate(CACHED_LAYOUTS);
    }
    layout
}

fn text_key(text: &str, font: &FontId, align: TextAlign, width: f32, resolved: bool) -> u64 {
    let align = match align {
        TextAlign::Left => 0,
        TextAlign::Center => 1,
        TextAlign::Right => 2,
    };
    text.bytes()
        .chain([0])
        .chain(font.as_str().bytes())
        .chain([0, align, u8::from(resolved)])
        .chain(width.to_le_bytes())
        .fold(fnv::OFFSET_BASIS, fnv::step)
}
