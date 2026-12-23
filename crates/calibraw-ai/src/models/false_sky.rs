//! False sky below the real one. The scene depth model takes bright surfaces
//! that look like sky for it, above all still water that mirrors it, often at
//! full confidence, and its depth there is that of the surroundings, so
//! neither tells them from the gaps in trees and steelwork that show real sky.
//! Two things together do: such a surface lies below all other sky with land
//! between, and the model hardly sees it at [`SECOND_LOOK`], where real sky
//! stays. Every constant here was chosen on 55 photos at 756 and 1008 px.
//!
//! "Below" is the source photo's, which is upright by its orientation tag. In
//! a photo turned on its side or its head the sky reaches the bottom edge, so
//! nothing lies below it and nothing is removed.

use super::depth::SceneDepthQuality;
use anyhow::{Context, Result};
use calibraw_core::pipeline::MaskImage;
use image::{imageops::FilterType, GrayImage};

/// The size of the second look.
pub(super) const SECOND_LOOK: SceneDepthQuality = SceneDepthQuality::Low;

/// Rows without sky that separate a doubtful area from the sky above, as a
/// share of the photo's longer side.
const SEPARATION: f32 = 0.05;
/// Areas below this share of the photo are specks: they neither carry the sky
/// further down nor are worth a second look of their own.
const SPECK: f32 = 7.5e-5;
/// Mean probability at the second look from which an area is real sky.
/// Of the larger areas, mirrored sky had at most 0.08 and sky behind a steel
/// lattice at least 0.72.
const CONFIRMED: f32 = 0.2;

/// Connected pixels with any probability of sky.
struct Area {
    pixels: Vec<usize>,
    /// Sum of the probabilities.
    weight: u64,
    top: usize,
    /// The row after the last.
    bottom: usize,
}

/// The areas of a predicted sky that may be false.
pub(super) struct DoubtfulSky(Vec<Area>);

impl DoubtfulSky {
    /// The areas of `sky` below all other sky, `None` if there are none or
    /// only specks.
    pub(super) fn find(sky: &MaskImage) -> Option<Self> {
        let mut areas = areas(sky);
        let main = (0..areas.len()).max_by_key(|&index| areas[index].weight)?;
        let mut horizon = areas.swap_remove(main).bottom;
        let separation = SEPARATION * sky.width.max(sky.height) as f32;
        let speck = SPECK * sky.pixels.len() as f32;

        areas.sort_by_key(|area| area.top);
        areas.retain(|area| {
            let doubtful = area.top as f32 > horizon as f32 + separation;
            if !doubtful && area.pixels.len() as f32 >= speck {
                horizon = horizon.max(area.bottom);
            }
            doubtful
        });
        areas
            .iter()
            .any(|area| area.pixels.len() as f32 >= speck)
            .then_some(Self(areas))
    }

    /// `sky`, which the areas were found in, without those that
    /// `second_look`, the same photo's sky at [`SECOND_LOOK`], does not
    /// confirm.
    pub(super) fn settle(self, sky: &MaskImage, second_look: MaskImage) -> Result<MaskImage> {
        let second_look = GrayImage::from_raw(
            second_look.width,
            second_look.height,
            second_look.pixels.to_vec(),
        )
        .context("the second sky mask does not match its size")?;
        let second_look =
            image::imageops::resize(&second_look, sky.width, sky.height, FilterType::Triangle)
                .into_raw();
        let mut pixels = sky.pixels.to_vec();
        let mut removed = 0;
        for area in &self.0 {
            let seen: u64 = area
                .pixels
                .iter()
                .map(|&pixel| u64::from(second_look[pixel]))
                .sum();
            if (seen as f32) < CONFIRMED * 255.0 * area.pixels.len() as f32 {
                removed += area.pixels.len();
                for &pixel in &area.pixels {
                    pixels[pixel] = 0;
                }
            }
        }
        calibraw_core::diagnostics::record(format!(
            "AI sky mask: {} areas below the sky checked, {:.3}% of the photo removed",
            self.0.len(),
            100.0 * removed as f32 / pixels.len() as f32
        ));
        MaskImage::new(sky.width, sky.height, pixels).context("invalid sky mask")
    }
}

/// The areas of `sky`, connected over edges and corners.
fn areas(sky: &MaskImage) -> Vec<Area> {
    let (width, height) = (sky.width as usize, sky.height as usize);
    let mut visited = vec![false; sky.pixels.len()];
    let mut areas = Vec::new();
    for start in 0..sky.pixels.len() {
        if visited[start] || sky.pixels[start] == 0 {
            continue;
        }
        visited[start] = true;
        // Every pixel is pushed once; the ones before `next` are expanded.
        let mut pixels = vec![start];
        let mut next = 0;
        let mut weight = 0;
        let mut bottom = 0;
        while let Some(&pixel) = pixels.get(next) {
            next += 1;
            let (x, y) = (pixel % width, pixel / width);
            weight += u64::from(sky.pixels[pixel]);
            bottom = bottom.max(y + 1);
            for ny in y.saturating_sub(1)..(y + 2).min(height) {
                for nx in x.saturating_sub(1)..(x + 2).min(width) {
                    let neighbor = ny * width + nx;
                    if !visited[neighbor] && sky.pixels[neighbor] != 0 {
                        visited[neighbor] = true;
                        pixels.push(neighbor);
                    }
                }
            }
        }
        areas.push(Area {
            pixels,
            weight,
            // The scan goes by row, so an area starts in its first one.
            top: start / width,
            bottom,
        });
    }
    areas
}
