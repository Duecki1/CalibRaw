use super::*;
use crate::app::ExportFileSize;
use crate::i18n::{tr, tr_fmt};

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

/// The edge or dimension the Size group's mode names, in pixels: a field
/// right under the mode, which names it, so it shows no label of its own;
/// assistive technology hears the mode's name.
fn export_pixels_field(ui: &mut Ui, mode_label: &str, pixels: &mut u32) {
    let width = ui.available_width().max(1.0);
    let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
    // Each mode keeps its own text while it is edited.
    ui.push_id(mode_label, |ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| {
                let response = ui
                    .add(
                        moduwu_design::NumberField::new(
                            pixels,
                            1..=crate::pipeline::MAX_EXPORT_EDGE,
                        )
                        .suffix(" px"),
                    )
                    .on_hover_text(tr("Target size in pixels; the aspect ratio is preserved."));
                let value = f64::from(*pixels);
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::drag_value(ui.is_enabled(), value);
                    info.label = Some(mode_label.to_owned());
                    info
                });
            },
        );
    });
}

/// What the user changed in [`export_settings_controls`].
pub(crate) struct ExportControlsChange {
    /// The format or the settings changed, which are saved for every export.
    pub(crate) settings_changed: bool,
    pub(crate) carousel: Option<CarouselAction>,
    pub(crate) watermark: Option<WatermarkAction>,
    pub(crate) frame: Option<FrameAction>,
}

/// The File, Size, Color space, Watermark, Frame and Metadata groups, shared
/// by the Export panel and the library's export dialog. `carousel` adds its
/// group after Frame; the dialog has none, as each photo places its own
/// stencil. `file_size` shows beside the Size heading.
pub(crate) fn export_settings_controls(
    ui: &mut Ui,
    format: &mut ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
    file_size: ExportFileSize,
    carousel: Option<CarouselView>,
    watermark: WatermarkView<'_>,
    frame: FrameView,
) -> ExportControlsChange {
    let previous = (*format, settings.clone());
    let file_top = ui.cursor().top();
    export_format_card(ui, format, settings);
    anchors::mark_block(ui, Anchor::ExportFile, file_top);
    // The file's format and quality show whole at the Portrait sheet's
    // automatic height.
    crate::ui::sheet_reveal::reveal_whole(ui, ui.min_rect().bottom());
    export_size_card(ui, settings, file_size);
    export_color_space_card(ui, *format, settings);
    let extras_top = ui.cursor().top();
    let watermark = super::watermark::watermark_card(ui, watermark);
    let frame = super::frame::frame_card(ui, frame);
    let carousel = carousel.and_then(|view| super::carousel::carousel_card(ui, view));
    anchors::mark_block(ui, Anchor::ExportExtras, extras_top);
    export_metadata_card(ui, settings);
    ExportControlsChange {
        settings_changed: previous.0 != *format || previous.1 != *settings,
        carousel,
        watermark,
        frame,
    }
}

/// The switch of an export group that adds something to the export, such
/// as a watermark.
pub(super) struct GroupSwitch<'a> {
    on: &'a mut bool,
    /// The group is loading what it adds: the switch waits beside a
    /// spinner.
    busy: bool,
}

impl<'a> GroupSwitch<'a> {
    pub(super) fn new(on: &'a mut bool) -> Self {
        Self { on, busy: false }
    }

