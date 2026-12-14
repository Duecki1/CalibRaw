//! Scaling a rendered, display-encoded picture down for the screen.

use super::AreaFilter;
use crate::color_math::{srgb_decode, srgb_encode};
use rayon::prelude::*;

/// Averages sRGB-encoded RGBA8 pixels (`input` wide and high) down to
/// `output`, which must not be larger. The average is taken in linear light,
/// so fine detail keeps the brightness the sensor saw instead of darkening
/// as an average of the encoded values would. Alpha is made opaque.
///
/// # Panics
///
/// When `source` is not `input[0] * input[1]` RGBA8 pixels, or an output
/// dimension is zero or larger than the input's.
pub fn downscale_display_rgba8(source: &[u8], input: [u32; 2], output: [u32; 2]) -> Vec<u8> {
    let [input_width, input_height] = input;
    let [output_width, output_height] = output;
    assert_eq!(
        source.len(),
        input_width as usize * input_height as usize * 4,
        "source is not RGBA8 of the stated size"
    );
    assert!(
        (1..=input_width).contains(&output_width) && (1..=input_height).contains(&output_height),
        "output {output:?} is not a reduction of {input:?}"
    );
    let filter = AreaFilter::new(input, output);
    let decode: [f32; 256] = std::array::from_fn(|value| srgb_decode(value as f32 / 255.0));
    let mut pixels = vec![255u8; output_width as usize * output_height as usize * 4];
    pixels
        .par_chunks_mut(output_width as usize * 4)
        .enumerate()
        .for_each(|(output_y, row)| {
            for (output_x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let rgb: [f32; 3] = filter.average(output_x, output_y, |sx, sy| {
                    let start = (sy * input_width as usize + sx) * 4;
                    std::array::from_fn(|i| decode[usize::from(source[start + i])])
                });
                for (channel, light) in rgb.into_iter().enumerate() {
                    pixel[channel] = (srgb_encode(light) * 255.0 + 0.5) as u8;
                }
            }
        });
    pixels
}
