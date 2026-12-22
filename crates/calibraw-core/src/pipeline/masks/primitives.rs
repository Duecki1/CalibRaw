//! Building blocks of mask geometry: path points, brush dabs, strokes and mask images.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct PathPoint {
    pub position: [f32; 2],
    #[serde(default)]
    pub handle_in: [f32; 2],
    #[serde(default)]
    pub handle_out: [f32; 2],
}

impl PathPoint {
    pub const fn corner(position: [f32; 2]) -> Self {
        Self {
            position,
            handle_in: [0.0, 0.0],
            handle_out: [0.0, 0.0],
        }
    }

    pub fn incoming(self) -> [f32; 2] {
        [
            self.position[0] + self.handle_in[0],
            self.position[1] + self.handle_in[1],
        ]
    }

    pub fn outgoing(self) -> [f32; 2] {
        [
            self.position[0] + self.handle_out[0],
            self.position[1] + self.handle_out[1],
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum MaskCombineMode {
    #[default]
    Add,
    Subtract,
    Intersect,
}

impl MaskCombineMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Intersect => "Intersect",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrushMode {
    #[default]
    Paint,
    Erase,
}

impl BrushMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Paint => "Brush",
            Self::Erase => "Eraser",
        }
    }

    pub fn dab_opacity(self, opacity_enabled: bool, opacity: f32) -> f32 {
        let magnitude = if opacity_enabled {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        match self {
            Self::Paint => magnitude,
            Self::Erase => -magnitude,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct BrushDab {
    pub center: [f32; 2],
    pub opacity: f32,
    pub size: f32,
    pub feather: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SubjectRefinement {
    #[serde(default = "default_subject_refinement_size")]
    pub size: f32,
    #[serde(default = "default_subject_refinement_feather")]
    pub feather: f32,
    #[serde(default = "default_subject_refinement_flow")]
    pub flow: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stroke_starts: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dabs: Vec<BrushDab>,
    /// Its card's switch: off keeps the strokes and renders the AI masks
    /// without them ([`MaskStack::apply_card_switches`]). Left out of files
    /// while on, as files without it mean.
    #[serde(default = "default_enabled", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
    /// Shapes and object selections that add to the subject or cut from it,
    /// in the order they were made among the brush strokes
    /// ([`RefineArea::after_stroke`]). Left out of files while empty, so
    /// brush-only refinements save as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<RefineArea>,
}

/// A shape or object selection that refines the subject.
///
/// Its part uses native normalized coordinates, like the subject mask it
/// refines and unlike mask components' radial and linear shapes, which live
/// in the lens-corrected image: a refinement follows the photo's content.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct RefineArea {
    /// The brush strokes (entries of [`SubjectRefinement::stroke_starts`])
    /// recorded before the area: it applies after them and before later ones.
    pub after_stroke: usize,
    /// The shape: Object, Path, Radial or Linear, combining Add or Subtract.
    pub part: MaskComponent,
}

impl RefineArea {
    /// The kinds an area can refine the subject with; the brush is the
    /// refinement's own strokes.
    pub const KINDS: [MaskKind; 4] = [
        MaskKind::Object,
        MaskKind::Path,
        MaskKind::Radial,
        MaskKind::Linear,
    ];
}

const fn default_enabled() -> bool {
    true
}

const fn is_enabled(enabled: &bool) -> bool {
    *enabled
}

impl Default for SubjectRefinement {
    fn default() -> Self {
        Self {
            size: default_subject_refinement_size(),
            feather: default_subject_refinement_feather(),
            flow: default_subject_refinement_flow(),
            stroke_starts: Vec::new(),
            dabs: Vec::new(),
            enabled: true,
            areas: Vec::new(),
        }
    }
}

impl SubjectRefinement {
    pub fn is_empty(&self) -> bool {
        self.dabs.is_empty() && self.areas.is_empty()
    }

    pub fn clear(&mut self) {
        self.dabs.clear();
        self.stroke_starts.clear();
        self.areas.clear();
    }

    /// Adds `part` after the strokes recorded so far. The first area of a
    /// refinement may subtract: it refines the subject, not an empty mask.
    pub fn push_area(&mut self, part: MaskComponent) {
        self.areas.push(RefineArea {
            after_stroke: self.stroke_starts.len(),
            part,
        });
    }

    /// The first dab of each recorded stroke, in order, as the brush groups
    /// them. Dabs before the first one predate stroke grouping.
    fn recorded_starts(&self) -> Vec<usize> {
        let mut starts = self
            .stroke_starts
            .iter()
            .copied()
            .filter(|&start| start < self.dabs.len())
            .collect::<Vec<_>>();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    /// The dab each area applies before, in order: the dabs before it apply
    /// first.
    pub(super) fn area_positions(&self) -> Vec<usize> {
        let starts = self.recorded_starts();
        let mut next = 0;
        self.areas
            .iter()
            .map(|area| {
                let end = starts
                    .get(area.after_stroke)
                    .copied()
                    .unwrap_or(self.dabs.len());
                next = end.max(next);
                next
            })
            .collect()
    }

    /// The refinement as its card lists it, in the order it applies: each
    /// area, and between them the brush strokes, one item per run of dabs
    /// that all add or all subtract. Dabs are signed by their opacity, so a
    /// run also ends where a stroke of the other mode starts.
    pub fn items(&self) -> Vec<RefineItem> {
        let mut areas = self.area_positions().into_iter().enumerate().peekable();
        let mut items = Vec::new();
        for (index, dab) in self.dabs.iter().enumerate() {
            while let Some((area, _)) = areas.next_if(|&(_, position)| position <= index) {
                items.push(RefineItem::Area(area));
            }
            let subtracts = dab.opacity < 0.0;
            match items.last_mut() {
                Some(RefineItem::Brush {
                    dabs,
                    subtracts: run_subtracts,
                }) if *run_subtracts == subtracts => dabs.end = index + 1,
                _ => items.push(RefineItem::Brush {
                    dabs: index..index + 1,
                    subtracts,
                }),
            }
        }
        items.extend(areas.map(|(area, _)| RefineItem::Area(area)));
        items
    }

    /// Removes the brush strokes whose dabs are `dabs`, as
    /// [`RefineItem::Brush`] gives them; the areas keep their places among
    /// the strokes that remain.
    pub fn remove_brush_strokes(&mut self, dabs: std::ops::Range<usize>) {
        let dabs = dabs.start.min(self.dabs.len())..dabs.end.min(self.dabs.len());
        if dabs.is_empty() {
            return;
        }
        let removed = dabs.len();
        let shift = |position: usize| {
            if position >= dabs.end {
                position - removed
            } else {
                position.min(dabs.start)
            }
        };
        let positions = self
            .area_positions()
            .into_iter()
            .map(shift)
            .collect::<Vec<_>>();
        self.dabs.drain(dabs.clone());
        self.stroke_starts = self
            .stroke_starts
            .iter()
            .filter(|start| !dabs.contains(start))
            .map(|&start| shift(start))
            .collect();
        let starts = self.recorded_starts();
        for (area, position) in self.areas.iter_mut().zip(positions) {
            area.after_stroke = starts.partition_point(|&start| start < position);
        }
    }

    /// Remaps the strokes and areas to `crop`.
    pub(super) fn crop(&mut self, crop: RegionCrop) {
        self.size *= crop.image_scale();
        for dab in &mut self.dabs {
            crop.point(&mut dab.center);
            dab.size *= crop.image_scale();
        }
        for area in &mut self.areas {
            area.part.geometry.crop(crop);
        }
    }

    pub fn composite(&self, raw_ai_mask: &MaskImage) -> Option<MaskImage> {
        if self.is_empty() {
            return Some(raw_ai_mask.clone());
        }
        let space = MaskRasterSpace::new(
            raw_ai_mask.width,
            raw_ai_mask.height,
            RasterImage::whole(raw_ai_mask.width, raw_ai_mask.height),
        );
        let mut probability = raw_ai_mask
            .pixels
            .iter()
            .map(|&raw| raw as f32 / 255.0)
            .collect::<Vec<_>>();
        refine_subject_probability(space, self, &mut probability);
        let pixels = probability
            .into_iter()
            .map(|probability| (probability * 255.0 + 0.5) as u8)
            .collect();
        MaskImage::new(raw_ai_mask.width, raw_ai_mask.height, pixels)
    }
}

/// One row of a subject refinement's list ([`SubjectRefinement::items`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefineItem {
    /// Strokes made one after another that all add to the subject, or all
    /// subtract from it: the dabs `dabs`.
    Brush {
        dabs: std::ops::Range<usize>,
        subtracts: bool,
    },
    /// The area at this index of [`SubjectRefinement::areas`].
    Area(usize),
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ObjectStroke {
    pub points: Vec<[f32; 2]>,
    pub positive: bool,
    #[serde(default)]
    pub brush_size: f32,
}

/// A part of a person that a Select People component covers. The names are
/// stored in sidecars; keep them stable.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize, serde::Serialize,
)]
pub enum PersonPart {
    /// Every part below, plus what none of them names (such as the tongue).
    EntirePerson,
    FaceNeck,
    /// Skin of the arms, hands, legs, feet and torso.
    BodySkin,
    Hair,
    /// Clothing, shoes and socks.
    Clothes,
    Lips,
    Teeth,
    Eyeglasses,
}

impl PersonPart {
    pub const ALL: [Self; 8] = [
        Self::EntirePerson,
        Self::FaceNeck,
        Self::BodySkin,
        Self::Hair,
        Self::Clothes,
        Self::Lips,
        Self::Teeth,
        Self::Eyeglasses,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::EntirePerson => "Entire person",
            Self::FaceNeck => "Face & neck",
            Self::BodySkin => "Body skin",
            Self::Hair => "Hair",
            Self::Clothes => "Clothes",
            Self::Lips => "Lips",
            Self::Teeth => "Teeth",
            Self::Eyeglasses => "Eyeglasses",
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct MaskImage {
    pub width: u32,
    pub height: u32,
    #[serde(with = "crate::base64_arc_bytes")]
    pub pixels: Arc<[u8]>,
    #[serde(skip, default = "unit_sampling_rect")]
    pub(super) sampling_rect: [f32; 4],
}

impl MaskImage {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let pixel_count = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        (pixels.len() == pixel_count).then(|| Self {
            width,
            height,
            pixels: pixels.into(),
            sampling_rect: unit_sampling_rect(),
        })
    }
}

/// How [`SceneNormals`] packs unit normals into its two 8-bit channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneNormalEncoding {
    /// Camera-space `x` and `y`, each as `round(127 n) + 128`, with
    /// `z = -sqrt(1 - x² - y²)`. Used by sidecars written before schema 15.
    ///
    /// migration: remove in v2.0.0
    #[default]
    LegacyXy,
    /// Octahedral encoding (Cigolle et al., "A Survey of Efficient
    /// Representations for Independent Unit Vectors", 2014) with the
    /// camera-facing hemisphere (`z < 0`) unfolded, matching
    /// `shaders/scene/bake_common.wgsl`, each coordinate stored as
    /// `round(127 e) + 128`. Keeps uniform angular precision (~0.7°) down to
    /// grazing angles and preserves slight `z > 0` tilt.
    Octahedral,
}

/// Surface normals predicted together with the scene depth
/// (`SceneDepth::normals`), in full-image coordinates at the model's
/// resolution, which may differ from the depth's.
///
/// Camera frame: x to the right, y down the image, z away from the camera.
/// Visible surfaces face the camera (`z < 0`). Sky faces the camera straight
/// on (`(0, 0, -1)`), which encodes to `(128, 128)` in both encodings.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneNormals {
    x: MaskImage,
    y: MaskImage,
    encoding: SceneNormalEncoding,
}

impl SceneNormals {
    /// The stored value of a component `n` in [-1, 1].
    pub fn encode(n: f32) -> u8 {
        (128.0 + (n.clamp(-1.0, 1.0) * 127.0).round()) as u8
    }

    /// The component a stored `value` holds; 0 decodes below -1.
    pub fn decode(value: u8) -> f32 {
        (f32::from(value) - 128.0) / 127.0
    }

    /// Octahedral encoding of a camera-space unit normal `normal` into two
    /// 8-bit channels (Cigolle et al., 2014), with `z < 0` unfolded so
    /// `(0, 0, -1)` maps to `(128, 128)`.
    pub fn encode_octahedral(normal: [f32; 3]) -> [u8; 2] {
        let l1 = normal[0].abs() + normal[1].abs() + normal[2].abs();
        if !l1.is_finite() || l1 <= 1e-8 {
            return [128, 128];
        }
        let mut ex = normal[0] / l1;
        let mut ey = normal[1] / l1;
        if normal[2] > 0.0 {
            let sx = if ex >= 0.0 { 1.0 } else { -1.0 };
            let sy = if ey >= 0.0 { 1.0 } else { -1.0 };
            let (ox, oy) = (ex, ey);
            ex = (1.0 - oy.abs()) * sx;
            ey = (1.0 - ox.abs()) * sy;
        }
        [Self::encode(ex), Self::encode(ey)]
    }

    /// Decodes an octahedral pair `(ex, ey)` in `[-1, 1]²` back to a unit
    /// camera-space normal (Cigolle et al., 2014).
    pub fn decode_octahedral_coords(ex: f32, ey: f32) -> [f32; 3] {
        let ex = ex.clamp(-1.0, 1.0);
        let ey = ey.clamp(-1.0, 1.0);
        let z = ex.abs() + ey.abs() - 1.0;
        let (x, y) = if z > 0.0 {
            let sx = if ex >= 0.0 { 1.0 } else { -1.0 };
            let sy = if ey >= 0.0 { 1.0 } else { -1.0 };
            ((1.0 - ey.abs()) * sx, (1.0 - ex.abs()) * sy)
        } else {
            (ex, ey)
        };
        let length = (x * x + y * y + z * z).sqrt().max(1e-6);
        [x / length, y / length, z / length]
    }

    /// Decodes interpolated normalized coordinates `(a, b)` in `[-1, 1]²`
    /// according to this map's encoding into a unit camera-space normal.
    pub fn decode_unit_coords(&self, a: f32, b: f32) -> [f32; 3] {
        match self.encoding {
            SceneNormalEncoding::LegacyXy => {
                let x = a.clamp(-1.0, 1.0);
                let y = b.clamp(-1.0, 1.0);
                let z = -(1.0 - x * x - y * y).max(0.0).sqrt();
                let length = (x * x + y * y + z * z).sqrt().max(1e-6);
                [x / length, y / length, z / length]
            }
            SceneNormalEncoding::Octahedral => Self::decode_octahedral_coords(a, b),
        }
    }

    /// Normals from their two components in the legacy XY encoding, which must
    /// cover the same pixels.
    pub fn new(x: MaskImage, y: MaskImage) -> Option<Self> {
        Self::with_encoding(x, y, SceneNormalEncoding::LegacyXy)
    }

    /// Normals from their two octahedrally-encoded components, which must
    /// cover the same pixels.
    pub fn new_octahedral(x: MaskImage, y: MaskImage) -> Option<Self> {
        Self::with_encoding(x, y, SceneNormalEncoding::Octahedral)
    }

    /// Normals from their two components and explicit `encoding`.
    pub fn with_encoding(
        x: MaskImage,
        y: MaskImage,
        encoding: SceneNormalEncoding,
    ) -> Option<Self> {
        (x.width == y.width && x.height == y.height).then_some(Self { x, y, encoding })
    }

    pub fn encoding(&self) -> SceneNormalEncoding {
        self.encoding
    }

    pub fn x(&self) -> &MaskImage {
        &self.x
    }

    pub fn y(&self) -> &MaskImage {
        &self.y
    }

    pub fn width(&self) -> u32 {
        self.x.width
    }

    pub fn height(&self) -> u32 {
        self.x.height
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct MaskRgbImage {
    pub width: u32,
    pub height: u32,
    #[serde(with = "crate::base64_arc_bytes")]
    pub rgba: Arc<[u8]>,
    #[serde(skip, default = "unit_sampling_rect")]
    pub(super) sampling_rect: [f32; 4],
}

impl MaskRgbImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let byte_count = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?
            .checked_mul(4)?;
        (rgba.len() == byte_count).then(|| Self {
            width,
            height,
            rgba: rgba.into(),
            sampling_rect: unit_sampling_rect(),
        })
    }
}

fn unit_sampling_rect() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}

impl Default for BrushDab {
    fn default() -> Self {
        Self {
            center: [0.5, 0.5],
            opacity: 1.0,
            size: 0.055,
            feather: 0.55,
        }
    }
}
