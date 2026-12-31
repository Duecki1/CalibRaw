//! White balance of a loaded RAW: as-shot values, temperature/tint and presets.

use super::*;
use crate::pipeline::film_negative::FilmSource;

impl ProfileColor {
    pub fn as_shot_white_balance(&self) -> Option<(f32, f32)> {
        #[cfg(libraw_available)]
        {
            Some(libraw_loader::as_shot_temperature_tint(
                self.white_balance_model.as_ref()?,
            ))
        }
        #[cfg(not(libraw_available))]
        {
            None
        }
    }

    /// Fixed temperature and tint slider ranges for this colour.
    pub fn white_balance_ranges(&self) -> Option<WhiteBalanceRanges> {
        #[cfg(libraw_available)]
        {
            libraw_loader::white_balance_ranges(self.white_balance_model.as_ref()?)
        }
        #[cfg(not(libraw_available))]
        {
            None
        }
    }

    /// Temperature and tint the sliders show for stored offsets, each limited
    /// to its own slider range.
    pub fn white_balance_temperature_tint(
        &self,
        temperature_offset: f32,
        tint_offset: f32,
    ) -> Option<(f32, f32)> {
        let (base_temperature, base_tint) = self.as_shot_white_balance()?;
        Some(self.white_balance_ranges()?.clamp(
            temperature_kelvin_from_offset(base_temperature, temperature_offset),
            white_balance_tint_from_offset(base_tint, tint_offset),
        ))
    }

    /// Stored offsets for a temperature and tint, each first limited to its
    /// own slider range.
    pub fn white_balance_offsets_from_temperature_tint(
        &self,
        temperature: f32,
        tint: f32,
    ) -> Option<(f32, f32)> {
        let (base_temperature, base_tint) = self.as_shot_white_balance()?;
        let (temperature, tint) = self.white_balance_ranges()?.clamp(temperature, tint);
        Some((
            temperature_offset_from_kelvin(base_temperature, temperature),
            white_balance_tint_offset(base_tint, tint),
        ))
    }

    /// Temperature and tint offsets from the as-shot white balance that
    /// render `white_balance` with this colour, as the sensor multipliers
    /// take them. Zero, so as shot, without a white-balance model.
    pub fn white_balance_offsets(&self, white_balance: WhiteBalance) -> (f32, f32) {
        match white_balance {
            WhiteBalance::AsShot => (0.0, 0.0),
            WhiteBalance::Custom { kelvin, tint, .. } => self
                .white_balance_offsets_from_temperature_tint(kelvin, tint)
                .unwrap_or((0.0, 0.0)),
            // migration: remove in v2.0.0
            WhiteBalance::LegacyOffset { temperature, tint } => (temperature, tint),
        }
    }

    /// White-balance multipliers, camera-to-working transform and
    /// hue/saturation table weight for temperature and tint offsets from
    /// `as_shot`, the photo's as-shot multipliers. As the DNG SDK renders a
    /// white, a dual-illuminant profile's matrices and table weight are
    /// interpolated at the white's own temperature; single-matrix models keep
    /// the as-shot transform and weight. The as-shot white returns the values
    /// the photo loaded with.
    pub fn adjusted_white_balance_and_camera_transform(
        &self,
        as_shot: [f32; 4],
        temperature: f32,
        tint: f32,
    ) -> ([f32; 4], [[f32; 4]; 3], f32) {
        let as_shot = (
            as_shot,
            self.cam_to_srgb,
            self.camera_profile.interpolation_weight,
        );
        if temperature.abs() < 1e-6 && tint.abs() < 1e-6 {
            return as_shot;
        }
        #[cfg(libraw_available)]
        if let Some(model) = &self.white_balance_model {
            if let Some(adjusted) = libraw_loader::adjusted_white_balance(
                model,
                temperature.clamp(-GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TEMPERATURE_LIMIT),
                tint.clamp(-GLOBAL_TINT_OFFSET_LIMIT, GLOBAL_TINT_OFFSET_LIMIT),
                self.camera_profile.interpolation_weight,
            ) {
                let (transform, weight) = adjusted.profile.unwrap_or((as_shot.1, as_shot.2));
                return (adjusted.coefficients, transform, weight);
            }
        }
        as_shot
    }
}

