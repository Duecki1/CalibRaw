//! Composition of replay video frames from rendered stills: fitting stills
//! to the canvas, transitions, stage titles and the brand outro. Frames are
//! tightly packed 8-bit sRGB `rgb24` rows.

use image::{imageops::FilterType, ImageBuffer, Rgba};
use rayon::prelude::*;
use std::ops::Range;

use crate::i18n::tr_fmt;
use crate::pipeline::{downscale_display_rgba8, RawThumbnail};

pub(super) const BRAND_TITLE: &str = "CalibRaw";
/// Video text stays English: the bitmap font has only the letters it uses.
const BRAND_SUBTITLE: &str = "A fast, GPU-accelerated open source RAW editor.";

const BRAND_ICON_PNG: &[u8] = include_bytes!("../../../../../packaging/icons/calibraw-256.png");

/// Pixels composed at a time on one thread.
const PARALLEL_PIXELS: usize = 64 * 1024;

pub(super) fn even_dimension(value: u32) -> u32 {
    let value = value.max(2);
    if value.is_multiple_of(2) {
        value
    } else {
        value - 1
    }
}

pub(super) fn replay_canvas_dimensions(width: u32, height: u32) -> (u32, u32) {
    let width = width.max(1);
    let height = height.max(1);
    let (maximum_width, maximum_height) = if width >= height {
        (1920.0_f64, 1080.0_f64)
    } else {
        (1080.0_f64, 1920.0_f64)
    };
    let scale = (maximum_width / f64::from(width)).min(maximum_height / f64::from(height));
    let output_width = (f64::from(width) * scale).round().max(2.0) as u32;
    let output_height = (f64::from(height) * scale).round().max(2.0) as u32;
    (even_dimension(output_width), even_dimension(output_height))
}

/// Where a photo lies on the canvas, in canvas pixels. It reaches past the
/// canvas where the frame cuts off its edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PhotoRect {
    pub(super) origin: [i32; 2],
    pub(super) size: [u32; 2],
}

impl PhotoRect {
    /// The canvas columns and rows the photo covers.
    pub(super) fn visible(self, canvas: [u32; 2]) -> [Range<u32>; 2] {
        [0, 1].map(|axis| {
            let start = self.origin[axis].max(0) as u32;
            let end = (i64::from(self.origin[axis]) + i64::from(self.size[axis]))
                .clamp(i64::from(start), i64::from(canvas[axis])) as u32;
            start..end
        })
    }
}

/// How the photo sits on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Framing {
    /// All of it, centred on dark grey.
    Whole,
    /// It fills the canvas where that cuts off no more than a third of it
    /// ([`SHOWCASE_LEAST_SHOWN`]). A wider photo shows whole, over a dark, blurred
    /// copy of itself.
    Showcase,
}

/// The least share of a photo a showcase shows to fill its frame. 9:16 shows 84 %
/// of a 2:3 photo, 75 % of a 3:4 one and 70 % of a 4:5 one.
const SHOWCASE_LEAST_SHOWN: f64 = 2.0 / 3.0;

/// The video frame and how photos sit on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Canvas {
    /// In pixels.
    pub(super) size: [u32; 2],
    pub(super) framing: Framing,
}

impl Canvas {
    /// Where a photo of `photo` pixels goes on the canvas, centred.
    pub(super) fn place(self, photo: [u32; 2]) -> PhotoRect {
        let canvas = self.size;
        let [across, down] =
            [0, 1].map(|axis| f64::from(canvas[axis]) / f64::from(photo[axis].max(1)));
        let (fit, fill) = (across.min(down), across.max(down));
        let fills = self.framing == Framing::Showcase && fit / fill >= SHOWCASE_LEAST_SHOWN;
        let size = [0, 1].map(|axis| {
            let edge = f64::from(canvas[axis]);
            if fills {
                (f64::from(photo[axis]) * fill).round().max(edge) as u32
            } else {
                (f64::from(photo[axis]) * fit).round().clamp(1.0, edge) as u32
            }
        });
        PhotoRect {
            origin: [0, 1].map(|axis| (canvas[axis] as i32 - size[axis] as i32) / 2),
            size,
        }
    }

    /// The canvas behind the photo.
    fn background(self, still: &RawThumbnail) -> Vec<u8> {
        let [width, height] = self.size;
        match self.framing {
            Framing::Whole => vec![18u8; width as usize * height as usize * 3],
            Framing::Showcase => blurred_backdrop(still, self.size),
        }
    }
}

