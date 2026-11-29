use crate::app::{AppAction, AppTab, CalibRawApp, SaveStatus};
use crate::i18n::{tr, tr_fmt};
use crate::ui::capture_format::{
    format_aperture, format_focal_length, format_iso, format_shutter_speed, FIELD_SEPARATOR,
};
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, Ui};

pub(crate) struct TopBar;

const LIBRARY_SIDEBAR_ALIGNMENT_ID: &str = "library-sidebar-toolbar-alignment-x";
const TOOLBAR_COMPACT_WIDTH: f32 = 620.0;
const TOOLBAR_COMPACT_ZOOM_WIDTH: f32 = 176.0;
/// Below this toolbar width the Develop rating shows its compact editor, so
/// the photo's name and capture summary keep their room.
const TOOLBAR_COMPACT_DEVELOP_REVIEW_WIDTH: f32 = 1440.0;
/// Below this toolbar width Compare shows its icon alone.
const TOOLBAR_COMPACT_COMPARE_WIDTH: f32 = 1000.0;
/// Narrowest the open photo's name gets before capture fields drop.
const PHOTO_NAME_MIN_WIDTH: f32 = 120.0;

const DEVELOP_ZOOM_FIT_POSITION: f32 = 0.18;

fn develop_zoom_to_slider(zoom: f32) -> f32 {
    let min = crate::ui::preview::MIN_PREVIEW_ZOOM;
    let max = crate::ui::preview::MAX_PREVIEW_ZOOM;
    let zoom = zoom.clamp(min, max);
    if zoom <= 1.0 {
        let span = (1.0 - min).max(f32::EPSILON);
        ((zoom - min) / span * DEVELOP_ZOOM_FIT_POSITION).clamp(0.0, DEVELOP_ZOOM_FIT_POSITION)
    } else {
        let logarithmic = zoom.ln() / max.ln();
        (DEVELOP_ZOOM_FIT_POSITION + logarithmic * (1.0 - DEVELOP_ZOOM_FIT_POSITION))
            .clamp(DEVELOP_ZOOM_FIT_POSITION, 1.0)
    }
}

/// Zoom presets as photo-pixel scales; `None` fits the photo to the window.
const DEVELOP_ZOOM_PRESETS: [(&str, Option<f32>); 4] = [
    ("Fit", None),
    ("50%", Some(0.5)),
    ("100% (1:1)", Some(1.0)),
    ("200%", Some(2.0)),
];

/// A zoom the user picked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ZoomRequest {
    /// Fits the photo to the window, centred.
    Fit,
    /// A fit-relative zoom.
    To(f32),
}

/// The rows of [`DEVELOP_ZOOM_PRESETS`] in a menu, for the fit-relative
/// `zoom` and the zoom that shows photo pixels 1:1 (`native_zoom`). Where
/// `checked`, the current choice shows as selected. Returns the zoom picked,
/// which closes the menu.
fn zoom_preset_rows(
    ui: &mut Ui,
    zoom: f32,
    native_zoom: Option<f32>,
    checked: bool,
) -> Option<ZoomRequest> {
    let mut picked = None;
    for (label, scale) in DEVELOP_ZOOM_PRESETS {
        let request = match (scale, native_zoom) {
            (None, _) => Some(ZoomRequest::Fit),
            (Some(scale), Some(native)) => Some(ZoomRequest::To(scale * native)),
            (Some(_), None) => None,
        };
        let mut item = moduwu_design::MenuItem::new(tr(label));
        if checked {
            let current = match request {
                Some(ZoomRequest::Fit) => crate::ui::preview::zoom_is_fit(zoom),
                Some(ZoomRequest::To(target)) => (zoom - target).abs() <= target * 1.0e-3,
                None => false,
            };
            item = item.selected(current);
        }
        if ui.add_enabled(request.is_some(), item).clicked() {
            picked = request;
            ui.close();
        }
    }
    picked
}

