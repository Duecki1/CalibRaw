//! The parametric tone curve: one slider for each of four tonal regions,
//! whose boundaries can move, instead of points. XMP presets describe the
//! same curve, whose exact shape is not published. This one is a smooth
//! approximation: each slider lifts or lowers its region with a bump that
//! fades out at the centres of the neighbouring regions, and black and white
//! stay fixed.

use super::{PointCurve, MAX_POINT_CURVE_POINTS};

/// Narrowest region the splits leave, in percent of the input.
const MIN_REGION_WIDTH: f32 = 5.0;
/// How much less a region's centre moves than its slider asks for, as a share
/// of how far that is towards the nearer knot beside it. At most it moves 0.6
/// of the way there, and as the bump falls off 1.5 times as steeply as a
/// straight line would, one slider never flattens the tones between them.
const EASING: f32 = 0.4;
/// The fixed tones (black, white) and the regions' centres.
const KNOTS: usize = 6;
/// Points from one knot to the next, which fill a [`PointCurve`].
const POINTS_PER_SPAN: usize = (MAX_POINT_CURVE_POINTS - 1) / (KNOTS - 1);

/// See the module documentation. It is applied before the photo's RGB point
/// curve, to the same values.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ParametricCurve {
    /// Shadows, darks, lights and highlights, -100 to +100.
    pub amounts: [f32; 4],
    /// The boundaries between those regions, ascending, in percent of the
    /// input.
    pub splits: [f32; 3],
}

impl Default for ParametricCurve {
    fn default() -> Self {
        Self {
            amounts: [0.0; 4],
            splits: Self::DEFAULT_SPLITS,
        }
    }
}

impl ParametricCurve {
    pub const DEFAULT_SPLITS: [f32; 3] = [25.0, 50.0, 75.0];

    /// Whether every tone stays as it is.
    pub fn is_identity(&self) -> bool {
        self.amounts.iter().all(|amount| amount.abs() <= 1e-6)
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn sanitize(&mut self) {
        self.amounts = self.amounts.map(|amount| amount.clamp(-100.0, 100.0));
        let mut below = 0.0;
        let mut regions_above = self.splits.len();
        for split in &mut self.splits {
            let highest = 100.0 - MIN_REGION_WIDTH * regions_above as f32;
            *split = split.clamp(below + MIN_REGION_WIDTH, highest);
            below = *split;
            regions_above -= 1;
        }
    }

    /// Moves the boundary `split` to `place`, as far as its neighbours let it.
    pub fn move_split(&mut self, split: usize, place: f32) {
        let below = split.checked_sub(1).map_or(0.0, |below| self.splits[below]);
        let above = self.splits.get(split + 1).copied().unwrap_or(100.0);
        self.splits[split] = place
            .min(above - MIN_REGION_WIDTH)
            .max(below + MIN_REGION_WIDTH);
    }

    /// The curve through points, which is how it renders and shows. Their
    /// inputs depend on the splits alone, so dragging a slider moves the
    /// curve smoothly.
    pub fn point_curve(&self) -> PointCurve {
        let mut curve = PointCurve::linear();
        if self.is_identity() {
            return curve;
        }
        let [shadow, midtone, highlight] = self.splits.map(|split| split / 100.0);
        let bounds = [0.0, shadow, midtone, highlight, 1.0];
        // Each knot's input and how far it is lifted.
        let mut knots = [[0.0; 2]; KNOTS];
        knots[KNOTS - 1][0] = 1.0;
        for region in 0..self.amounts.len() {
            knots[region + 1][0] = (bounds[region] + bounds[region + 1]) * 0.5;
        }
        for (region, amount) in self.amounts.into_iter().enumerate() {
            let [before, centre, after] = [0, 1, 2].map(|knot| knots[region + knot][0]);
            // At ±100 a slider asks for half its region's width, which is at
            // most the way to the nearer knot.
            let lift = amount / 100.0 * (centre - bounds[region]);
            let nearer = (centre - before).min(after - centre);
            knots[region + 1][1] = lift * (1.0 - EASING * lift.abs() / nearer);
        }
        // Opposing neighbouring sliders can fold the curve over; holding its
        // highest output so far keeps it rising.
        let mut level = 0.0_f32;
        let spans = knots.windows(2).flat_map(|span| {
            (0..POINTS_PER_SPAN).map(|step| {
                let t = step as f32 / POINTS_PER_SPAN as f32;
                let smooth = t * t * (3.0 - 2.0 * t);
                let x = span[0][0] + (span[1][0] - span[0][0]) * t;
                [x, x + span[0][1] + (span[1][1] - span[0][1]) * smooth]
            })
        });
        // White, the last point, is already in place.
        for (point, [x, y]) in curve.points.iter_mut().zip(spans) {
            level = level.max(y.min(1.0));
            *point = [x, level];
        }
        curve.len = MAX_POINT_CURVE_POINTS as u32;
        curve
    }
}