impl LoadedRaw {
    pub fn as_shot_temperature_kelvin(&self) -> Option<f32> {
        self.as_shot_white_balance().map(|value| value.0)
    }

    pub fn as_shot_white_balance(&self) -> Option<(f32, f32)> {
        self.profile_color.as_shot_white_balance()
    }

    /// Fixed temperature and tint slider ranges for this image.
    pub fn white_balance_ranges(&self) -> Option<WhiteBalanceRanges> {
        self.profile_color.white_balance_ranges()
    }

    /// Temperature and tint the sliders show for stored offsets, each limited
    /// to its own slider range.
    pub fn white_balance_temperature_tint(
        &self,
        temperature_offset: f32,
        tint_offset: f32,
    ) -> Option<(f32, f32)> {
        self.profile_color
            .white_balance_temperature_tint(temperature_offset, tint_offset)
    }

    /// Stored offsets for a temperature and tint, each first limited to its
    /// own slider range.
    pub fn white_balance_offsets_from_temperature_tint(
        &self,
        temperature: f32,
        tint: f32,
    ) -> Option<(f32, f32)> {
        self.profile_color
            .white_balance_offsets_from_temperature_tint(temperature, tint)
    }

    /// Temperature and tint offsets from the as-shot white balance that
    /// render `white_balance` on this photo, as the sensor multipliers take
    /// them. Zero, so as shot, when the photo has no white-balance model.
    pub fn white_balance_offsets(&self, white_balance: WhiteBalance) -> (f32, f32) {
        self.profile_color.white_balance_offsets(white_balance)
    }

    /// Temperature and tint the sliders show for `white_balance`, each limited
    /// to its own slider range.
    pub fn shown_white_balance(&self, white_balance: WhiteBalance) -> Option<(f32, f32)> {
        match white_balance {
            WhiteBalance::AsShot => self.white_balance_temperature_tint(0.0, 0.0),
            WhiteBalance::Custom { kelvin, tint, .. } => {
                Some(self.white_balance_ranges()?.clamp(kelvin, tint))
            }
            // migration: remove in v2.0.0
            WhiteBalance::LegacyOffset { temperature, tint } => {
                self.white_balance_temperature_tint(temperature, tint)
            }
        }
    }

    /// A custom white balance of `kelvin` and `tint`, each first limited to
    /// its own slider range.
    pub fn custom_white_balance(&self, kelvin: f32, tint: f32) -> Option<WhiteBalance> {
        let (kelvin, tint) = self.white_balance_ranges()?.clamp(kelvin, tint);
        let (temperature_offset, tint_offset) =
            self.white_balance_offsets_from_temperature_tint(kelvin, tint)?;
        Some(WhiteBalance::Custom {
            kelvin,
            tint,
            older_reader_offsets: [temperature_offset, tint_offset],
        })
    }

    /// The custom white balance that stored offsets give this photo.
    pub fn white_balance_from_offsets(
        &self,
        (temperature_offset, tint_offset): (f32, f32),
    ) -> Option<WhiteBalance> {
        let (kelvin, tint) =
            self.white_balance_temperature_tint(temperature_offset, tint_offset)?;
        self.custom_white_balance(kelvin, tint)
    }

    /// `white_balance` as this photo keeps it: as shot without a
    /// white-balance model, whose photos render none, and a custom white
    /// balance limited to this camera's slider ranges, with offsets for older
    /// readers from this photo. Unchanged when the ranges are unknown.
    pub fn resolve_white_balance(&self, white_balance: WhiteBalance) -> WhiteBalance {
        if !self.has_white_balance_model() {
            return WhiteBalance::AsShot;
        }
        match white_balance {
            WhiteBalance::AsShot => WhiteBalance::AsShot,
            WhiteBalance::Custom { kelvin, tint, .. } => self
                .custom_white_balance(kelvin, tint)
                .unwrap_or(white_balance),
            // migration: remove in v2.0.0. Offsets saved up to v1.3 become
            // the white balance they rendered on this photo.
            WhiteBalance::LegacyOffset { temperature, tint } => self
                .white_balance_from_offsets((temperature, tint))
                .unwrap_or(white_balance),
        }
    }

