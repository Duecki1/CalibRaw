//! The Glow's card: its Style, then what most edits need: Amount, Range,
//! Spread (Size for Shape) and its colour, Warmth or a picked one; Warmth's
//! track runs yellow to red for Halation and cool to warm otherwise, as its
//! tint does (styled_glow.rs in calibraw-core); Star adds its Points, Motion,
//! Streak and Star their Direction, and Shape its Shape, a Star shape's Tips
//! or a Polygon's Corners, and Rotation. Two collapsed sections hold the rest:
//! Glow details has Core and, for the streaking styles and Shape, Softness;
//! Color separation has Dispersion (but for Motion) and Split, whose mode
//! and, for Shift, direction show once Split is above 0.

use super::{
    effect_details_with_help, float_param_slider, light_color, styled_effect_card, StyleChoice,
};
use crate::i18n::tr;
use crate::pipeline::{
    effect_params::styled_glow, GlowShape, GlowSplitMode, GlowStyle, MaskEffect, StarPoints,
    StyledGlowEffectSettings,
};
use crate::ui::components::adjustment_slider::{
    float_param_angle, gradient_float_param_slider, SliderGradient,
};
use eframe::egui::{Color32, Ui};

/// Halation's Warmth track: yellow, orange and red.
const HALATION_WARMTH: SliderGradient = SliderGradient::ChannelHue {
    left: Color32::from_rgb(255, 210, 40),
    center: Color32::from_rgb(255, 130, 30),
    right: Color32::from_rgb(220, 30, 15),
};

/// The width Points' and Split's segments take where the card is wide
/// enough.
const CHOICE_WIDTH: f32 = 160.0;

/// Its style is the Glow family's Bloom, Diffusion, Halation, Motion, Streak,
/// Star and Shape (`style`).
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut StyledGlowEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    style: Option<&mut StyleChoice>,
) -> bool {
    styled_effect_card(
        ui,
        MaskEffect::StyledGlow,
        settings,
        enabled,
        remove,
        style,
        |ui, settings| {
            let mut changed = float_param_slider(ui, &mut settings.amount, styled_glow::AMOUNT);
            changed |= float_param_slider(ui, &mut settings.range, styled_glow::RANGE);
            let shaped = settings.style.shaped();
            let spread = if shaped {
                styled_glow::SIZE
            } else {
                styled_glow::SPREAD
            };
            changed |= float_param_slider(ui, &mut settings.spread, spread);
            let warmth = match settings.style {
                GlowStyle::Halation => HALATION_WARMTH,
                GlowStyle::Bloom
                | GlowStyle::Diffusion
                | GlowStyle::Motion
                | GlowStyle::Streak
                | GlowStyle::Star
                | GlowStyle::Shape => SliderGradient::Temperature,
            };
            let warmth_swatch = settings.warmth_swatch();
            changed |= light_color(
                ui,
                "glow-color-picker",
                &mut settings.color_mode,
                &mut settings.color,
                styled_glow::COLOR,
                warmth_swatch,
                |ui| {
                    gradient_float_param_slider(
                        ui,
                        &mut settings.warmth,
                        styled_glow::WARMTH,
                        warmth,
                    )
                },
            );
            if settings.style == GlowStyle::Star {
                changed |= star_points(ui, &mut settings.points);
            }
            if settings.style.streaks() {
                changed |= float_param_angle(ui, &mut settings.direction, styled_glow::DIRECTION);
            }
            if shaped {
                changed |= glow_shape(ui, &mut settings.shape);
                if let Some(points) = settings.shape.points() {
                    changed |= float_param_slider(ui, &mut settings.shape_points, points);
                }
                changed |= float_param_angle(ui, &mut settings.direction, styled_glow::ROTATION);
            }
            changed |= glow_details(ui, settings);
            changed |= color_separation(ui, settings);
            changed
        },
    )
}

/// Star's Points: its rays, 4, 6 or 8.
fn star_points(ui: &mut Ui, points: &mut StarPoints) -> bool {
    let options = StarPoints::ALL.map(|option| (option, option.label()));
    moduwu_design::form_row(ui, tr("Points"), CHOICE_WIDTH, |ui, width| {
        moduwu_design::segmented_control(ui, points, &options, width).changed()
    })
    .inner
}

/// Shape's choice, with what the shapes are as its tooltip.
fn glow_shape(ui: &mut Ui, shape: &mut GlowShape) -> bool {
    let before = *shape;
    moduwu_design::form_combo_with_help(
        ui,
        tr("Shape"),
        "glow-shape",
        tr(shape.label()),
        240.0,
        tr(styled_glow::SHAPE_HELP),
        |ui| {
            for option in GlowShape::ALL {
                moduwu_design::combo_value(ui, shape, option, tr(option.label()));
            }
        },
    );
    *shape != before
}

/// Core, then Softness for the streaking styles and Shape.
fn glow_details(ui: &mut Ui, settings: &mut StyledGlowEffectSettings) -> bool {
    let softness = settings.style.streaks() || settings.style.shaped();
    let help = if settings.style.shaped() {
        styled_glow::SHAPE_DETAILS_HELP
    } else if softness {
        styled_glow::STREAK_DETAILS_HELP
    } else {
        styled_glow::GLOW_DETAILS_HELP
    };
    effect_details_with_help(ui, tr(styled_glow::GLOW_DETAILS), Some(tr(help)), |ui| {
        let mut changed = float_param_slider(ui, &mut settings.core, styled_glow::CORE);
        if softness {
            changed |= float_param_slider(ui, &mut settings.softness, styled_glow::SOFTNESS);
        }
        changed
    })
}

/// Dispersion, then Split with, once it is above 0, its mode and, for Shift,
/// its direction.
fn color_separation(ui: &mut Ui, settings: &mut StyledGlowEffectSettings) -> bool {
    let disperses = settings.style.disperses();
    let help = if disperses {
        styled_glow::COLOR_SEPARATION_HELP
    } else {
        styled_glow::SPLIT_HELP
    };
    effect_details_with_help(
        ui,
        tr(styled_glow::COLOR_SEPARATION),
        Some(tr(help)),
        |ui| {
            let mut changed = false;
            if disperses {
                changed |=
                    float_param_slider(ui, &mut settings.dispersion, styled_glow::DISPERSION);
            }
            changed |= float_param_slider(ui, &mut settings.split, styled_glow::SPLIT);
            if settings.split > 0.0 {
                let options = GlowSplitMode::ALL.map(|mode| (mode, tr(mode.label())));
                changed |=
                    moduwu_design::form_row(ui, tr("Split mode"), CHOICE_WIDTH, |ui, width| {
                        moduwu_design::segmented_control(
                            ui,
                            &mut settings.split_mode,
                            &options,
                            width,
                        )
                        .changed()
                    })
                    .inner;
                if settings.split_mode == GlowSplitMode::Shift {
                    changed |= float_param_angle(
                        ui,
                        &mut settings.split_direction,
                        styled_glow::SPLIT_DIRECTION,
                    );
                }
            }
            changed
        },
    )
}
