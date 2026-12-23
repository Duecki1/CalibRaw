//! `MaskGeometry`: the shape of one mask component and its serialized defaults.

use super::*;

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum MaskGeometry {
    Fullscreen,
    Brush {
        size: f32,
        feather: f32,
        #[serde(default)]
        opacity_enabled: bool,
        #[serde(default = "default_brush_opacity")]
        opacity: f32,
        #[serde(default = "default_brush_overlap_enabled")]
        overlap_enabled: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        stroke_starts: Vec<usize>,
        dabs: Vec<BrushDab>,
    },
    Radial {
        center: [f32; 2],
        radius: [f32; 2],
        rotation: f32,
        feather: f32,
        initialized: bool,
    },
    Linear {
        start: [f32; 2],
        end: [f32; 2],
        feather: f32,
        initialized: bool,
    },
    Path {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        points: Vec<PathPoint>,
        #[serde(default)]
        grow: f32,
        #[serde(default)]
        feather: f32,
    },
    Ai {
        mask: Option<MaskImage>,
        #[serde(default)]
        grow: f32,
        feather: f32,
    },
    Object {
        mask: Option<MaskImage>,
        #[serde(default)]
        grow: f32,
        feather: f32,
        #[serde(default = "default_object_brush_size")]
        brush_size: f32,
        #[serde(default = "default_object_edge_refine")]
        edge_refine: f32,
        #[serde(default)]
        strokes: Vec<ObjectStroke>,
    },
    LuminanceRange {
        #[serde(default, skip_serializing)]
        source: Option<MaskRgbImage>,
        low: f32,
        high: f32,
        #[serde(default)]
        grow: f32,
        /// Softness below `low`; also the mask's shared shape feather.
        feather: f32,
        /// Softness above `high`. Absent in sidecars written before the two
        /// edges could differ, where `feather` softened both.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        high_feather: Option<f32>,
    },
    /// Written by `serialize_color_range`, which leaves out the source and
    /// adds a retired `feather` for older readers; reading ignores it.
    #[serde(serialize_with = "crate::migrations::older_readers::serialize_color_range")]
    ColorRange {
        #[serde(default)]
        source: Option<MaskRgbImage>,
        sample: [f32; 3],
        tolerance: f32,
        #[serde(default)]
        grow: f32,
        sampled: bool,
    },
    DepthRange {
        /// The stack's [`SceneDepth::selection_map`](crate::pipeline::SceneDepth::selection_map)
        /// for the range's scale while the stack has depth, cropped with the
        /// stack; never stored.
        #[serde(skip)]
        depth: Option<crate::pipeline::DepthSelectionMap>,
        /// The canonical photo rendering used to guide depth-mask edges onto
        /// photo silhouettes at raster resolution, like Luminance and Color
        /// range masks; never stored.
        #[serde(skip)]
        source: Option<MaskRgbImage>,
        #[serde(flatten)]
        range: DepthRangeSettings,
    },
    /// Parts of one or more people in the photo.
    Person {
        /// The people, each as the centre of their detected outline in
        /// fractions of the full image; a refresh selects whoever is there
        /// then. Empty until people are found, which selects the most
        /// prominent one.
        #[serde(default)]
        anchors: Vec<[f32; 2]>,
        parts: BTreeSet<PersonPart>,
        mask: Option<MaskImage>,
        grow: f32,
        feather: f32,
    },
    /// Reserved shape-less geometry of a Depth range mask. No code creates it, but the
    /// sidecar validator accepts it, so the serialized name must keep loading.
    Placeholder,
}

/// What the positions of a [`DepthRangeSettings`] measure, each 0 at the
/// photo's nearest surface and 1 at its farthest. Serialized; keep the names
/// stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DepthRangeScale {
    /// Even in the log of distance
    /// ([`SceneCamera::control_depth`](crate::pipeline::SceneCamera::control_depth)),
    /// as the depth sliders of effects are.
    Distance,
    /// Linear in disparity, for masks saved before the scale was chosen.
    ///
    /// migration: remove in v2.0.0, with `migrations::depth_range_scale`.
    Disparity,
}

/// Relative-depth selection with independently softened near and far cutoffs.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(from = "crate::migrations::depth_range_feather::StoredDepthRange")]
pub struct DepthRangeSettings {
    pub near: f32,
    pub far: f32,
    // Retain the schema's existing range-feather key for the near end.
    // The added far_feather overrides it for the far end on newer readers.
    #[serde(rename = "feather")]
    pub near_feather: f32,
    pub far_feather: f32,
    /// Stays with the mask while its range is edited: another scale needs
    /// another selection map ([`MaskStack::set_scene_depth`](crate::pipeline::MaskStack::set_scene_depth)).
    #[serde(skip_serializing_if = "crate::migrations::depth_range_scale::is_left_out")]
    pub scale: DepthRangeScale,
}

