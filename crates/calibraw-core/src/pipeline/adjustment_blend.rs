//! Fading adjustment groups part of the way between two edits, for the
//! amount of an applied preset. Only settings that can take values in between
//! fade; switches and choices keep the newer edit's value.
use super::{
    AdjustmentGroupSet, Calibration, ColorGradeWheel, ColorGrading, ExposureParams, LoadedRaw,
    ParametricCurve, PointColor, PointColorRange, PointColors, PointCurve, PrimaryCalibration,
    WhiteBalance, MAX_POINT_CURVE_POINTS,
};

impl ExposureParams {
    /// `self`, an edit whose `groups` were just set over `before` (by
    /// applying a preset), with those groups `amount` of the way from
    /// `before`'s settings to `self`'s: 0 gives `before`'s, 1 gives `self`.
    ///
    /// Settings that cannot take a value in between, such as switches and
    /// choices, keep `self`'s at every amount. A custom white balance fades
    /// in temperature and tint on `raw`, which supplies the as-shot one; it
    /// keeps `self`'s without `raw`.
    pub fn faded_from(
        &self,
        before: &Self,
        groups: AdjustmentGroupSet,
        amount: f32,
        raw: Option<&LoadedRaw>,
    ) -> Self {
        if !amount.is_finite() || amount >= 1.0 {
            return *self;
        }
        let amount = amount.max(0.0);
        // Every setting outside `groups` is the same on both sides, so
        // fading the whole edit changes only those of `groups`.
        let mut from = *self;
        for group in groups.iter() {
            from.copy_group_from(before, group);
        }
        let mut faded = from.blend(self, amount);
        if let Some(raw) = raw {
            faded.white_balance =
                raw.blend_white_balance(from.white_balance, self.white_balance, amount);
        }
        faded.sanitize_tone_curves();
        faded
    }