/// Zooms the Develop preview as `request` asks, clamped to the preview's
/// zoom range.
fn apply_zoom_request(app: &mut CalibRawApp, request: ZoomRequest) {
    match request {
        ZoomRequest::Fit => {
            if (app.preview.zoom - 1.0).abs() > f32::EPSILON || app.preview.center != [0.5, 0.5] {
                app.preview.zoom = 1.0;
                app.preview.center = [0.5, 0.5];
                app.note_preview_motion();
            }
        }
        ZoomRequest::To(zoom) => {
            let zoom = zoom.clamp(
                crate::ui::preview::MIN_PREVIEW_ZOOM,
                crate::ui::preview::MAX_PREVIEW_ZOOM,
            );
            if (app.preview.zoom - zoom).abs() > f32::EPSILON {
                app.preview.zoom = zoom;
                app.note_preview_motion();
            }
        }
    }
}

/// The readout for a fit-relative `zoom`: "Fit", or the photo-pixel scale,
/// where 100% shows one photo pixel per screen pixel.
fn develop_zoom_readout(zoom: f32, native_zoom: Option<f32>) -> String {
    if crate::ui::preview::zoom_is_fit(zoom) {
        return tr("Fit").to_owned();
    }
    match native_zoom.filter(|native| native.is_finite() && *native > 0.0) {
        Some(native) => format!("{:.0}%", zoom / native * 100.0),
        None => "–".to_owned(),
    }
}

fn develop_slider_to_zoom(position: f32) -> f32 {
    let min = crate::ui::preview::MIN_PREVIEW_ZOOM;
    let max = crate::ui::preview::MAX_PREVIEW_ZOOM;
    let position = position.clamp(0.0, 1.0);
    if position <= DEVELOP_ZOOM_FIT_POSITION {
        let fraction = position / DEVELOP_ZOOM_FIT_POSITION.max(f32::EPSILON);
        egui::lerp(min..=1.0, fraction)
    } else {
        let fraction = (position - DEVELOP_ZOOM_FIT_POSITION) / (1.0 - DEVELOP_ZOOM_FIT_POSITION);
        (max.ln() * fraction).exp().clamp(1.0, max)
    }
}

impl TopBar {
    pub(crate) fn library_sidebar_default_width(
        ctx: &egui::Context,
        viewport_left: f32,
    ) -> Option<f32> {
        // A left Panel paints its separator half a stroke-width inside its outer
        // edge. Include that inset so its painted line, rather than its layout
        // rect, aligns with the toolbar separator's painted centerline.
        let panel_separator_inset = ctx
            .style_of(ctx.theme())
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .width
            * 0.5;
        ctx.data(|data| {
            data.get_temp::<f32>(egui::Id::new(LIBRARY_SIDEBAR_ALIGNMENT_ID))
                .map(|separator_x| separator_x - viewport_left + panel_separator_inset)
                .filter(|width| width.is_finite() && *width > 0.0)
        })
    }

