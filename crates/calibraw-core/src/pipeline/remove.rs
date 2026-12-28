use super::color_profile::{linear_rec2020_to_unlimited_srgb, unlimited_srgb_to_linear_rec2020};
use super::{ExposureParams, LoadedRaw, MaskKind};
use crate::color_math::{srgb_decode, srgb_encode};
use crate::matrix;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::{Arc, OnceLock};

mod ai_edit;
mod area;
mod brush;
mod passes;
mod scene_color;
pub use ai_edit::is_ai_edited;
pub use area::*;
pub use brush::*;
pub use passes::*;
pub use scene_color::*;

pub const BIG_LAMA_INPUT_EDGE: u32 = 512;
pub const REMOVE_MAX_STROKES: usize = 512;
pub const REMOVE_MAX_POINTS_PER_STROKE: usize = 65_536;
pub const REMOVE_MAX_PATCHES_PER_STROKE: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetouchTool {
    #[default]
    Clone,
    Heal,
}

impl RetouchTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clone => "Clone",
            Self::Heal => "Heal",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetouchAlignment {
    #[default]
    None,
    Aligned,
    Registered,
    Fixed,
}

impl RetouchAlignment {
    pub const ALL: [Self; 4] = [Self::None, Self::Aligned, Self::Registered, Self::Fixed];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Aligned => "Aligned",
            Self::Registered => "Registered",
            Self::Fixed => "Fixed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetouchStroke {
    pub tool: RetouchTool,
    pub alignment: RetouchAlignment,
    pub source: [f32; 2],
    pub destination: [f32; 2],
    /// GIMP-style hard-center fraction. The remaining radius is feathered.
    pub hardness: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoveBrushPoint {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoveBrushStroke {
    pub points: Vec<RemoveBrushPoint>,
    #[serde(default)]
    pub dilation_radius: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl NativeRect {
    pub fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        // Lazy: the sizes underflow when the rectangles do not overlap.
        (x1 > x0 && y1 > y0).then(|| Self {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }

    fn contains(self, other: Self) -> bool {
        self.intersect(other) == Some(other)
    }

    /// Pixels between the two rectangles along the axis they lie further
    /// apart on; 0 when they touch or overlap.
    pub fn gap(self, other: Self) -> u32 {
        let along = |start: u32, end: u32, other_start: u32, other_end: u32| {
            other_start
                .saturating_sub(end)
                .max(start.saturating_sub(other_end))
        };
        along(self.x, self.right(), other.x, other.right()).max(along(
            self.y,
            self.bottom(),
            other.y,
            other.bottom(),
        ))
    }

    /// The smallest rectangle around both.
    fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemovePatchSidecarCache {
    pub fingerprint: u64,
    pub rgb_png: Arc<[u8]>,
    pub alpha_png: Arc<[u8]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemovePatch {
    pub bounds: NativeRect,
    #[serde(
        default,
        with = "arc_u16_le_base64",
        skip_serializing_if = "arc_u16_is_empty"
    )]
    pub rgb_scene16f: Arc<[u16]>,
    #[serde(
        default,
        with = "crate::base64_arc_bytes",
        skip_serializing_if = "arc_u8_is_empty"
    )]
    pub alpha: Arc<[u8]>,
    #[serde(skip)]
    pub(crate) sidecar_cache: Arc<OnceLock<RemovePatchSidecarCache>>,
}

fn arc_u16_is_empty(values: &Arc<[u16]>) -> bool {
    values.is_empty()
}

fn arc_u8_is_empty(values: &Arc<[u8]>) -> bool {
    values.is_empty()
}

impl PartialEq for RemovePatch {
    fn eq(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && self.rgb_scene16f == other.rgb_scene16f
            && self.alpha == other.alpha
    }
}

impl RemovePatch {
    pub fn new_scene(
        bounds: NativeRect,
        rgb_scene16f: Vec<u16>,
        alpha: Vec<u8>,
    ) -> Result<Self, &'static str> {
        let pixels = (bounds.width as usize)
            .checked_mul(bounds.height as usize)
            .ok_or("remove patch pixel count overflows")?;
        if pixels == 0 {
            return Err("remove patch is empty");
        }
        if rgb_scene16f.len() != pixels.saturating_mul(3) {
            return Err("remove scene RGB length does not match bounds");
        }
        if alpha.len() != pixels {
            return Err("remove patch alpha length does not match bounds");
        }
        Ok(Self {
            bounds,
            rgb_scene16f: Arc::from(rgb_scene16f),
            alpha: Arc::from(alpha),
            sidecar_cache: Arc::default(),
        })
    }

    pub fn has_scene_pixels(&self) -> bool {
        !self.rgb_scene16f.is_empty()
    }
}

/// What a Remove, Clone or Heal stroke covered.
#[derive(Clone, Debug, PartialEq)]
pub enum RemoveArea {
    /// A brush stroke. Clone and Heal strokes are always brushed.
    Brush(RemoveBrushStroke),
    /// A Remove selection made with the area tools; its patches' alpha holds
    /// what was filled. `kind` is the tool of the selection's first part,
    /// which names the stroke.
    Selection { kind: MaskKind },
}

impl Default for RemoveArea {
    fn default() -> Self {
        Self::Brush(RemoveBrushStroke::default())
    }
}

impl RemoveArea {
    pub fn brush(&self) -> Option<&RemoveBrushStroke> {
        match self {
            Self::Brush(brush) => Some(brush),
            Self::Selection { .. } => None,
        }
    }
}

/// Saved as a `brush` and, for a selection, its `area` kind beside an empty
/// brush, so a brush stroke saves as it did before selections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredRemoveStroke", into = "StoredRemoveStroke")]
pub struct RemoveStroke {
    pub area: RemoveArea,
    pub patches: Vec<RemovePatch>,
    pub retouch: Option<RetouchStroke>,
    pub opacity: f32,
}

impl Default for RemoveStroke {
    fn default() -> Self {
        Self {
            area: RemoveArea::default(),
            patches: Vec::new(),
            retouch: None,
            opacity: 1.0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredRemoveStroke {
    brush: RemoveBrushStroke,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    area: Option<MaskKind>,
    #[serde(default)]
    patches: Vec<RemovePatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retouch: Option<RetouchStroke>,
    #[serde(default = "default_remove_stroke_opacity")]
    opacity: f32,
}

impl From<StoredRemoveStroke> for RemoveStroke {
    fn from(stored: StoredRemoveStroke) -> Self {
        Self {
            area: match stored.area {
                Some(kind) => RemoveArea::Selection { kind },
                None => RemoveArea::Brush(stored.brush),
            },
            patches: stored.patches,
            retouch: stored.retouch,
            opacity: stored.opacity,
        }
    }
}

// Serializing takes the stroke by value; its patches are shared `Arc`s, so the
// copy `serde(into)` makes holds no pixels of its own.
impl From<RemoveStroke> for StoredRemoveStroke {
    fn from(stroke: RemoveStroke) -> Self {
        let (brush, area) = match stroke.area {
            RemoveArea::Brush(brush) => (brush, None),
            RemoveArea::Selection { kind } => (RemoveBrushStroke::default(), Some(kind)),
        };
        Self {
            brush,
            area,
            patches: stroke.patches,
            retouch: stroke.retouch,
            opacity: stroke.opacity,
        }
    }
}

const fn default_remove_stroke_opacity() -> f32 {
    1.0
}

impl RemoveStroke {
    pub fn composite_opacity(&self) -> f32 {
        self.opacity.clamp(0.0, 1.0)
    }

    /// Whether the stroke covers the point `x`, `y` in native pixels: one of
    /// its brush dabs reaches it, or one of its patches filled the pixel
    /// there (any alpha above zero; a patch without alpha counts as its
    /// whole bounds).
    pub fn covers(&self, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        let dabbed = self.area.brush().is_some_and(|brush| {
            brush.points.iter().any(|point| {
                let (dx, dy) = (x - point.x, y - point.y);
                dx * dx + dy * dy <= point.radius * point.radius
            })
        });
        if dabbed {
            return true;
        }
        if x < 0.0 || y < 0.0 {
            return false;
        }
        // Saturating: a point past `u32::MAX` lies outside every patch.
        let (x, y) = (x as u32, y as u32);
        self.patches.iter().any(|patch| {
            let bounds = patch.bounds;
            if x < bounds.x || y < bounds.y || x >= bounds.right() || y >= bounds.bottom() {
                return false;
            }
            if patch.alpha.is_empty() {
                return true;
            }
            let index = (y - bounds.y) as usize * bounds.width as usize + (x - bounds.x) as usize;
            patch.alpha.get(index).is_some_and(|alpha| *alpha > 0)
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoveEditState {
    #[serde(default)]
    pub strokes: Vec<RemoveStroke>,
}

impl RemoveEditState {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveMask {
    pub bounds: NativeRect,
    pub pixels: Vec<u8>,
}

impl RemoveMask {
    pub fn is_empty(&self) -> bool {
        self.pixels.iter().all(|value| *value == 0)
    }

    /// Number of masked pixels inside `region`.
    fn count_in(&self, region: NativeRect) -> usize {
        let Some(overlap) = self.bounds.intersect(region) else {
            return 0;
        };
        let width = self.bounds.width as usize;
        (overlap.y..overlap.bottom())
            .map(|y| {
                let row = (y - self.bounds.y) as usize * width;
                let start = row + (overlap.x - self.bounds.x) as usize;
                self.pixels[start..start + overlap.width as usize]
                    .iter()
                    .filter(|value| **value != 0)
                    .count()
            })
            .sum()
    }

    fn masked_fraction(&self, region: NativeRect) -> f32 {
        let area = region.width as usize * region.height as usize;
        self.count_in(region) as f32 / area.max(1) as f32
    }

    /// Masked pixels inside `region`, with bounds shrunk to fit them.
    fn restricted_to(&self, region: NativeRect) -> Option<Self> {
        let overlap = self.bounds.intersect(region)?;
        let mut pixels = vec![0u8; overlap.width as usize * overlap.height as usize];
        for y in overlap.y..overlap.bottom() {
            for x in overlap.x..overlap.right() {
                if self.contains_global(x, y) {
                    pixels[(y - overlap.y) as usize * overlap.width as usize
                        + (x - overlap.x) as usize] = 255;
                }
            }
        }
        Self {
            bounds: overlap,
            pixels,
        }
        .shrunk()
    }

    /// Sets every pixel that is set in `other`, growing the bounds to hold it.
    fn add(&mut self, other: &Self) {
        if !self.bounds.contains(other.bounds) {
            let bounds = self.bounds.union(other.bounds);
            let inner = std::mem::replace(
                self,
                Self {
                    bounds,
                    pixels: vec![0; bounds.width as usize * bounds.height as usize],
                },
            );
            self.add(&inner);
        }
        let width = self.bounds.width as usize;
        let left = (other.bounds.x - self.bounds.x) as usize;
        let top = (other.bounds.y - self.bounds.y) as usize;
        let columns = other.bounds.width as usize;
        for (row, source) in other.pixels.chunks_exact(columns.max(1)).enumerate() {
            let start = (top + row) * width + left;
            for (pixel, value) in self.pixels[start..start + columns].iter_mut().zip(source) {
                *pixel |= value;
            }
        }
    }

    /// Clears every pixel that is not set in `other`.
    fn intersect(&mut self, other: &Self) {
        let columns = self.bounds.width as usize;
        for (y, row) in (self.bounds.y..).zip(self.pixels.chunks_exact_mut(columns.max(1))) {
            for (x, pixel) in (self.bounds.x..).zip(row) {
                if !other.contains_global(x, y) {
                    *pixel = 0;
                }
            }
        }
    }

    /// The mask without its specks beside larger spots.
    fn without_specks(&self) -> Self {
        let components = self.connected_components();
        let mut rest = self.clone();
        for (spot, is_speck) in components.iter().zip(specks_among(&components)) {
            if is_speck {
                rest.subtract(spot);
            }
        }
        rest
    }

    /// Clears every pixel that is set in `other`.
    pub fn subtract(&mut self, other: &Self) {
        let Some(overlap) = self.bounds.intersect(other.bounds) else {
            return;
        };
        for y in overlap.y..overlap.bottom() {
            for x in overlap.x..overlap.right() {
                if other.contains_global(x, y) {
                    let index = (y - self.bounds.y) as usize * self.bounds.width as usize
                        + (x - self.bounds.x) as usize;
                    self.pixels[index] = 0;
                }
            }
        }
    }

    /// Separate spots of the mask (8-connected), each with tight bounds.
    fn connected_components(&self) -> Vec<Self> {
        let width = self.bounds.width as usize;
        let height = self.bounds.height as usize;
        // 0 = unvisited; otherwise the 1-based component number.
        let mut labels = vec![0u32; self.pixels.len()];
        let mut component_bounds: Vec<[usize; 4]> = Vec::new();
        let mut stack = Vec::new();
        for start in 0..self.pixels.len() {
            if labels[start] != 0 || self.pixels[start] == 0 {
                continue;
            }
            let label = component_bounds.len() as u32 + 1;
            let mut bounds = [usize::MAX, usize::MAX, 0, 0];
            labels[start] = label;
            stack.push(start);
            while let Some(index) = stack.pop() {
                let (x, y) = (index % width, index / width);
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
                for neighbor_y in y.saturating_sub(1)..(y + 2).min(height) {
                    for neighbor_x in x.saturating_sub(1)..(x + 2).min(width) {
                        let neighbor = neighbor_y * width + neighbor_x;
                        if labels[neighbor] == 0 && self.pixels[neighbor] != 0 {
                            labels[neighbor] = label;
                            stack.push(neighbor);
                        }
                    }
                }
            }
            component_bounds.push(bounds);
        }
        component_bounds
            .into_iter()
            .enumerate()
            .map(|(index, [left, top, right, bottom])| {
                let label = index as u32 + 1;
                let mut pixels = Vec::with_capacity((right - left) * (bottom - top));
                for y in top..bottom {
                    pixels.extend(
                        labels[y * width + left..y * width + right]
                            .iter()
                            .map(|value| if *value == label { 255 } else { 0 }),
                    );
                }
                Self {
                    bounds: NativeRect {
                        x: self.bounds.x + left as u32,
                        y: self.bounds.y + top as u32,
                        width: (right - left) as u32,
                        height: (bottom - top) as u32,
                    },
                    pixels,
                }
            })
            .collect()
    }

    /// Largest distance in native pixels from a masked pixel to the nearest
    /// unmasked one: half the stroke's thickness at its widest.
    fn max_half_width(&self) -> f32 {
        // Pad by one pixel so the bounds' border counts as unmasked.
        let width = self.bounds.width as usize + 2;
        let height = self.bounds.height as usize + 2;
        let mut distance = vec![0u32; width * height];
        for y in 0..self.bounds.height as usize {
            for x in 0..self.bounds.width as usize {
                if self.pixels[y * self.bounds.width as usize + x] != 0 {
                    distance[(y + 1) * width + x + 1] = CHAMFER_FAR;
                }
            }
        }
        chamfer_distances(&mut distance, width, height);
        let maximum = distance.iter().copied().max().unwrap_or(0);
        maximum as f32 / CHAMFER_ORTHOGONAL as f32
    }

    /// The mask split into square tiles of `edge`, dropping empty ones.
    fn tiles(&self, edge: u32) -> Vec<Self> {
        let edge = edge.max(1);
        let mut tiles = Vec::new();
        let mut y = self.bounds.y;
        while y < self.bounds.bottom() {
            let mut x = self.bounds.x;
            while x < self.bounds.right() {
                let tile = NativeRect {
                    x,
                    y,
                    width: edge.min(self.bounds.right() - x),
                    height: edge.min(self.bounds.bottom() - y),
                };
                tiles.extend(self.restricted_to(tile));
                x += edge;
            }
            y += edge;
        }
        tiles
    }

    /// The same mask with bounds shrunk to its set pixels; `None` when empty.
    fn shrunk(self) -> Option<Self> {
        let width = self.bounds.width as usize;
        let (mut left, mut top, mut right, mut bottom) = (usize::MAX, usize::MAX, 0, 0);
        for (index, value) in self.pixels.iter().enumerate() {
            if *value != 0 {
                let (x, y) = (index % width, index / width);
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
        if right <= left || bottom <= top {
            return None;
        }
        let bounds = NativeRect {
            x: self.bounds.x + left as u32,
            y: self.bounds.y + top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        let mut pixels = Vec::with_capacity((right - left) * (bottom - top));
        for y in top..bottom {
            pixels.extend_from_slice(&self.pixels[y * width + left..y * width + right]);
        }
        Some(Self { bounds, pixels })
    }

    pub fn contains_global(&self, x: u32, y: u32) -> bool {
        if x < self.bounds.x
            || y < self.bounds.y
            || x >= self.bounds.right()
            || y >= self.bounds.bottom()
        {
            return false;
        }
        let local_x = (x - self.bounds.x) as usize;
        let local_y = (y - self.bounds.y) as usize;
        self.pixels[local_y * self.bounds.width as usize + local_x] != 0
    }
}

/// Chamfer 3-4 distances are kept in thirds of a pixel: an orthogonal step
/// costs 3 and a diagonal one 4 (about 3 * sqrt(2)).
const CHAMFER_ORTHOGONAL: u32 = 3;
const CHAMFER_DIAGONAL: u32 = 4;
/// The distance a pixel starts at before [`chamfer_distances`] finds a
/// nearer zero; far enough that adding steps cannot overflow.
const CHAMFER_FAR: u32 = u32::MAX / 2;

/// Replaces each value of the `width` by `height` grid by its chamfer 3-4
/// distance to the nearest zero, in thirds of a pixel. Values start at 0 or
/// [`CHAMFER_FAR`]; the outermost rows and columns keep their start, so
/// callers pad the grid by a pixel.
fn chamfer_distances(distance: &mut [u32], width: usize, height: usize) {
    let neighbors = [
        (-1isize, 0isize, CHAMFER_ORTHOGONAL),
        (0, -1, CHAMFER_ORTHOGONAL),
        (-1, -1, CHAMFER_DIAGONAL),
        (1, -1, CHAMFER_DIAGONAL),
    ];
    for y in 1..height.saturating_sub(1) {
        for x in 1..width - 1 {
            let index = y * width + x;
            for (dx, dy, step) in neighbors {
                let neighbor = (index as isize + dy * width as isize + dx) as usize;
                distance[index] = distance[index].min(distance[neighbor] + step);
            }
        }
    }
    for y in (1..height.saturating_sub(1)).rev() {
        for x in (1..width - 1).rev() {
            let index = y * width + x;
            for (dx, dy, step) in neighbors {
                let neighbor = (index as isize - dy * width as isize - dx) as usize;
                distance[index] = distance[index].min(distance[neighbor] + step);
            }
        }
    }
}

mod arc_u16_le_base64 {
    use super::*;
    use base64::Engine as _;

    pub(super) fn serialize<S>(values: &Arc<[u16]>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut bytes = Vec::with_capacity(values.len().saturating_mul(2));
        for value in values.iter().copied() {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<Arc<[u16]>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(serde::de::Error::custom)?;
        if bytes.len() % 2 != 0 {
            return Err(serde::de::Error::custom("RGB16 patch byte length is odd"));
        }
        let values = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        Ok(Arc::from(values))
    }
}