    /// Stored offsets for the camera reference white, D65.
    pub fn reference_white_balance_offsets(&self) -> Option<(f32, f32)> {
        #[cfg(libraw_available)]
        {
            let (temperature, tint) =
                libraw_loader::xyz_temperature_tint(crate::color_math::D65_XYZ)?;
            self.white_balance_offsets_from_temperature_tint(temperature, tint)
        }
        #[cfg(not(libraw_available))]
        {
            None
        }
    }

    pub fn camera_white_balance_presets(&self) -> Vec<WhiteBalancePreset> {
        crate::pipeline::white_balance_presets::for_camera(&self.camera_make, &self.camera_model)
    }

    fn physical_white_balance_coefficients(&self, logical: [f32; 4]) -> Option<[f32; 4]> {
        let model = self.profile_color.white_balance_model.as_ref()?;
        let mut physical = model.base_wb;
        for (index, descriptor) in model.cdesc.iter().enumerate() {
            physical[index] = match *descriptor as char {
                'R' | 'r' => logical[0],
                'G' | 'g' => logical[1],
                'B' | 'b' => logical[2],
                _ => model.base_wb[index],
            };
        }
        Some(physical)
    }

    pub fn white_balance_offsets_from_coefficients(
        &self,
        logical_coefficients: [f32; 4],
    ) -> Option<(f32, f32)> {
        #[cfg(libraw_available)]
        {
            let model = self.profile_color.white_balance_model.as_ref()?;
            let physical = self.physical_white_balance_coefficients(logical_coefficients)?;
            let (temperature, tint) =
                libraw_loader::temperature_tint_from_coefficients(&model.color, physical)?;
            self.white_balance_offsets_from_temperature_tint(temperature, tint)
        }
        #[cfg(not(libraw_available))]
        {
            let _ = logical_coefficients;
            None
        }
    }