/// Canvas pixels across each pixel of the picture a backdrop is enlarged from.
const BACKDROP_REDUCTION: u32 = 40;
/// How bright the backdrop is beside the photo it repeats.
const BACKDROP_BRIGHTNESS: f32 = 0.35;

/// `still` enlarged to cover the canvas, blurred and darkened.
fn blurred_backdrop(still: &RawThumbnail, [width, height]: [u32; 2]) -> Vec<u8> {
    let source =
        ImageBuffer::<Rgba<u8>, _>::from_raw(still.width, still.height, still.rgba.as_slice())
            .expect("a rendered still has the byte count of its size");
    let [small_width, small_height] =
        [width, height].map(|edge| edge.div_ceil(BACKDROP_REDUCTION).max(1));
    let scale = (f64::from(small_width) / f64::from(still.width.max(1)))
        .max(f64::from(small_height) / f64::from(still.height.max(1)));
    let covering = [(still.width, small_width), (still.height, small_height)]
        .map(|(edge, small)| ((f64::from(edge) * scale).round() as u32).max(small));
    let small = image::imageops::thumbnail(&source, covering[0], covering[1]);
    let small = image::imageops::crop_imm(
        &small,
        (covering[0] - small_width) / 2,
        (covering[1] - small_height) / 2,
        small_width,
        small_height,
    )
    .to_image();
    let small = image::imageops::blur(&small, 1.5);
    image::imageops::resize(&small, width, height, FilterType::Gaussian)
        .pixels()
        .flat_map(|pixel| {
            let [red, green, blue, _] = pixel.0;
            [red, green, blue].map(|channel| to_level(f32::from(channel) * BACKDROP_BRIGHTNESS))
        })
        .collect()
}

/// `canvas` with `still` resampled into `rect` ([`Canvas::place`]).
pub(super) fn fit_to_canvas(still: &RawThumbnail, rect: PhotoRect, canvas: Canvas) -> Vec<u8> {
    let [width, height] = rect.size;
    let resized;
    let pixels = if [width, height] == [still.width, still.height] {
        &still.rgba
    } else if width <= still.width && height <= still.height {
        resized =
            downscale_display_rgba8(&still.rgba, [still.width, still.height], [width, height]);
        &resized
    } else {
        // A photo smaller than the video is enlarged.
        let source =
            ImageBuffer::<Rgba<u8>, _>::from_raw(still.width, still.height, still.rgba.as_slice())
                .expect("a rendered still has the byte count of its size");
        resized = image::imageops::resize(&source, width, height, FilterType::Lanczos3).into_raw();
        &resized
    };
    let canvas_size = canvas.size;
    let mut canvas = canvas.background(still);
    let [columns, rows] = rect.visible(canvas_size);
    // The photo's first column and row on the canvas.
    let [left, top] = [(0, columns.start), (1, rows.start)]
        .map(|(axis, start)| (start as i32 - rect.origin[axis]) as usize);
    let photo_rows = canvas
        .chunks_exact_mut(canvas_size[0] as usize * 3)
        .skip(rows.start as usize)
        .take(rows.len());
    for (row, source) in photo_rows.zip(pixels.chunks_exact(width as usize * 4).skip(top)) {
        let row = &mut row[columns.start as usize * 3..columns.end as usize * 3];
        for (pixel, source) in row
            .chunks_exact_mut(3)
            .zip(source.chunks_exact(4).skip(left))
        {
            pixel.copy_from_slice(&source[..3]);
        }
    }
    canvas
}

pub(super) fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn smootherstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// `value`, a blend of 8-bit channels and so within 0 to 255, rounded to the
/// nearest level. `f32::round` is a library call on x86-64, which keeps the
/// loops below from being vectorized.
fn to_level(value: f32) -> u8 {
    (value + 0.5) as i32 as u8
}

pub(super) fn crossfade(a: &[u8], b: &[u8], amount: f32, output: &mut [u8]) {
    const CHUNK: usize = PARALLEL_PIXELS * 3;
    let amount = amount.clamp(0.0, 1.0);
    let inverse = 1.0 - amount;
    output
        .par_chunks_mut(CHUNK)
        .zip(a.par_chunks(CHUNK))
        .zip(b.par_chunks(CHUNK))
        .for_each(|((output, a), b)| {
            for ((out, left), right) in output.iter_mut().zip(a).zip(b) {
                *out = to_level(f32::from(*left) * inverse + f32::from(*right) * amount);
            }
        });
}