    /// Every setting `amount` (0–1) of the way to `target`'s.
    fn blend(&self, target: &Self, amount: f32) -> Self {
        // Destructured without `..`: a new field does not compile until it
        // is given a way to fade.
        let Self {
            black_point,
            exposure,
            contrast,
            sigmoid: _,
            scene_rendering: _,
            profile_tone_curve: _,
            white_balance: _,
            raster_temperature,
            hue,
            saturation,
            vibrance,
            treatment: _,
            brightness,
            parametric_curve,
            tone_curve,
            tone_curve_response: _,
            tone_curve_red,
            tone_curve_green,
            tone_curve_blue,
            chroma_denoise,
            luminance_denoise,
            denoise_detail,
            denoise_quality: _,
            ai_denoise_enabled: _,
            ai_denoise_amount,
            hot_pixel_removal: _,
            detail_pending: _,
            demosaic_mode: _,
            dual_threshold,
            frequency_chroma,
            highlight_method: _,
            highlight_clip,
            highlight_reconstruction,
            chromatic_aberration,
            film: _,
            highlights,
            shadows,
            highlights_response: _,
            legacy_whites: _,
            legacy_shadows: _,
            whites,
            blacks,
            blacks_response: _,
            texture,
            clarity,
            dehaze,
            added_haze_response: _,
            sharpen_amount,
            sharpen_radius,
            sharpen_detail,
            sharpen_masking,
            sharpen_method,
            hsl_hue,
            mixer_hue_response: _,
            hsl_saturation,
            legacy_hsl_saturation: _,
            hsl_luminance,
            monochrome_mix,
            point_colors,
            point_color_visualize: _,
            color_grading,
            calibration,
            cards_off: _,
        } = *self;
        // The two sharpening methods read their controls in different units,
        // so a change of method takes the new controls as they are.
        let same_sharpening = sharpen_method == target.sharpen_method;
        let sharpening = |from: f32, to: f32| {
            if same_sharpening {
                from.blend(to, amount)
            } else {
                to
            }
        };
        Self {
            black_point: black_point.blend(target.black_point, amount),
            exposure: exposure.blend(target.exposure, amount),
            contrast: contrast.blend(target.contrast, amount),
            // The tone mapper's settings are one choice.
            sigmoid: target.sigmoid,
            scene_rendering: target.scene_rendering,
            profile_tone_curve: target.profile_tone_curve,
            // Needs the photo's as-shot white balance (`faded_from`).
            white_balance: target.white_balance,
            raster_temperature: raster_temperature.blend(target.raster_temperature, amount),
            hue: hue.blend(target.hue, amount),
            saturation: saturation.blend(target.saturation, amount),
            vibrance: vibrance.blend(target.vibrance, amount),
            treatment: target.treatment,
            brightness: brightness.blend(target.brightness, amount),
            parametric_curve: parametric_curve.blend(target.parametric_curve, amount),
            tone_curve: tone_curve.blend(target.tone_curve, amount),
            tone_curve_response: target.tone_curve_response,
            tone_curve_red: tone_curve_red.blend(target.tone_curve_red, amount),
            tone_curve_green: tone_curve_green.blend(target.tone_curve_green, amount),
            tone_curve_blue: tone_curve_blue.blend(target.tone_curve_blue, amount),
            chroma_denoise: chroma_denoise.blend(target.chroma_denoise, amount),
            luminance_denoise: luminance_denoise.blend(target.luminance_denoise, amount),
            denoise_detail: denoise_detail.blend(target.denoise_detail, amount),
            denoise_quality: target.denoise_quality,
            ai_denoise_enabled: target.ai_denoise_enabled,
            ai_denoise_amount: ai_denoise_amount.blend(target.ai_denoise_amount, amount),
            hot_pixel_removal: target.hot_pixel_removal,
            detail_pending: target.detail_pending,
            demosaic_mode: target.demosaic_mode,
            dual_threshold: dual_threshold.blend(target.dual_threshold, amount),
            frequency_chroma: frequency_chroma.blend(target.frequency_chroma, amount),
            highlight_method: target.highlight_method,
            highlight_clip: highlight_clip.blend(target.highlight_clip, amount),
            highlight_reconstruction: highlight_reconstruction
                .blend(target.highlight_reconstruction, amount),
            chromatic_aberration: chromatic_aberration.blend(target.chromatic_aberration, amount),
            // How the source is read is one choice.
            film: target.film,
            highlights: highlights.blend(target.highlights, amount),
            highlights_response: target.highlights_response,
            legacy_whites: target.legacy_whites,
            legacy_shadows: target.legacy_shadows,
            shadows: shadows.blend(target.shadows, amount),
            whites: whites.blend(target.whites, amount),
            blacks: blacks.blend(target.blacks, amount),
            blacks_response: target.blacks_response,
            texture: texture.blend(target.texture, amount),
            clarity: clarity.blend(target.clarity, amount),
            dehaze: dehaze.blend(target.dehaze, amount),
            added_haze_response: target.added_haze_response,
            sharpen_amount: sharpening(sharpen_amount, target.sharpen_amount),
            // A radius of 0 is the photo's own, which no other radius fades to.
            sharpen_radius: if sharpen_radius > 0.0 && target.sharpen_radius > 0.0 {
                sharpening(sharpen_radius, target.sharpen_radius)
            } else {
                target.sharpen_radius
            },
            sharpen_detail: sharpening(sharpen_detail, target.sharpen_detail),
            sharpen_masking: sharpening(sharpen_masking, target.sharpen_masking),
            sharpen_method: target.sharpen_method,
            mixer_hue_response: target.mixer_hue_response,
            hsl_hue: hsl_hue.blend(target.hsl_hue, amount),
            hsl_saturation: hsl_saturation.blend(target.hsl_saturation, amount),
            legacy_hsl_saturation: target.legacy_hsl_saturation,
            hsl_luminance: hsl_luminance.blend(target.hsl_luminance, amount),
            monochrome_mix: monochrome_mix.blend(target.monochrome_mix, amount),
            point_colors: point_colors.blend(target.point_colors, amount),
            point_color_visualize: target.point_color_visualize,
            color_grading: color_grading.blend(target.color_grading, amount),
            calibration: calibration.blend(target.calibration, amount),
            cards_off: target.cards_off,
        }
    }
}

