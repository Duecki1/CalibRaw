//! Planning inpainting passes: native-resolution and downscaled crops.

use super::*;

/// Splits a stroke into the passes that fill it at the best resolution a
/// model taking at most `pass_edge` pixels a side allows: each separate spot
/// on its own, thin strokes in native-resolution tiles, and larger objects in
/// one downscaled pass with enough surrounding context. A selection's speck
/// beside a larger spot is filled in that spot's pass; a painted stroke has
/// only spots that were meant. Big-LaMa takes `NATIVE_PASS_EDGE`; a larger
/// edge scales the tiles with it.
pub fn plan_remove_passes(
    image_width: u32,
    image_height: u32,
    target: &RemoveTarget,
    pass_edge: u32,
) -> Vec<RemovePass> {
    let RemoveTarget { area, mask, fringe } = target;
    let pass_edge = pass_edge.max(1);
    if image_width == 0 || image_height == 0 || mask.is_empty() {
        return Vec::new();
    }
    let components = mask.connected_components();
    let specks = match area {
        RemoveArea::Brush(_) => vec![false; components.len()],
        RemoveArea::Selection { .. } => specks_among(&components),
    };
    // An object is as thin as it was before its fringe.
    let max_tiled_half_width = MAX_TILED_HALF_WIDTH + *fringe as f32;
    let downscaled =
        |target: &RemoveMask| downscaled_pass(image_width, image_height, mask, target, pass_edge);
    let tiled = spot_passes(&components, &specks, |component| {
        native_passes(
            image_width,
            image_height,
            mask,
            component,
            pass_edge,
            max_tiled_half_width,
        )
        .unwrap_or_else(|| vec![downscaled(component)])
    });
    let native_count = tiled
        .iter()
        .filter(|pass| pass.crop.width.max(pass.crop.height) <= pass_edge)
        .count();
    if native_count <= MAX_TILED_PASSES && tiled.len() <= REMOVE_MAX_PATCHES_PER_STROKE {
        return tiled;
    }
    let per_component = spot_passes(&components, &specks, |component| {
        vec![downscaled(component)]
    });
    if per_component.len() <= REMOVE_MAX_PATCHES_PER_STROKE {
        per_component
    } else {
        vec![downscaled(mask)]
    }
}

/// Which of the separate `spots` are specks beside a larger spot. An object
/// selection leaves them along its outline.
pub(super) fn specks_among(spots: &[RemoveMask]) -> Vec<bool> {
    let small = |spot: &RemoveMask| spot.bounds.width.max(spot.bounds.height) <= SPECK_EDGE;
    spots
        .iter()
        .map(|spot| {
            small(spot)
                && spots
                    .iter()
                    .any(|other| !small(other) && other.bounds.gap(spot.bounds) <= SPECK_REACH)
        })
        .collect()
}

/// The passes `plan` makes of each of the separate `spots`, in their order,
/// with each of the `specks` among them moved into the nearest pass whose crop
/// holds it: a pass of its own would cost as much as the object's.
fn spot_passes(
    spots: &[RemoveMask],
    specks: &[bool],
    plan: impl Fn(&RemoveMask) -> Vec<RemovePass>,
) -> Vec<RemovePass> {
    let (specks, larger): (Vec<_>, Vec<_>) = spots
        .iter()
        .zip(specks)
        .enumerate()
        .partition(|(_, (_, is_speck))| **is_speck);
    // Each pass beside the index of its spot.
    let mut passes = larger
        .into_iter()
        .flat_map(|(index, (spot, _))| plan(spot).into_iter().map(move |pass| (index, pass)))
        .collect::<Vec<_>>();
    for (index, (speck, _)) in specks {
        let nearest = passes
            .iter_mut()
            .filter(|(_, pass)| pass.crop.contains(speck.bounds))
            .min_by_key(|(_, pass)| pass.target.bounds.gap(speck.bounds));
        match nearest {
            Some((_, pass)) => pass.target.add(speck),
            None => passes.extend(plan(speck).into_iter().map(|pass| (index, pass))),
        }
    }
    passes.sort_by_key(|(index, _)| *index);
    passes.into_iter().map(|(_, pass)| pass).collect()
}

