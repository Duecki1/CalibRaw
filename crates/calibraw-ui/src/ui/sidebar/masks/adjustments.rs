use super::*;
use crate::app::DevelopUiState;
use crate::ui::components::point_color::PointColorUiState;

/// Sidebar tab selections used by the local mask adjustment sections.
pub(super) struct LocalAdjustmentTabs<'a> {
    pub(super) tone_curve: &'a mut ToneCurveTab,
    /// The tone curve is drawn over the preview, for the layout shown.
    pub(super) curve_overlay: &'a mut bool,
    /// The session's copied tone curve, shared with the global curve.
    pub(super) copied_tone_curve: &'a mut Option<crate::pipeline::PointCurve>,
    pub(super) color_grade: &'a mut ColorGradeTab,
    pub(super) hsl_mixer_color: &'a mut HslMixerColor,
    pub(super) point_color: &'a mut PointColorUiState,
    pub(super) point_color_tab: &'a mut bool,
}

impl<'a> LocalAdjustmentTabs<'a> {
    /// The selections of the mask cards; `vertical` for the portrait layout.
    pub(super) fn for_masks(develop_ui: &'a mut DevelopUiState, vertical: bool) -> Self {
        let overlay = &mut develop_ui.tone_curve_overlay;
        Self {
            tone_curve: &mut develop_ui.tone_curve_tab,
            curve_overlay: if vertical {
                &mut overlay.vertical
            } else {
                &mut overlay.sidebar
            },
            copied_tone_curve: &mut develop_ui.copied_tone_curve,
            color_grade: &mut develop_ui.color_grade_tab,
            hsl_mixer_color: &mut develop_ui.hsl_mixer_color,
            point_color: &mut develop_ui.mask_point_color,
            point_color_tab: &mut develop_ui.mask_point_color_tab,
        }
    }
}

/// What colour a mask's photo has for its cards to change.
#[derive(Clone, Copy, Debug)]
pub(super) struct PhotoColors {
    /// It renders black and white
    /// ([`crate::pipeline::ExposureParams::renders_monochrome`], or its sensor
    /// has no colour filters), which leaves the colour controls nothing to
    /// change and the Color Mixer card the mix.
    pub(super) renders_monochrome: bool,
    /// Its sensor has no colour filters, so there is no colour noise either.
    pub(super) monochrome_sensor: bool,
}

/// The part of a mask the local adjustment cards edit: its adjustments and
/// the switches of their cards, and the effect components the Effects card
/// can add to; and what colour its photo has.
pub(super) struct LocalAdjustmentTarget<'a> {
    mask_index: usize,
    pub(super) adjustments: &'a mut crate::pipeline::LocalAdjustments,
    pub(super) cards_off: &'a mut crate::pipeline::AdjustmentGroupSet,
    pub(super) effect_components: &'a [crate::pipeline::EffectComponent],
    pub(super) colors: PhotoColors,
}

impl<'a> LocalAdjustmentTarget<'a> {
    pub(super) fn of(mask_index: usize, mask: &'a mut LocalMask, colors: PhotoColors) -> Self {
        Self {
            mask_index,
            adjustments: &mut mask.adjustments,
            cards_off: &mut mask.cards_off,
            effect_components: &mask.effect_components,
            colors,
        }
    }
}

/// What a local adjustment card asks of its handler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LocalAdjustmentResponse {
    /// An adjustment changed.
    pub(super) changed: bool,
    /// The card's switch flipped.
    pub(super) switched: bool,
    /// An effect to add to the mask's effect components.
    pub(super) added_effect: Option<MaskEffect>,
}

/// Applies a local adjustment card's response to its mask and returns whether
/// the mask changed. An added effect's card scrolls into view.
pub(super) fn apply_local_adjustment_response(
    ctx: &egui::Context,
    mask: &mut LocalMask,
    response: LocalAdjustmentResponse,
) -> bool {
    if response.changed {
        mask.adjustments_enabled = true;
    }
    if let Some(effect) = response.added_effect {
        mask.effect_components
            .push(crate::pipeline::EffectComponent::new(effect));
        mask_effects::reveal_effect_card(ctx, effect);
    }
    response.changed || response.switched || response.added_effect.is_some()
}