impl Default for DepthRangeSettings {
    fn default() -> Self {
        Self {
            near: 0.0,
            far: 0.5,
            near_feather: 0.1,
            far_feather: 0.1,
            scale: DepthRangeScale::Distance,
        }
    }
}

impl DepthRangeSettings {
    /// The UI curve and mask rasterizer use the same depth response. An end at
    /// 0 or 1 selects to the end of the track, and its fade comes in as the end
    /// moves inwards, reaching full strength once all of it is on the track, so
    /// moving an end off the track changes nothing suddenly.
    #[inline]
    pub fn weight(&self, depth: f32) -> f32 {
        let near = self.near.clamp(0.0, 1.0);
        let far = self.far.clamp(near, 1.0);
        let smooth = |value: f32| {
            let value = value.clamp(0.0, 1.0);
            value * value * (3.0 - 2.0 * value)
        };
        let near_width = self.near_feather.clamp(0.0, 1.0);
        let far_width = self.far_feather.clamp(0.0, 1.0);
        let lower = if near_width > 0.0 {
            let strength = (near / (near_width * 0.5)).min(1.0);
            smooth((depth - near) / near_width + 0.5) * strength + (1.0 - strength)
        } else {
            f32::from(depth >= near)
        };
        let upper = if far_width > 0.0 {
            let strength = ((1.0 - far) / (far_width * 0.5)).min(1.0);
            (1.0 - smooth((depth - far) / far_width + 0.5)) * strength + (1.0 - strength)
        } else {
            f32::from(depth <= far)
        };
        lower * upper
    }
}

fn default_object_brush_size() -> f32 {
    0.055
}

pub(super) fn default_subject_refinement_size() -> f32 {
    0.035
}

pub(super) fn default_subject_refinement_feather() -> f32 {
    0.55
}

pub(super) fn default_subject_refinement_flow() -> f32 {
    1.0
}

fn default_brush_opacity() -> f32 {
    1.0
}

fn default_brush_overlap_enabled() -> bool {
    true
}

fn default_object_edge_refine() -> f32 {
    0.55
}

impl MaskGeometry {
    pub fn for_kind(kind: MaskKind) -> Self {
        match kind {
            MaskKind::Fullscreen => Self::Fullscreen,
            MaskKind::Brush => Self::Brush {
                size: 0.055,
                feather: 0.55,
                opacity_enabled: false,
                opacity: default_brush_opacity(),
                overlap_enabled: default_brush_overlap_enabled(),
                stroke_starts: Vec::new(),
                dabs: Vec::new(),
            },
            MaskKind::Radial => Self::Radial {
                center: [0.5, 0.5],
                radius: [0.22, 0.16],
                rotation: 0.0,
                feather: 0.55,
                initialized: false,
            },
            MaskKind::Linear => Self::Linear {
                start: [0.35, 0.5],
                end: [0.65, 0.5],
                feather: 1.0,
                initialized: false,
            },
            MaskKind::Path => Self::Path {
                points: Vec::new(),
                grow: 0.0,
                feather: 0.0,
            },
            MaskKind::Subject | MaskKind::Background | MaskKind::Sky => Self::Ai {
                mask: None,
                grow: 0.0,
                feather: 0.0,
            },
            MaskKind::Object => Self::Object {
                mask: None,
                grow: 0.0,
                feather: 0.0,
                brush_size: default_object_brush_size(),
                edge_refine: default_object_edge_refine(),
                strokes: Vec::new(),
            },
            MaskKind::LuminanceRange => Self::LuminanceRange {
                source: None,
                low: 0.2,
                high: 0.8,
                grow: 0.0,
                feather: 0.15,
                high_feather: None,
            },
            MaskKind::ColorRange => Self::ColorRange {
                source: None,
                sample: [0.5; 3],
                tolerance: DEFAULT_COLOR_TOLERANCE,
                grow: 0.0,
                sampled: false,
            },
            MaskKind::DepthRange => Self::DepthRange {
                depth: None,
                source: None,
                range: DepthRangeSettings::default(),
            },
            MaskKind::Person => Self::Person {
                anchors: Vec::new(),
                parts: BTreeSet::from([PersonPart::EntirePerson]),
                mask: None,
                grow: 0.0,
                feather: 0.0,
            },
        }
    }