/// The colour the editor shows a selected mask's area in.
const MASK_HIGHLIGHT_RGB: [f32; 3] = [78.0, 163.0, 255.0];
/// Opacity of that colour over a fully covered pixel, as in the editor.
const MASK_HIGHLIGHT_ALPHA: f32 = 92.0 / 255.0;
/// How much the area outside the mask darkens, so the highlight reads at
/// video sizes.
const MASK_HIGHLIGHT_DIM: f32 = 0.4;

/// Tints the area of `frame` that `coverage` selects (one byte per pixel,
/// 255 fully covered) in the editor's mask colour and dims the rest, both by
/// `amount` from 0 (unchanged) to 1.
pub(super) fn highlight_mask(frame: &mut [u8], coverage: &[u8], amount: f32) {
    let amount = amount.clamp(0.0, 1.0);
    frame
        .par_chunks_mut(PARALLEL_PIXELS * 3)
        .zip(coverage.par_chunks(PARALLEL_PIXELS))
        .for_each(|(frame, coverage)| {
            for (pixel, &covered) in frame.chunks_exact_mut(3).zip(coverage) {
                let covered = f32::from(covered) / 255.0;
                let dim = 1.0 - MASK_HIGHLIGHT_DIM * amount * (1.0 - covered);
                let tint = MASK_HIGHLIGHT_ALPHA * amount * covered;
                for (channel, highlight) in pixel.iter_mut().zip(MASK_HIGHLIGHT_RGB) {
                    let value = f32::from(*channel) * dim;
                    *channel = to_level(value + (highlight - value) * tint);
                }
            }
        });
}

/// The colours a showcase shows a mask's areas in, in the order of
/// [`MaskOverlay::areas`](super::drawing::MaskOverlay::areas): red adds, green
/// is taken away and blue is what an intersection applies to.
const SHOWCASE_RGB: [[f32; 3]; 3] = [
    [235.0, 26.0, 20.0],
    [30.0, 200.0, 84.0],
    [40.0, 104.0, 255.0],
];
/// Opacity of those colours where an area covers a pixel fully: strong enough
/// to follow on a phone, with the photo still visible beneath.
const SHOWCASE_ALPHA: f32 = 0.6;

/// Tints `frame` in the colours of `areas`, by `amount` from 0 (unchanged) to 1.
pub(super) fn tint_areas(frame: &mut [u8], areas: &[[u8; 3]], amount: f32) {
    let strength = SHOWCASE_ALPHA * amount.clamp(0.0, 1.0) / 255.0;
    frame
        .par_chunks_mut(PARALLEL_PIXELS * 3)
        .zip(areas.par_chunks(PARALLEL_PIXELS))
        .for_each(|(frame, areas)| {
            for (pixel, areas) in frame.chunks_exact_mut(3).zip(areas) {
                if *areas == [0; 3] {
                    continue;
                }
                let alphas = areas.map(|area| f32::from(area) * strength);
                let rest = 1.0 - alphas.iter().sum::<f32>();
                for (index, channel) in pixel.iter_mut().enumerate() {
                    let tint: f32 = (0..3)
                        .map(|area| alphas[area] * SHOWCASE_RGB[area][index])
                        .sum();
                    *channel = to_level(f32::from(*channel) * rest + tint);
                }
            }
        });
}

/// `original` left of `divider`, a share of the width, and `final_edit` right
/// of it, with a light line between them.
pub(super) fn split_frame(
    original: &[u8],
    final_edit: &[u8],
    width: u32,
    divider: f32,
    output: &mut [u8],
) {
    let split_x = (divider.clamp(0.0, 1.0) * width as f32).round() as u32;
    let divider_width = (width / 480).clamp(2, 5);
    let start = split_x.saturating_sub(divider_width / 2);
    let end = split_x.saturating_add(divider_width.div_ceil(2)).min(width);
    let [row, split, start, end] = [width, split_x, start, end].map(|x| x as usize * 3);
    for ((output, original), final_edit) in output
        .chunks_exact_mut(row)
        .zip(original.chunks_exact(row))
        .zip(final_edit.chunks_exact(row))
    {
        output[..split].copy_from_slice(&original[..split]);
        output[split..].copy_from_slice(&final_edit[split..]);
        output[start..end].fill(238);
    }
}

