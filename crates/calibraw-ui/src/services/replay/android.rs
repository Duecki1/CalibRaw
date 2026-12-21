//! Replay encoding through the platform's codec (MediaCodec on Android),
//! which takes planar YUV.

use super::video::REPLAY_FPS;
use crate::platform::{Platform, ReplayVideoEncoder};
use rayon::prelude::*;
use std::path::Path;

pub(super) struct ReplayFrameWriter {
    encoder: Box<dyn ReplayVideoEncoder>,
    width: usize,
    yuv: Vec<u8>,
}

impl ReplayFrameWriter {
    pub(super) fn start(
        platform: &dyn Platform,
        path: &Path,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        Ok(Self {
            encoder: platform.start_replay_encoder(path, width, height, REPLAY_FPS)?,
            width: width as usize,
            yuv: vec![0; width as usize * height as usize * 3 / 2],
        })
    }

    /// `rgb` as the next `count` frames, converted once.
    pub(super) fn write_frames(&mut self, rgb: &[u8], count: u32) -> Result<(), String> {
        rgb_to_yuv420(rgb, self.width, &mut self.yuv);
        self.encoder.write_frames(&self.yuv, count)
    }

    pub(super) fn finish(self) -> Result<(), String> {
        self.encoder.finish()
    }
}

/// Converts `rgb`, rows of `width` pixels, to `yuv`: the luma plane, then the
/// U and the V plane at half the width and height, each sample from the mean
/// of its 2 × 2 pixels. BT.601 limited range, matching the Android codec's
/// configured colour metadata. Both dimensions are even.
fn rgb_to_yuv420(rgb: &[u8], width: usize, yuv: &mut [u8]) {
    assert!(rgb.len().is_multiple_of(3));
    let pixels = rgb.len() / 3;
    assert!(width.is_multiple_of(2) && pixels.is_multiple_of(width * 2));
    assert_eq!(yuv.len(), pixels * 3 / 2);
    let (luma, chroma) = yuv.split_at_mut(pixels);
    let (u, v) = chroma.split_at_mut(pixels / 4);
    // Two pixel rows make one chroma row.
    rgb.par_chunks_exact(width * 2 * 3)
        .zip(luma.par_chunks_exact_mut(width * 2))
        .zip(u.par_chunks_exact_mut(width / 2))
        .zip(v.par_chunks_exact_mut(width / 2))
        .for_each(|(((rgb, luma), u), v)| {
            for (column, (u, v)) in u.iter_mut().zip(v).enumerate() {
                let mut sum = [0i32; 3];
                for index in [0, 1, width, width + 1].map(|offset| column * 2 + offset) {
                    let [r, g, b] = [0, 1, 2].map(|channel| i32::from(rgb[index * 3 + channel]));
                    luma[index] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                    sum[0] += r;
                    sum[1] += g;
                    sum[2] += b;
                }
                let [r, g, b] = sum.map(|value| (value + 2) / 4);
                *u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
                *v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
            }
        });
}
