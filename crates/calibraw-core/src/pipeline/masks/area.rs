//! Areas: where a tool acts, as mask components combined in order.
//!
//! A mask's components and a tool's area (Remove's selection, Refine's
//! shapes) combine the same way; this module owns that combination. Area
//! parts use native normalized coordinates throughout, so they follow the
//! photo's content: unlike a mask's radial and linear components, they are
//! never placed in the lens-corrected image.

use super::*;

/// Moves `existing` toward `coverage` combined into it by `mode`, by
/// `opacity` (0 to 1).
fn combine_into(existing: &mut [f32], coverage: &[f32], mode: MaskCombineMode, opacity: f32) {
    match mode {
        MaskCombineMode::Add => combine_with(existing, coverage, opacity, f32::max),
        MaskCombineMode::Subtract => {
            combine_with(existing, coverage, opacity, |dst, src| dst * (1.0 - src));
        }
        MaskCombineMode::Intersect => {
            combine_with(existing, coverage, opacity, |dst, src| dst * src);
        }
    }
}

/// [`combine_into`] for one mode. Full opacity takes the combined value itself rather
/// than a blend, so masks without component opacity stay bit-identical.
fn combine_with(
    existing: &mut [f32],
    coverage: &[f32],
    opacity: f32,
    combine: impl Fn(f32, f32) -> f32 + Sync,
) {
    existing
        .par_iter_mut()
        .zip(coverage.par_iter())
        .for_each(|(dst, &src)| {
            let combined = combine(*dst, src);
            *dst = if opacity < 1.0 {
                *dst + (combined - *dst) * opacity
            } else {
                combined
            };
        });
}

/// Combines the enabled, initialized `components` in order into coverage of
/// `len` pixels, rasterizing each with `rasterize`; `None` when none of them
/// applies. Each component's inversion and opacity apply here.
pub(super) fn combine_components<'a>(
    components: impl IntoIterator<Item = &'a MaskComponent>,
    len: usize,
    mut rasterize: impl FnMut(&MaskComponent) -> Vec<f32>,
) -> Option<Vec<f32>> {
    let mut combined: Option<Vec<f32>> = None;
    for component in components {
        if !component.enabled || !component.geometry.is_initialized() {
            continue;
        }
        // A mask begins empty. A leading subtraction or intersection cannot
        // affect it, so avoid rasterizing an otherwise discarded component.
        if combined.is_none() && component.combine != MaskCombineMode::Add {
            combined = Some(vec![0.0; len]);
            continue;
        }
        let mut coverage = rasterize(component);
        if component.invert {
            coverage
                .par_iter_mut()
                .for_each(|value| *value = 1.0 - *value);
        }
        let opacity = component.opacity.clamp(0.0, 1.0);

        let Some(existing) = combined.as_mut() else {
            combined = Some(if component.combine == MaskCombineMode::Add {
                // Moving an empty mask toward the coverage scales it.
                if opacity < 1.0 {
                    coverage.par_iter_mut().for_each(|value| *value *= opacity);
                }
                coverage
            } else {
                raster_buffers::recycle(coverage);
                vec![0.0; len]
            });
            continue;
        };
        combine_into(existing, &coverage, component.combine, opacity);
        raster_buffers::recycle(coverage);
    }
    combined
}

/// Rasterizes an area part, which reads no subject refinement and no
/// lens-corrected coordinates.
fn rasterize_part(part: &MaskComponent, extent: [u32; 2], image: RasterImage) -> Vec<f32> {
    rasterize_component(
        part,
        extent[0],
        extent[1],
        image,
        &SubjectRefinement::default(),
        None,
    )
}

/// Where a tool acts: mask components combined in order, as a mask's are,
/// without adjustments. The first part always adds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Area {
    parts: Vec<MaskComponent>,
}

impl Area {
    pub fn parts(&self) -> &[MaskComponent] {
        &self.parts
    }