impl Sidebar {
    pub(super) fn show_local_adjustment_card(
        ui: &mut Ui,
        target: LocalAdjustmentTarget<'_>,
        section: MaskSection,
        title: &'static str,
        default_open: bool,
        foldable: bool,
        mut tabs: LocalAdjustmentTabs<'_>,
    ) -> LocalAdjustmentResponse {
        let group = match section {
            MaskSection::Light => AdjustmentGroup::Light,
            MaskSection::ToneCurve => AdjustmentGroup::ToneCurve,
            MaskSection::Color => AdjustmentGroup::Color,
            MaskSection::ColorGrading => AdjustmentGroup::ColorGrading,
            MaskSection::Detail => AdjustmentGroup::Detail,
            MaskSection::Effects => AdjustmentGroup::Effects,
            MaskSection::ColorMixer => AdjustmentGroup::ColorMixer,
            MaskSection::Properties => return LocalAdjustmentResponse::default(),
        };
        let LocalAdjustmentTarget {
            mask_index,
            adjustments,
            cards_off,
            effect_components,
            colors,
        } = target;
        let monochrome = colors.renders_monochrome;
        let mut response = LocalAdjustmentResponse::default();
        let reset = |adjustments: &mut crate::pipeline::LocalAdjustments| {
            if group == AdjustmentGroup::ColorMixer {
                adjustments.reset_color_mixer_card(monochrome);
            } else {
                adjustments.reset_group(group);
            }
        };
        // `LocalAdjustments` is `Copy`; one probe per card and frame.
        let mut probe = *adjustments;
        reset(&mut probe);
        let state = super::super::adjustment_cards::CardState::new(
            !cards_off.contains(group),
            probe != *adjustments,
        );
        // One Color Mixer card under either name, so it keeps its fold state.
        let name = if section == MaskSection::ColorMixer {
            Self::color_mixer_name(monochrome, false)
        } else {
            super::super::adjustment_cards::card_title_text(title)
        };
        // The Tone Curve card's menu copies and pastes the shown channel's
        // curve (`tone_curve_clipboard_items`). It works on a copy of the
        // copied curve, as the card's body borrows `tabs`.
        let curve_tab = *tabs.tone_curve;
        let shown_curve = *ToneCurveChannels::of_mask(adjustments).channel(curve_tab);
        let mut copied_curve = *tabs.copied_tone_curve;
        let mut paste_curve = false;
        let mut curve_menu = |ui: &mut Ui| {
            paste_curve |= tone_curve_clipboard_items(ui, shown_curve, &mut copied_curve);
        };
        let menu: Option<super::super::adjustment_cards::CardMenu<'_>> =
            (section == MaskSection::ToneCurve).then_some(&mut curve_menu);
        let action = Self::adjustment_card_with_menu(
            ui,
            title,
            name,
            default_open,
            foldable,
            state,
            menu,
            |ui| {
                ui.push_id(mask_index, |ui| {
                    if section == MaskSection::Effects {
                        response =
                            Self::show_local_mask_effects(ui, adjustments, effect_components);
                    } else {
                        response.changed = Self::show_local_mask_adjustment_section(
                            ui,
                            adjustments,
                            section,
                            colors,
                            &mut tabs,
                        );
                    }
                });
            },
        );
        *tabs.copied_tone_curve = copied_curve;
        if let Some(copied) = copied_curve.filter(|_| paste_curve) {
            response.changed |=
                paste_tone_curve(ToneCurveChannels::of_mask(adjustments), curve_tab, copied);
            adjustments.sanitize_tone_curves();
        }
        match action {
            super::super::adjustment_cards::CardAction::None => {}
            super::super::adjustment_cards::CardAction::Toggle => {
                cards_off.set(group, state.on);
                response.switched = true;
            }
            super::super::adjustment_cards::CardAction::Reset => {
                reset(adjustments);
                cards_off.set(group, false);
                response.changed = true;
            }
        }
        response
    }

    fn show_local_mask_adjustment_section(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        section: MaskSection,
        colors: PhotoColors,
        tabs: &mut LocalAdjustmentTabs<'_>,
    ) -> bool {
        let monochrome = colors.renders_monochrome;
        match section {
            // The Effects card also adds effects (`show_local_mask_effects`).
            MaskSection::Properties | MaskSection::Effects => false,
            MaskSection::Light => Self::show_local_mask_light(ui, adjustment),
            MaskSection::ToneCurve => Self::show_local_mask_tone_curve(
                ui,
                adjustment,
                tabs.tone_curve,
                tabs.curve_overlay,
            ),
            MaskSection::Color => Self::show_local_mask_color(ui, adjustment, monochrome),
            MaskSection::ColorGrading => {
                Self::show_local_mask_color_grading(ui, adjustment, tabs.color_grade)
            }
            MaskSection::Detail => {
                Self::show_local_mask_detail(ui, adjustment, colors.monochrome_sensor)
            }
            MaskSection::ColorMixer => color_mixer_body(
                ui,
                ColorMixerSettings::of_mask(adjustment),
                monochrome,
                tabs.hsl_mixer_color,
                tabs.point_color,
                tabs.point_color_tab,
            ),
        }
    }

