use super::*;
use crate::i18n::{tr, tr_fmt};

pub(super) fn show_export_action_panel<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let padding = crate::ui::layout::panel_padding(ui.ctx());
    // The panel frame already keeps its contents clear of the rounded
    // corners; the button sits the panel padding above the panel's edge.
    let corner_inset = f32::from(crate::ui::layout::DockedSurfaces::of(ui.ctx()).radius()) * 0.4;
    let bottom = (padding - corner_inset.round()).max(0.0);
    egui::Panel::bottom("develop-export-action")
        .resizable(false)
        .show_separator_line(false)
        .exact_size(moduwu_design::Metrics::of(ui.ctx()).control_height + padding + bottom)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(egui::Margin {
                    left: padding.round() as i8,
                    right: padding.round() as i8,
                    top: padding.round() as i8,
                    bottom: bottom as i8,
                }),
        )
        .show(ui, |ui| {
            crate::ui::layout::docked_panel_contents(ui, contents)
        })
}

pub(super) fn enforce_export_bit_depth(
    format: ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
) {
    match format {
        ExportFormat::Jpeg => settings.bit_depth = ExportBitDepth::Eight,
        ExportFormat::Png | ExportFormat::JpegXl if settings.bit_depth.is_float() => {
            settings.bit_depth = ExportBitDepth::Sixteen
        }
        _ => {}
    }
}

const EXPORT_FIELD_WIDTH: f32 = 220.0;

fn export_number_row<Num>(
    ui: &mut Ui,
    label: &str,
    value: &mut Num,
    range: std::ops::RangeInclusive<Num>,
    suffix: &str,
    help: &str,
) where
    Num: egui::emath::Numeric + Copy,
{
    ui.push_id(label, |ui| {
        moduwu_design::form_row_with_help(ui, label, EXPORT_FIELD_WIDTH, help, |ui, width| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, moduwu_design::Metrics::of(ui.ctx()).control_height),
                egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    ui.add(moduwu_design::NumberField::new(value, range).suffix(suffix));
                },
            );
        });
    });
}

/// What the user changed in [`export_settings_controls`].
pub(crate) struct ExportControlsChange {
    pub(crate) format_changed: bool,
    /// The colour space the user picked, if they picked one.
    pub(crate) color_space: Option<OutputColorSpace>,
    /// Whether exports embed the rating, if the user switched it.
    pub(crate) include_rating: Option<bool>,
    pub(crate) carousel: Option<CarouselAction>,
    pub(crate) watermark: Option<WatermarkAction>,
}

/// The File, Size, Color space, Watermark and Metadata groups, shared by the
/// Export panel and the library's export dialog. `carousel` adds its group
/// after Watermark; the dialog has none, as each photo places its own
/// stencil.
pub(crate) fn export_settings_controls(
    ui: &mut Ui,
    format: &mut ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
    carousel: Option<CarouselView>,
    watermark: WatermarkView,
) -> ExportControlsChange {
    let previous_color_space = settings.color_space;
    let format_changed = export_format_card(ui, format, settings);
    export_size_card(ui, settings);
    export_color_space_card(ui, *format, settings);
    let color_space =
        (settings.color_space != previous_color_space).then_some(settings.color_space);
    let watermark = super::watermark::watermark_card(ui, watermark);
    let carousel = carousel.and_then(|view| super::carousel::carousel_card(ui, view));
    let previous_include_rating = settings.include_rating;
    export_metadata_card(ui, settings);
    let include_rating =
        (settings.include_rating != previous_include_rating).then_some(settings.include_rating);
    ExportControlsChange {
        format_changed,
        color_space,
        include_rating,
        carousel,
        watermark,
    }
}

/// Closes a group of export controls: the panel padding, then a divider.
pub(super) fn end_group(ui: &mut Ui) {
    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()));
    moduwu_design::section_divider(ui);
}

/// A caption over a control of a group, such as Quality: weak body text
/// with a small gap below.
fn caption(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).weak());
    ui.add_space(4.0);
}