    pub fn is_initialized(&self) -> bool {
        match self {
            Self::Fullscreen => true,
            Self::Brush { dabs, .. } => !dabs.is_empty(),
            Self::Radial { initialized, .. } | Self::Linear { initialized, .. } => *initialized,
            Self::Path { points, .. } => points.len() >= 3,
            Self::Ai { mask, .. } | Self::Object { mask, .. } | Self::Person { mask, .. } => {
                mask.is_some()
            }
            Self::DepthRange { depth, .. } => depth.is_some(),
            Self::LuminanceRange { source, .. } => source.is_some(),
            Self::ColorRange {
                source, sampled, ..
            } => source.is_some() && *sampled,
            Self::Placeholder => false,
        }
    }
}

/// A native region of the full image, as mask geometry is remapped to it:
/// normalized coordinates move to the region's, and sizes measured against
/// the image's shorter edge grow by `image_scale`.
#[derive(Clone, Copy, Debug)]
pub(super) struct RegionCrop {
    u0: f32,
    v0: f32,
    du: f32,
    dv: f32,
    image_scale: f32,
}

impl RegionCrop {
    /// The native region `[x, y, width, height]` of an image of `full` pixels.
    pub(super) fn new(region: [u32; 4], full: [u32; 2]) -> Self {
        let [x, y, width, height] = region;
        let full_width = full[0].max(1);
        let full_height = full[1].max(1);
        let width = width.max(1);
        let height = height.max(1);
        Self {
            u0: x as f32 / full_width as f32,
            v0: y as f32 / full_height as f32,
            du: width as f32 / full_width as f32,
            dv: height as f32 / full_height as f32,
            image_scale: full_width.min(full_height) as f32 / width.min(height) as f32,
        }
    }

    pub(super) fn point(self, point: &mut [f32; 2]) {
        point[0] = (point[0] - self.u0) / self.du.max(f32::EPSILON);
        point[1] = (point[1] - self.v0) / self.dv.max(f32::EPSILON);
    }

    pub(super) fn image_scale(self) -> f32 {
        self.image_scale
    }
}

impl MaskGeometry {
    /// Remaps the geometry to `crop`. Scene depth stays in full-image
    /// coordinates; a Depth Range's selection map is cropped with the rest. A
    /// Path stays in them too, because how far its feather may reach depends on
    /// the whole shape; [`rasterize_path`] places it in the crop.
    pub(super) fn crop(&mut self, crop: RegionCrop) {
        let RegionCrop {
            u0,
            v0,
            du,
            dv,
            image_scale,
        } = crop;
        match self {
            Self::Fullscreen | Self::Placeholder | Self::Path { .. } => {}
            Self::Brush { size, dabs, .. } => {
                *size *= image_scale;
                for dab in dabs {
                    crop.point(&mut dab.center);
                    dab.size *= image_scale;
                }
            }
            Self::Radial { center, radius, .. } => {
                crop.point(center);
                radius[0] /= du.max(f32::EPSILON);
                radius[1] /= dv.max(f32::EPSILON);
            }
            Self::Linear { start, end, .. } => {
                crop.point(start);
                crop.point(end);
            }
            Self::Ai {
                mask,
                grow,
                feather,
            }
            | Self::Person {
                mask,
                grow,
                feather,
                ..
            } => {
                *mask = mask
                    .as_ref()
                    .map(|source| crop_mask_image(source, u0, v0, du, dv));
                *grow *= image_scale;
                *feather *= image_scale.powf(1.0 / 1.30);
            }
            Self::Object {
                mask,
                grow,
                feather,
                brush_size,
                strokes,
                ..
            } => {
                *mask = mask
                    .as_ref()
                    .map(|source| crop_mask_image(source, u0, v0, du, dv));
                *grow *= image_scale;
                *feather *= image_scale.powf(1.0 / 1.30);
                *brush_size *= image_scale;
                for stroke in strokes {
                    if stroke.brush_size > 0.0 {
                        stroke.brush_size *= image_scale;
                    }
                    for point in &mut stroke.points {
                        crop.point(point);
                    }
                }
            }
            Self::LuminanceRange { source, grow, .. } | Self::ColorRange { source, grow, .. } => {
                *source = source
                    .as_ref()
                    .map(|source| crop_rgb_image(source, u0, v0, du, dv));
                *grow *= image_scale;
            }
            Self::DepthRange { depth, source, .. } => {
                *depth = depth
                    .as_ref()
                    .map(|image| crop_depth_selection_map(image, u0, v0, du, dv));
                *source = source
                    .as_ref()
                    .map(|image| crop_rgb_image(image, u0, v0, du, dv));
            }
        }
    }
}