    fn show_local_mask_light(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
    ) -> bool {
        use crate::pipeline::effect_params::adjustment as params;

        let mut changed = false;
        changed |= float_param_slider(ui, &mut adjustment.exposure, params::EXPOSURE);
        changed |= float_param_slider(ui, &mut adjustment.contrast, params::CONTRAST);
        changed |= float_param_slider(ui, &mut adjustment.highlights, params::HIGHLIGHTS);
        changed |= float_param_slider(ui, &mut adjustment.shadows, params::SHADOWS);
        changed |= float_param_slider(ui, &mut adjustment.whites, params::WHITES);
        changed |= float_param_slider(ui, &mut adjustment.blacks, params::BLACKS);
        changed
    }

    /// The Color card of a mask; a black-and-white photo (`monochrome`) has
    /// no colour for its Hue, Vibrance and Saturation to change.
    fn show_local_mask_color(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        monochrome: bool,
    ) -> bool {
        use crate::pipeline::effect_params::adjustment as params;

        let mut changed = false;
        changed |= gradient_float_param_slider(
            ui,
            &mut adjustment.temperature,
            params::TEMPERATURE,
            SliderGradient::Temperature,
        );
        changed |= gradient_float_param_slider(
            ui,
            &mut adjustment.tint,
            params::TINT,
            SliderGradient::Tint,
        );
        ui.add_enabled_ui(!monochrome, |ui| {
            changed |= hue_adjustment_slider(ui, &mut adjustment.hue);
            changed |= float_param_slider(ui, &mut adjustment.vibrance, params::VIBRANCE);
            changed |= float_param_slider(ui, &mut adjustment.saturation, params::SATURATION);
        });
        changed
    }

    /// The Detail card of a mask: noise reduction on top of the photo's, then
    /// sharpening. A monochrome sensor has no colour noise to reduce.
    fn show_local_mask_detail(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        monochrome_sensor: bool,
    ) -> bool {
        use crate::pipeline::effect_params::adjustment as params;

        let mut changed = false;
        moduwu_design::strong_with_help(
            ui,
            tr("Noise reduction"),
            tr("Reduces noise inside the mask, in addition to the noise reduction of the whole photo."),
        );
        changed |= float_param_slider(
            ui,
            &mut adjustment.luminance_denoise,
            params::LUMINANCE_DENOISE,
        );
        if !monochrome_sensor {
            changed |= float_param_slider(ui, &mut adjustment.color_denoise, params::COLOR_DENOISE);
        }
        moduwu_design::section_separator(ui);
        moduwu_design::strong_with_help(
            ui,
            tr("Sharpening"),
            tr("Positive values sharpen fine detail inside the mask. Negative values soften it."),
        );
        changed |= float_param_slider(ui, &mut adjustment.sharpness, params::SHARPNESS);
        changed
    }

    fn show_local_mask_effects(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        effect_components: &[crate::pipeline::EffectComponent],
    ) -> LocalAdjustmentResponse {
        use crate::pipeline::effect_params::adjustment as params;

        let mut changed = false;
        changed |= float_param_slider(ui, &mut adjustment.texture, params::TEXTURE);
        changed |= float_param_slider(ui, &mut adjustment.clarity, params::CLARITY);
        changed |= float_param_slider(ui, &mut adjustment.dehaze, params::DEHAZE);
        moduwu_design::section_separator(ui);
        let added_effect = mask_effects::add_effect_button(
            ui,
            effect_components,
            mask_effects::PhotoTiles::HIDDEN,
        )
        .and_then(mask_effects::EffectPick::effect);
        LocalAdjustmentResponse {
            changed,
            switched: false,
            added_effect,
        }
    }

    fn show_local_mask_color_grading(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        selected_grade_tab: &mut ColorGradeTab,
    ) -> bool {
        color_grading_editor(ui, &mut adjustment.color_grading, selected_grade_tab)
    }

    fn show_local_mask_tone_curve(
        ui: &mut Ui,
        adjustment: &mut crate::pipeline::LocalAdjustments,
        selected_tab: &mut ToneCurveTab,
        overlay: &mut bool,
    ) -> bool {
        let brightness_changed = float_param_slider(
            ui,
            &mut adjustment.brightness,
            crate::pipeline::effect_params::adjustment::BRIGHTNESS,
        );
        moduwu_design::section_separator(ui);
        let curve_changed = tone_curve_channel_editor(
            ui,
            ToneCurveChannels::of_mask(adjustment),
            selected_tab,
            32.0,
            CurveOverlay {
                enabled: overlay,
                region: Self::photo_overlay_region(ui.ctx()),
            },
        );
        if curve_changed {
            adjustment.sanitize_tone_curves();
        }
        brightness_changed || curve_changed
    }
}