impl LoadedRaw {
    /// A white balance `amount` (0–1) of the way from `from` to `to` on this
    /// photo: temperature in mired, tint linearly, as the sliders show them.
    /// `to` when either cannot be shown, as on a photo without a
    /// white-balance model.
    pub fn blend_white_balance(
        &self,
        from: WhiteBalance,
        to: WhiteBalance,
        amount: f32,
    ) -> WhiteBalance {
        if from == to || amount >= 1.0 {
            return to;
        }
        let (Some((from_kelvin, from_tint)), Some((to_kelvin, to_tint))) =
            (self.shown_white_balance(from), self.shown_white_balance(to))
        else {
            return to;
        };
        let mired = (1.0e6 / from_kelvin).blend(1.0e6 / to_kelvin, amount);
        self.custom_white_balance(1.0e6 / mired, from_tint.blend(to_tint, amount))
            .unwrap_or(to)
    }
}

/// A setting that can take values between two of its values.
trait Blend: Copy + PartialEq {
    /// The value `amount` (0–1) of the way to `target`: `self` at 0,
    /// `target` at 1, and `self` whenever both are equal.
    fn blend(self, target: Self, amount: f32) -> Self;
}

impl Blend for f32 {
    fn blend(self, target: Self, amount: f32) -> Self {
        if self == target {
            self
        } else {
            self * (1.0 - amount) + target * amount
        }
    }
}

impl<const N: usize> Blend for [f32; N] {
    fn blend(self, target: Self, amount: f32) -> Self {
        std::array::from_fn(|index| self[index].blend(target[index], amount))
    }
}

impl Blend for ParametricCurve {
    /// The splits of a curve at rest shape nothing, so on the way from or to
    /// one the other's hold.
    fn blend(self, target: Self, amount: f32) -> Self {
        if amount <= 0.0 {
            return self;
        }
        if amount >= 1.0 {
            return target;
        }
        let splits = if self.is_identity() {
            target.splits
        } else if target.is_identity() {
            self.splits
        } else {
            self.splits.blend(target.splits, amount)
        };
        Self {
            amounts: self.amounts.blend(target.amounts, amount),
            splits,
        }
    }
}

impl Blend for PointCurve {
    /// Curves with the same number of points move each point. Otherwise both
    /// are sampled, between their points linearly, at the points of either
    /// (of the longer one when all would not fit) and the samples move.
    fn blend(self, target: Self, amount: f32) -> Self {
        if self == target || amount <= 0.0 {
            return self;
        }
        if amount >= 1.0 {
            return target;
        }
        let from = curve_points(&self);
        let to = curve_points(&target);
        let mut points = [[1.0, 1.0]; MAX_POINT_CURVE_POINTS];
        let len = if from.len() == to.len() {
            for (point, (from, to)) in points.iter_mut().zip(from.iter().zip(to)) {
                *point = from.blend(*to, amount);
            }
            from.len()
        } else {
            let mut positions: Vec<f32> = from.iter().chain(to).map(|point| point[0]).collect();
            positions.sort_by(f32::total_cmp);
            positions.dedup();
            if positions.len() > MAX_POINT_CURVE_POINTS {
                let longer = if from.len() > to.len() { from } else { to };
                positions = longer.iter().map(|point| point[0]).collect();
            }
            for (point, x) in points.iter_mut().zip(&positions) {
                *point = [*x, curve_value(from, *x).blend(curve_value(to, *x), amount)];
            }
            positions.len()
        };
        let mut curve = Self {
            points,
            len: len as u32,
        };
        curve.sanitize();
        curve
    }
}

/// The points of `curve` in use.
fn curve_points(curve: &PointCurve) -> &[[f32; 2]] {
    &curve.points[..(curve.len as usize).clamp(2, MAX_POINT_CURVE_POINTS)]
}

/// The output of the polyline through `points`, sorted by input, at `x`.
fn curve_value(points: &[[f32; 2]], x: f32) -> f32 {
    let Some(next) = points.iter().position(|point| point[0] >= x) else {
        return points.last().map_or(x, |point| point[1]);
    };
    if next == 0 {
        return points[0][1];
    }
    let [x0, y0] = points[next - 1];
    let [x1, y1] = points[next];
    if x1 - x0 <= f32::EPSILON {
        y1
    } else {
        y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    }
}