fn blend_pixel(pixel: &mut [u8], color: [u8; 3], alpha: u8) {
    let alpha = f32::from(alpha) / 255.0;
    let inverse = 1.0 - alpha;
    for channel in 0..3 {
        pixel[channel] = (f32::from(pixel[channel]) * inverse + f32::from(color[channel]) * alpha)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

/// The 5 × 7 bitmap of `character`, top row first, or `None` when the font
/// has no glyph for it.
fn glyph_rows(character: char) -> Option<[u8; 7]> {
    Some(match character {
        'A' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'B' => [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
        'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'D' => [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e],
        'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'F' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'G' => [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
        'H' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'I' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x1f],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'M' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'P' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'Q' => [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
        'R' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        'S' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        'T' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0a],
        'X' => [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        'a' => [0x00, 0x00, 0x0e, 0x01, 0x0f, 0x11, 0x0f],
        'b' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1e],
        'c' => [0x00, 0x00, 0x0e, 0x10, 0x10, 0x11, 0x0e],
        'd' => [0x01, 0x01, 0x0d, 0x13, 0x11, 0x11, 0x0f],
        'e' => [0x00, 0x00, 0x0e, 0x11, 0x1f, 0x10, 0x0e],
        'f' => [0x06, 0x08, 0x1e, 0x08, 0x08, 0x08, 0x08],
        'i' => [0x04, 0x00, 0x0c, 0x04, 0x04, 0x04, 0x0e],
        'l' => [0x0c, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0e, 0x11, 0x11, 0x11, 0x0e],
        'p' => [0x00, 0x00, 0x1e, 0x11, 0x1e, 0x10, 0x10],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0f, 0x10, 0x0e, 0x01, 0x1e],
        't' => [0x08, 0x08, 0x1e, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0d],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0a],
        '-' => [0x00, 0x00, 0x00, 0x0e, 0x00, 0x00, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x06, 0x04],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        ' ' => [0; 7],
        _ => return None,
    })
}

/// Whether the stage title font can draw every character of `title`. Stage
/// titles are drawn in capitals ([`draw_stage_title`]).
pub(super) fn title_is_drawable(title: &str) -> bool {
    title
        .chars()
        .all(|character| glyph_rows(character.to_ascii_uppercase()).is_some())
}

fn bitmap_text_width(text: &str, scale: i32) -> i32 {
    let count = text.chars().count() as i32;
    if count == 0 {
        return 0;
    }
    count * 5 * scale + (count - 1) * scale
}

/// One line of the built-in bitmap font: where it starts, how large it is and how it blends.
#[derive(Clone, Copy)]
struct BitmapTextRun<'a> {
    text: &'a str,
    x: i32,
    y: i32,
    scale: i32,
    color: [u8; 3],
    alpha: u8,
}

fn draw_bitmap_text(frame: &mut [u8], width: u32, height: u32, run: BitmapTextRun<'_>) {
    let BitmapTextRun {
        text,
        x: start_x,
        y: start_y,
        scale,
        color,
        alpha,
    } = run;
    let mut cursor_x = start_x;
    for character in text.chars() {
        let rows = glyph_rows(character).unwrap_or([0; 7]);
        for (row, bits) in rows.into_iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let x = cursor_x + column * scale + sx;
                        let y = start_y + row as i32 * scale + sy;
                        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                            continue;
                        }
                        let index = (y as usize * width as usize + x as usize) * 3;
                        blend_pixel(&mut frame[index..index + 3], color, alpha);
                    }
                }
            }
        }
        cursor_x += 6 * scale;
    }
}

fn fitted_bitmap_scale(text: &str, max_width: u32, preferred: u32) -> i32 {
    let units = (text.chars().count().max(1) * 6 - 1) as u32;
    (max_width / units).min(preferred).max(1) as i32
}