    /// The parts, to edit their geometry; their order and combine modes are
    /// kept by [`Self::push`] and [`Self::pop`].
    pub fn parts_mut(&mut self) -> &mut [MaskComponent] {
        &mut self.parts
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Whether any part selects something yet.
    pub fn is_initialized(&self) -> bool {
        self.parts
            .iter()
            .any(|part| part.enabled && part.geometry.is_initialized())
    }

    pub fn push(&mut self, part: MaskComponent) {
        self.parts.push(part);
        self.restore_base_combine();
    }

    pub fn pop(&mut self) -> Option<MaskComponent> {
        let part = self.parts.pop();
        self.restore_base_combine();
        part
    }

    fn restore_base_combine(&mut self) {
        if let Some(base) = self.parts.first_mut() {
            base.combine = MaskCombineMode::Add;
        }
    }

    /// Native pixels around a region of an image of `full` pixels that decide
    /// the coverage inside it. [`Self::coverage`] sees only its region, so one
    /// that cuts through a grown or feathered part needs this margin.
    pub fn shape_margin(&self, full: [u32; 2]) -> u32 {
        let image_edge = full[0].min(full[1]) as f32;
        self.parts
            .iter()
            .map(|part| component_shape_margin_pixels(part, image_edge).ceil() as u32)
            .max()
            .unwrap_or(0)
    }

    /// Coverage of the native region `[x, y, width, height]` of an image of
    /// `full` pixels, rasterized at `extent` pixels, 0 to 1.
    pub fn coverage(&self, extent: [u32; 2], region: [u32; 4], full: [u32; 2]) -> Vec<f32> {
        let len = extent[0] as usize * extent[1] as usize;
        if len == 0 {
            return Vec::new();
        }
        let parts = cropped_parts(&self.parts, region, full);
        let image = RasterImage::region(region, full);
        combine_components(parts.iter(), len, |part| {
            rasterize_part(part, extent, image)
        })
        .unwrap_or_else(|| vec![0.0; len])
    }
}

/// `parts` placed in the native region `[x, y, width, height]` of an image
/// of `full` pixels.
fn cropped_parts(
    parts: &[MaskComponent],
    region: [u32; 4],
    full: [u32; 2],
) -> std::borrow::Cow<'_, [MaskComponent]> {
    if region == [0, 0, full[0], full[1]] {
        return std::borrow::Cow::Borrowed(parts);
    }
    let crop = RegionCrop::new(region, full);
    parts
        .iter()
        .cloned()
        .map(|mut part| {
            part.geometry.crop(crop);
            part
        })
        .collect()
}

/// The prompts painted for the Object parts among `parts` whose selection
/// has not arrived, as the brush paints them, over the native region
/// `[x, y, width, height]` of an image of `full` pixels at `extent` pixels;
/// `None` when no part awaits its selection. Areas leave such parts out
/// until their mask arrives, so this shows only what was painted, while the
/// selection runs.
pub fn object_prompt_coverage<'a>(
    parts: impl IntoIterator<Item = &'a MaskComponent>,
    extent: [u32; 2],
    region: [u32; 4],
    full: [u32; 2],
) -> Option<Vec<f32>> {
    let pending = parts
        .into_iter()
        .filter(|part| part.enabled && part.awaits_object_selection())
        .cloned()
        .collect::<Vec<_>>();
    let len = extent[0] as usize * extent[1] as usize;
    if pending.is_empty() || len == 0 {
        return None;
    }
    let image = RasterImage::region(region, full);
    let mut combined = vec![0.0f32; len];
    for part in cropped_parts(&pending, region, full).iter() {
        // Without a mask, an Object part rasterizes its prompt.
        let coverage = rasterize_part(part, extent, image);
        combine_into(&mut combined, &coverage, MaskCombineMode::Add, 1.0);
        raster_buffers::recycle(coverage);
    }
    Some(combined)
}

/// Applies `refinement` to a subject `probability` raster of `space`: its
/// brush strokes as a signed delta, and its areas in the order they were
/// made among them. A refinement without areas adds one delta of all its
/// strokes, as refinements before areas did.
pub(super) fn refine_subject_probability(
    space: MaskRasterSpace,
    refinement: &SubjectRefinement,
    probability: &mut [f32],
) {
    let dabs = refinement.dabs.as_slice();
    let apply_strokes = |probability: &mut [f32], range: std::ops::Range<usize>| {
        if range.is_empty() {
            return;
        }
        let starts = refinement
            .stroke_starts
            .iter()
            .filter(|&&start| range.contains(&start))
            .map(|&start| start - range.start)
            .collect::<Vec<_>>();
        let delta = rasterize_refinement_delta(space, &dabs[range], &starts);
        probability
            .par_iter_mut()
            .zip(delta.into_par_iter())
            .for_each(|(probability, delta)| {
                *probability = (*probability + delta).clamp(0.0, 1.0);
            });
    };
    if refinement.areas.is_empty() {
        apply_strokes(probability, 0..dabs.len());
        return;
    }
    let image = space.image;
    let mut next = 0;
    for (area, end) in refinement.areas.iter().zip(refinement.area_positions()) {
        apply_strokes(probability, next..end);
        next = end;
        let part = &area.part;
        if !part.enabled || !part.geometry.is_initialized() {
            continue;
        }
        let mut coverage = rasterize_part(part, space.raster, image);
        if part.invert {
            coverage
                .par_iter_mut()
                .for_each(|value| *value = 1.0 - *value);
        }
        combine_into(
            probability,
            &coverage,
            part.combine,
            part.opacity.clamp(0.0, 1.0),
        );
        raster_buffers::recycle(coverage);
    }
    apply_strokes(probability, next..dabs.len());
}