    /// Offsets of the white balance that makes the area from `first` to
    /// `second` (normalized source coordinates) neutral. On a film negative
    /// that is the area's positive, which `film` gives. Works on a sensor
    /// mosaic and on a camera-linear raster (LinearRaw DNG); a rendered
    /// raster has no white balance to estimate.
    pub fn white_balance_offsets_from_area(
        &self,
        first: [f32; 2],
        second: [f32; 2],
        black_point: f32,
        film: &FilmSource,
    ) -> Option<(f32, f32)> {
        if self.is_display_referred_raster() {
            return None;
        }
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let mut min = [first[0].min(second[0]), first[1].min(second[1])];
        let mut max = [first[0].max(second[0]), first[1].max(second[1])];
        let minimum_u = (12.0 / self.width as f32).min(0.08);
        let minimum_v = (12.0 / self.height as f32).min(0.08);
        if max[0] - min[0] < minimum_u {
            let center = 0.5 * (min[0] + max[0]);
            min[0] = center - 0.5 * minimum_u;
            max[0] = center + 0.5 * minimum_u;
        }
        if max[1] - min[1] < minimum_v {
            let center = 0.5 * (min[1] + max[1]);
            min[1] = center - 0.5 * minimum_v;
            max[1] = center + 0.5 * minimum_v;
        }
        min = min.map(|value| value.clamp(0.0, 1.0));
        max = max.map(|value| value.clamp(0.0, 1.0));
        let x0 = (min[0] * self.width as f32).floor() as u32;
        let y0 = (min[1] * self.height as f32).floor() as u32;
        let x1 = ((max[0] * self.width as f32).ceil() as u32)
            .max(x0 + 1)
            .min(self.width);
        let y1 = ((max[1] * self.height as f32).ceil() as u32)
            .max(y0 + 1)
            .min(self.height);

        const MAX_PICKER_SAMPLES: f64 = 262_144.0;
        let area_pixels = f64::from(x1 - x0) * f64::from(y1 - y0);
        let mut stride = (area_pixels / MAX_PICKER_SAMPLES).sqrt().ceil().max(1.0) as usize;
        while stride.is_multiple_of(2) || stride.is_multiple_of(3) {
            stride += 1;
        }

        // Samples from black (0) to the white level (1), outside which a
        // sample is too dark or too close to clipping to judge colour by.
        let usable = |value: f32| value.is_finite() && (0.001..0.98).contains(&value);
        let rows = (y0..y1).step_by(stride);
        let columns = || (x0..x1).step_by(stride);
        let [red, green, blue] = match self.scene_linear_raster() {
            // A camera-linear raster holds camera RGB before white balance,
            // normalized from black to white like `normalized_sensor_value`.
            // The raster shaders take no black point, so neither does this.
            // A pixel counts only when all its channels are usable, so one
            // clipped channel cannot tilt the colour.
            Some(raster) if self.is_camera_linear_raster() => {
                let mut sums = [0.0f64; 3];
                let mut count = 0u64;
                for y in rows {
                    for x in columns() {
                        let index = (y as usize * self.width as usize + x as usize) * 3;
                        let pixel = &raster[index..index + 3];
                        if pixel.iter().all(|value| usable(*value)) {
                            for (sum, value) in sums.iter_mut().zip(pixel) {
                                *sum += f64::from(*value);
                            }
                            count += 1;
                        }
                    }
                }
                if count == 0 {
                    return None;
                }
                sums.map(|sum| (sum / count as f64) as f32)
            }
            _ => {
                let mut sums = [0.0f64; 4];
                let mut counts = [0u64; 4];
                for y in rows {
                    for x in columns() {
                        let index = y as usize * self.width as usize + x as usize;
                        let channel = usize::from(self.color_indices[index].min(3));
                        let value = self.normalized_sensor_value(index, black_point);
                        if usable(value) {
                            sums[channel] += f64::from(value);
                            counts[channel] += 1;
                        }
                    }
                }
                let mean = |channel: usize| {
                    (counts[channel] > 0).then(|| (sums[channel] / counts[channel] as f64) as f32)
                };
                let red = mean(0)?;
                let blue = mean(2)?;
                let greens = [mean(1), mean(3)].into_iter().flatten().collect::<Vec<_>>();
                if greens.is_empty() {
                    return None;
                }
                [red, greens.iter().sum::<f32>() / greens.len() as f32, blue]
            }
        };
        // The colour the white balance must neutralize, in the units of its
        // multipliers. A negative's positive follows the white balance
        // relative to the as-shot one (`pack_camera_params`).
        let [red, green, blue] = match film.negative() {
            None => [red, green, blue],
            Some(negative) => {
                let positive = negative.positive([red, green, blue]);
                std::array::from_fn(|channel| positive[channel] / self.wb_coeffs[channel])
            }
        };
        if !(red > 1e-6 && green > 1e-6 && blue > 1e-6) {
            return None;
        }
        self.white_balance_offsets_from_coefficients([green / red, 1.0, green / blue, 1.0])
    }

    /// The sample at `index` of the sensor mosaic, from black (0) to the
    /// white level (1), with the edit's `black_point` applied as the GPU's
    /// `raw_sensor_at` applies it.
    pub(crate) fn normalized_sensor_value(&self, index: usize, black_point: f32) -> f32 {
        let channel = usize::from(self.color_indices[index].min(3));
        let metadata_black = self.black_levels_per_pixel[index];
        let white = self.white_levels[channel].max(metadata_black + 1.0);
        let sensor_range = (white - metadata_black).max(1.0);
        let calibrated_black = (metadata_black + black_point.clamp(-0.25, 0.25) * sensor_range)
            .clamp(0.0, white - 1.0);
        (f32::from(self.raw_pixels[index]) - calibrated_black) / (white - calibrated_black)
    }

    /// White-balance multipliers, camera-to-working transform and
    /// hue/saturation table weight for temperature and tint offsets from the
    /// as-shot white ([`ProfileColor::adjusted_white_balance_and_camera_transform`]).
    pub fn adjusted_white_balance_and_camera_transform(
        &self,
        temperature: f32,
        tint: f32,
    ) -> ([f32; 4], [[f32; 4]; 3], f32) {
        self.profile_color
            .adjusted_white_balance_and_camera_transform(self.wb_coeffs, temperature, tint)
    }

