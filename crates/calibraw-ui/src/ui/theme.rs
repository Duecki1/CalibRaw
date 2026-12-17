use crate::appearance::{UiDensity, UiDesign};
use crate::pipeline::MaskCombineMode;
use crate::platform::{self, PlatformCaps, SystemFont};
use crate::ui::layout::Shell;
use eframe::egui::{self, Color32};
use std::borrow::Cow;
use std::sync::Arc;

/// The Dark grey preview background: a little lighter than the window
/// colour of the dark themes, so the inset canvas reads as a surface.
pub(crate) const CANVAS_BACKDROP: Color32 = Color32::from_rgb(22, 23, 26);
pub(crate) const MASK_ADD: Color32 = Color32::from_rgb(78, 163, 255);
pub(crate) const MASK_SUBTRACT: Color32 = Color32::from_rgb(255, 105, 105);
pub(crate) const DROP_TARGET: Color32 = Color32::from_rgb(225, 62, 62);
/// A person's canvas highlight when a click adds them to a people mask.
pub(crate) const PERSON_ADD: Color32 = Color32::from_rgb(92, 210, 116);
/// A person's canvas highlight when a click removes them from a people mask.
pub(crate) const PERSON_REMOVE: Color32 = MASK_SUBTRACT;
/// Lens Blur's depth overlay and focus range track: surfaces nearer than the
/// focus range, inside it and farther.
pub(crate) const FOCUS_NEAR: Color32 = Color32::from_rgb(255, 150, 60);
pub(crate) const FOCUS_IN: Color32 = Color32::from_rgb(92, 210, 116);
pub(crate) const FOCUS_FAR: Color32 = Color32::from_rgb(88, 150, 245);
pub(crate) fn inpaint_stroke_highlight() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 96, 78, 62)
}

pub(crate) fn inpaint_stroke_active() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 120, 84, 84)
}
/// A sub-mask's combine mode on the mask strip: green adds, red subtracts
/// and blue intersects. Light themes get darker shades for contrast on a
/// light panel.
pub(crate) fn mask_combine_color(combine: MaskCombineMode, dark_mode: bool) -> Color32 {
    match (combine, dark_mode) {
        (MaskCombineMode::Add, true) => Color32::from_rgb(92, 205, 116),
        (MaskCombineMode::Subtract, true) => Color32::from_rgb(244, 96, 96),
        (MaskCombineMode::Intersect, true) => Color32::from_rgb(92, 156, 250),
        (MaskCombineMode::Add, false) => Color32::from_rgb(36, 140, 66),
        (MaskCombineMode::Subtract, false) => Color32::from_rgb(204, 54, 54),
        (MaskCombineMode::Intersect, false) => Color32::from_rgb(44, 104, 214),
    }
}
pub(crate) const CHANNEL_RED: Color32 = Color32::from_rgb(238, 84, 84);
pub(crate) const CHANNEL_GREEN: Color32 = Color32::from_rgb(92, 210, 116);
pub(crate) const CHANNEL_BLUE: Color32 = Color32::from_rgb(88, 150, 245);

pub(crate) const MASK_COMPONENT_COLORS: [Color32; 8] = [
    MASK_ADD,
    Color32::from_rgb(255, 116, 102),
    Color32::from_rgb(83, 211, 146),
    Color32::from_rgb(242, 192, 75),
    Color32::from_rgb(183, 124, 255),
    Color32::from_rgb(63, 207, 220),
    Color32::from_rgb(255, 133, 196),
    Color32::from_rgb(180, 205, 88),
];

/// Channel names are translated where shown (`tr`).
pub(crate) const HSL_CHANNELS: [(&str, Color32); 8] = [
    ("Red", Color32::from_rgb(232, 76, 82)),
    ("Orange", Color32::from_rgb(238, 137, 48)),
    ("Yellow", Color32::from_rgb(224, 193, 57)),
    ("Green", Color32::from_rgb(75, 184, 101)),
    ("Aqua", Color32::from_rgb(52, 184, 184)),
    ("Blue", Color32::from_rgb(73, 130, 232)),
    ("Purple", Color32::from_rgb(153, 94, 218)),
    ("Magenta", Color32::from_rgb(219, 79, 163)),
];

pub(crate) const TEMPERATURE_COOL: Color32 = Color32::from_rgb(72, 128, 235);
pub(crate) const TEMPERATURE_NEUTRAL: Color32 = Color32::from_gray(208);
pub(crate) const TEMPERATURE_WARM: Color32 = Color32::from_rgb(244, 157, 62);
pub(crate) const TINT_GREEN: Color32 = Color32::from_rgb(76, 181, 112);
pub(crate) const TINT_NEUTRAL: Color32 = Color32::from_gray(202);
pub(crate) const TINT_MAGENTA: Color32 = Color32::from_rgb(222, 84, 174);
pub(crate) const LUMINANCE_BLACK: Color32 = Color32::from_rgb(10, 10, 10);
pub(crate) const LUMINANCE_WHITE: Color32 = Color32::from_rgb(246, 246, 246);