    pub(super) fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

/// A group of export controls, a foldable flat section like the Edit
/// panel's: its title, given `help` on hover, and given `switch` a switch at
/// the row's end, then `body` while the group is open. A group with a switch
/// shows `body` only while it is on, folds only then (its title keeps the
/// chevron's place), and opens when switched on. Returns what `body`
/// returned, if it was drawn.
pub(super) fn export_group<R>(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    switch: Option<GroupSwitch<'_>>,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    group(ui, title, help, switch, None, body)
}

/// An image's width and height, as the Export and Crop panels show them.
pub(super) fn pixel_size(width: u32, height: u32) -> String {
    format!("{width} × {height} px")
}

/// A value at the end of a section's title row, such as a size, in the
/// muted colour of text that is read rather than edited.
pub(super) fn header_value(ui: &mut Ui, value: &str) {
    ui.label(egui::RichText::new(value).color(ui.visuals().weak_text_color()));
}

/// [`export_group`], with `value` at the end of the title's row, where it
/// shows while the group is folded too.
fn group<R>(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    mut switch: Option<GroupSwitch<'_>>,
    value: Option<&str>,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let mut inner = None;
    moduwu_design::flat_section(ui, |ui| {
        ui.push_id(title, |ui| {
            ui.spacing_mut().interact_size.y =
                moduwu_design::section_header_height(moduwu_design::Metrics::of(ui.ctx()));
            let reveal_id = ui.make_persistent_id("reveal");
            let was_on = switch.as_ref().is_none_or(|switch| *switch.on);
            let mut header = |ui: &mut Ui, _open: bool| {
                ui.set_min_height(ui.spacing().interact_size.y);
                let row = moduwu_design::section_header_row(ui, title, false, |ui| {
                    if let Some(value) = value {
                        header_value(ui, value);
                    }
                    let Some(switch) = switch.as_mut() else {
                        return Vec::new();
                    };
                    let toggle = ui
                        .add_enabled_ui(!switch.busy, |ui| {
                            moduwu_design::toggle_switch(ui, switch.on, title)
                        })
                        .inner;
                    if switch.busy {
                        ui.add(egui::Spinner::new());
                    }
                    vec![toggle.rect]
                });
                if let Some(help) = help {
                    row.title.on_hover_text(help);
                }
                row.background_clicked
            };
            if was_on {
                let reveal = ui
                    .ctx()
                    .data_mut(|data| data.remove_temp::<bool>(reveal_id))
                    .unwrap_or(false);
                super::adjustment_cards::foldable_section(ui, true, reveal, None, header, |ui| {
                    inner = Some(body(ui));
                    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
                });
            } else {
                ui.horizontal(|ui| {
                    ui.add_space(moduwu_design::SECTION_DISCLOSURE_WIDTH);
                    header(ui, false);
                });
            }
            if !was_on && switch.is_some_and(|switch| *switch.on) {
                ui.ctx().data_mut(|data| data.insert_temp(reveal_id, true));
                ui.ctx().request_repaint();
            }
        });
    });
    inner
}

/// The label of a full-width control inside a group, such as Quality:
/// body text like every other row label, with a small gap below; the
/// group's heading stays the only heading.
fn row_label(ui: &mut Ui, text: &str) {
    ui.label(text);
    ui.add_space(4.0);
}

/// The format, its quality and precision.
fn export_format_card(
    ui: &mut Ui,
    format: &mut ExportFormat,
    settings: &mut crate::pipeline::ExportSettings,
) {
    let padding = crate::ui::layout::panel_padding(ui.ctx());
    export_group(ui, tr("File"), None, None, |ui| {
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
        ui.add_space(padding);

        if *format == ExportFormat::Jpeg {
            row_label(ui, tr("Quality"));
            jpeg_quality(ui, &mut settings.jpeg_quality);
        } else {
            // The precisions say what they are; the list is titled.
            moduwu_design::combo_box("export-bit-depth", tr(settings.bit_depth.label()), width)
                .title(tr("Precision"))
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
    });
    enforce_export_bit_depth(*format, settings);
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
        // The Quality label above names it already.
        moduwu_design::combo_box("jpeg-quality-choice", label, width)
            .title(tr("Quality"))
            .show_ui(ui, |ui| {
                for (choice, label) in choices {
                    moduwu_design::combo_value(ui, &mut selected, choice, label);
                }
            });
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
    export_group(ui, tr("Color space"), None, None, |ui| {
        let width = ui.available_width().max(1.0);
        moduwu_design::combo_box("export-color-space", settings.color_space.label(), width)
            .show_ui(ui, |ui| {
                for space in OutputColorSpace::ALL {
                    moduwu_design::combo_value(ui, &mut settings.color_space, space, space.label());
                }
            })
            .response
            .on_hover_text(tr("sRGB displays correctly everywhere. Wider spaces keep more saturated colors but need color-managed viewers; use 16-bit with ProPhoto RGB and Rec. 2020."));
    });
}

/// How the export is sized: the resize mode, its value and upscaling, with
/// the size of what the export writes beside the heading.
fn export_size_card(
    ui: &mut Ui,
    settings: &mut crate::pipeline::ExportSettings,
    file_size: ExportFileSize,
) {
    let value = match file_size {
        ExportFileSize::File(width, height) => Some(pixel_size(width, height)),
        ExportFileSize::Slides(slides, width, height) => {
            Some(format!("{slides} × {}", pixel_size(width, height)))
        }
        ExportFileSize::Unknown
        | ExportFileSize::TooLarge
        | ExportFileSize::FrameTooLarge
        | ExportFileSize::SlidesUnavailable => None,
    };
    group(
        ui,
        tr("Size"),
        Some(tr("Choose how the exported image is sized. Original uses the full dimensions after cropping and transforms; edge and dimension modes preserve the aspect ratio.")),
        None,
        value.as_deref(),
        |ui| {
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
                    AdjustmentSlider::new(tr("Scale"), &mut settings.percentage, 1.0..=400.0)
                        .id_salt("Scale (%)")
                        .suffix(" %")
                        .decimals(1)
                        .step(0.1)
                        .reset_to(crate::pipeline::ExportSettings::default().percentage)
                        .show(ui);
                }
                ExportResizeMode::LongEdge
                | ExportResizeMode::ShortEdge
                | ExportResizeMode::Width
                | ExportResizeMode::Height => {
                    ui.add_space(4.0);
                    export_pixels_field(
                        ui,
                        tr(settings.resize_mode.label()),
                        &mut settings.edge_or_dimension,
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
            // The Frame and Carousel groups say when theirs cannot be exported.
            if file_size == ExportFileSize::TooLarge {
                ui.label(
                    egui::RichText::new(tr("This photo cannot be exported at this size."))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }
        },
    );
}

/// Whether the export keeps the photo's metadata, and its rating with it.
fn export_metadata_card(ui: &mut Ui, settings: &mut crate::pipeline::ExportSettings) {
    export_group(
        ui,
        tr("Metadata"),
        Some(tr("Embeds available source, camera, lens, exposure, creator, original-size, software, and normalized-orientation metadata in the exported image.")),
        Some(GroupSwitch::new(&mut settings.keep_metadata)),
        |ui| {
            moduwu_design::toggle_with_help(
                ui,
                &mut settings.include_rating,
                tr("Include rating"),
                tr("Embeds the star rating, the pick or reject flag and the color label as XMP, which Lightroom, Windows and other apps read."),
            );
        },
    );
}

impl Sidebar {
    /// How tall [`Self::show_export_action`] is: one row where the replay sits
    /// beside Export, two where it sits above.
    pub(super) fn export_action_height(ui: &Ui, app: &CalibRawApp) -> f32 {
        let row = moduwu_design::labelled_icon_button_height(ui.ctx());
        if app.caps().has_media_library() {
            row
        } else {
            row * 2.0 + ui.spacing().item_spacing.y
        }
    }

    pub(super) fn show_export_action(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let carousel = app.carousel_view();
        let export_enabled = app.can_export() && app.export_file_size().exportable();
        let export_label = if carousel.enabled {
            tr_fmt(
                "Export {count} slides…",
                &[("count", &carousel.carousel.slides())],
            )
        } else {
            tr("Export…").to_owned()
        };

        // Media-library platforms: Replay and Share flank Export in one row.
        // They share one width, which centres Export.
        let publishes = app.caps().has_media_library();
        let response = if publishes {
            ui.horizontal(|ui| {
                let gap = ui.spacing().item_spacing.x;
                let row_width = ui.available_width();
                let replay_label = tr("Replay");
                let share_label = tr("Share");
                // Long labels truncate before Export gets less than a third.
                let side_width = moduwu_design::labelled_icon_button_width(ui, replay_label)
                    .max(moduwu_design::labelled_icon_button_width(ui, share_label))
                    .min(((row_width - gap * 2.0) / 3.0).max(1.0));
                let side_button = |ui: &mut Ui, enabled, icon, label| {
                    ui.add_enabled_ui(enabled, |ui| {
                        moduwu_design::large_labelled_icon_button(
                            ui,
                            moduwu_design::ButtonKind::Secondary,
                            Some(icon),
                            label,
                            Some(side_width),
                        )
                    })
                    .inner
                };
                let replay = side_button(
                    ui,
                    app.can_export(),
                    moduwu_design::Icon::Film,
                    replay_label,
                )
                .on_hover_text(tr("Create and share edit replay"));
                if replay.clicked() {
                    app.create_edit_replay(frame);
                }
                let export_width = (row_width - (side_width + gap) * 2.0).max(1.0);
                let export = ui
                    .add_enabled_ui(export_enabled, |ui| {
                        moduwu_design::large_labelled_icon_button(
                            ui,
                            moduwu_design::ButtonKind::Primary,
                            None,
                            &export_label,
                            Some(export_width),
                        )
                    })
                    .inner;
                let share =
                    side_button(ui, export_enabled, moduwu_design::Icon::Share, share_label)
                        .on_hover_text(tr("Export and share"));
                if share.clicked() {
                    app.export_and_share(frame);
                }
                export
            })
            .inner
        } else {
            // The replay has a row of its own above Export.
            let replay_label = tr("Export edit as Replay…");
            let replay = ui
                .add_enabled_ui(app.can_export(), |ui| {
                    let width = ui.available_width().max(1.0);
                    moduwu_design::labelled_icon_button(
                        ui,
                        moduwu_design::ButtonKind::Secondary,
                        Some(moduwu_design::Icon::Film),
                        replay_label,
                        Some(width),
                    )
                })
                .inner
                // A narrow panel truncates the label.
                .on_hover_text(replay_label);
            if replay.clicked() {
                app.create_edit_replay(frame);
            }
            ui.add_enabled_ui(export_enabled, |ui| {
                let width = ui.available_width().max(1.0);
                moduwu_design::primary_button(ui, export_label, width)
            })
            .inner
        };
        anchors::mark(ui, Anchor::ExportAction, response.rect);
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
                let frame_view = app.frame_view();
                let file_size = app.export_file_size();
                let change = export_settings_controls(
                    ui,
                    &mut app.export.format,
                    &mut app.export.settings,
                    file_size,
                    Some(carousel),
                    app.export.watermark.view(),
                    frame_view,
                );
                if change.settings_changed {
                    app.export_settings_edited();
                }
                if let Some(action) = change.carousel {
                    app.apply_carousel_action(action);
                }
                if let Some(action) = change.watermark {
                    app.apply_watermark_action(action);
                }
                if let Some(action) = change.frame {
                    app.apply_frame_action(action);
                }

                if let Some((fraction, phase)) = app.edit_replay_progress_state() {
                    ui.add_space(moduwu_design::SPACE_SM);
                    crate::ui::progress_dialog::progress_rows(
                        ui,
                        &phase,
                        Some(fraction),
                        tr("Edit Replay"),
                        false,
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
                    crate::ui::progress_dialog::progress_rows(
                        ui,
                        &text,
                        (total > 0).then_some(fraction),
                        tr("Exporting"),
                        false,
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
