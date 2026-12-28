//! Match the fill to its surroundings in model sRGB before restoring grain.
//! Solve for a smooth colour offset, leaving the prediction's detail intact.
//! The original pixels under the selection never enter the boundary values.

use super::{
    dilate_square, ensure_not_cancelled, solve_heal_laplace, NativeSurroundings, RemoveMask,
};
use crate::pipeline::REMOVE_SEAM_BAND;
use anyhow::Result;

/// Native pixels. Pin the offset to zero in the interior. Work with a halo
/// so the solver's tile edge is well beyond the width of the transition.
const BAND: usize = REMOVE_SEAM_BAND as usize;
const HALO: u32 = 3 * BAND as u32;
const TILE: u32 = 512;

pub(super) fn fill(
    target: &RemoveMask,
    scene: &NativeSurroundings<'_>,
    prediction: impl Fn(u32, u32) -> [f32; 3],
    context: impl Fn(u32, u32) -> [f32; 3],
    mut write: impl FnMut(u32, u32, [f32; 3]),
) -> Result<()> {
    let bounds = target.bounds;
    for top in (bounds.y..bounds.bottom()).step_by(TILE as usize) {
        for left in (bounds.x..bounds.right()).step_by(TILE as usize) {
            ensure_not_cancelled(scene.cancellation)?;
            let right = (left + TILE).min(bounds.right());
            let bottom = (top + TILE).min(bounds.bottom());
            let x0 = left.saturating_sub(HALO).max(scene.bounds.x);
            let y0 = top.saturating_sub(HALO).max(scene.bounds.y);
            let x1 = (right + HALO).min(scene.bounds.right());
            let y1 = (bottom + HALO).min(scene.bounds.bottom());
            let w = (x1 - x0) as usize;
            let h = (y1 - y0) as usize;
            let index = |x: u32, y: u32| (y - y0) as usize * w + (x - x0) as usize;
            let mut outside = vec![false; w * h];
            let mut offset = vec![0.0; w * h * 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    // A later pass may still contain the object. Only sample
                    // untouched background or a finished neighbouring pass.
                    if scene.pending.contains_global(x, y) {
                        continue;
                    }
                    let i = index(x, y);
                    outside[i] = true;
                    // Continue the closest generated colour one pixel past
                    // the rim. The model may move features outside the hole.
                    let mut sum = [0.0; 3];
                    let mut count = 0;
                    for (nx, ny) in [
                        (x.saturating_sub(1), y),
                        (x + 1, y),
                        (x, y.saturating_sub(1)),
                        (x, y + 1),
                    ] {
                        if target.contains_global(nx, ny) {
                            let rgb = prediction(nx, ny);
                            for c in 0..3 {
                                sum[c] += rgb[c];
                            }
                            count += 1;
                        }
                    }
                    if count > 0 {
                        let source = context(x, y);
                        for c in 0..3 {
                            offset[3 * i + c] = source[c] - sum[c] / count as f32;
                        }
                    }
                }
            }
            let mut band = dilate_square(&outside, w, h, BAND);
            for (inside, &exterior) in band.iter_mut().zip(&outside) {
                *inside &= !exterior;
            }
            solve_heal_laplace(&mut offset, w, h, &band, scene.cancellation)?;
            for y in top..bottom {
                for x in left..right {
                    if target.contains_global(x, y) {
                        let rgb = prediction(x, y);
                        let i = 3 * index(x, y);
                        write(
                            x,
                            y,
                            std::array::from_fn(|c| (rgb[c] + offset[i + c]).clamp(0.0, 1.0)),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}
