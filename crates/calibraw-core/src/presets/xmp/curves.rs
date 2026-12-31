//! Tone curves of XMP presets: point curves, the parametric curve, and
//! fitting a curve into CalibRaw's point limit.

use super::document::{parse_number, Element, Properties, Warnings};
use crate::pipeline::{ParametricCurve, PointCurve, MAX_POINT_CURVE_POINTS};

/// In the order of [`ParametricCurve::amounts`].
const PARAMETRIC_AMOUNT_KEYS: [&str; 4] = [
    "ParametricShadows",
    "ParametricDarks",
    "ParametricLights",
    "ParametricHighlights",
];
/// In the order of [`ParametricCurve::splits`], in percent too.
const PARAMETRIC_SPLIT_KEYS: [&str; 3] = [
    "ParametricShadowSplit",
    "ParametricMidtoneSplit",
    "ParametricHighlightSplit",
];
/// Output error below which fitting stops adding points.
const FIT_TOLERANCE: f32 = 1.0 / 1024.0;

/// Reads the point curve property `element` as sorted 0–1 points. An
/// unreadable curve is reported as `what`.
pub(super) fn read_points(
    element: &Element,
    what: &str,
    warnings: &mut Warnings,
) -> Option<Vec<[f32; 2]>> {
    let points = parse_points(&element.seq_texts(), warnings);
    if points.is_none() {
        warnings.push(format!("{what} could not be read; it was left linear."));
    }
    points
}

/// Parses "x, y" points in 0–255 into sorted 0–1 points with distinct
/// inputs. Needs at least two.
fn parse_points(raw_points: &[&str], warnings: &mut Warnings) -> Option<Vec<[f32; 2]>> {
    let mut points = Vec::with_capacity(raw_points.len());
    for raw in raw_points {
        let point = raw
            .split_once(',')
            .and_then(|(x, y)| Some([parse_number(x)?, parse_number(y)?]));
        let Some([x, y]) = point else {
            warnings.push(format!("The tone curve point “{raw}” could not be read."));
            continue;
        };
        if !(0.0..=255.0).contains(&x) || !(0.0..=255.0).contains(&y) {
            warnings.push(format!(
                "The tone curve point “{raw}” is outside the 0–255 range and was skipped."
            ));
            continue;
        }
        points.push([x / 255.0, y / 255.0]);
    }
    points.sort_by(|left, right| left[0].total_cmp(&right[0]));
    points.dedup_by(|left, right| (left[0] - right[0]).abs() < f32::EPSILON);
    (points.len() >= 2).then_some(points)
}

/// The curve through `points`. A curve with more points than CalibRaw
/// stores keeps the points that best reproduce it.
pub(super) fn point_curve(points: &[[f32; 2]], warnings: &mut Warnings) -> PointCurve {
    if points.len() <= MAX_POINT_CURVE_POINTS {
        return curve_from_points(points);
    }
    let fitted = fit_points(points, MAX_POINT_CURVE_POINTS);
    warnings.push(format!(
        "The tone curve has {} points; it was simplified to {}.",
        points.len(),
        fitted.len()
    ));
    curve_from_points(&fitted)
}

/// The parametric curve stored in `properties`, or `None` when it leaves
/// every tone unchanged.
pub(super) fn parametric_curve(
    properties: &Properties<'_>,
    warnings: &mut Warnings,
) -> Option<ParametricCurve> {
    let amounts = PARAMETRIC_AMOUNT_KEYS.map(|key| properties.number(key, warnings).unwrap_or(0.0));
    let splits = std::array::from_fn(|split| {
        properties
            .number(PARAMETRIC_SPLIT_KEYS[split], warnings)
            .unwrap_or(ParametricCurve::DEFAULT_SPLITS[split])
    });
    let mut curve = ParametricCurve { amounts, splits };
    curve.sanitize();
    (!curve.is_identity()).then_some(curve)
}

/// At most `max_points` of `points` (sorted, at least two), always keeping
/// both ends. Points are added where the polyline through the kept points
/// misses the others most, until it is within [`FIT_TOLERANCE`].
fn fit_points(points: &[[f32; 2]], max_points: usize) -> Vec<[f32; 2]> {
    let mut kept = vec![0, points.len() - 1];
    while kept.len() < max_points {
        let worst = kept
            .windows(2)
            .flat_map(|pair| {
                let (start, end) = (pair[0], pair[1]);
                (start + 1..end).map(move |index| (index, chord_error(points, start, end, index)))
            })
            .max_by(|left, right| left.1.total_cmp(&right.1));
        match worst {
            Some((index, error)) if error > FIT_TOLERANCE => {
                let at = kept.partition_point(|&kept| kept < index);
                kept.insert(at, index);
            }
            _ => break,
        }
    }
    kept.into_iter().map(|index| points[index]).collect()
}

/// How far `points[index]` lies from the chord between `points[start]` and
/// `points[end]`, measured along the output.
fn chord_error(points: &[[f32; 2]], start: usize, end: usize, index: usize) -> f32 {
    let [x0, y0] = points[start];
    let [x1, y1] = points[end];
    let [x, y] = points[index];
    let on_chord = if x1 - x0 <= f32::EPSILON {
        y0
    } else {
        y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    };
    (y - on_chord).abs()
}

fn curve_from_points(points: &[[f32; 2]]) -> PointCurve {
    let mut curve = PointCurve::linear();
    curve.points = [[1.0, 1.0]; MAX_POINT_CURVE_POINTS];
    let len = points.len().min(MAX_POINT_CURVE_POINTS);
    curve.points[..len].copy_from_slice(&points[..len]);
    curve.len = len as u32;
    curve.sanitize();
    curve
}
