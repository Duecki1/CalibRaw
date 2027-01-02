//! The values one step of the edit history changed ([`super::EditStep`]),
//! named as their controls are and shown as the controls show them: card by
//! card in the panels' order, then the masks, effects and Retouch strokes.
//! A change no single control explains (a curve, a crop rectangle) is listed
//! under its card or tool.
use super::steps::{Change, EditPart, Label, ValueChange};
use super::EditSnapshot;
use crate::app::camera_match::MatchSource;
use crate::pipeline::effect_params::{self, FloatParamSpec};
use crate::pipeline::{
    AdjustmentGroup, CardSwitch, ColorGrading, EffectComponent, EffectControl, EffectSettings,
    EffectSettingsVisitor, ExposureParams, GeometryTransform, LoadedRaw, LocalAdjustments,
    LocalMask, MaskComponent, MaskEffect, RemoveStroke, RetouchTool, Treatment,
};
use std::sync::Arc;

/// The colours of the Color Mixer and B&W Mix, in their bands' order.
const MIXER_COLORS: [&str; 8] = [
    "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta",
];

/// The values that lead from `previous` to `next`, in panel order.
pub(super) fn between(
    previous: &EditSnapshot,
    next: &EditSnapshot,
    raw: Option<&LoadedRaw>,
) -> Vec<ValueChange> {
    let mut changes = Changes::default();
    changes.geometry(&previous.geometry, &next.geometry);
    changes.exposure(&previous.exposure, &next.exposure, raw);
    changes.looks(previous, next);
    if previous.lens.enabled != next.lens.enabled {
        changes.switch(
            EditPart::LensCorrections,
            keys(&["Lens corrections"]),
            previous.lens.enabled,
            next.lens.enabled,
        );
    } else if previous.lens != next.lens {
        changes.part(EditPart::LensCorrections);
    }
    changes.card_fallbacks(&previous.exposure, &next.exposure);
    if !Arc::ptr_eq(&previous.masks, &next.masks) {
        let (before, after) = (&*previous.masks, &*next.masks);
        changes.effects(
            EditPart::Effects,
            &[],
            &before.global_effects,
            &after.global_effects,
        );
        changes.masks(&before.masks, &after.masks);
        if !changes.has(EditPart::Masks)
            && (before.masks != after.masks || before.global_effects == after.global_effects)
        {
            changes.part(EditPart::Masks);
        }
    }
    if !Arc::ptr_eq(&previous.remove, &next.remove) {
        changes.strokes(&previous.remove.strokes, &next.remove.strokes);
    }
    changes.list
}

/// How a control shows its value: decimals, the sign of positive values on a
/// range centred on zero, a unit, and a scale from the stored value (100 for
/// a fraction shown in percent).
#[derive(Clone, Copy)]
struct Format {
    decimals: usize,
    signed: bool,
    suffix: &'static str,
    scale: f32,
}

impl Format {
    /// A slider centred on zero.
    const fn signed(decimals: usize) -> Self {
        Self {
            decimals,
            signed: true,
            suffix: "",
            scale: 1.0,
        }
    }

    const fn plain(decimals: usize) -> Self {
        Self {
            signed: false,
            ..Self::signed(decimals)
        }
    }

    /// A fraction a slider shows in whole hundredths, as the Amount and
    /// noise reduction sliders do.
    const fn hundredths() -> Self {
        Self {
            scale: 100.0,
            ..Self::plain(0)
        }
    }

    /// A fraction shown in whole percent (`fraction_percent_slider`).
    const fn percent() -> Self {
        Self::hundredths().suffix(" %")
    }

    const fn suffix(self, suffix: &'static str) -> Self {
        Self { suffix, ..self }
    }

    /// As [`crate::ui::components::adjustment_slider::AdjustmentSlider::from_spec`]
    /// shows a value of `spec`.
    fn of(spec: FloatParamSpec) -> Self {
        Self {
            signed: spec.min < 0.0 && spec.max > 0.0,
            ..Self::plain(spec.decimals)
        }
    }