pub(super) fn brand_outro_frame(width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut frame = vec![0u8; width as usize * height as usize * 3];
    let icon = image::load_from_memory(BRAND_ICON_PNG)
        .map_err(|error| {
            tr_fmt(
                "Could not decode embedded CalibRaw icon: {error}",
                &[("error", &error)],
            )
        })?
        .into_rgb8();
    let short_edge = width.min(height);
    // A very wide or tall crop makes a frame narrower than the smallest icon.
    let icon_side = ((short_edge as f32 * 0.18).round() as u32)
        .clamp(96, 256)
        .min(short_edge);
    let icon = image::imageops::resize(&icon, icon_side, icon_side, FilterType::Lanczos3);

    let brand_scale =
        fitted_bitmap_scale(BRAND_TITLE, width * 3 / 4, (short_edge / 90).clamp(7, 14));
    let subtitle_scale = fitted_bitmap_scale(
        BRAND_SUBTITLE,
        width * 9 / 10,
        (short_edge / 230).clamp(3, 6),
    );
    let brand_height = 7 * brand_scale;
    let subtitle_height = 7 * subtitle_scale;
    let gap_after_icon = (short_edge as f32 * 0.055).round() as i32;
    let gap_after_title = (short_edge as f32 * 0.035).round() as i32;
    let group_height =
        icon_side as i32 + gap_after_icon + brand_height + gap_after_title + subtitle_height;
    let group_top = ((height as i32 - group_height) / 2).max(0);

    let icon_x = (width.saturating_sub(icon_side) / 2) as usize;
    let icon_y = group_top as usize;
    for y in 0..icon_side as usize {
        let source_start = y * icon_side as usize * 3;
        let destination_start = ((icon_y + y) * width as usize + icon_x) * 3;
        let bytes = icon_side as usize * 3;
        frame[destination_start..destination_start + bytes]
            .copy_from_slice(&icon.as_raw()[source_start..source_start + bytes]);
    }

    let brand_y = group_top + icon_side as i32 + gap_after_icon;
    let brand_x = (width as i32 - bitmap_text_width(BRAND_TITLE, brand_scale)) / 2;
    draw_bitmap_text(
        &mut frame,
        width,
        height,
        BitmapTextRun {
            text: BRAND_TITLE,
            x: brand_x,
            y: brand_y,
            scale: brand_scale,
            color: [255, 255, 255],
            alpha: 255,
        },
    );

    let subtitle_y = brand_y + brand_height + gap_after_title;
    let subtitle_x = (width as i32 - bitmap_text_width(BRAND_SUBTITLE, subtitle_scale)) / 2;
    draw_bitmap_text(
        &mut frame,
        width,
        height,
        BitmapTextRun {
            text: BRAND_SUBTITLE,
            x: subtitle_x,
            y: subtitle_y,
            scale: subtitle_scale,
            color: [205, 205, 205],
            alpha: 255,
        },
    );
    Ok(frame)
}

fn rounded_rect_contains(x: i32, y: i32, width: i32, height: i32, radius: i32) -> bool {
    if x < 0 || y < 0 || x >= width || y >= height {
        return false;
    }
    if x >= radius && x < width - radius || y >= radius && y < height - radius {
        return true;
    }
    let cx = if x < radius {
        radius
    } else {
        width - radius - 1
    };
    let cy = if y < radius {
        radius
    } else {
        height - radius - 1
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= radius * radius
}

pub(super) fn draw_stage_title(frame: &mut [u8], width: u32, height: u32, title: &str, alpha: f32) {
    let title = title.to_ascii_uppercase();
    // Long titles, such as mask names, shrink to stay inside the frame.
    let scale = fitted_bitmap_scale(&title, width * 4 / 5, (width.min(height) / 280).clamp(3, 6));
    let glyph_width = 5 * scale;
    let spacing = scale;
    let text_width = title.chars().count() as i32 * (glyph_width + spacing) - spacing;
    let padding_x = 4 * scale;
    let padding_y = 3 * scale;
    let box_width = text_width + padding_x * 2;
    let box_height = 7 * scale + padding_y * 2;
    let box_x = (width as i32 - box_width) / 2;
    let box_y = (height as f32 * 0.045).round() as i32;
    let radius = 3 * scale;
    let alpha = alpha.clamp(0.0, 1.0);
    let background_alpha = (176.0 * alpha).round() as u8;
    let text_alpha = (245.0 * alpha).round() as u8;

    for local_y in 0..box_height {
        for local_x in 0..box_width {
            if !rounded_rect_contains(local_x, local_y, box_width, box_height, radius) {
                continue;
            }
            let x = box_x + local_x;
            let y = box_y + local_y;
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let index = (y as usize * width as usize + x as usize) * 3;
            blend_pixel(&mut frame[index..index + 3], [8, 8, 8], background_alpha);
        }
    }

    draw_bitmap_text(
        frame,
        width,
        height,
        BitmapTextRun {
            text: &title,
            x: box_x + padding_x,
            y: box_y + padding_y,
            scale,
            color: [255, 255, 255],
            alpha: text_alpha,
        },
    );
}

/// Opacity of a stage's title on `frame` of the stage's `total` frames: it
/// fades in at the start and out at the end.
pub(super) fn stage_title_alpha(frame: u32, total: u32) -> f32 {
    let fade = 6u32.min(total / 2).max(1);
    if frame < fade {
        smootherstep((frame + 1) as f32 / fade as f32)
    } else if frame + fade >= total {
        smootherstep((total - frame) as f32 / fade as f32)
    } else {
        1.0
    }
}