pub(crate) fn adaptive_backdrop_from_rgba(rgba: &[u8]) -> Color32 {
    let pixel_count = rgba.len() / 4;
    if pixel_count == 0 {
        return CANVAS_BACKDROP;
    }

    let sample_stride = (pixel_count / 4096).max(1);
    let mut sums = [0_u64; 3];
    let mut weight = 0_u64;
    for pixel in rgba.chunks_exact(4).step_by(sample_stride) {
        let alpha = u64::from(pixel[3]);
        if alpha == 0 {
            continue;
        }
        for channel in 0..3 {
            sums[channel] += u64::from(pixel[channel]) * alpha;
        }
        weight += alpha;
    }
    if weight == 0 {
        return CANVAS_BACKDROP;
    }

    let average = sums.map(|sum| sum as f32 / weight as f32);
    let luma = average[0] * 0.2126 + average[1] * 0.7152 + average[2] * 0.0722;
    let offsets = average.map(|channel| channel - luma);
    let largest_offset = offsets
        .iter()
        .map(|offset| offset.abs())
        .fold(0.0_f32, f32::max);
    let chroma_scale = if largest_offset > 0.0 {
        (14.0 / largest_offset).min(0.18)
    } else {
        0.0
    };
    let muted = offsets.map(|offset| (32.0 + offset * chroma_scale).clamp(18.0, 50.0) as u8);
    Color32::from_rgb(muted[0], muted[1], muted[2])
}

pub(crate) fn text_on_backdrop(color: Color32) -> Color32 {
    let luminance = f32::from(color.r()) * 0.2126
        + f32::from(color.g()) * 0.7152
        + f32::from(color.b()) * 0.0722;
    if luminance >= 145.0 {
        Color32::from_rgb(24, 25, 28)
    } else {
        Color32::from_rgb(242, 243, 246)
    }
}

const FILLED_ICON_FONT: &str = "phosphor-fill";

pub(crate) fn filled_icon_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name(FILLED_ICON_FONT.into()))
}

pub(crate) fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Bold);
    egui_phosphor::add_font_bytes_as_family(
        &mut fonts,
        FILLED_ICON_FONT,
        egui_phosphor::Variant::Fill.font_bytes(),
    );
    if let Some(font) = platform::chinese_font(crate::i18n::active_uses_traditional_chinese()) {
        add_fallback_font(&mut fonts, font, "system-chinese");
    }
    if let Some(font) = platform::hindi_font() {
        add_fallback_font(&mut fonts, font, "system-hindi");
    }
    ctx.set_fonts(fonts);
    ctx.options_mut(|options| {
        // Ctrl/Cmd +/- zoom the photo preview (`Preview::zoom_with_keyboard`),
        // not the interface.
        options.zoom_with_keyboard = false;
        // The window decorations keep following the system theme, not the
        // app's (egui 0.36 syncs them by default).
        options.sync_window_theme = false;
    });
    // A placeholder until the app applies its saved design for its platform.
    apply(
        ctx,
        UiDesign::default(),
        UiDensity::default(),
        PlatformCaps::CURRENT,
        Shell::current(PlatformCaps::CURRENT, ctx),
    );
}

/// Adds `font` after every other font of both families, so it only draws
/// characters they lack (Chinese names and Hindi interface text).
fn add_fallback_font(fonts: &mut egui::FontDefinitions, font: SystemFont, name: &str) {
    fonts.font_data.insert(
        name.to_owned(),
        Arc::new(egui::FontData {
            font: Cow::Borrowed(font.bytes),
            index: font.index,
            tweak: egui::FontTweak::default(),
        }),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push(name.to_owned());
    }
}

/// Installs `design`'s colours with `density`'s metrics for a device with
/// `caps` in `shell`. Views read the touch layout and control sizes from
/// these metrics (`moduwu_design::Metrics::of`), so they follow the app's
/// platform rather than the build target.
pub(crate) fn apply(
    ctx: &egui::Context,
    design: UiDesign,
    density: UiDensity,
    caps: PlatformCaps,
    shell: Shell,
) {
    design
        .design()
        .theme()
        .apply_with_metrics(ctx, density.metrics(caps, shell));
}

/// Turns the interface's animations off while `reduced`: egui, Moduwu and
/// [`crate::ui::guide::motion`] all read the style's animation time. Follows
/// [`apply`], which sets that time for a moving interface.
pub(crate) fn apply_motion(ctx: &egui::Context, reduced: bool) {
    ctx.all_styles_mut(|style| {
        if reduced {
            style.animation_time = 0.0;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        } else {
            style.scroll_animation = egui::style::ScrollAnimation::default();
        }
    });
}

/// Scales the interface by `scale` on top of the system's display scale.
/// egui multiplies its native pixels per point by the zoom factor, so text
/// and icons stay sharp; the change takes effect, and repaints, on the next
/// frame. Keyboard zoom stays off ([`install`]): Ctrl/Cmd +/- zoom the photo.
pub(crate) fn apply_scale(ctx: &egui::Context, scale: crate::appearance::UiScale) {
    ctx.set_zoom_factor(scale.zoom_factor());
}

impl crate::performance_settings::MaskOverlayTint {
    pub(crate) fn color(self) -> Option<egui::Color32> {
        use egui::Color32;

        Some(match self {
            Self::Auto => return None,
            Self::Red => Color32::from_rgb(248, 65, 73),
            Self::Green => Color32::from_rgb(66, 228, 112),
            Self::Blue => Color32::from_rgb(62, 142, 255),
            Self::Yellow => Color32::from_rgb(255, 225, 54),
            Self::White => Color32::WHITE,
        })
    }
}