    /// The toolbar panel above docked Develop and, on desktop, the other tabs.
    /// Touch screens show it only for docked Develop; elsewhere the overlay
    /// controls ([`Self::show_portrait`]) and the tabs' own headers stand in.
    pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        if app.caps().is_mobile() {
            Self::show_tablet(ui, app);
        } else {
            Self::show_desktop(ui, app, frame);
        }
    }

    pub(crate) fn back_icon_button(ui: &mut Ui, size: egui::Vec2) -> egui::Response {
        moduwu_design::ghost_icon_button(
            ui,
            egui_phosphor::regular::ARROW_LEFT,
            size,
            tr("Back to Library"),
        )
    }

    fn history_icon_button(
        ui: &mut Ui,
        enabled: bool,
        redo: bool,
        size: egui::Vec2,
        hover_text: &str,
    ) -> egui::Response {
        let icon = if redo {
            egui_phosphor::regular::ARROW_U_UP_RIGHT
        } else {
            egui_phosphor::regular::ARROW_U_UP_LEFT
        };
        ui.add_enabled_ui(enabled, |ui| {
            moduwu_design::ghost_icon_button(ui, icon, size, hover_text)
        })
        .inner
    }

    fn show_history_controls(ui: &mut Ui, app: &mut CalibRawApp, shortcuts: bool) {
        let undo_tip = if shortcuts {
            tr("Undo the last edit (Ctrl/Cmd+Z)")
        } else {
            tr("Undo the last edit")
        };
        let redo_tip = if shortcuts {
            tr("Redo the last edit (Ctrl/Cmd+Shift+Z or Ctrl+Y)")
        } else {
            tr("Redo the last edit")
        };
        let mut buttons = [(false, undo_tip), (true, redo_tip)];
        // Undo stays left of Redo in a right-to-left row too.
        if ui.layout().prefer_right_to_left() {
            buttons.reverse();
        }
        for (redo, tooltip) in buttons {
            if Self::history_icon_button(
                ui,
                app.action_enabled(if redo {
                    AppAction::RedoEdit
                } else {
                    AppAction::UndoEdit
                }),
                redo,
                moduwu_design::toolbar_icon_size(),
                tooltip,
            )
            .clicked()
            {
                app.dispatch_action(if redo {
                    AppAction::RedoEdit
                } else {
                    AppAction::UndoEdit
                });
            }
        }
    }

    /// The open photo's save state ([`CalibRawApp::save_status`]) as a quiet
    /// button that saves now; a failed save shows in the warning colour and
    /// retries. Nothing shows while the photo cannot be saved.
    fn show_save_status(ui: &mut Ui, app: &mut CalibRawApp) {
        use egui_phosphor::regular as icons;
        let status = app.save_status();
        let (icon, label, color) = match status {
            SaveStatus::Unavailable => return,
            SaveStatus::Pending => (
                icons::DOT_OUTLINE,
                tr("Edited"),
                ui.visuals().weak_text_color(),
            ),
            SaveStatus::Saving => (
                icons::CLOUD_ARROW_UP,
                tr("Saving…"),
                ui.visuals().weak_text_color(),
            ),
            SaveStatus::Saved => (icons::CHECK, tr("Saved"), ui.visuals().weak_text_color()),
            SaveStatus::Failed => (icons::WARNING, tr("Not saved"), ui.visuals().warn_fg_color),
        };
        let tooltip = if status == SaveStatus::Failed {
            tr("Saving failed. Click to try again.").to_owned()
        } else {
            match app
                .preferences
                .shortcuts
                .label(crate::app::ShortcutAction::SaveEdits)
            {
                Some(shortcut) => format!("{} ({shortcut})", tr("Save edits now")),
                None => tr("Save edits now").to_owned(),
            }
        };
        let text = egui::RichText::new(format!("{icon} {label}"))
            .small()
            .color(color);
        if ui
            .add(egui::Button::new(text).frame(false))
            .on_hover_text(tooltip)
            .clicked()
        {
            app.dispatch_action(AppAction::SaveEdits);
        }
    }

    /// The Portrait top bar: Back, Undo and Redo, then at the right end ⋯
    /// and Export. Running tasks and a failed save show between them.
    pub(crate) fn show_portrait(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::prepare_toolbar(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            Self::show_portrait_menu(ui, app);
            Self::show_export_button(ui, app);
            app.show_background_tasks(ui);
            if app.save_status() == SaveStatus::Failed {
                Self::show_save_status(ui, app);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if Self::back_icon_button(ui, moduwu_design::toolbar_icon_size()).clicked() {
                    app.activate_tab(AppTab::Library);
                }
                Self::show_history_controls(ui, app, false);
            });
        });
    }

    /// The Portrait top bar's ⋯ menu, a sheet named after the open photo:
    /// its save status with Save now, its rating and flag, Info, zoom, the
    /// current tool's actions and Settings. The button shows as selected
    /// while Info shows in the tool sheet.
    fn show_portrait_menu(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::app::SidebarTab;
        use crate::ui::sidebar::Sidebar;
        use egui_phosphor::regular as icons;

        let info_shown = app.develop_ui.sidebar_open && app.ui.sidebar_tab == SidebarTab::Info;
        let response = moduwu_design::ghost_icon_toggle_button(
            ui,
            icons::DOTS_THREE,
            info_shown,
            moduwu_design::toolbar_icon_size(),
            tr("More actions"),
        );
        moduwu_design::dropdown_menu(&response, |ui| {
            if app.develop.loaded_raw.is_some() || app.develop.original_raw.is_some() {
                moduwu_design::menu_title(ui, &Sidebar::open_photo_name(app));
            }
            Self::save_menu_item(ui, app);
            crate::ui::library::show_current_photo_review_row(ui, app);
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Image Info")).icon(icons::INFO))
                .clicked()
            {
                // Selecting the open tab again would fold the sheet.
                if app.ui.sidebar_tab == SidebarTab::Info {
                    app.develop_ui.sidebar_open = true;
                } else {
                    app.dispatch_action(AppAction::SelectSidebarTab(SidebarTab::Info));
                }
                ui.close();
            }
            if app.develop.loaded_raw.is_some() {
                let (zoom, native_zoom) = (app.preview.zoom, app.preview.native_zoom);
                let picked = ui
                    .add_enabled_ui(app.preview.gpu_pipeline.is_some(), |ui| {
                        moduwu_design::submenu(
                            ui,
                            moduwu_design::MenuItem::new(tr("Zoom"))
                                .icon(icons::MAGNIFYING_GLASS)
                                .value(develop_zoom_readout(zoom, native_zoom)),
                            |ui| zoom_preset_rows(ui, zoom, native_zoom, true),
                        )
                        .inner
                        .flatten()
                    })
                    .inner;
                if let Some(request) = picked {
                    apply_zoom_request(app, request);
                }
            }
            if Sidebar::panel_has_actions(app) {
                ui.separator();
                Sidebar::show_panel_actions(ui, app);
            }
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Settings")).icon(icons::GEAR))
                .clicked()
            {
                app.activate_tab(AppTab::Settings);
                ui.close();
            }
        });
    }

    /// Save now, as a menu row reading the open photo's save state
    /// ([`CalibRawApp::save_status`]); nothing while it cannot be saved.
    fn save_menu_item(ui: &mut Ui, app: &mut CalibRawApp) {
        let status = match app.save_status() {
            SaveStatus::Unavailable => return,
            SaveStatus::Pending => tr("Edited"),
            SaveStatus::Saving => tr("Saving…"),
            SaveStatus::Saved => tr("Saved"),
            SaveStatus::Failed => tr("Not saved"),
        };
        let item = moduwu_design::MenuItem::new(tr("Save edits now"))
            .icon(egui_phosphor::regular::FLOPPY_DISK)
            .value(status);
        if ui
            .add_enabled(app.action_enabled(AppAction::SaveEdits), item)
            .clicked()
        {
            app.dispatch_action(AppAction::SaveEdits);
            ui.close();
        }
    }

    /// How the open photo was taken, within `room` points: the exposure
    /// settings, then the lens and camera dimmed. A narrow room drops fields
    /// from the end, down to the focal length alone where only one field
    /// fits; a photo that records none, or a room too narrow, has none.
    fn capture_summary_galley(
        ui: &Ui,
        app: &CalibRawApp,
        room: f32,
    ) -> Option<std::sync::Arc<egui::Galley>> {
        let raw = app
            .develop
            .original_raw
            .as_deref()
            .or(app.develop.loaded_raw.as_deref())?;
        let text_color = ui.visuals().text_color();
        let dimmed_color = ui.visuals().weak_text_color();
        let focal_length = format_focal_length(raw.focal_length);
        let exposure = [
            format_aperture(raw.aperture),
            format_shutter_speed(raw.capture_metadata.shutter_seconds),
            format_iso(raw.capture_metadata.iso_speed),
            focal_length.clone(),
        ]
        .into_iter()
        .flatten()
        .map(|field| (field, text_color));
        let equipment = [&raw.lens_model, &raw.camera_model]
            .into_iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .map(|name| (name.to_owned(), dimmed_color));
        let fields: Vec<(String, Color32)> = exposure.chain(equipment).collect();
        let single_field = focal_length
            .map(|field| (field, text_color))
            .or_else(|| fields.first().cloned());

        let font = egui::TextStyle::Body.resolve(ui.style());
        let summary = |fields: &[(String, Color32)]| {
            let mut job = LayoutJob::default();
            for (index, (field, color)) in fields.iter().enumerate() {
                if index > 0 {
                    let format = TextFormat::simple(font.clone(), dimmed_color);
                    job.append(FIELD_SEPARATOR, 0.0, format);
                }
                job.append(field, 0.0, TextFormat::simple(font.clone(), *color));
            }
            job
        };
        (2..=fields.len())
            .rev()
            .map(|count| summary(&fields[..count]))
            .chain(
                single_field
                    .as_ref()
                    .map(|field| summary(std::slice::from_ref(field))),
            )
            .map(|job| ui.painter().layout_job(job))
            .find(|galley| galley.size().x <= room)
    }

    /// The open photo's name and how it was taken, at the start of what is
    /// left of a left-to-right toolbar row. As room runs out the name
    /// ellipsizes down to [`PHOTO_NAME_MIN_WIDTH`], then capture fields drop
    /// from the end. A click opens Info in a popover below them.
    fn show_photo_title(ui: &mut Ui, app: &mut CalibRawApp) {
        if app.develop.loaded_raw.is_none() && app.develop.original_raw.is_none() {
            return;
        }
        let name = crate::ui::sidebar::Sidebar::open_photo_name(app);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let strong = ui.visuals().strong_text_color();
        let name_width = ui
            .painter()
            .layout_no_wrap(name.clone(), font, strong)
            .size()
            .x
            .ceil();
        let room = ui.available_width();
        let summary_width = Self::capture_summary_galley(ui, app, f32::INFINITY)
            .map_or(0.0, |galley| galley.size().x + ui.spacing().item_spacing.x);
        let name_room = name_width
            .min((room - summary_width).max(PHOTO_NAME_MIN_WIDTH))
            .min(room);
        let height = ui.available_height();
        let name_response = ui
            .allocate_ui_with_layout(
                egui::vec2(name_room, height),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(name).strong())
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                },
            )
            .inner;
        let mut response = name_response;
        if let Some(galley) = Self::capture_summary_galley(ui, app, ui.available_width()) {
            let summary = ui.add(
                egui::Label::new(galley)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            );
            response = response.union(summary);
        }
        // The name and summary act as one button that opens Info.
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("Image information"))
        });
        let response = response.on_hover_text(tr("Image information"));
        if response.clicked() {
            app.develop_ui.info_open = !app.develop_ui.info_open;
        }
        let mut open = app.develop_ui.info_open;
        egui::Popup::from_response(&response)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| {
                egui::ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.7)
                    .show(ui, |ui| crate::ui::sidebar::Sidebar::show_info(ui, app));
            });
        app.develop_ui.info_open = open;
    }

    fn show_develop_zoom_control(ui: &mut Ui, app: &mut CalibRawApp) {
        let enabled = app.preview.gpu_pipeline.is_some();
        let available_width = ui.available_width().max(1.0);
        let compact = available_width < TOOLBAR_COMPACT_ZOOM_WIDTH;
        let readout_width = if compact { 43.0 } else { 49.0 };
        let icon_width = 16.0;
        let item_spacing = 4.0;
        // Everything except the track has a fixed width. Give the shared slider
        // exactly the rest so it cannot push the toolbar break away from the dock.
        let slider_width =
            (available_width - readout_width - icon_width - item_spacing * 2.0).max(1.0);
        let reset_position = develop_zoom_to_slider(1.0);
        let mut slider_position = develop_zoom_to_slider(app.preview.zoom);
        let native_zoom = app.preview.native_zoom;
        let mut requested_zoom = None;
        let mut reset_requested = false;
        let touch = app.caps().is_mobile();

        ui.add_enabled_ui(enabled, |ui| {
            ui.spacing_mut().item_spacing.x = item_spacing;

            // The icon is the zoom slider's title, so it carries the tooltip.
            let icon_response = moduwu_design::still_hover_text(
                ui.add_sized(
                    [icon_width, moduwu_design::Metrics::of(ui.ctx()).control_height],
                    egui::Label::new(
                        egui::RichText::new(egui_phosphor::regular::MAGNIFYING_GLASS).size(15.0),
                    )
                    .sense(egui::Sense::click()),
                ),
                if touch {
                    tr("Preview zoom\nDouble-tap to reset.")
                } else {
                    tr("Preview zoom\nDouble-click to reset.")
                },
            );
            if moduwu_design::double_tapped(&icon_response) {
                reset_requested = true;
            }

            let slider_interaction =
                AdjustmentSlider::new("develop-preview-zoom", &mut slider_position, 0.0..=1.0)
                    .decimals(5)
                    .step(0.01)
                    .reset_to(reset_position)
                    .show_inline(ui, slider_width);
            if slider_interaction.changed {
                requested_zoom = Some(develop_slider_to_zoom(slider_position));
            }
            reset_requested |= slider_interaction.reset_requested;

            let displayed_zoom = if reset_requested {
                1.0
            } else {
                requested_zoom.unwrap_or(app.preview.zoom)
            };
            let zoom_text = develop_zoom_readout(displayed_zoom, native_zoom);
            let readout_response = ui.add_sized(
                [readout_width, moduwu_design::Metrics::of(ui.ctx()).control_height],
                egui::Label::new(zoom_text)
                    .sense(egui::Sense::click()),
            );
            let current_zoom = app.preview.zoom;
            moduwu_design::dropdown_menu(&readout_response, |ui| {
                match zoom_preset_rows(ui, current_zoom, native_zoom, false) {
                    Some(ZoomRequest::Fit) => reset_requested = true,
                    Some(ZoomRequest::To(zoom)) => requested_zoom = Some(zoom),
                    None => {}
                }
            });

            let help = if touch {
                tr("Preview zoom. 100% shows one photo pixel per screen pixel. Tap the value for \
                 Fit and 100%, or double-tap the photo to switch between them.")
                    .to_owned()
            } else {
                let shortcuts = &app.preferences.shortcuts;
                match (
                    shortcuts.label(crate::app::ShortcutAction::ZoomFit),
                    shortcuts.label(crate::app::ShortcutAction::ZoomNative),
                ) {
                    (Some(fit), Some(native)) => tr_fmt(
                        "Preview zoom. 100% shows one photo pixel per screen pixel. Click the value \
                         for Fit and 100%, or press {fit} and {native}. Double-click the photo to switch \
                         between them.",
                        &[("fit", &fit), ("native", &native)],
                    ),
                    _ => tr(
                        "Preview zoom. 100% shows one photo pixel per screen pixel. Click the value \
                         for Fit and 100%. Double-click the photo to switch between them.",
                    )
                    .to_owned(),
                }
            };
            icon_response.union(readout_response).on_hover_text(help);
        });

        if reset_requested {
            apply_zoom_request(app, ZoomRequest::Fit);
        } else if let Some(zoom) = requested_zoom {
            apply_zoom_request(app, ZoomRequest::To(zoom));
        }
    }

    /// The Develop controls at the right of a right-to-left toolbar row,
    /// rightmost first: the panel toggle, Export, zoom, the rating, Compare
    /// (desktop), Redo, Undo and the save status. `toolbar_width` chooses
    /// how much of each fits.
    fn show_develop_controls(ui: &mut Ui, app: &mut CalibRawApp, toolbar_width: f32) {
        Self::show_sidebar_toggle(ui, app);
        Self::show_export_button(ui, app);
        // A media-library photo opens without a path, so ask for the document.
        if app.develop.loaded_raw.is_some() {
            let zoom_width = if toolbar_width >= TOOLBAR_COMPACT_COMPARE_WIDTH {
                160.0
            } else {
                TOOLBAR_COMPACT_ZOOM_WIDTH - 40.0
            };
            ui.allocate_ui_with_layout(
                egui::vec2(
                    zoom_width,
                    moduwu_design::Metrics::of(ui.ctx()).toolbar_height,
                ),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| Self::show_develop_zoom_control(ui, app),
            );
        }
        let compact_review = toolbar_width < TOOLBAR_COMPACT_DEVELOP_REVIEW_WIDTH;
        crate::ui::library::show_current_photo_review(ui, app, compact_review);
        if app.caps().is_desktop() {
            Self::show_compare_toggle(ui, app, toolbar_width >= TOOLBAR_COMPACT_COMPARE_WIDTH);
        }
        Self::show_history_controls(ui, app, app.caps().is_desktop());
        Self::show_save_status(ui, app);
    }

    /// Shows or hides the editing panel; a panel toggle, so neutral.
    fn show_sidebar_toggle(ui: &mut Ui, app: &mut CalibRawApp) {
        let open = app.develop_ui.sidebar_open;
        if moduwu_design::neutral_icon_toggle_button(
            ui,
            crate::ui::icons::UiIcon::Sidebar.glyph(),
            open,
            moduwu_design::toolbar_icon_size(),
            if open {
                tr("Hide editing sidebar")
            } else {
                tr("Show editing sidebar")
            },
        )
        .clicked()
        {
            app.develop_ui.sidebar_open = !open;
        }
    }

    /// Opens the Export panel. It is the screen's primary button until the
    /// panel shows, whose own Export… then is, so it shows as selected.
    fn show_export_button(ui: &mut Ui, app: &mut CalibRawApp) {
        let label = format!("{} {}", egui_phosphor::regular::EXPORT, tr("Export"));
        let panel_open =
            app.develop_ui.sidebar_open && app.ui.sidebar_tab == crate::app::SidebarTab::Export;
        let response = if panel_open {
            moduwu_design::neutral_toggle_button(ui, label, true)
        } else {
            moduwu_design::primary_action_button(ui, label)
        };
        if response.clicked() {
            app.dispatch_action(AppAction::SelectSidebarTab(crate::app::SidebarTab::Export));
        }
    }

    /// Shows the original while on; labelled where the row has room.
    fn show_compare_toggle(ui: &mut Ui, app: &mut CalibRawApp, labelled: bool) {
        let original_visible = app.preview.original_visible();
        let tooltip = if original_visible {
            tr("Show edited preview")
        } else {
            tr("Show original preview")
        };
        let icon = egui_phosphor::regular::CIRCLE_HALF;
        let clicked = ui
            .add_enabled_ui(app.preview.gpu_pipeline.is_some(), |ui| {
                if labelled {
                    moduwu_design::toggle_button(
                        ui,
                        format!("{icon} {}", tr("Compare")),
                        original_visible,
                    )
                    .on_hover_text(tooltip)
                } else {
                    moduwu_design::ghost_icon_toggle_button(
                        ui,
                        icon,
                        original_visible,
                        moduwu_design::toolbar_icon_size(),
                        tooltip,
                    )
                }
            })
            .inner
            .clicked();
        if clicked {
            app.toggle_original_preview();
        }
    }

    /// Settings, at the right end of the desktop toolbar; on while Settings
    /// shows, when it returns to the tab Settings opened from.
    fn show_settings_button(ui: &mut Ui, app: &mut CalibRawApp) {
        if moduwu_design::neutral_icon_toggle_button(
            ui,
            egui_phosphor::regular::GEAR,
            app.ui.active_tab == AppTab::Settings,
            moduwu_design::toolbar_icon_size(),
            tr("Settings"),
        )
        .clicked()
        {
            app.toggle_settings();
        }
    }

    /// The docked Develop toolbar of a tablet: the desktop one with Back in
    /// place of the tab switcher. It has no original toggle, since a finger
    /// resting on the photo shows the original, and no keyboard shortcuts.
    fn show_tablet(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::prepare_toolbar(ui);
        let toolbar_width = ui.available_width();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            Self::show_develop_controls(ui, app, toolbar_width);
            app.show_background_tasks(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if Self::back_icon_button(ui, moduwu_design::toolbar_icon_size()).clicked() {
                    app.activate_tab(AppTab::Library);
                }
                ui.separator();
                Self::show_photo_title(ui, app);
            });
        });
    }

    fn show_desktop(ui: &mut Ui, app: &mut CalibRawApp, _frame: &eframe::Frame) {
        moduwu_design::prepare_toolbar(ui);
        let toolbar_width = ui.available_width();
        let compact = toolbar_width < TOOLBAR_COMPACT_WIDTH;
        // Tab widths keep the Library sidebar edge aligned with the toolbar while
        // giving each tab a wide hit target.
        let tab_width = if compact { 88.0 } else { 98.0 };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            Self::show_settings_button(ui, app);
            if app.ui.active_tab == AppTab::Develop {
                Self::show_develop_controls(ui, app, toolbar_width);
            }

            app.show_background_tasks(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // As wide as three tab buttons and their gaps, which the Library
                // sidebar edge aligns with; Settings opens from its own button.
                let tabs_width = tab_width * 3.0 + ui.spacing().item_spacing.x * 2.0;
                let mut tab = app.ui.active_tab;
                if moduwu_design::segmented_control(
                    ui,
                    &mut tab,
                    &[
                        (AppTab::Library, tr("Library")),
                        (AppTab::Develop, tr("Develop")),
                    ],
                    tabs_width,
                )
                .changed()
                {
                    app.activate_tab(tab);
                }
                let library_search_separator = ui.separator();
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new(LIBRARY_SIDEBAR_ALIGNMENT_ID),
                        library_search_separator.rect.center().x,
                    );
                });
                if app.ui.active_tab == AppTab::Library {
                    let search_width = if compact { 142.0 } else { 210.0 };
                    let focus_search = app.app_shortcuts_allowed(ui.ctx())
                        && ui.input(|input| {
                            app.preferences
                                .shortcuts
                                .pressed(input, crate::app::ShortcutAction::SearchFilenames)
                        });
                    let search_help = match app
                        .preferences
                        .shortcuts
                        .label(crate::app::ShortcutAction::SearchFilenames)
                    {
                        Some(shortcut) => tr_fmt(
                            "Filter by filename. Separate names with commas and press Enter to select every match ({shortcut}).",
                            &[("shortcut", &shortcut)],
                        ),
                        None => tr("Filter by filename. Separate names with commas and press Enter to select every match.").to_owned(),
                    };
                    let search_response = ui
                        .add_sized(
                            [search_width, moduwu_design::Metrics::of(ui.ctx()).control_height],
                            moduwu_design::singleline_text_edit(app.library.search_query_mut()).hint_text(
                                format!(
                                    "{} {}",
                                    egui_phosphor::regular::MAGNIFYING_GLASS,
                                    tr("Search filenames…"),
                                ),
                            ),
                        )
                        .on_hover_text(search_help);
                    if focus_search {
                        search_response.request_focus();
                    }
                    let select_matches = search_response.has_focus()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        });
                    let clear_search = search_response.has_focus()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        });
                    if select_matches {
                        app.library.select_search_matches();
                    }
                    if clear_search {
                        app.library.clear_search();
                        search_response.surrender_focus();
                    }

                    let open = if compact {
                        moduwu_design::ghost_icon_button(
                            ui,
                            egui_phosphor::regular::FOLDER_OPEN,
                            moduwu_design::toolbar_icon_size(),
                            tr("Open photo folder"),
                        )
                    } else {
                        moduwu_design::toolbar_button(ui, tr("Open Folder…"), 108.0)
                            .on_hover_text(tr("Open photo folder"))
                    };
                    if open.clicked() {
                        app.open_library_folder_dialog();
                    }
                }

                if app.ui.active_tab == AppTab::Develop {
                    Self::show_photo_title(ui, app);
                }
            });
        });
    }
}