/// Native-resolution passes for a target, or `None` when one of them would
/// not keep enough unmasked context. A target too long for one pass is tiled
/// if no pixel lies further than `max_tiled_half_width` from its edge.
fn native_passes(
    image_width: u32,
    image_height: u32,
    stroke: &RemoveMask,
    target: &RemoveMask,
    pass_edge: u32,
    max_tiled_half_width: f32,
) -> Option<Vec<RemovePass>> {
    let target_edge = target.bounds.width.max(target.bounds.height);
    let tiles = if target_edge + 2 * MIN_CONTEXT_MARGIN <= pass_edge {
        vec![target.clone()]
    } else if target.max_half_width() <= max_tiled_half_width {
        // The same share of each crop is context as with Big-LaMa's edge.
        let tile_edge = (u64::from(REMOVE_TILE_EDGE) * u64::from(pass_edge)
            / u64::from(NATIVE_PASS_EDGE))
        .max(1);
        target.tiles(u32::try_from(tile_edge).unwrap_or(u32::MAX))
    } else {
        return None;
    };
    if tiles.len() > MAX_TILED_PASSES {
        return None;
    }
    tiles
        .into_iter()
        .map(|tile| {
            let crop = square_around(image_width, image_height, tile.bounds, pass_edge);
            (stroke.masked_fraction(crop) <= MAX_MASKED_FRACTION)
                .then_some(RemovePass { crop, target: tile })
        })
        .collect()
}

fn downscaled_pass(
    image_width: u32,
    image_height: u32,
    stroke: &RemoveMask,
    target: &RemoveMask,
    pass_edge: u32,
) -> RemovePass {
    let shortest = image_width.min(image_height).max(1);
    let target_edge = target.bounds.width.max(target.bounds.height).max(1);
    if target_edge > shortest {
        // A square crop cannot contain the target; use the complete image.
        return RemovePass {
            crop: NativeRect {
                x: 0,
                y: 0,
                width: image_width,
                height: image_height,
            },
            target: target.clone(),
        };
    }
    let mut edge = ((target_edge as f32 * DOWNSCALED_CONTEXT_FACTOR).ceil() as u32)
        .max(target_edge + 2 * MIN_CONTEXT_MARGIN)
        .max(pass_edge)
        .min(shortest);
    let mut crop = square_around(image_width, image_height, target.bounds, edge);
    while stroke.masked_fraction(crop) > MAX_MASKED_FRACTION && edge < shortest {
        edge = (edge + edge / 4).min(shortest);
        crop = square_around(image_width, image_height, target.bounds, edge);
    }
    RemovePass {
        crop,
        target: target.clone(),
    }
}

fn square_around(image_width: u32, image_height: u32, bounds: NativeRect, edge: u32) -> NativeRect {
    square_inside_image(
        image_width,
        image_height,
        bounds.x + bounds.width / 2,
        bounds.y + bounds.height / 2,
        edge,
    )
}

fn square_inside_image(
    image_width: u32,
    image_height: u32,
    center_x: u32,
    center_y: u32,
    requested_edge: u32,
) -> NativeRect {
    let edge = requested_edge
        .max(1)
        .min(image_width.max(1))
        .min(image_height.max(1));
    let half = edge / 2;
    let mut x = center_x.saturating_sub(half);
    let mut y = center_y.saturating_sub(half);
    if x.saturating_add(edge) > image_width {
        x = image_width.saturating_sub(edge);
    }
    if y.saturating_add(edge) > image_height {
        y = image_height.saturating_sub(edge);
    }
    NativeRect {
        x,
        y,
        width: edge,
        height: edge,
    }
}