    /// Converts an illuminant log-chroma `uv = [ln(L_R/L_G), ln(L_B/L_G)]`
    /// estimated in as-shot white-balanced linear sRGB into a [`WhiteBalance`]
    /// for this camera's white-balance model.
    ///
    /// A neutral surface in the as-shot linear sRGB image appears as
    /// `L_srgb = [exp(u), 1, exp(v)]`. Mapping through `SRGB_TO_REC2020`, the
    /// inverse of the as-shot camera-to-working matrix, and dividing out
    /// `wb_coeffs` recovers the raw camera neutral response, which is converted
    /// to `(kelvin, tint)` via the DNG dual-illuminant solver.
    pub fn white_balance_from_as_shot_srgb_illuminant(&self, uv: [f32; 2]) -> Option<WhiteBalance> {
        if self.is_display_referred_raster()
            || self.is_monochrome_sensor()
            || !self.has_white_balance_model()
            || !uv[0].is_finite()
            || !uv[1].is_finite()
        {
            return None;
        }
        let u = uv[0].clamp(-2.0, 2.0);
        let v = uv[1].clamp(-2.0, 2.0);
        let illuminant_srgb = [u.exp(), 1.0, v.exp()];
        let illuminant_rec2020 = crate::color_math::linear_srgb_to_rec2020(illuminant_srgb);
        let cam_to_working: [[f32; 3]; 3] = self
            .profile_color
            .cam_to_srgb
            .map(|row| [row[0], row[1], row[2]]);
        let working_to_cam = crate::matrix::invert(cam_to_working)?;
        let cam_balanced = crate::matrix::transform(working_to_cam, illuminant_rec2020);
        let wb_green = if self.noise_profile.green2_present {
            0.5 * (self.wb_coeffs[1] + self.wb_coeffs[3])
        } else {
            self.wb_coeffs[1]
        };
        let as_shot_rgb = [self.wb_coeffs[0], wb_green, self.wb_coeffs[2]];
        if as_shot_rgb.iter().any(|&g| !g.is_finite() || g <= 1e-6) {
            return None;
        }
        let cam_raw = [
            cam_balanced[0] / as_shot_rgb[0],
            cam_balanced[1] / as_shot_rgb[1],
            cam_balanced[2] / as_shot_rgb[2],
        ];
        if cam_raw.iter().any(|&c| !c.is_finite() || c <= 1e-6) {
            return None;
        }
        let offsets = self.white_balance_offsets_from_coefficients([
            cam_raw[1] / cam_raw[0],
            1.0,
            cam_raw[1] / cam_raw[2],
            1.0,
        ])?;
        self.white_balance_from_offsets(offsets)
    }