impl Blend for PrimaryCalibration {
    fn blend(self, target: Self, amount: f32) -> Self {
        Self {
            hue: self.hue.blend(target.hue, amount),
            saturation: self.saturation.blend(target.saturation, amount),
        }
    }
}

impl Blend for Calibration {
    fn blend(self, target: Self, amount: f32) -> Self {
        Self {
            red: self.red.blend(target.red, amount),
            green: self.green.blend(target.green, amount),
            blue: self.blue.blend(target.blue, amount),
        }
    }
}

impl Blend for ColorGradeWheel {
    /// Hue and saturation move as a point on the colour wheel, so a fade
    /// between two hues passes through neither the hues between them nor
    /// a wrap around the circle.
    fn blend(self, target: Self, amount: f32) -> Self {
        if self == target || amount <= 0.0 {
            return self;
        }
        if amount >= 1.0 {
            return target;
        }
        let point = |wheel: Self| {
            let angle = wheel.hue.to_radians();
            [
                wheel.saturation * angle.cos(),
                wheel.saturation * angle.sin(),
            ]
        };
        let [x, y] = point(self).blend(point(target), amount);
        let saturation = x.hypot(y);
        let hue = if saturation <= 1e-6 {
            target.hue
        } else {
            y.atan2(x).to_degrees().rem_euclid(360.0)
        };
        Self {
            hue,
            saturation,
            luminance: self.luminance.blend(target.luminance, amount),
        }
    }
}

impl Blend for ColorGrading {
    fn blend(self, target: Self, amount: f32) -> Self {
        Self {
            shadows: self.shadows.blend(target.shadows, amount),
            midtones: self.midtones.blend(target.midtones, amount),
            highlights: self.highlights.blend(target.highlights, amount),
            global: self.global.blend(target.global, amount),
            blending: self.blending.blend(target.blending, amount),
            balance: self.balance.blend(target.balance, amount),
            legacy_luminance: target.legacy_luminance,
        }
    }
}

impl Blend for PointColorRange {
    fn blend(self, target: Self, amount: f32) -> Self {
        let [min, inner_min, inner_max, max] = [self.min, self.inner_min, self.inner_max, self.max]
            .blend(
                [target.min, target.inner_min, target.inner_max, target.max],
                amount,
            );
        Self::new(min, inner_min, inner_max, max)
    }
}

impl Blend for PointColor {
    /// The adjustment of one sampled colour; `target`'s sample.
    fn blend(self, target: Self, amount: f32) -> Self {
        Self {
            sample_hsl: target.sample_hsl,
            hue_shift: self.hue_shift.blend(target.hue_shift, amount),
            saturation_shift: self.saturation_shift.blend(target.saturation_shift, amount),
            luminance_shift: self.luminance_shift.blend(target.luminance_shift, amount),
            range: self.range.blend(target.range, amount),
            hue_range: self.hue_range.blend(target.hue_range, amount),
            saturation_range: self.saturation_range.blend(target.saturation_range, amount),
            luminance_range: self.luminance_range.blend(target.luminance_range, amount),
        }
    }
}

impl Blend for PointColors {
    /// The same sampled colours fade their adjustments. Otherwise `target`'s
    /// colours replace them, with shifts that grow from none.
    fn blend(self, target: Self, amount: f32) -> Self {
        if self == target || amount <= 0.0 {
            return self;
        }
        let same_samples = self.len() == target.len()
            && self
                .iter()
                .zip(target.iter())
                .all(|(from, to)| from.sample_hsl == to.sample_hsl);
        let mut blended = target;
        for (index, to) in blended.iter_mut().enumerate() {
            let from = if same_samples {
                self[index]
            } else {
                PointColor {
                    hue_shift: 0.0,
                    saturation_shift: 0.0,
                    luminance_shift: 0.0,
                    ..*to
                }
            };
            *to = from.blend(*to, amount);
        }
        blended
    }
}