/// A group's title with a switch at the end of its row, which turns what
/// the group adds on or off. Returns the switch's response.
pub(super) fn switch_heading(
    ui: &mut Ui,
    title: &str,
    on: &mut bool,
    help: Option<&str>,
) -> egui::Response {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let height = moduwu_design::section_heading_height(metrics);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let switch = moduwu_design::toggle_switch(ui, on, title);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let title = moduwu_design::section_title(ui, title);
                if let Some(help) = help {
                    title.on_hover_text(help);
                }
            });
            switch
        },
    )
    .inner
}

/// The format, its quality and precision. Returns whether the format changed.
fn export_format_card(
    ui: &mut Ui,
    format: &mut ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
) -> bool {
    let previous_format = *format;
    let padding = crate::ui::layout::panel_padding(ui.ctx());
    moduwu_design::section_heading(ui, tr("File"));
    let width = ui.available_width().max(1.0);
    moduwu_design::segmented_control(
        ui,
        format,
        &[
            (ExportFormat::Jpeg, "JPEG"),
            (ExportFormat::Png, "PNG"),
            (ExportFormat::Tiff, "TIFF"),
            (ExportFormat::JpegXl, "JXL"),
        ],
        width,
    );
    enforce_export_bit_depth(*format, settings);
    ui.add_space(padding);

    if *format == ExportFormat::Jpeg {
        caption(ui, tr("Quality"));
        jpeg_quality(ui, &mut settings.jpeg_quality);
    } else {
        caption(ui, tr("Precision"));
        moduwu_design::combo_box("export-bit-depth", tr(settings.bit_depth.label()), width)
            .show_ui(ui, |ui| {
                for depth in [
                    ExportBitDepth::Eight,
                    ExportBitDepth::Sixteen,
                    ExportBitDepth::Float32Linear,
                ] {
                    let supported = match *format {
                        ExportFormat::Jpeg => depth == ExportBitDepth::Eight,
                        ExportFormat::Png => !depth.is_float(),
                        ExportFormat::Tiff => true,
                        ExportFormat::JpegXl => !depth.is_float(),
                    };
                    if supported {
                        moduwu_design::combo_value(ui, &mut settings.bit_depth, depth, tr(depth.label()));
                    }
                }
            })
            .response
            .on_hover_text(tr("8-bit offers broad compatibility. 16-bit preserves finer tonal steps. 32-bit float stores the developed image in linear Rec.2020."));
    }
    end_group(ui);
    *format != previous_format
}

/// Preset values keep their original numbers. Choosing Custom reveals the
/// exact value without changing it until the user actually edits it.
fn jpeg_quality(ui: &mut Ui, quality: &mut u8) {
    let default = crate::pipeline::ExportSettings::default().jpeg_quality;
    let choices = [
        (Some(80), tr("Small")),
        (Some(default), tr("Default")),
        (Some(100), tr("Max")),
        (None, tr("Custom")),
    ];
    let custom = ui.make_persistent_id("jpeg-quality-custom");
    let editing = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(custom))
        .unwrap_or(false);
    let mut selected = (!editing && [80, default, 100].contains(quality)).then_some(*quality);
    let current = selected;
    let width = ui.available_width();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let fits = ui.fonts_mut(|fonts| {
        choices.iter().all(|(_, label)| {
            fonts
                .layout_no_wrap((*label).to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
                + 12.0
                <= width / choices.len() as f32
        })
    });
    if fits {
        moduwu_design::segmented_control(ui, &mut selected, &choices, width);
    } else {
        let label = choices
            .iter()
            .find(|(choice, _)| *choice == selected)
            .map_or(tr("Custom"), |(_, label)| *label);
        moduwu_design::form_combo(
            ui,
            tr("JPEG quality"),
            "jpeg-quality-choice",
            label,
            EXPORT_FIELD_WIDTH,
            |ui| {
                for (choice, label) in choices {
                    moduwu_design::combo_value(ui, &mut selected, choice, label);
                }
            },
        );
    }
    if selected != current {
        ui.ctx()
            .data_mut(|data| data.insert_temp(custom, selected.is_none()));
        if let Some(preset) = selected {
            *quality = preset;
        }
    }
    if selected.is_none() {
        ui.add_space(4.0);
        AdjustmentSlider::new(tr("JPEG quality"), quality, 1..=100)
            .reset_to(default)
            .show(ui);
    }
}