    /// Samples this RAW into an `out_width × out_height` grid of as-shot
    /// white-balanced linear sRGB pixels (`>= 0`), without applying user edits
    /// or tone mapping. Runs on CPU for off-UI-thread analysis such as Auto
    /// white balance.
    pub fn as_shot_linear_srgb_grid(
        &self,
        out_width: u32,
        out_height: u32,
    ) -> Option<Vec<[f32; 3]>> {
        if self.is_display_referred_raster()
            || self.is_monochrome_sensor()
            || !self.has_white_balance_model()
            || self.width == 0
            || self.height == 0
            || out_width == 0
            || out_height == 0
        {
            return None;
        }
        let src_w = self.width as usize;
        let src_h = self.height as usize;
        let out_w = out_width as usize;
        let out_h = out_height as usize;
        let cam_to_working: [[f32; 3]; 3] = self
            .profile_color
            .cam_to_srgb
            .map(|row| [row[0], row[1], row[2]]);
        let wb_green = if self.noise_profile.green2_present {
            0.5 * (self.wb_coeffs[1] + self.wb_coeffs[3])
        } else {
            self.wb_coeffs[1]
        };
        let clip_level = self.sensor_saturation.level().max(0.01);
        let clip_threshold = SensorSaturation::CLIP_DETECTION * clip_level;
        let min_wb = self.wb_coeffs[0]
            .min(wb_green)
            .min(self.wb_coeffs[2])
            .max(1e-4);
        let neutral_white_cap = clip_level * min_wb;
        let shading_at = |ox: usize, oy: usize| -> [f32; 3] {
            let Some(map) = self.lens_shading.as_ref() else {
                return [1.0; 3];
            };
            let u = (ox as f32 + 0.5) / out_w as f32;
            let v = (oy as f32 + 0.5) / out_h as f32;
            map.sample_rgb(u, v)
        };
        let to_srgb = |cam_balanced: [f32; 3], ox: usize, oy: usize| -> [f32; 3] {
            let shading = shading_at(ox, oy);
            let shaded = [
                cam_balanced[0] * shading[0],
                cam_balanced[1] * shading[1],
                cam_balanced[2] * shading[2],
            ];
            let rec2020 = crate::matrix::transform(cam_to_working, shaded);
            let srgb = crate::color_math::rec2020_to_linear_srgb(rec2020);
            [srgb[0].max(0.0), srgb[1].max(0.0), srgb[2].max(0.0)]
        };

        let mut grid = Vec::with_capacity(out_w * out_h);

        let sample_rgb_grid = |rgb: &[f32],
                               check_per_pixel_clip: bool,
                               clip_shares: Option<&[f32]>,
                               grid: &mut Vec<[f32; 3]>| {
            let wb = [self.wb_coeffs[0], wb_green, self.wb_coeffs[2]];
            for oy in 0..out_h {
                let y0 = (oy * src_h) / out_h;
                let y1 = (((oy + 1) * src_h) / out_h).max(y0 + 1).min(src_h);
                let step_y = (y1 - y0).div_ceil(8).max(1);
                for ox in 0..out_w {
                    let x0 = (ox * src_w) / out_w;
                    let x1 = (((ox + 1) * src_w) / out_w).max(x0 + 1).min(src_w);
                    let step_x = (x1 - x0).div_ceil(8).max(1);
                    let mut sums = [0.0f64; 3];
                    let mut count = 0u64;
                    for y in (y0..y1).step_by(step_y) {
                        let row = y * src_w;
                        for x in (x0..x1).step_by(step_x) {
                            let idx = (row + x) * 3;
                            let r = rgb[idx].max(0.0);
                            let g = rgb[idx + 1].max(0.0);
                            let b = rgb[idx + 2].max(0.0);
                            let mut balanced = [r * wb[0], g * wb[1], b * wb[2]];
                            let clipped = (check_per_pixel_clip
                                && (r >= clip_threshold
                                    || g >= clip_threshold
                                    || b >= clip_threshold))
                                || clip_shares.is_some_and(|shares| {
                                    shares[idx] > 0.0
                                        || shares[idx + 1] > 0.0
                                        || shares[idx + 2] > 0.0
                                });
                            if clipped {
                                balanced = balanced.map(|c| c.min(neutral_white_cap));
                            }
                            sums[0] += f64::from(balanced[0]);
                            sums[1] += f64::from(balanced[1]);
                            sums[2] += f64::from(balanced[2]);
                            count += 1;
                        }
                    }
                    let inv = if count > 0 { 1.0 / count as f64 } else { 0.0 };
                    let cam_balanced = [
                        (sums[0] * inv) as f32,
                        (sums[1] * inv) as f32,
                        (sums[2] * inv) as f32,
                    ];
                    grid.push(to_srgb(cam_balanced, ox, oy));
                }
            }
        };

        if let Some(raster) = self.scene_linear_raster() {
            if !self.is_camera_linear_raster() {
                return None;
            }
            let (check_per_pixel, shares) = match &self.raster_clipping {
                RasterClipping::None => (false, None),
                RasterClipping::PerPixel => (true, None),
                RasterClipping::Averaged(clip) => (true, Some(clip.shares())),
            };
            sample_rgb_grid(raster, check_per_pixel, shares, &mut grid);
            return Some(grid);
        }

        if let Some(binned) = self.binned_sensor.as_ref() {
            let shares = binned.clipping().map(BinnedClipping::shares);
            sample_rgb_grid(binned.rgb(), true, shares, &mut grid);
            return Some(grid);
        }

        if self.raw_pixels.is_empty() {
            return None;
        }
        // Step in complete CFA repeat blocks (2x2 Bayer, 6x6 X-Trans) so every
        // sample combines co-located red, green and blue photosites without
        // rainbow subsampling aliasing on fine textures.
        let period = self.cfa_kind.period() as usize;
        if src_w < period || src_h < period {
            return None;
        }
        // Cap visited blocks per cell monotonically across sensor sizes (including
        // 40 MP X-Trans where each 6x6 block already averages 36 photosites).
        let max_blocks_per_axis = if period <= 2 { 6 } else { 2 };

        for oy in 0..out_h {
            let mut y0 = (oy * src_h) / out_h;
            let mut y1 = (((oy + 1) * src_h) / out_h).max(y0 + period).min(src_h);
            if y1 - y0 < period {
                y0 = src_h - period;
                y1 = src_h;
            }
            let y_blocks = ((y1 - y0) / period).max(1);
            let step_by_y = y_blocks.div_ceil(max_blocks_per_axis) * period;
            for ox in 0..out_w {
                let mut x0 = (ox * src_w) / out_w;
                let mut x1 = (((ox + 1) * src_w) / out_w).max(x0 + period).min(src_w);
                if x1 - x0 < period {
                    x0 = src_w - period;
                    x1 = src_w;
                }
                let x_blocks = ((x1 - x0) / period).max(1);
                let step_by_x = x_blocks.div_ceil(max_blocks_per_axis) * period;
                let mut sums = [0.0f64; 3];
                let mut block_count = 0u64;
                let mut by = y0;
                while by + period <= y1 {
                    let mut bx = x0;
                    while bx + period <= x1 {
                        let mut b_sums = [0.0f64; 3];
                        let mut b_counts = [0u32; 3];
                        let mut any_clipped = false;
                        for dy in 0..period {
                            let row = (by + dy) * src_w;
                            for dx in 0..period {
                                let idx = row + bx + dx;
                                let channel = usize::from(self.color_indices[idx].min(3));
                                let norm = self.normalized_sensor_value(idx, 0.0).max(0.0);
                                if norm >= clip_threshold {
                                    any_clipped = true;
                                }
                                let balanced = norm * self.wb_coeffs[channel];
                                let rgb_idx = match channel {
                                    0 => 0,
                                    2 => 2,
                                    _ => 1,
                                };
                                b_sums[rgb_idx] += f64::from(balanced);
                                b_counts[rgb_idx] += 1;
                            }
                        }
                        if b_counts[0] > 0 && b_counts[1] > 0 && b_counts[2] > 0 {
                            let mut rgb = [
                                (b_sums[0] / f64::from(b_counts[0])) as f32,
                                (b_sums[1] / f64::from(b_counts[1])) as f32,
                                (b_sums[2] / f64::from(b_counts[2])) as f32,
                            ];
                            // Sensor-saturated photosites multiplied by wb_coeffs (>1 on R/B)
                            // turn clipped white clouds magenta unless capped at neutral white.
                            if any_clipped {
                                rgb = rgb.map(|c| c.min(neutral_white_cap));
                            }
                            sums[0] += f64::from(rgb[0]);
                            sums[1] += f64::from(rgb[1]);
                            sums[2] += f64::from(rgb[2]);
                            block_count += 1;
                        }
                        bx += step_by_x;
                    }
                    by += step_by_y;
                }
                let inv = if block_count > 0 {
                    1.0 / block_count as f64
                } else {
                    0.0
                };
                let cam_balanced = [
                    (sums[0] * inv) as f32,
                    (sums[1] * inv) as f32,
                    (sums[2] * inv) as f32,
                ];
                grid.push(to_srgb(cam_balanced, ox, oy));
            }
        }
        Some(grid)
    }
}
