use super::*;
use crate::app::LensMode;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{
    effect_params, CardSwitch, PointCurve, SharpenMethod, Treatment, MAX_CAPTURE_RADIUS,
    MIN_CAPTURE_RADIUS,
};

const LENS_CARD_TITLE: &str = "Lens Corrections";
const COLOR_MIXER_CARD_TITLE: &str = "Color Mixer";

/// What the Color card changed or asked for.
pub(super) struct ColorCardChanges {
    pub(super) exposure: bool,
    /// Show the black-and-white mix: the Color Mixer card of a photo that
    /// renders black and white ([`ExposureParams::renders_monochrome`]).
    pub(super) show_mix: bool,
    /// Run Auto white balance on the open RAW photo.
    pub(super) auto_wb: bool,
    /// Clear the spatial mixed-light white-balance map (e.g. "As shot", a
    /// white-balance preset, or resetting the Color card).
    pub(super) clear_local_white_balance: bool,
}

/// What the Lens Corrections card changed.
#[derive(Default)]
pub(super) struct OpticsChanges {
    /// The lens correction, which corrects the photo again.
    pub(super) lens: bool,
    /// Its develop settings ([`ExposureParams::copy_lens_correction_from`]).
    pub(super) exposure: bool,
}

/// Chooses between the photo's built-in correction, offered only when it has
/// one, a Lensfun profile and hand-set corrections.
fn lens_mode_selector(ui: &mut Ui, mode: &mut LensMode, built_in: bool) {
    let modes = [
        (LensMode::BuiltIn, tr("Built-in")),
        (LensMode::Profile, tr("Profile")),
        (LensMode::Manual, tr("Manual")),
    ];
    let offered = if built_in { &modes[..] } else { &modes[1..] };
    moduwu_design::segmented_control(ui, mode, offered, ui.available_width().max(1.0));
}

