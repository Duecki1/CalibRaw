//! What an edit derives from the rendered image content.

use super::{MaskComponent, MaskGeometry, MaskKind, MaskStack};

/// An object selection an edit holds: its prompt strokes and the mask
/// segmented from them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectSource {
    /// A mask's Object component.
    Mask {
        mask_index: usize,
        component_index: usize,
    },
    /// An Object area of the subject refinement.
    Refinement { area_index: usize },
}

/// Whether `component` is an object selection with a positive stroke, which
/// is all segmentation needs.
fn prompts_object(component: &MaskComponent) -> bool {
    match (component.kind, &component.geometry) {
        (MaskKind::Object, MaskGeometry::Object { strokes, .. }) => strokes
            .iter()
            .any(|stroke| stroke.positive && !stroke.points.is_empty()),
        _ => false,
    }
}

/// Image-content results an edit depends on.
///
/// Each result is derived from the rendered source image, either by a local AI
/// model or by sampling the image directly. They all go stale together when
/// that image changes, and one update refreshes them together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentDependencies {
    /// Subject and background masks share one subject segmentation.
    pub subject: bool,
    /// Sky masks share one sky segmentation.
    pub sky: bool,
    /// Depth-range masks, depth fog, Relight and the other depth effects share
    /// one scene depth estimate.
    pub scene_depth: bool,
    /// Each object selection with a positive stroke: object masks, and the
    /// subject refinement's object areas while a subject or background mask
    /// reads them. Every object needs its own segmentation.
    pub objects: Vec<ObjectSource>,
    /// People masks share one people detection, and each person one
    /// body-part segmentation.
    pub people: bool,
    /// Luminance and sampled colour ranges read the source image itself.
    pub range_sources: bool,
}

impl ContentDependencies {
    pub fn is_empty(&self) -> bool {
        !self.needs_ai() && !self.range_sources
    }

    /// Whether refreshing these results runs a local AI model.
    pub fn needs_ai(&self) -> bool {
        self.subject || self.sky || self.scene_depth || !self.objects.is_empty() || self.people
    }

    /// Model jobs one update runs: one per shared result plus one per object.
    pub fn ai_run_count(&self) -> usize {
        usize::from(self.subject)
            + usize::from(self.sky)
            + usize::from(self.scene_depth)
            + self.objects.len()
            + usize::from(self.people)
    }
}

impl MaskStack {
    pub fn content_dependencies(&self) -> ContentDependencies {
        let mut dependencies = ContentDependencies {
            scene_depth: self.has_scene_depth_effect(),
            ..ContentDependencies::default()
        };
        for (mask_index, mask) in self.masks.iter().enumerate() {
            for (component_index, component) in mask.components.iter().enumerate() {
                match (component.kind, &component.geometry) {
                    (MaskKind::Subject | MaskKind::Background, MaskGeometry::Ai { .. }) => {
                        dependencies.subject = true;
                    }
                    (MaskKind::Sky, MaskGeometry::Ai { .. }) => dependencies.sky = true,
                    (MaskKind::DepthRange, MaskGeometry::DepthRange { .. }) => {
                        dependencies.scene_depth = true;
                    }
                    (MaskKind::Object, _) if prompts_object(component) => {
                        dependencies.objects.push(ObjectSource::Mask {
                            mask_index,
                            component_index,
                        });
                    }
                    (MaskKind::Person, MaskGeometry::Person { .. }) => dependencies.people = true,
                    (MaskKind::LuminanceRange, MaskGeometry::LuminanceRange { .. })
                    | (MaskKind::ColorRange, MaskGeometry::ColorRange { sampled: true, .. }) => {
                        dependencies.range_sources = true;
                    }
                    _ => {}
                }
            }
        }
        if dependencies.subject {
            dependencies.objects.extend(
                self.subject_refinement
                    .areas
                    .iter()
                    .enumerate()
                    .filter(|(_, area)| prompts_object(&area.part))
                    .map(|(area_index, _)| ObjectSource::Refinement { area_index }),
            );
        }
        dependencies
    }

    /// Scene depth is required by a depth-range mask or an effect that reads it
    /// (`has_scene_depth_effect`) but absent.
    pub fn scene_depth_missing(&self) -> bool {
        self.scene_depth.is_none() && self.content_dependencies().scene_depth
    }
}