/// The colour space of 8- and 16-bit output, where the format can write
/// another than sRGB. A float master is always linear Rec.2020, and JPEG XL
/// always sRGB, so neither shows the group; the choice stays saved for the
/// formats that use it.
fn export_color_space_card(
    ui: &mut Ui,
    format: ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
) {
    let writes_choice = OutputColorSpace::ALL
        .iter()
        .all(|&space| format.supports_color_space(space));
    let bit_depth = if format == ExportFormat::Jpeg {
        ExportBitDepth::Eight
    } else {
        settings.bit_depth
    };
    if !writes_choice || bit_depth.is_float() {
        return;
    }
    moduwu_design::section_heading(ui, tr("Color space"));
    let width = ui.available_width().max(1.0);
    moduwu_design::combo_box("export-color-space", settings.color_space.label(), width)
        .show_ui(ui, |ui| {
            for space in OutputColorSpace::ALL {
                moduwu_design::combo_value(ui, &mut settings.color_space, space, space.label());
            }
        })
        .response
        .on_hover_text(tr("sRGB displays correctly everywhere. Wider spaces keep more saturated colors but need color-managed viewers; use 16-bit with ProPhoto RGB and Rec. 2020."));
    end_group(ui);
}

/// How the export is sized: the resize mode, its value and upscaling.
fn export_size_card(ui: &mut Ui, settings: &mut crate::pipeline::ExportSettings) {
    moduwu_design::section_heading(ui, tr("Size"))
        .on_hover_text(tr("Choose how the exported image is sized. Original uses the full dimensions after cropping and transforms; edge and dimension modes preserve the aspect ratio."));
    let width = ui.available_width().max(1.0);
    moduwu_design::combo_box(
        "export-resize-mode",
        tr(settings.resize_mode.label()),
        width,
    )
    .show_ui(ui, |ui| {
        for mode in [
            ExportResizeMode::Original,
            ExportResizeMode::LongEdge,
            ExportResizeMode::ShortEdge,
            ExportResizeMode::Width,
            ExportResizeMode::Height,
            ExportResizeMode::Percentage,
        ] {
            moduwu_design::combo_value(ui, &mut settings.resize_mode, mode, tr(mode.label()));
        }
    });

    match settings.resize_mode {
        ExportResizeMode::Original => {}
        ExportResizeMode::Percentage => {
            ui.add_space(4.0);
            AdjustmentSlider::new(tr("Scale (%)"), &mut settings.percentage, 1.0..=400.0)
                .decimals(1)
                .step(0.1)
                .reset_to(crate::pipeline::ExportSettings::default().percentage)
                .show(ui);
        }
        ExportResizeMode::LongEdge
        | ExportResizeMode::ShortEdge
        | ExportResizeMode::Width
        | ExportResizeMode::Height => {
            ui.add_space(6.0);
            export_number_row(
                ui,
                tr(settings.resize_mode.label()),
                &mut settings.edge_or_dimension,
                1..=crate::pipeline::MAX_EXPORT_EDGE,
                " px",
                tr("Target size in pixels; the aspect ratio is preserved."),
            );
        }
    }

    if settings.resize_mode != ExportResizeMode::Original {
        ui.add_space(4.0);
        moduwu_design::toggle_with_help(
            ui,
            &mut settings.allow_upscale,
            tr("Allow upscaling"),
            tr("Allow exports to exceed the original image dimensions when the requested size is larger."),
        );
    }
    end_group(ui);
}

/// Whether the export keeps the photo's metadata, and its rating with it.
fn export_metadata_card(ui: &mut Ui, settings: &mut crate::pipeline::ExportSettings) {
    switch_heading(
        ui,
        tr("Metadata"),
        &mut settings.keep_metadata,
        Some(tr("Embeds available source, camera, lens, exposure, creator, original-size, software, and normalized-orientation metadata in the exported image.")),
    );
    if settings.keep_metadata {
        moduwu_design::toggle_with_help(
            ui,
            &mut settings.include_rating,
            tr("Include rating"),
            tr("Embeds the star rating and the pick or reject flag as XMP, which Lightroom, Windows and other apps read."),
        );
    }
    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()));
}