    /// `value` as the slider's field shows it: a centred range signs
    /// positive values and never shows -0.
    fn text(self, value: f32) -> String {
        let value = f64::from(value * self.scale);
        let decimals = self.decimals;
        let text = format!("{value:.decimals$}");
        let zero = text
            .trim_start_matches(['-', '+'])
            .chars()
            .all(|character| character == '0' || character == '.');
        let text = if zero {
            text.trim_start_matches('-').to_owned()
        } else if self.signed && value > 0.0 {
            format!("+{text}")
        } else {
            text
        };
        text + self.suffix
    }
}

fn keys(keys: &[&'static str]) -> Vec<Label> {
    keys.iter().map(|&key| Label::Key(key)).collect()
}

/// `prefix`, then `keys`.
fn path(prefix: &[Label], keys: &[&'static str]) -> Vec<Label> {
    let mut path = prefix.to_vec();
    path.extend(keys.iter().map(|&key| Label::Key(key)));
    path
}

const fn on_off(on: bool) -> &'static str {
    if on {
        "On"
    } else {
        "Off"
    }
}

#[derive(Default)]
struct Changes {
    list: Vec<ValueChange>,
}

impl Changes {
    fn has(&self, part: EditPart) -> bool {
        self.list.iter().any(|change| change.part == part)
    }

    fn push(&mut self, part: EditPart, path: Vec<Label>, change: Change) {
        self.list.push(ValueChange { part, path, change });
    }

    /// The card or tool itself, changed in a way no control names.
    fn part(&mut self, part: EditPart) {
        self.push(part, keys(&[part.name()]), Change::Changed);
    }

    fn number(
        &mut self,
        part: EditPart,
        path: Vec<Label>,
        before: f32,
        after: f32,
        format: Format,
    ) {
        if before == after {
            return;
        }
        let (before, after) = (format.text(before), format.text(after));
        // A change below the control's precision shows nothing to compare.
        if before != after {
            self.push(
                part,
                path,
                Change::Values(Label::Text(before), Label::Text(after)),
            );
        }
    }

    fn switch(&mut self, part: EditPart, path: Vec<Label>, before: bool, after: bool) {
        if before != after {
            self.push(
                part,
                path,
                Change::Values(Label::Key(on_off(before)), Label::Key(on_off(after))),
            );
        }
    }

    fn geometry(&mut self, before: &GeometryTransform, after: &GeometryTransform) {
        if before == after {
            return;
        }
        let part = EditPart::Crop;
        let degrees = Format::signed(1).suffix("°");
        self.number(
            part,
            keys(&["Straighten", "Angle"]),
            before.rotation_degrees,
            after.rotation_degrees,
            degrees,
        );
        if before.quarter_turns % 4 != after.quarter_turns % 4 {
            let turn = |quarters: u8| Label::Text(format!("{}°", u16::from(quarters % 4) * 90));
            self.push(
                part,
                keys(&["Rotate"]),
                Change::Values(turn(before.quarter_turns), turn(after.quarter_turns)),
            );
        }
        self.switch(
            part,
            keys(&["Flip horizontal"]),
            before.flip_horizontal,
            after.flip_horizontal,
        );
        self.switch(
            part,
            keys(&["Flip vertical"]),
            before.flip_vertical,
            after.flip_vertical,
        );
        for (label, before, after) in ["Vertical", "Horizontal"]
            .into_iter()
            .zip(before.displayed_perspective())
            .zip(after.displayed_perspective())
            .map(|((label, before), after)| (label, before, after))
        {
            self.number(part, keys(&["Transform", label]), before, after, degrees);
        }
        self.number(
            part,
            keys(&["Transform", "Aspect"]),
            before.displayed_aspect_stretch(),
            after.displayed_aspect_stretch(),
            Format::signed(0),
        );
        self.number(
            part,
            keys(&["Horizontal skew"]),
            before.horizontal_skew_degrees,
            after.horizontal_skew_degrees,
            degrees,
        );
        self.number(
            part,
            keys(&["Vertical skew"]),
            before.vertical_skew_degrees,
            after.vertical_skew_degrees,
            degrees,
        );
        if before.aspect_ratio != after.aspect_ratio {
            self.push(part, keys(&["Aspect ratio"]), Change::Changed);
        }
        // The crop rectangle, which a straighten or transform also refits.
        if !self.has(part) {
            self.part(part);
        }
    }

    fn exposure(
        &mut self,
        before: &ExposureParams,
        after: &ExposureParams,
        raw: Option<&LoadedRaw>,
    ) {
        use EditPart as P;
        if before == after {
            return;
        }
        for card in CardSwitch::ALL {
            let part = match card {
                CardSwitch::Light => P::Light,
                CardSwitch::ToneCurve => P::ToneCurve,
                CardSwitch::Color => P::Color,
                CardSwitch::ColorGrading => P::ColorGrading,
                CardSwitch::Detail => P::Detail,
                CardSwitch::Effects => P::Effects,
                CardSwitch::ColorMixer => P::ColorMixer,
                CardSwitch::Calibration => P::Calibration,
                CardSwitch::FilmNegative => P::FilmNegative,
                CardSwitch::Lut => P::Lut,
                CardSwitch::CameraMatch => P::CameraMatch,
            };
            self.switch(
                part,
                keys(&[part.name()]),
                before.card_on(card),
                after.card_on(card),
            );
        }

        if before.profile_tone_curve != after.profile_tone_curve {
            self.push(
                P::CameraProfile,
                keys(&["Profile tone curve"]),
                Change::Changed,
            );
        }

        type Slider = (&'static str, fn(&ExposureParams) -> f32, Format);
        let sliders =
            |changes: &mut Self, part: EditPart, prefix: &[&'static str], list: &[Slider]| {
                for &(label, value, format) in list {
                    let mut names = prefix.to_vec();
                    names.push(label);
                    changes.number(part, keys(&names), value(before), value(after), format);
                }
            };

        sliders(
            self,
            P::Light,
            &[],
            &[
                ("Exposure", |e| e.exposure, Format::signed(2)),
                ("Contrast", |e| e.contrast, Format::signed(0)),
                ("Highlights", |e| e.highlights, Format::signed(0)),
                ("Shadows", |e| e.shadows, Format::signed(0)),
                ("Whites", |e| e.whites, Format::signed(0)),
                ("Blacks", |e| e.blacks, Format::signed(0)),
            ],
        );

        sliders(
            self,
            P::ToneCurve,
            &[],
            &[("Brightness", |e| e.brightness, Format::signed(0))],
        );
        if before.tone_curve != after.tone_curve
            || before.tone_curve_red != after.tone_curve_red
            || before.tone_curve_green != after.tone_curve_green
            || before.tone_curve_blue != after.tone_curve_blue
            || before.tone_curve_response != after.tone_curve_response
        {
            self.push(P::ToneCurve, keys(&["Tone curve"]), Change::Changed);
        }
        sliders(
            self,
            P::ToneCurve,
            &["Parametric curve"],
            &[
                (
                    "Highlights",
                    |e| e.parametric_curve.amounts[3],
                    Format::signed(0),
                ),
                (
                    "Lights",
                    |e| e.parametric_curve.amounts[2],
                    Format::signed(0),
                ),
                (
                    "Darks",
                    |e| e.parametric_curve.amounts[1],
                    Format::signed(0),
                ),
                (
                    "Shadows",
                    |e| e.parametric_curve.amounts[0],
                    Format::signed(0),
                ),
                (
                    "Highlights split",
                    |e| e.parametric_curve.splits[2],
                    Format::plain(0),
                ),
                (
                    "Midtones split",
                    |e| e.parametric_curve.splits[1],
                    Format::plain(0),
                ),
                (
                    "Shadows split",
                    |e| e.parametric_curve.splits[0],
                    Format::plain(0),
                ),
            ],
        );

        self.switch(
            P::Color,
            keys(&["B&W"]),
            before.treatment == Treatment::Monochrome,
            after.treatment == Treatment::Monochrome,
        );
        if before.white_balance != after.white_balance {
            let shown = raw.and_then(|raw| {
                Some((
                    raw.shown_white_balance(before.white_balance)?,
                    raw.shown_white_balance(after.white_balance)?,
                ))
            });
            match shown {
                Some(((kelvin_before, tint_before), (kelvin_after, tint_after))) => {
                    self.number(
                        P::Color,
                        keys(&["Temperature"]),
                        kelvin_before,
                        kelvin_after,
                        Format::plain(0).suffix(" K"),
                    );
                    self.number(
                        P::Color,
                        keys(&["Tint"]),
                        tint_before,
                        tint_after,
                        Format::signed(0),
                    );
                }
                None => self.push(P::Color, keys(&["White balance"]), Change::Changed),
            }
        }
        self.number(
            P::Color,
            keys(&["Temperature"]),
            before.raster_temperature,
            after.raster_temperature,
            Format::of(effect_params::adjustment::TEMPERATURE),
        );
        sliders(
            self,
            P::Color,
            &[],
            &[
                ("Hue", |e| e.hue, Format::of(effect_params::adjustment::HUE)),
                ("Vibrance", |e| e.vibrance, Format::signed(0)),
                ("Saturation", |e| e.saturation, Format::signed(0)),
            ],
        );

        self.grading(
            P::ColorGrading,
            &[],
            &before.color_grading,
            &after.color_grading,
        );

        self.switch(
            P::Detail,
            keys(&["Remove hot pixels"]),
            before.hot_pixel_removal,
            after.hot_pixel_removal,
        );
        self.switch(
            P::Detail,
            keys(&["AI denoise"]),
            before.ai_denoise_enabled,
            after.ai_denoise_enabled,
        );
        sliders(
            self,
            P::Detail,
            &["AI denoise"],
            &[("Strength", |e| e.ai_denoise_amount, Format::hundredths())],
        );
        sliders(
            self,
            P::Detail,
            &["Noise reduction"],
            &[
                ("Luminance", |e| e.luminance_denoise, Format::plain(0)),
                ("Color", |e| e.chroma_denoise, Format::hundredths()),
            ],
        );
        sliders(
            self,
            P::Detail,
            &[],
            &[("Denoise Detail", |e| e.denoise_detail, Format::plain(0))],
        );
        if before.denoise_quality != after.denoise_quality {
            self.push(
                P::Detail,
                keys(&["Denoise quality"]),
                Change::Values(
                    Label::Key(before.denoise_quality.label()),
                    Label::Key(after.denoise_quality.label()),
                ),
            );
        }
        if before.sharpen_method != after.sharpen_method {
            self.push(P::Detail, keys(&["Capture sharpening"]), Change::Changed);
        }
        sliders(
            self,
            P::Detail,
            &["Capture sharpening"],
            &[("Amount", |e| e.sharpen_amount, Format::plain(0))],
        );
        // Radius 0 is the photo's own, which its slider shows.
        let radius = |exposure: &ExposureParams| match raw {
            Some(raw) if exposure.sharpen_radius <= 0.0 => raw.capture_radius,
            _ => exposure.sharpen_radius,
        };
        self.number(
            P::Detail,
            keys(&["Capture sharpening", "Radius"]),
            radius(before),
            radius(after),
            Format::plain(2),
        );
        sliders(
            self,
            P::Detail,
            &["Capture sharpening"],
            &[
                ("Detail", |e| e.sharpen_detail, Format::plain(0)),
                ("Masking", |e| e.sharpen_masking, Format::plain(0)),
            ],
        );

        sliders(
            self,
            P::Effects,
            &[],
            &[
                ("Texture", |e| e.texture, Format::signed(0)),
                ("Clarity", |e| e.clarity, Format::signed(0)),
                ("Dehaze", |e| e.dehaze, Format::signed(0)),
            ],
        );

        self.mixer(
            P::ColorMixer,
            &[],
            [
                &before.hsl_hue,
                &before.hsl_saturation,
                &before.hsl_luminance,
            ],
            [&after.hsl_hue, &after.hsl_saturation, &after.hsl_luminance],
        );
        self.monochrome_mix(
            P::ColorMixer,
            &[],
            &before.monochrome_mix,
            &after.monochrome_mix,
        );
        if before.point_colors != after.point_colors {
            self.push(P::ColorMixer, keys(&["Point Color"]), Change::Changed);
        }

        let calibration = |exposure: &ExposureParams| {
            let calibration = exposure.calibration;
            [
                ("Red Primary", calibration.red),
                ("Green Primary", calibration.green),
                ("Blue Primary", calibration.blue),
            ]
        };
        for ((primary, before), (_, after)) in
            calibration(before).into_iter().zip(calibration(after))
        {
            self.number(
                P::Calibration,
                keys(&[primary, "Hue"]),
                before.hue,
                after.hue,
                Format::signed(0),
            );
            self.number(
                P::Calibration,
                keys(&[primary, "Saturation"]),
                before.saturation,
                after.saturation,
                Format::signed(0),
            );
        }

        self.number(
            P::LensCorrections,
            keys(&["Chromatic aberration", "Amount"]),
            before.chromatic_aberration,
            after.chromatic_aberration,
            Format::plain(0),
        );
    }

    /// The cards whose settings changed without a control above naming
    /// them, and the RAW decoding settings no card owns.
    fn card_fallbacks(&mut self, before: &ExposureParams, after: &ExposureParams) {
        if before == after {
            return;
        }
        let mut grouped = *before;
        for group in AdjustmentGroup::ALL {
            let mut probe = *before;
            probe.copy_group_from(after, group);
            grouped.copy_group_from(after, group);
            let part = EditPart::of_group(group);
            if probe != *before && !self.has(part) {
                self.part(part);
            }
        }
        if (before.sigmoid != after.sigmoid
            || before.profile_tone_curve != after.profile_tone_curve)
            && !self.has(EditPart::CameraProfile)
        {
            self.part(EditPart::CameraProfile);
        }
        if before.film != after.film && !self.has(EditPart::FilmNegative) {
            self.part(EditPart::FilmNegative);
        }
        grouped.cards_off = after.cards_off;
        grouped.profile_tone_curve = after.profile_tone_curve;
        grouped.sigmoid = after.sigmoid;
        grouped.film = after.film;
        grouped.chromatic_aberration = after.chromatic_aberration;
        if grouped != *after {
            self.part(EditPart::Processing);
        }
    }

    /// The LUT and Camera match, which the edit keeps beside its settings.
    fn looks(&mut self, previous: &EditSnapshot, next: &EditSnapshot) {
        let none = || Label::Key("None");
        match (&previous.look_lut, &next.look_lut) {
            (Some(before), Some(after)) if before.id == after.id => self.number(
                EditPart::Lut,
                keys(&["LUT", "Amount"]),
                before.amount,
                after.amount,
                Format::hundredths(),
            ),
            (before, after) if before != after => {
                let name = |lut: &Option<crate::luts::LookLut>| {
                    lut.as_ref()
                        .map_or_else(none, |lut| Label::Text(lut.name.clone()))
                };
                self.push(
                    EditPart::Lut,
                    keys(&["LUT"]),
                    Change::Values(name(before), name(after)),
                );
            }
            _ => {}
        }
        if previous.local_white_balance != next.local_white_balance {
            let label = |map: &Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>| {
                if map.is_some() {
                    Label::Key("Auto (mixed lighting)")
                } else {
                    Label::Key("None")
                }
            };
            self.push(
                EditPart::of_group(AdjustmentGroup::Color),
                keys(&["White balance"]),
                Change::Values(
                    label(&previous.local_white_balance),
                    label(&next.local_white_balance),
                ),
            );
        }
        let camera = EditPart::CameraMatch;
        match (
            previous.camera_match.component(),
            next.camera_match.component(),
        ) {
            (Some(before), Some(after)) => {
                let references = [previous, next].map(|state| state.camera_match.reference());
                if references[0] != references[1] {
                    let [before, after] =
                        references.map(|reference| Label::Key(MatchSource::of(reference).name()));
                    // One image replaced by another has no value to tell them apart.
                    let change = if before == after {
                        Change::Changed
                    } else {
                        Change::Values(before, after)
                    };
                    self.push(camera, keys(&[camera.name()]), change);
                }
                self.number(
                    camera,
                    keys(&[camera.name(), "Amount"]),
                    before,
                    after,
                    Format::hundredths(),
                );
            }
            (before, after) => {
                self.switch(
                    camera,
                    keys(&[camera.name()]),
                    before.is_some(),
                    after.is_some(),
                );
            }
        }
    }

    fn grading(
        &mut self,
        part: EditPart,
        prefix: &[Label],
        before: &ColorGrading,
        after: &ColorGrading,
    ) {
        if before == after {
            return;
        }
        let wheels = |grading: &ColorGrading| {
            [
                ("Shadows", grading.shadows),
                ("Mid", grading.midtones),
                ("Highlights", grading.highlights),
                ("Global", grading.global),
            ]
        };
        for ((wheel, before), (_, after)) in wheels(before).into_iter().zip(wheels(after)) {
            for (label, before, after, format) in [
                ("Hue", before.hue, after.hue, Format::plain(0)),
                (
                    "Saturation",
                    before.saturation,
                    after.saturation,
                    Format::plain(0),
                ),
                (
                    "Luminance",
                    before.luminance,
                    after.luminance,
                    Format::signed(0),
                ),
            ] {
                self.number(part, path(prefix, &[wheel, label]), before, after, format);
            }
        }
        self.number(
            part,
            path(prefix, &["Blending"]),
            before.blending,
            after.blending,
            Format::plain(0),
        );
        self.number(
            part,
            path(prefix, &["Balance"]),
            before.balance,
            after.balance,
            Format::signed(0),
        );
    }

    /// A colour mixer's hue, saturation and luminance bands.
    fn mixer(
        &mut self,
        part: EditPart,
        prefix: &[Label],
        before: [&[f32; 8]; 3],
        after: [&[f32; 8]; 3],
    ) {
        for (index, color) in MIXER_COLORS.into_iter().enumerate() {
            for (band, label) in ["Hue", "Saturation", "Luminance"].into_iter().enumerate() {
                self.number(
                    part,
                    path(prefix, &[color, label]),
                    before[band][index],
                    after[band][index],
                    Format::signed(0),
                );
            }
        }
    }

    fn monochrome_mix(
        &mut self,
        part: EditPart,
        prefix: &[Label],
        before: &[f32; 8],
        after: &[f32; 8],
    ) {
        for (index, color) in MIXER_COLORS.into_iter().enumerate() {
            self.number(
                part,
                path(prefix, &["B&W Mix", color]),
                before[index],
                after[index],
                Format::signed(0),
            );
        }
    }

    /// Masks added, removed or changed, each by its name.
    fn masks(&mut self, before: &[LocalMask], after: &[LocalMask]) {
        let part = EditPart::Masks;
        if before.len() != after.len() {
            let first = before
                .iter()
                .zip(after)
                .position(|(before, after)| before != after)
                .unwrap_or(before.len().min(after.len()));
            let (mask, note) = if after.len() == before.len() + 1 {
                (&after[first], "Added")
            } else if before.len() == after.len() + 1 {
                (&before[first], "Removed")
            } else {
                return;
            };
            self.push(
                part,
                vec![Label::Text(mask.name.clone())],
                Change::Note(note),
            );
            return;
        }
        for (before, after) in before.iter().zip(after) {
            if before != after {
                self.mask(before, after);
            }
        }
    }

    fn mask(&mut self, before: &LocalMask, after: &LocalMask) {
        let part = EditPart::Masks;
        let listed = self.list.len();
        let name = [Label::Text(after.name.clone())];
        if before.name != after.name {
            self.push(
                part,
                path(&name, &["Name"]),
                Change::Values(
                    Label::Text(before.name.clone()),
                    Label::Text(after.name.clone()),
                ),
            );
        }
        self.switch(part, name.to_vec(), before.enabled, after.enabled);
        self.switch(part, path(&name, &["Invert"]), before.invert, after.invert);
        self.number(
            part,
            path(&name, &["Opacity"]),
            before.opacity,
            after.opacity,
            Format::percent(),
        );
        self.switch(
            part,
            path(&name, &["Adjustments"]),
            before.adjustments_enabled,
            after.adjustments_enabled,
        );
        self.components(&name, &before.components, &after.components);
        for group in AdjustmentGroup::ALL {
            self.switch(
                part,
                path(&name, &[EditPart::of_group(group).name()]),
                !before.cards_off.contains(group),
                !after.cards_off.contains(group),
            );
        }
        self.local_adjustments(&name, &before.adjustments, &after.adjustments);
        self.effects(
            part,
            &name,
            &before.effect_components,
            &after.effect_components,
        );
        if self.list.len() == listed {
            self.push(part, name.to_vec(), Change::Changed);
        }
    }

    fn components(&mut self, prefix: &[Label], before: &[MaskComponent], after: &[MaskComponent]) {
        let part = EditPart::Masks;
        if before.len() != after.len() {
            let first = before
                .iter()
                .zip(after)
                .position(|(before, after)| before != after)
                .unwrap_or(before.len().min(after.len()));
            let (component, note) = if after.len() == before.len() + 1 {
                (&after[first], "Added")
            } else if before.len() == after.len() + 1 {
                (&before[first], "Removed")
            } else {
                self.push(part, prefix.to_vec(), Change::Changed);
                return;
            };
            let mut path = prefix.to_vec();
            path.push(Label::Text(component.name.clone()));
            self.push(part, path, Change::Note(note));
            return;
        }
        for (before, after) in before.iter().zip(after) {
            if before == after {
                continue;
            }
            let listed = self.list.len();
            let mut name = prefix.to_vec();
            name.push(Label::Text(after.name.clone()));
            self.switch(part, name.clone(), before.enabled, after.enabled);
            self.switch(part, path(&name, &["Invert"]), before.invert, after.invert);
            self.number(
                part,
                path(&name, &["Opacity"]),
                before.opacity,
                after.opacity,
                Format::percent(),
            );
            // Its shape, brush strokes or range.
            if self.list.len() == listed {
                self.push(part, name, Change::Changed);
            }
        }
    }

    /// A mask's adjustments, named as its panel names them
    /// ([`effect_params::adjustment`]).
    fn local_adjustments(
        &mut self,
        prefix: &[Label],
        before: &LocalAdjustments,
        after: &LocalAdjustments,
    ) {
        use effect_params::adjustment as spec;
        let part = EditPart::Masks;
        if before == after {
            return;
        }
        type Slider = (FloatParamSpec, fn(&LocalAdjustments) -> f32);
        let sliders: [Slider; 15] = [
            (spec::EXPOSURE, |a| a.exposure),
            (spec::CONTRAST, |a| a.contrast),
            (spec::HIGHLIGHTS, |a| a.highlights),
            (spec::SHADOWS, |a| a.shadows),
            (spec::WHITES, |a| a.whites),
            (spec::BLACKS, |a| a.blacks),
            (spec::BRIGHTNESS, |a| a.brightness),
            (spec::TEMPERATURE, |a| a.temperature),
            (spec::TINT, |a| a.tint),
            (spec::HUE, |a| a.hue),
            (spec::VIBRANCE, |a| a.vibrance),
            (spec::SATURATION, |a| a.saturation),
            (spec::TEXTURE, |a| a.texture),
            (spec::CLARITY, |a| a.clarity),
            (spec::DEHAZE, |a| a.dehaze),
        ];
        for (spec, value) in sliders {
            self.number(
                part,
                path(prefix, &[spec.label]),
                value(before),
                value(after),
                Format::of(spec),
            );
        }
        // Named by their section, as "Luminance" and "Color" alone are not.
        let detail: [(&[&'static str], Slider); 3] = [
            (
                &["Noise reduction", "Luminance"],
                (spec::LUMINANCE_DENOISE, |a| a.luminance_denoise),
            ),
            (
                &["Noise reduction", "Color"],
                (spec::COLOR_DENOISE, |a| a.color_denoise),
            ),
            (&["Sharpness"], (spec::SHARPNESS, |a| a.sharpness)),
        ];
        for (name, (spec, value)) in detail {
            self.number(
                part,
                path(prefix, name),
                value(before),
                value(after),
                Format::of(spec),
            );
        }
        if before.tone_curve != after.tone_curve
            || before.tone_curve_red != after.tone_curve_red
            || before.tone_curve_green != after.tone_curve_green
            || before.tone_curve_blue != after.tone_curve_blue
            || before.tone_curve_response != after.tone_curve_response
        {
            self.push(part, path(prefix, &["Tone curve"]), Change::Changed);
        }
        self.grading(part, prefix, &before.color_grading, &after.color_grading);
        self.mixer(
            part,
            prefix,
            [
                &before.hsl_hue,
                &before.hsl_saturation,
                &before.hsl_luminance,
            ],
            [&after.hsl_hue, &after.hsl_saturation, &after.hsl_luminance],
        );
        self.monochrome_mix(part, prefix, &before.monochrome_mix, &after.monochrome_mix);
        if before.point_colors != after.point_colors {
            self.push(part, path(prefix, &["Point Color"]), Change::Changed);
        }
    }

    /// Effects added, removed or changed: each by its name and that of the
    /// control that changed.
    fn effects(
        &mut self,
        part: EditPart,
        prefix: &[Label],
        before: &[EffectComponent],
        after: &[EffectComponent],
    ) {
        if before.len() != after.len() {
            let first = before
                .iter()
                .zip(after)
                .position(|(before, after)| before != after)
                .unwrap_or(before.len().min(after.len()));
            let (effect, note) = if after.len() == before.len() + 1 {
                (after[first].effect, "Added")
            } else if before.len() == after.len() + 1 {
                (before[first].effect, "Removed")
            } else {
                self.part(part);
                return;
            };
            self.push(part, path(prefix, &[effect.label()]), Change::Note(note));
            return;
        }
        for (before, after) in before.iter().zip(after) {
            if before == after {
                continue;
            }
            let name = path(prefix, &[after.effect.label()]);
            if before.effect != after.effect {
                self.push(part, name, Change::Changed);
                continue;
            }
            let listed = self.list.len();
            self.switch(part, name.clone(), before.enabled, after.enabled);
            let controls = |component: &EffectComponent| {
                let mut settings = component.settings.clone();
                settings
                    .visit_mut(component.effect, ControlValues)
                    .unwrap_or_default()
            };
            for (before, after) in controls(before).into_iter().zip(controls(after)) {
                match (before, after) {
                    (
                        ControlValue::Number(before, spec, suffix),
                        ControlValue::Number(after, _, _),
                    ) => self.number(
                        part,
                        path(&name, &[spec.label]),
                        before,
                        after,
                        Format::of(spec).suffix(suffix),
                    ),
                    (ControlValue::Switch(before, label), ControlValue::Switch(after, _)) => {
                        self.switch(part, path(&name, &[label]), before, after);
                    }
                    (ControlValue::Color(before, label), ControlValue::Color(after, _))
                        if before != after =>
                    {
                        self.push(part, path(&name, &[label]), Change::Changed);
                    }
                    _ => {}
                }
            }
            if self.list.len() == listed {
                self.push(part, name, Change::Changed);
            }
        }
    }

    /// Retouch strokes added or removed, by their tool.
    fn strokes(&mut self, before: &[RemoveStroke], after: &[RemoveStroke]) {
        let part = EditPart::Retouch;
        let tool = |stroke: &RemoveStroke| match stroke.retouch.as_ref().map(|retouch| retouch.tool)
        {
            None => "Remove",
            Some(RetouchTool::Clone) => "Clone",
            Some(RetouchTool::Heal) => "Heal",
        };
        let first = before
            .iter()
            .zip(after)
            .position(|(before, after)| before != after)
            .unwrap_or(before.len().min(after.len()));
        if after.len() == before.len() + 1 {
            self.push(part, keys(&[tool(&after[first])]), Change::Note("Added"));
        } else if before.len() == after.len() + 1 {
            self.push(part, keys(&[tool(&before[first])]), Change::Note("Removed"));
        } else {
            self.part(part);
        }
    }
}

/// One stored value of an effect, with what its control is named.
enum ControlValue {
    /// A slider, angle or seed, with the unit its control adds.
    Number(f32, FloatParamSpec, &'static str),
    Switch(bool, &'static str),
    Color([f32; 3], &'static str),
}

/// Reads an effect's values in the order its card shows them.
struct ControlValues;

impl EffectSettingsVisitor for ControlValues {
    type Output = Vec<ControlValue>;

    fn visit<S: EffectSettings>(self, _effect: MaskEffect, settings: &mut S) -> Self::Output {
        let controls = settings.controls();
        let mut values = Vec::new();
        for control in controls.all() {
            match control {
                EffectControl::Slider(value, spec) | EffectControl::Seed(value, spec) => {
                    values.push(ControlValue::Number(**value, *spec, ""));
                }
                EffectControl::Angle(value, spec) => {
                    values.push(ControlValue::Number(**value, *spec, "°"));
                }
                EffectControl::Toggle(value, spec) => {
                    values.push(ControlValue::Switch(**value, spec.label));
                }
                EffectControl::Color(value, spec) => {
                    values.push(ControlValue::Color(**value, spec.label));
                }
                EffectControl::Position(value, specs) => {
                    for (value, spec) in value.iter().zip(specs) {
                        values.push(ControlValue::Number(*value, *spec, ""));
                    }
                }
            }
        }
        values
    }
}