impl Sidebar {
    pub(super) fn show_optics(ui: &mut Ui, app: &mut CalibRawApp, foldable: bool) -> OpticsChanges {
        let mut changes = OpticsChanges::default();
        let mut open_adjust_dialog = false;
        let capture = app.develop.original_raw.as_ref().map(|raw| {
            let lens = match (raw.lens_make.trim(), raw.lens_model.trim()) {
                ("", "") => tr("Not reported").to_owned(),
                ("", model) => model.to_owned(),
                (maker, "") => maker.to_owned(),
                (maker, model) => format!("{maker} {model}"),
            };
            let focal = (raw.focal_length > 0.0).then(|| format!("{:.1} mm", raw.focal_length));
            let aperture = (raw.aperture > 0.0).then(|| format!("f/{:.1}", raw.aperture));
            (lens, focal, aperture)
        });
        let monochrome_sensor = app
            .develop
            .original_raw
            .as_deref()
            .is_some_and(LoadedRaw::is_monochrome_sensor);
        if std::mem::take(&mut app.develop_ui.reveal_lens_card) {
            adjustment_cards::reveal_adjustment_card(ui.ctx(), LENS_CARD_TITLE);
        }

        // The card's switch is the lens correction's own: off, neither the
        // profile or manual correction nor chromatic aberration removal applies.
        let on = app.develop.lens_correction.enabled;
        let edited = app
            .develop
            .lens_correction
            .differs_from_automatic(app.preferences.automatic_lens_correction)
            || app.develop.exposure.chromatic_aberration
                != ExposureParams::default().chromatic_aberration;
        let state = adjustment_cards::CardState::new(on, edited);
        let action = Self::adjustment_card(ui, LENS_CARD_TITLE, false, foldable, state, |ui| {
            let lens_correction_busy = app.lens_correction_busy();
            let state = &mut app.develop.lens_correction;
            let mut mode = state.mode();
            ui.add_enabled_ui(!lens_correction_busy, |ui| {
                lens_mode_selector(ui, &mut mode, state.built_in_available)
            });
            if mode != state.mode() {
                state.set_mode(mode);
                changes.lens = true;
            }

            ui.add_space(moduwu_design::SPACE_XXS);
            // Grid cells do not wrap text, so the camera and lens names
            // wrap explicitly instead of running past the sidebar.
            egui::Grid::new("lens-correction-capture-metadata")
                .num_columns(2)
                .spacing(egui::vec2(10.0, 3.0))
                .show(ui, |ui| {
                    ui.label(tr("Camera"));
                    ui.add(
                        egui::Label::new(if state.catalog.camera_label.is_empty() {
                            tr("Not matched")
                        } else {
                            state.catalog.camera_label.as_str()
                        })
                        .wrap(),
                    );
                    ui.end_row();
                    if let Some((lens, focal, aperture)) = &capture {
                        ui.label(tr("RAW lens"));
                        ui.add(egui::Label::new(lens).wrap());
                        ui.end_row();
                        if let Some(focal) = focal {
                            ui.label(tr("Focal length"));
                            ui.label(focal);
                            ui.end_row();
                        }
                        if let Some(aperture) = aperture {
                            ui.label(tr("Aperture"));
                            ui.label(aperture);
                            ui.end_row();
                        }
                    }
                });

            ui.add_space(moduwu_design::SPACE_XS);
            if mode == LensMode::BuiltIn {
                // The DNG's own correction has nothing to choose.
            } else if mode == LensMode::Manual {
                open_adjust_dialog = ui
                    .add_enabled_ui(!lens_correction_busy, |ui| {
                        moduwu_design::full_width_button(ui, tr("Adjust"))
                    })
                    .inner
                    .clicked();
            } else {
                let makers = state.makers();
                let previous_maker = state.shown_maker().to_owned();
                let mut maker = previous_maker.clone();
                let selected_maker_text = if maker.is_empty() {
                    if state.selected_model.is_empty() {
                        tr("Select a brand").to_owned()
                    } else {
                        tr("Unknown").to_owned()
                    }
                } else {
                    maker.clone()
                };
                ui.add_enabled_ui(
                    state.catalog.available && !makers.is_empty() && !lens_correction_busy,
                    |ui| {
                        moduwu_design::form_combo(
                            ui,
                            tr("Brand"),
                            "lens-correction-brand",
                            selected_maker_text,
                            240.0,
                            |ui| {
                                for listed in &makers {
                                    moduwu_design::combo_value(
                                        ui,
                                        &mut maker,
                                        listed.clone(),
                                        if listed.is_empty() {
                                            tr("Unknown")
                                        } else {
                                            listed
                                        },
                                    );
                                }
                            },
                        );
                    },
                );
                let mut selection_changed = maker != previous_maker && state.choose_maker(maker);

                let models = state.models_for_maker(state.shown_maker());
                let previous_model = state.shown_model().to_owned();
                let mut model = previous_model.clone();
                let selected_model_text = if model.is_empty() {
                    tr("Select a lens").to_owned()
                } else {
                    model.clone()
                };
                ui.add_enabled_ui(
                    state.catalog.available && !models.is_empty() && !lens_correction_busy,
                    |ui| {
                        moduwu_design::form_combo(
                            ui,
                            tr("Lens"),
                            "lens-correction-model",
                            selected_model_text,
                            240.0,
                            |ui| {
                                for listed in &models {
                                    moduwu_design::combo_value(
                                        ui,
                                        &mut model,
                                        listed.clone(),
                                        listed,
                                    );
                                }
                            },
                        );
                    },
                );
                if model != previous_model {
                    state.choose_model(model);
                    selection_changed = true;
                }

                ui.add_space(moduwu_design::SPACE_XS);
                let previous_corrections = state.corrections;
                ui.add_enabled_ui(state.catalog.available && !lens_correction_busy, |ui| {
                    moduwu_design::toggle_with_help(
                        ui,
                        &mut state.corrections.geometry,
                        tr("Geometry"),
                        tr("Correct lens distortion and colour fringing (lateral chromatic aberration)."),
                    );
                    moduwu_design::toggle_with_help(
                        ui,
                        &mut state.corrections.vignetting,
                        tr("Vignetting"),
                        tr("Brighten the corners the lens darkens."),
                    );
                });
                // At least one correction must stay selected.
                if !state.corrections.geometry && !state.corrections.vignetting {
                    state.corrections = previous_corrections;
                }
                selection_changed |= state.corrections != previous_corrections;
                if selection_changed {
                    state.applied = false;
                    if let Some(selection) = state.selected_lens() {
                        state.catalog.status = if state.enabled {
                            tr_fmt("Applying {label}…", &[("label", &selection.label())])
                        } else {
                            tr_fmt(
                                "Selected {label}. Enable correction to apply it.",
                                &[("label", &selection.label())],
                            )
                        };
                    }
                    if state.enabled {
                        changes.lens = true;
                    }
                }
            }

            // A monochrome sensor records no colours to fringe.
            if !monochrome_sensor {
                moduwu_design::section_separator(ui);
                moduwu_design::strong_with_help(
                    ui,
                    tr("Chromatic aberration"),
                    tr("Removes colour fringes along high-contrast edges: moves red and blue back onto green, then desaturates the purple, blue and green fringes that remain."),
                );
                changes.exposure |= AdjustmentSlider::new(
                    tr("Amount"),
                    &mut app.develop.exposure.chromatic_aberration,
                    0.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .show(ui);
            }
        });
        match action {
            adjustment_cards::CardAction::None => {}
            // The photo is corrected again, which a running correction would race.
            adjustment_cards::CardAction::Toggle if app.lens_correction_busy() => {}
            adjustment_cards::CardAction::Toggle => {
                app.develop.lens_correction.enabled = !on;
                changes.lens = true;
                // Chromatic aberration removal follows the switch.
                changes.exposure = true;
            }
            adjustment_cards::CardAction::Reset => {
                let automatic = app.preferences.automatic_lens_correction;
                let state = &mut app.develop.lens_correction;
                *state = crate::app::LensCorrectionState::automatic(
                    state.catalog.clone(),
                    automatic,
                    state.built_in_available,
                );
                changes.lens = true;
                app.develop
                    .exposure
                    .copy_lens_correction_from(&ExposureParams::default());
                changes.exposure = true;
            }
        }
        if open_adjust_dialog {
            app.open_manual_lens_dialog();
        }
        changes
    }

    pub(super) fn show_basic(ui: &mut Ui, exposure: &mut ExposureParams, foldable: bool) -> bool {
        let mut changed = false;
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::Light);
        let action =
            Self::adjustment_card(ui, "Light", true, foldable, card.state(exposure), |ui| {
                changed |=
                    AdjustmentSlider::new(tr("Exposure"), &mut exposure.exposure, -5.0..=5.0)
                        .decimals(2)
                        .step(0.05)
                        .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Contrast"), &mut exposure.contrast, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |= AdjustmentSlider::new(
                    tr("Highlights"),
                    &mut exposure.highlights,
                    -100.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Shadows"), &mut exposure.shadows, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Whites"), &mut exposure.whites, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Blacks"), &mut exposure.blacks, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
            });
        changed |= card.apply(action, exposure);
        changed
    }

    /// `copied`: the session's copied curve, which the card's ⋯ menu takes
    /// from the shown channel and pastes on it
    /// ([`tone_curve_clipboard_items`]).
    pub(super) fn show_tone_curve(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        selected_tab: &mut ToneCurveTab,
        overlay: &mut bool,
        copied: &mut Option<PointCurve>,
        foldable: bool,
    ) -> bool {
        let mut changed = false;
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::ToneCurve);
        let tab = *selected_tab;
        let shown = *ToneCurveChannels::of_photo(exposure).channel(tab);
        let mut paste = false;
        let action = Self::adjustment_card_with_menu(
            ui,
            "Tone Curve",
            adjustment_cards::card_title_text("Tone Curve"),
            false,
            foldable,
            card.state(exposure),
            Some(&mut |ui| paste |= tone_curve_clipboard_items(ui, shown, copied)),
            |ui| {
                changed |= AdjustmentSlider::new(
                    tr("Brightness"),
                    &mut exposure.brightness,
                    -100.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .show(ui);
                moduwu_design::section_separator(ui);
                changed |= tone_curve_channel_editor(
                    ui,
                    ToneCurveChannels::of_photo(exposure),
                    selected_tab,
                    4.0,
                    CurveOverlay {
                        enabled: overlay,
                        region: Self::photo_overlay_region(ui.ctx()),
                    },
                );
                changed |=
                    parametric_curve::parametric_curve_sliders(ui, &mut exposure.parametric_curve);
            },
        );
        if let Some(copied) = copied.filter(|_| paste) {
            changed |= paste_tone_curve(ToneCurveChannels::of_photo(exposure), tab, copied);
        }
        changed |= card.apply(action, exposure);
        changed
    }

    /// `loading`: a photo is opening, whose white balance rows keep the
    /// place of the last photo's (`photo_rows`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_color(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        raw: Option<&LoadedRaw>,
        loading: bool,
        white_balance_picker_active: &mut bool,
        auto_wb_available: bool,
        local_white_balance_active: bool,
        foldable: bool,
    ) -> ColorCardChanges {
        let mut changed = false;
        let mut show_mix = false;
        let mut auto_wb = false;
        let mut clear_local_white_balance = false;
        // A monochrome sensor's photo is black and white whatever the
        // treatment, has no white balance and no colours to mix; its edit
        // keeps the stored treatment.
        let monochrome_sensor = raw.is_some_and(LoadedRaw::is_monochrome_sensor);
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::Color);
        let mut card_state = card.state(exposure);
        if local_white_balance_active {
            card_state.edited = Some(true);
        }
        let action = Self::adjustment_card(ui, "Color", false, foldable, card_state, |ui| {
            if !monochrome_sensor {
                let mut treatment = exposure.treatment;
                if moduwu_design::segmented_control(
                    ui,
                    &mut treatment,
                    &[
                        (Treatment::Color, tr("Color")),
                        (Treatment::Monochrome, tr("B&W")),
                    ],
                    ui.available_width(),
                )
                .changed()
                {
                    exposure.treatment = treatment;
                    changed = true;
                }
                ui.add_space(moduwu_design::SPACE_XS);
            }
            if exposure.renders_monochrome() && !monochrome_sensor {
                // The mix is in another card, which this leads to.
                show_mix = moduwu_design::labelled_icon_button(
                    ui,
                    moduwu_design::ButtonKind::Secondary,
                    Some(moduwu_design::Icon::Swatches),
                    tr("B&W Mix"),
                    Some(ui.available_width()),
                )
                .clicked();
                ui.add_space(moduwu_design::SPACE_XS);
            }
            super::photo_rows::photo_rows(ui, "white-balance", loading, |ui| {
                if let Some((raw, (shown_kelvin, shown_tint))) = raw.and_then(|raw| {
                    raw.shown_white_balance(exposure.white_balance)
                        .map(|shown| (raw, shown))
                }) {
                    let presets = raw.camera_white_balance_presets();
                    let current = raw.white_balance_offsets(exposure.white_balance);
                    let matches_current = |candidate: (f32, f32)| {
                        (candidate.0 - current.0).abs() < 0.01
                            && (candidate.1 - current.1).abs() < 0.01
                    };
                    let selection = if *white_balance_picker_active {
                        tr("From image area").to_owned()
                    } else if local_white_balance_active {
                        tr("Auto (mixed lighting)").to_owned()
                    } else if current.0.abs() < 1e-5 && current.1.abs() < 1e-5 {
                        tr("As shot").to_owned()
                    } else if raw
                        .reference_white_balance_offsets()
                        .is_some_and(&matches_current)
                    {
                        tr("Camera reference (D65)").to_owned()
                    } else if let Some(preset) = presets.iter().find(|preset| {
                        raw.white_balance_offsets_from_coefficients(preset.coefficients)
                            .is_some_and(&matches_current)
                    }) {
                        preset.name.clone()
                    } else if let Some(temperature) = [2500.0, 3200.0, 4500.0, 6000.0, 8500.0]
                        .into_iter()
                        .find(|temperature| {
                            raw.white_balance_offsets_from_temperature_tint(*temperature, 0.0)
                                .is_some_and(&matches_current)
                        })
                    {
                        format!("{temperature:.0}K")
                    } else {
                        tr("User modified").to_owned()
                    };
                    let metrics = moduwu_design::Metrics::of(ui.ctx());
                    let picker_edge = if metrics.touch_layout {
                        48.0
                    } else {
                        metrics.toolbar_icon_edge
                    };
                    let wb_label = tr("White balance");
                    let show_auto = exposure.film.is_positive();
                    let font_id = egui::TextStyle::Body.resolve(ui.style());
                    let label_width = ui.fonts_mut(|fonts| {
                        fonts
                            .layout_no_wrap(
                                wb_label.to_owned(),
                                font_id.clone(),
                                ui.visuals().text_color(),
                            )
                            .size()
                            .x
                    });
                    let auto_label = tr("Neutralize");
                    let auto_width = if show_auto {
                        ui.fonts_mut(|fonts| {
                            fonts
                                .layout_no_wrap(
                                    auto_label.to_owned(),
                                    font_id,
                                    ui.visuals().text_color(),
                                )
                                .size()
                                .x
                        }) + ui.spacing().button_padding.x * 2.0
                            + ui.spacing().item_spacing.x
                    } else {
                        0.0
                    };
                    // Keep enough width for the preset label so the combo
                    // neither overlaps the row label nor collapses to "…"
                    // at large font sizes or in verbose locales.
                    let min_combo_width = 96.0;
                    let needed_single_row = label_width
                        + picker_edge
                        + auto_width
                        + min_combo_width
                        + ui.spacing().item_spacing.x * 3.0;
                    let single_row = ui.available_width() >= needed_single_row;
                    let show_wb_controls = |ui: &mut Ui| {
                        let picker = moduwu_design::ghost_icon_toggle_button(
                            ui,
                            egui_phosphor::bold::EYEDROPPER,
                            *white_balance_picker_active,
                            egui::Vec2::splat(picker_edge),
                            tr("Pick a neutral gray or white area in the image"),
                        );
                        if picker.clicked() {
                            *white_balance_picker_active = !*white_balance_picker_active;
                        }
                        if show_auto
                            && moduwu_design::secondary_button_enabled(
                                ui,
                                auto_wb_available,
                                auto_label,
                            )
                            .on_hover_text(tr(
                                "Neutralize: detect and correct color cast or mixed lighting",
                            ))
                            .clicked()
                        {
                            auto_wb = true;
                        }
                        let max_combo = if single_row {
                            160.0
                        } else {
                            ui.available_width()
                        };
                        let combo_width = ui.available_width().clamp(1.0, max_combo.max(1.0));
                        moduwu_design::combo_box(
                            "global-white-balance-preset",
                            selection,
                            combo_width,
                        )
                        .title(wb_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .add(moduwu_design::MenuItem::new(tr("As shot")))
                                .clicked()
                            {
                                ui.close();
                                exposure.white_balance = WhiteBalance::AsShot;
                                *white_balance_picker_active = false;
                                clear_local_white_balance = true;
                                changed = true;
                            }
                            if ui
                                .add(moduwu_design::MenuItem::new(tr("From image area")))
                                .clicked()
                            {
                                ui.close();
                                *white_balance_picker_active = true;
                            }
                            ui.label(
                                egui::RichText::new(tr("Reference"))
                                    .strong()
                                    .color(ui.visuals().weak_text_color()),
                            );
                            if ui
                                .add(moduwu_design::MenuItem::new(tr("Camera reference (D65)")))
                                .clicked()
                            {
                                ui.close();
                                if let Some(white_balance) = raw
                                    .reference_white_balance_offsets()
                                    .and_then(|offsets| raw.white_balance_from_offsets(offsets))
                                {
                                    exposure.white_balance = white_balance;
                                    *white_balance_picker_active = false;
                                    clear_local_white_balance = true;
                                    changed = true;
                                }
                            }
                            if !presets.is_empty() {
                                ui.separator();
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} {}",
                                        raw.camera_make, raw.camera_model
                                    ))
                                    .strong(),
                                );
                                for preset in &presets {
                                    if ui.add(moduwu_design::MenuItem::new(&preset.name)).clicked()
                                    {
                                        ui.close();
                                        if let Some(white_balance) = raw
                                            .white_balance_offsets_from_coefficients(
                                                preset.coefficients,
                                            )
                                            .and_then(|offsets| {
                                                raw.white_balance_from_offsets(offsets)
                                            })
                                        {
                                            exposure.white_balance = white_balance;
                                            *white_balance_picker_active = false;
                                            clear_local_white_balance = true;
                                            changed = true;
                                        }
                                    }
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new(tr("Fixed temperature"))
                                    .strong()
                                    .color(ui.visuals().weak_text_color()),
                            );
                            for temperature in [2500.0, 3200.0, 4500.0, 6000.0, 8500.0] {
                                if ui
                                    .add(moduwu_design::MenuItem::new(format!("{temperature:.0}K")))
                                    .clicked()
                                {
                                    ui.close();
                                    if let Some(white_balance) =
                                        raw.custom_white_balance(temperature, 0.0)
                                    {
                                        exposure.white_balance = white_balance;
                                        *white_balance_picker_active = false;
                                        clear_local_white_balance = true;
                                        changed = true;
                                    }
                                }
                            }
                        });
                    };
                    if single_row {
                        moduwu_design::property_row(ui, wb_label, show_wb_controls);
                    } else {
                        ui.label(wb_label);
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            show_wb_controls,
                        );
                    }

                    let (mut kelvin, mut tint) = (shown_kelvin, shown_tint);
                    let ranges = raw
                        .white_balance_ranges()
                        .expect("white-balance ranges were checked above");
                    let base_kelvin = raw.as_shot_temperature_kelvin().unwrap_or(kelvin);
                    let kelvin_changed = ui
                        .push_id(base_kelvin.to_bits(), |ui| {
                            AdjustmentSlider::new(
                                tr("Temperature"),
                                &mut kelvin,
                                ranges.temperature.clone(),
                            )
                            .id_salt("Temperature (K)")
                            .suffix(" K")
                            .decimals(0)
                            .step(10.0)
                            .scale(moduwu_design::SliderScale::Reciprocal)
                            .gradient(SliderGradient::Temperature)
                            .reset_to(base_kelvin)
                            .show(ui)
                        })
                        .inner;
                    let base_tint = raw.as_shot_white_balance().map_or(tint, |value| value.1);
                    let tint_range = ranges.tint;
                    let tint_neutral_fraction = ((0.0 - tint_range.start())
                        / (tint_range.end() - tint_range.start()).max(f32::EPSILON))
                    .clamp(0.0, 1.0);
                    let tint_changed = ui
                        .push_id(base_tint.to_bits(), |ui| {
                            AdjustmentSlider::new(tr("Tint"), &mut tint, tint_range)
                                .decimals(0)
                                .step(1.0)
                                .gradient(SliderGradient::CameraTint {
                                    neutral_fraction: tint_neutral_fraction,
                                })
                                .reset_to(base_tint)
                                .show(ui)
                        })
                        .inner;
                    if kelvin_changed || tint_changed {
                        // Both sliders back at the as-shot values, as their reset
                        // leaves them, is as shot again.
                        let as_shot = raw
                            .white_balance_offsets_from_temperature_tint(kelvin, tint)
                            .is_some_and(|(temperature, tint)| {
                                temperature.abs() < 1e-5 && tint.abs() < 1e-5
                            });
                        let white_balance = if as_shot {
                            Some(WhiteBalance::AsShot)
                        } else {
                            raw.custom_white_balance(kelvin, tint)
                        };
                        if let Some(white_balance) = white_balance {
                            exposure.white_balance = white_balance;
                            *white_balance_picker_active = false;
                            changed = true;
                        }
                    }
                } else {
                    *white_balance_picker_active = false;
                    if monochrome_sensor {
                        // No white balance to show.
                    } else if raw.is_some_and(LoadedRaw::is_display_referred_raster) {
                        changed |= gradient_float_param_slider(
                            ui,
                            &mut exposure.raster_temperature,
                            effect_params::adjustment::TEMPERATURE,
                            SliderGradient::Temperature,
                        );
                    } else {
                        ui.label(tr("White balance"));
                        ui.label(
                            egui::RichText::new(tr(
                                "Unavailable: this image has no usable white-balance metadata",
                            ))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                        );
                    }
                }
            });
            // The treatment and white balance show at the Portrait sheet's
            // automatic height.
            crate::ui::sheet_reveal::reveal_to(ui, ui.min_rect().bottom());
            // A black-and-white photo keeps these for a return to colour
            // but has no colour for them to change (`Treatment::Monochrome`).
            ui.add_enabled_ui(!exposure.renders_monochrome() && !monochrome_sensor, |ui| {
                changed |= hue_adjustment_slider(ui, &mut exposure.hue);
                changed |=
                    AdjustmentSlider::new(tr("Vibrance"), &mut exposure.vibrance, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |= AdjustmentSlider::new(
                    tr("Saturation"),
                    &mut exposure.saturation,
                    -100.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .show(ui);
            });
        });
        changed |= card.apply(action, exposure);
        if matches!(action, adjustment_cards::CardAction::Reset) && local_white_balance_active {
            clear_local_white_balance = true;
            changed = true;
        }
        if !exposure.card_on(CardSwitch::Color)
            || !matches!(action, adjustment_cards::CardAction::None)
        {
            *white_balance_picker_active = false;
        }
        ColorCardChanges {
            exposure: changed,
            show_mix,
            auto_wb,
            clear_local_white_balance,
        }
    }

    pub(super) fn show_color_grading(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        selected_tab: &mut ColorGradeTab,
        foldable: bool,
    ) -> bool {
        let mut changed = false;
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::ColorGrading);
        let action = Self::adjustment_card(
            ui,
            "Color Grading",
            false,
            foldable,
            card.state(exposure),
            |ui| {
                changed |= color_grading_editor(ui, &mut exposure.color_grading, selected_tab);
            },
        );
        changed |= card.apply(action, exposure);
        changed
    }

    /// Capture sharpening by deconvolution. Radius 0 is the photo's own, as
    /// the noise reduction starts at the photo's: the slider shows
    /// `capture_radius`, moving it sets a radius of the edit's own, and its
    /// reset returns to the photo's.
    fn show_capture_deconvolution(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        defaults: &ExposureParams,
        capture_radius: f32,
    ) -> bool {
        moduwu_design::strong_with_help(
            ui,
            tr("Capture sharpening"),
            tr("Deconvolution restores the detail the lens and sensor blurred. Amount sets how far it goes, Radius the blur it undoes (measured from the photo until you change it), Detail how faint a contrast it sharpens, and Masking how strictly it keeps to edges."),
        );
        let mut changed =
            AdjustmentSlider::new(tr("Amount"), &mut exposure.sharpen_amount, 0.0..=150.0)
                .decimals(0)
                .step(1.0)
                .reset_to(defaults.sharpen_amount)
                .show(ui);
        // The slider shows the radius the photo renders with. Its reset is the
        // photo's own, stored as the default Radius 0: a slider's reset stays
        // within its range, which 0 is below.
        let photo_radius = capture_radius.clamp(MIN_CAPTURE_RADIUS, MAX_CAPTURE_RADIUS);
        let mut radius = if exposure.sharpen_radius > 0.0 {
            exposure.sharpen_radius
        } else {
            photo_radius
        };
        if AdjustmentSlider::new(
            tr("Radius"),
            &mut radius,
            MIN_CAPTURE_RADIUS..=MAX_CAPTURE_RADIUS,
        )
        .decimals(2)
        .step(0.01)
        .reset_to(photo_radius)
        .show(ui)
        {
            exposure.sharpen_radius = if radius == photo_radius {
                defaults.sharpen_radius
            } else {
                radius
            };
            changed = true;
        }
        changed |= AdjustmentSlider::new(tr("Detail"), &mut exposure.sharpen_detail, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(defaults.sharpen_detail)
            .show(ui);
        changed |= AdjustmentSlider::new(tr("Masking"), &mut exposure.sharpen_masking, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(defaults.sharpen_masking)
            .show(ui);
        changed
    }

    /// The capture sharpening an edit saved before deconvolution keeps
    /// (`SharpenMethod::Legacy`), with a switch to deconvolution.
    fn show_legacy_capture_sharpening(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        defaults: &ExposureParams,
    ) -> bool {
        moduwu_design::strong_with_help(
            ui,
            tr("Capture sharpening"),
            tr("Edge-aware capture sharpening restores fine detail while its radius, detail, and masking controls limit halos and noisy texture."),
        );
        let mut changed =
            AdjustmentSlider::new(tr("Amount"), &mut exposure.sharpen_amount, 0.0..=150.0)
                .decimals(0)
                .step(1.0)
                .reset_to(SharpenMethod::LEGACY_DEFAULT_AMOUNT)
                .show(ui);
        changed |= AdjustmentSlider::new(tr("Radius"), &mut exposure.sharpen_radius, 0.5..=3.0)
            .decimals(2)
            .step(0.05)
            .reset_to(SharpenMethod::LEGACY_DEFAULT_RADIUS)
            .show(ui);
        changed |= AdjustmentSlider::new(tr("Detail"), &mut exposure.sharpen_detail, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(defaults.sharpen_detail)
            .show(ui);
        changed |= AdjustmentSlider::new(tr("Masking"), &mut exposure.sharpen_masking, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(defaults.sharpen_masking)
            .show(ui);
        if moduwu_design::secondary_button(ui, tr("Use deconvolution"))
            .on_hover_text(tr("This photo keeps the sharpening it was edited with. Deconvolution restores more of the detail the lens and sensor blurred."))
            .clicked()
        {
            exposure.use_deconvolution();
            changed = true;
        }
        changed
    }

    /// The Detail card. `defaults` holds the photo's first-open Detail
    /// settings, which slider double-clicks and the card reset restore.
    pub(super) fn show_detail(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        defaults: &ExposureParams,
        photo: DetailPhoto,
        foldable: bool,
    ) -> (bool, Option<bool>) {
        let DetailPhoto {
            hot_pixels,
            ai_denoise,
            ai_strength_available,
            monochrome_sensor,
            ..
        } = photo;
        let mut changed = false;
        let mut ai_request = None;
        let ai_before = exposure.ai_denoise_enabled;
        let card = adjustment_cards::PhotoCard::group_from(AdjustmentGroup::Detail, defaults);
        let action = Self::adjustment_card(
            ui,
            "Detail",
            false,
            foldable,
            card.state(exposure),
            |ui| {
                moduwu_design::strong_with_help(
                ui,
                tr("Noise reduction"),
                tr("Profiled noise reduction follows the a·signal+b noise model estimated from the photo: its sensor data for RAWs, its pixels for rendered photos."),
            );
                changed |= AdjustmentSlider::new(
                    tr("Luminance"),
                    &mut exposure.luminance_denoise,
                    0.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .reset_to(defaults.luminance_denoise)
                .show(ui);
                // A monochrome sensor has no colour noise to reduce.
                if !monochrome_sensor {
                    let mut color_percent = exposure.chroma_denoise.clamp(0.0, 1.0) * 100.0;
                    if AdjustmentSlider::new(tr("Color"), &mut color_percent, 0.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .reset_to(defaults.chroma_denoise.clamp(0.0, 1.0) * 100.0)
                        .show(ui)
                    {
                        exposure.chroma_denoise = color_percent / 100.0;
                        changed = true;
                    }
                }
                changed |= AdjustmentSlider::new(
                    tr("Denoise Detail"),
                    &mut exposure.denoise_detail,
                    0.0..=100.0,
                )
                .decimals(0)
                .step(1.0)
                .reset_to(defaults.denoise_detail)
                .show(ui);
                let previous_quality = exposure.denoise_quality;
                moduwu_design::form_combo(
                    ui,
                    tr("Denoise quality"),
                    "develop-denoise-quality",
                    tr(exposure.denoise_quality.label()),
                    150.0,
                    |ui| {
                        moduwu_design::combo_value(
                            ui,
                            &mut exposure.denoise_quality,
                            DenoiseQuality::Fast,
                            tr(DenoiseQuality::Fast.label()),
                        );
                        moduwu_design::combo_value(
                            ui,
                            &mut exposure.denoise_quality,
                            DenoiseQuality::Balanced,
                            tr(DenoiseQuality::Balanced.label()),
                        );
                        moduwu_design::combo_value(
                            ui,
                            &mut exposure.denoise_quality,
                            DenoiseQuality::High,
                            tr(DenoiseQuality::High.label()),
                        );
                    },
                );
                changed |= previous_quality != exposure.denoise_quality;
                moduwu_design::section_separator(ui);
                changed |= match exposure.sharpen_method {
                    SharpenMethod::Deconvolution => Self::show_capture_deconvolution(
                        ui,
                        exposure,
                        defaults,
                        photo.capture_radius,
                    ),
                    SharpenMethod::Legacy => {
                        Self::show_legacy_capture_sharpening(ui, exposure, defaults)
                    }
                };
                // The photo's switches close the card, together under one
                // divider.
                if hot_pixels || ai_denoise != AiDenoiseOffer::Hidden {
                    moduwu_design::section_separator(ui);
                }
                if hot_pixels {
                    changed |= moduwu_design::toggle_row(
                        ui,
                        &mut exposure.hot_pixel_removal,
                        tr("Remove hot pixels"),
                    )
                    .changed();
                }
                if ai_denoise != AiDenoiseOffer::Hidden {
                    let available = ai_denoise == AiDenoiseOffer::Available;
                    let mut ai_enabled = exposure.ai_denoise_enabled && available;
                    let toggle = ui
                    .add_enabled_ui(available, |ui| {
                        moduwu_design::toggle_with_help(
                            ui,
                            &mut ai_enabled,
                            tr("AI Denoise"),
                            tr("Runs Greycard locally on Bayer and X-Trans RAWs."),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(match ai_denoise {
                        AiDenoiseOffer::UnavailableForMonochrome => tr("AI denoise isn’t available for monochrome sensors yet. Use Luminance noise reduction instead."),
                        _ => tr("AI denoise isn’t available for linear DNGs: the camera demosaiced this file before saving it, as phones do. Use Luminance and Color noise reduction instead."),
                    });
                    if available && toggle.changed() {
                        ai_request = Some(ai_enabled);
                    }
                    // Only a switch that can be turned on is marked.
                    if available {
                        ui.weak(tr("Experimental"));
                    }
                    if ai_strength_available && exposure.ai_denoise_enabled {
                        let mut strength_percent =
                            exposure.ai_denoise_amount.clamp(0.0, 1.0) * 100.0;
                        if AdjustmentSlider::new(tr("Strength"), &mut strength_percent, 0.0..=100.0)
                            .decimals(0)
                            .step(1.0)
                            .reset_to(defaults.ai_denoise_amount * 100.0)
                            .show(ui)
                        {
                            exposure.ai_denoise_amount = strength_percent / 100.0;
                            changed = true;
                        }
                    }
                }
            },
        );
        changed |= card.apply(action, exposure);
        if exposure.ai_denoise_enabled != ai_before {
            ai_request = Some(exposure.ai_denoise_enabled);
            exposure.ai_denoise_enabled = ai_before;
        }
        (changed, ai_request)
    }

    /// The Effects card. Returns whether a slider changed and what its add
    /// controls asked to add to `global_effects` or the photo.
    pub(super) fn show_presence(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        global_effects: &[crate::pipeline::EffectComponent],
        photo_tiles: mask_effects::PhotoTiles,
        foldable: bool,
    ) -> (bool, Option<mask_effects::EffectPick>) {
        let mut changed = false;
        let mut added = None;
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::Effects);
        let action =
            Self::adjustment_card(ui, "Effects", false, foldable, card.state(exposure), |ui| {
                changed |=
                    AdjustmentSlider::new(tr("Texture"), &mut exposure.texture, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Clarity"), &mut exposure.clarity, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);
                changed |=
                    AdjustmentSlider::new(tr("Dehaze"), &mut exposure.dehaze, -100.0..=100.0)
                        .decimals(0)
                        .step(1.0)
                        .show(ui);

                moduwu_design::section_separator(ui);
                added = mask_effects::add_effect_controls(
                    ui,
                    &mask_effects::QUICK_EFFECTS,
                    global_effects,
                    photo_tiles,
                );
            });
        changed |= card.apply(action, exposure);
        (changed, added)
    }

    /// The name of a Color Mixer card, the photo's or a mask's, on its header
    /// or, `short`, on a tab: B&W Mix while the photo renders black and white
    /// (`monochrome`, [`ExposureParams::renders_monochrome`]), which the card
    /// then shows ([`color_mixer_body`]).
    pub(super) fn color_mixer_name(monochrome: bool, short: bool) -> &'static str {
        match (monochrome, short) {
            (true, _) => tr("B&W Mix"),
            (false, false) => adjustment_cards::card_title_text(COLOR_MIXER_CARD_TITLE),
            (false, true) => tr("Mixer"),
        }
    }

    /// The Color Mixer card, unfolded and scrolled to when
    /// [`DevelopUiState::reveal_color_mixer_card`] asks.
    ///
    /// [`DevelopUiState::reveal_color_mixer_card`]: crate::app::DevelopUiState::reveal_color_mixer_card
    pub(super) fn show_color_mixer_card(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        foldable: bool,
    ) -> bool {
        if std::mem::take(&mut app.develop_ui.reveal_color_mixer_card) {
            adjustment_cards::reveal_adjustment_card(ui.ctx(), COLOR_MIXER_CARD_TITLE);
        }
        Self::show_hsl(
            ui,
            &mut app.develop.exposure,
            &mut app.develop_ui.hsl_mixer_color,
            &mut app.develop_ui.point_color,
            &mut app.develop_ui.point_color_tab,
            foldable,
        )
    }

    fn show_hsl(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        selected_color: &mut HslMixerColor,
        point_color: &mut crate::ui::components::point_color::PointColorUiState,
        point_color_tab: &mut bool,
        foldable: bool,
    ) -> bool {
        let mut changed = false;
        let monochrome = exposure.renders_monochrome();
        let card = adjustment_cards::PhotoCard::new(CardSwitch::ColorMixer, |exposure| {
            exposure.reset_color_mixer_card(monochrome)
        });
        // One card under either name, so it keeps its fold state.
        let action = Self::adjustment_card_named(
            ui,
            COLOR_MIXER_CARD_TITLE,
            Self::color_mixer_name(monochrome, false),
            false,
            foldable,
            card.state(exposure),
            |ui| {
                changed |= color_mixer_body(
                    ui,
                    ColorMixerSettings::of_photo(exposure),
                    monochrome,
                    selected_color,
                    point_color,
                    point_color_tab,
                );
            },
        );
        changed |= card.apply(action, exposure);
        changed
    }

    /// The Calibration card: the hue and saturation of the red, green and
    /// blue primaries ([`crate::pipeline::Calibration`]).
    pub(super) fn show_calibration(
        ui: &mut Ui,
        exposure: &mut ExposureParams,
        foldable: bool,
    ) -> bool {
        use crate::pipeline::CALIBRATION_LIMIT;
        use crate::ui::theme::HSL_CHANNELS as CHANNELS;

        let mut changed = false;
        let card = adjustment_cards::PhotoCard::group(AdjustmentGroup::Calibration);
        let action = Self::adjustment_card(
            ui,
            "Calibration",
            false,
            foldable,
            card.state(exposure),
            |ui| {
                let calibration = &mut exposure.calibration;
                // Each primary with the channels its hue track runs through, as
                // the hue turns it (negative, neutral, positive).
                let primaries = [
                (
                    &mut calibration.red,
                    tr("Red Primary"),
                    tr("Turns the red primary towards magenta or orange and makes it more or less saturated. Every color that contains red shifts with it."),
                    [7, 0, 1],
                ),
                (
                    &mut calibration.green,
                    tr("Green Primary"),
                    tr("Turns the green primary towards yellow or cyan and makes it more or less saturated. Every color that contains green shifts with it."),
                    [2, 3, 4],
                ),
                (
                    &mut calibration.blue,
                    tr("Blue Primary"),
                    tr("Turns the blue primary towards cyan or purple and makes it more or less saturated. Every color that contains blue shifts with it."),
                    [4, 5, 6],
                ),
            ];
                for (index, (primary, heading, help, [negative, neutral, positive])) in
                    primaries.into_iter().enumerate()
                {
                    if index > 0 {
                        moduwu_design::section_separator(ui);
                    }
                    moduwu_design::strong_with_help(ui, heading, help);
                    let accent = CHANNELS[neutral].1;
                    ui.push_id(("calibration-primary", index), |ui| {
                        changed |= AdjustmentSlider::new(
                            tr("Hue"),
                            &mut primary.hue,
                            -CALIBRATION_LIMIT..=CALIBRATION_LIMIT,
                        )
                        .decimals(0)
                        .step(1.0)
                        .accent(accent)
                        .gradient(SliderGradient::ChannelHue {
                            left: CHANNELS[negative].1,
                            center: accent,
                            right: CHANNELS[positive].1,
                        })
                        .show(ui);
                        changed |= AdjustmentSlider::new(
                            tr("Saturation"),
                            &mut primary.saturation,
                            -CALIBRATION_LIMIT..=CALIBRATION_LIMIT,
                        )
                        .decimals(0)
                        .step(1.0)
                        .accent(accent)
                        .gradient(SliderGradient::Saturation(accent))
                        .show(ui);
                    });
                }
            },
        );
        changed |= card.apply(action, exposure);
        changed
    }
}

/// What the open photo offers the Detail card.
#[derive(Clone, Copy, Debug)]
pub(super) struct DetailPhoto {
    /// Hot pixel removal, which only a sensor mosaic has photosites for.
    pub(super) hot_pixels: bool,
    pub(super) ai_denoise: AiDenoiseOffer,
    /// Whether the photo has an AI result that can be blended with the
    /// original: a Bayer RAW whose denoised mosaic is loaded.
    pub(super) ai_strength_available: bool,
    /// The blur radius measured from the photo ([`LoadedRaw::capture_radius`]),
    /// which capture sharpening deconvolves while its Radius is automatic.
    pub(super) capture_radius: f32,
    /// A sensor without colour filters ([`LoadedRaw::is_monochrome_sensor`]),
    /// which has no colour noise to reduce.
    pub(super) monochrome_sensor: bool,
}

/// Whether the Detail card offers AI denoise for the open photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiDenoiseOffer {
    Available,
    /// A linear DNG, which the camera demosaiced before saving: the switch
    /// shows, turned off, with why on hover.
    UnavailableForLinearDng,
    /// A monochrome sensor, which Greycard does not denoise yet: the switch
    /// shows, turned off, with why on hover.
    UnavailableForMonochrome,
    /// A rendered photo or raster TIFF, which has no sensor data for Greycard.
    Hidden,
}

impl AiDenoiseOffer {
    pub(super) fn for_photo(raw: Option<&LoadedRaw>) -> Self {
        match raw {
            Some(raw) if raw.is_monochrome_sensor() => Self::UnavailableForMonochrome,
            Some(raw) if raw.is_camera_linear_raster() => Self::UnavailableForLinearDng,
            Some(raw) if raw.is_pre_demosaiced_raster() => Self::Hidden,
            _ => Self::Available,
        }
    }
}