/// A square, glyph-only touch action filling `rect` exactly.
fn square_icon_action(
    ui: &mut Ui,
    rect: egui::Rect,
    enabled: bool,
    glyph: impl Into<moduwu_design::Glyph<'static>>,
    label: &str,
) -> egui::Response {
    let glyph = glyph.into();
    let response = ui
        .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                // The touch button padding would widen the square past `rect`.
                ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                let response = ui.add(egui::Button::new("").min_size(rect.size()));
                // Painted rather than laid out by the button, which does not
                // centre a lone glyph in a fixed-size button. The disabled
                // painter fades it with the frame.
                let color = ui.style().interact(&response).text_color();
                glyph.paint(
                    ui.painter(),
                    response.rect.center(),
                    rect.height() * 0.5,
                    color,
                );
                response
            })
            .inner
        })
        .inner
        .on_hover_text(label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

impl Sidebar {
    pub(super) fn show_export_action(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let carousel = app.carousel_view();
        let dimensions_valid = if carousel.enabled {
            carousel.layout.is_some()
        } else {
            app.develop.loaded_raw.as_ref().is_some_and(|raw| {
                let (width, height) = app
                    .develop
                    .geometry
                    .crop_pixel_dimensions(raw.width, raw.height);
                app.export
                    .settings
                    .checked_output_dimensions(width, height)
                    .is_ok()
            })
        };
        let export_enabled = app.can_export() && dimensions_valid;
        let export_label = if carousel.enabled {
            tr_fmt(
                "Export {count} slides…",
                &[("count", &carousel.carousel.slides())],
            )
        } else {
            tr("Export…").to_owned()
        };

        // Android row: square replay and share actions flank a shortened Export.
        // Each control gets an exact rect so the touch button padding cannot
        // push the row past the panel edge.
        let publishes = app.caps().has_media_library();
        let response = if publishes {
            let edge = moduwu_design::Metrics::of(ui.ctx()).control_height;
            let gap = ui.spacing().item_spacing.x;
            let (row, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width().max(3.0 * edge), edge),
                egui::Sense::hover(),
            );
            let replay_rect = egui::Rect::from_min_size(row.min, egui::vec2(edge, edge));
            let share_rect = egui::Rect::from_min_size(
                egui::pos2(row.right() - edge, row.top()),
                egui::vec2(edge, edge),
            );
            let export_rect = egui::Rect::from_min_max(
                egui::pos2(replay_rect.right() + gap, row.top()),
                egui::pos2(
                    (share_rect.left() - gap).max(replay_rect.right() + gap),
                    row.bottom(),
                ),
            );

            if square_icon_action(
                ui,
                replay_rect,
                app.can_export(),
                moduwu_design::Icon::Film,
                tr("Create and share edit replay"),
            )
            .clicked()
            {
                app.create_edit_replay(frame);
            }
            let export = ui
                .scope_builder(egui::UiBuilder::new().max_rect(export_rect), |ui| {
                    ui.add_enabled_ui(export_enabled, |ui| {
                        moduwu_design::primary_button(ui, export_label, export_rect.width())
                    })
                    .inner
                })
                .inner;
            if square_icon_action(
                ui,
                share_rect,
                export_enabled,
                egui_phosphor::bold::SHARE_NETWORK,
                tr("Export and share"),
            )
            .clicked()
            {
                app.export_and_share(frame);
            }
            export
        } else {
            ui.add_enabled_ui(export_enabled, |ui| {
                let width = ui.available_width().max(1.0);
                moduwu_design::primary_button(ui, export_label, width)
            })
            .inner
        };
        if response.clicked() {
            match app.export.format {
                ExportFormat::Jpeg => app.export_jpeg(frame),
                ExportFormat::Png => app.export_png(frame),
                ExportFormat::Tiff => app.export_tiff(frame),
                ExportFormat::JpegXl => app.export_jxl(frame),
            }
        }
    }

    /// Edit In for the open photo: the system's chooser where it decides,
    /// otherwise a menu of the editors added in Settings and a way to add one.
    fn show_edit_in_action(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        use crate::edit_in::EditInTarget;
        let response = ui
            .add_enabled_ui(app.can_export(), |ui| {
                moduwu_design::full_width_button(ui, tr("Edit in…"))
            })
            .inner;
        if app.edit_in_support() == crate::platform::EditInSupport::SystemChooser {
            if response.clicked() {
                app.edit_open_photo_in(frame, EditInTarget::SystemChooser);
            }
            return;
        }
        let targets = app.edit_in_targets();
        let mut chosen = None;
        let mut add_editor = false;
        moduwu_design::dropdown_menu(&response, |ui| {
            // As wide as the button it opens from; a longer editor name
            // widens it rather than wrapping.
            ui.set_min_width(response.rect.width());
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for target in &targets {
                let EditInTarget::Editor(editor) = target else {
                    continue;
                };
                if ui
                    .add(moduwu_design::MenuItem::new(editor.name.as_str()))
                    .clicked()
                {
                    chosen = Some(target.clone());
                    ui.close();
                }
            }
            if !targets.is_empty() {
                ui.separator();
            }
            if ui
                .add(moduwu_design::MenuItem::new(tr("Add editor…")))
                .clicked()
            {
                add_editor = true;
                ui.close();
            }
        });
        if let Some(target) = chosen {
            app.edit_open_photo_in(frame, target);
        }
        if add_editor {
            app.choose_editor_program();
        }
    }

    pub(super) fn show_export(ui: &mut Ui, app: &mut CalibRawApp, _frame: &eframe::Frame) {
        let content_width = ui.available_width().max(1.0);
        let column_width = content_width;

        ui.allocate_ui_with_layout(
            egui::vec2(column_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_width(column_width);
                ui.set_max_width(column_width);
                if app.exports_marked_ai_edited() {
                    crate::ui::components::ai_edit_notice::ai_edit_notice(ui);
                    moduwu_design::card_gap(ui);
                }
                let carousel = app.carousel_view();
                let change = export_settings_controls(
                    ui,
                    &mut app.export.format,
                    &mut app.export.settings,
                    Some(carousel),
                    app.export.watermark.view(),
                );
                if change.format_changed
                    || change.color_space.is_some()
                    || change.include_rating.is_some()
                {
                    app.persist_performance_settings();
                }
                if let Some(action) = change.carousel {
                    app.apply_carousel_action(action);
                }
                if let Some(action) = change.watermark {
                    app.apply_watermark_action(action);
                }

                if let Some((fraction, phase)) = app.edit_replay_progress_state() {
                    ui.add_space(moduwu_design::SPACE_SM);
                    ui.add_sized(
                        [ui.available_width(), 18.0],
                        egui::ProgressBar::new(fraction).text(phase),
                    );
                }

                if let Some((completed, total)) = app.export_progress_state() {
                    ui.add_space(moduwu_design::SPACE_SM);
                    let (fraction, text) = if total == 0 {
                        (0.0, tr("Preparing export…").to_owned())
                    } else {
                        (
                            (completed as f32 / total as f32).clamp(0.0, 1.0),
                            tr_fmt("Exporting — {completed}/{total} tiles", &[("completed", &completed), ("total", &total)]),
                        )
                    };
                    ui.add_sized(
                        [ui.available_width(), 18.0],
                        egui::ProgressBar::new(fraction).text(text),
                    );
                    if let Some((done, batch_total)) = app.library_batch_export_progress() {
                        ui.label(
                            egui::RichText::new(tr_fmt("Batch: {done}/{batch_total} images completed", &[("done", &done), ("batch_total", &batch_total)]))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                        );
                    }
                }

                ui.add_space(moduwu_design::SPACE_SM);
                // Android offers the replay as an icon beside Export.
                if app.caps().has_folders() {
                    let export_enabled = app.can_export();
                    moduwu_design::section_separator(ui);
                    let replay_response = ui
                        .add_enabled_ui(export_enabled, |ui| {
                            moduwu_design::full_width_button(ui, tr("Create Edit Replay…"))
                        })
                        .inner
                        .on_hover_text(
                            tr("Create a short 30 FPS MP4 that replays the current edit by category."),
                        );
                    if replay_response.clicked() {
                        app.create_edit_replay(_frame);
                    }
                }
                if app.edit_in_support() != crate::platform::EditInSupport::Unavailable {
                    Self::show_edit_in_action(ui, app, _frame);
                }
                if app.export_task_active() {
                    ui.label(
                        egui::RichText::new(
                            tr("An export is already running. Minimize its progress window to keep editing."),
                        )
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                } else if !app.can_export() && app.export_progress_state().is_none() {
                    ui.label(
                        egui::RichText::new(
                            tr("Export becomes available after a RAW image has finished loading."),
                        )
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                }
            },
        );
    }
}
