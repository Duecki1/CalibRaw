use crate::app::{AppAction, AppTab, CalibRawApp, SaveStatus};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::RenderedImageFormat;
use crate::ui::capture_format::{
    format_aperture, format_iso, format_shutter_speed, FIELD_SEPARATOR,
};
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::guide::{anchors, Anchor};
use crate::ui::photo_contents;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, Ui};
use moduwu_design::ScrollFade;

pub(crate) struct TopBar;

const TOOLBAR_COMPACT_WIDTH: f32 = 620.0;
/// Width of the Library and Develop switch: at least 190 points, 160 when
/// compact, and wider when a translated label needs it ([`tabs_width`]).
const TABS_WIDTH: f32 = 190.0;
const TABS_COMPACT_WIDTH: f32 = 160.0;
/// Width of the zoom slider in the zoom menu.
const DEVELOP_ZOOM_SLIDER_WIDTH: f32 = 180.0;
/// How long the zoom button takes to brighten once the photo can be zoomed,
/// in seconds.
const ZOOM_FADE: f32 = 0.2;
/// Below this toolbar width the Develop rating shows its compact editor, so
/// the photo's name and capture summary keep their room.
const TOOLBAR_COMPACT_DEVELOP_REVIEW_WIDTH: f32 = 1440.0;
/// Below this toolbar width Compare shows its icon alone.
const TOOLBAR_COMPACT_COMPARE_WIDTH: f32 = 1000.0;
/// Narrowest the open photo's name gets before capture fields drop.
const PHOTO_NAME_MIN_WIDTH: f32 = 120.0;
/// Space between the format tag's outline and its text.
const FORMAT_TAG_PADDING: egui::Vec2 = egui::vec2(6.0, 3.0);

const DEVELOP_ZOOM_FIT_POSITION: f32 = 0.18;

/// The width of the Library and Develop switch showing `labels` whole: its
/// equal segments each fit the widest label with button padding on both
/// sides, and the switch is never narrower than `minimum`.
fn tabs_width(ui: &Ui, labels: &[&str], minimum: f32) -> f32 {
    let widest = labels
        .iter()
        .map(|label| {
            egui::WidgetText::from(*label)
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Button,
                )
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let segment = widest + 2.0 * ui.spacing().button_padding.x;
    minimum.max(segment * labels.len() as f32).ceil()
}

/// What the format tag means: "Editing JPEG".
fn editing_format(format: RenderedImageFormat) -> String {
    tr_fmt("Editing {label}", &[("label", &format.label())])
}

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
    /// The toolbar panel of the desktop shell, on desktops and tablets:
    /// above docked Develop and the other destinations. Portrait Develop has
    /// its overlay controls ([`Self::show_portrait`]) instead, and a phone's
    /// destinations draw their own headers.
    pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, _frame: &eframe::Frame) {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::TopBar);
        moduwu_design::prepare_toolbar(ui);
        let toolbar_width = ui.available_width();
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let tabs = [
            (AppTab::Library, tr("Library")),
            (AppTab::Develop, tr("Develop")),
        ];
        let minimum = if toolbar_width < TOOLBAR_COMPACT_WIDTH || metrics.density.is_compact() {
            TABS_COMPACT_WIDTH
        } else {
            TABS_WIDTH
        };
        let tabs_width = tabs_width(ui, &tabs.map(|(_, label)| label), minimum);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Settings stays anchored at the far right across every tab so it
            // never jumps when switching between Library and Develop.
            Self::show_settings_button(ui, app);
            if app.ui.active_tab == AppTab::Develop {
                Self::show_develop_controls(ui, app, toolbar_width, tabs_width);
            }

            app.show_background_tasks(ui);
            if app.ui.active_tab == AppTab::Library {
                let title_room = tabs_width + Self::group_gap(ui);
                crate::ui::library::Library::show_toolbar_controls(
                    ui,
                    app,
                    toolbar_width,
                    Self::icon_edge(ui),
                    title_room,
                );
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let mut tab = app.ui.active_tab;
                let tabs = moduwu_design::segmented_control(ui, &mut tab, &tabs, tabs_width);
                anchors::mark(ui, Anchor::AppTabs, tabs.rect);
                if tabs.changed() {
                    app.activate_tab(tab);
                }
                match app.ui.active_tab {
                    AppTab::Develop => {
                        ui.add_space(Self::group_gap(ui));
                        photo_contents::fade_in(ui);
                        Self::show_photo_title(ui, app);
                    }
                    AppTab::Library => {
                        ui.add_space(Self::group_gap(ui));
                        let icon_edge = Self::icon_edge(ui);
                        crate::ui::library::Library::show_toolbar_title(ui, app, icon_edge);
                    }
                    AppTab::Settings => {}
                }
            });
        });
    }

    pub(crate) fn back_icon_button(ui: &mut Ui, size: egui::Vec2) -> egui::Response {
        moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Back, size, tr("Back to Library"))
    }

    fn history_icon_button(
        ui: &mut Ui,
        enabled: bool,
        redo: bool,
        size: egui::Vec2,
        hover_text: &str,
    ) -> egui::Response {
        let icon = if redo {
            moduwu_design::Icon::Redo
        } else {
            moduwu_design::Icon::Undo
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
            let button = Self::history_icon_button(
                ui,
                app.action_enabled(if redo {
                    AppAction::RedoEdit
                } else {
                    AppAction::UndoEdit
                }),
                redo,
                Self::icon_edge(ui),
                tooltip,
            );
            anchors::mark(ui, Anchor::History, button.rect);
            if button.clicked() {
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
    ///
    /// `beside` is the width in points the rest of the row needs, item
    /// spacing included. Where the text does not fit next to it the icon
    /// shows alone, as wide as an icon button if there is room; where not
    /// even the icon fits, nothing shows.
    fn show_save_status(ui: &mut Ui, app: &mut CalibRawApp, beside: f32) {
        use egui_phosphor::bold as icons;
        use moduwu_design::{Glyph, Icon};
        let status = app.save_status();
        let (icon, label, color): (Glyph<'_>, _, _) = match status {
            SaveStatus::Unavailable => return,
            SaveStatus::Pending => (
                icons::DOT_OUTLINE.into(),
                tr("Edited"),
                ui.visuals().weak_text_color(),
            ),
            SaveStatus::Saving => (
                icons::CLOUD_ARROW_UP.into(),
                tr("Saving…"),
                ui.visuals().weak_text_color(),
            ),
            SaveStatus::Saved => (
                Icon::Check.into(),
                tr("Saved"),
                ui.visuals().weak_text_color(),
            ),
            SaveStatus::Failed => (
                icons::WARNING.into(),
                tr("Not saved"),
                ui.visuals().warn_fg_color,
            ),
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
        // A quiet button: a 14 pt icon, then the status in caption text.
        let font = egui::FontId::proportional(11.0);
        let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
        const ICON: f32 = 14.0;
        let gap = ui.spacing().item_spacing.x;
        let labelled_width = ICON + gap + galley.size().x;
        let room = ui.available_width() - beside;
        if room < ICON {
            return;
        }
        let labelled = labelled_width <= room;
        let width = if labelled {
            labelled_width
        } else {
            Self::icon_edge(ui).x.min(room)
        };
        let size = egui::vec2(width, ui.spacing().interact_size.y);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let icon_x = if labelled {
                rect.left() + ICON * 0.5
            } else {
                rect.center().x
            };
            icon.paint(painter, egui::pos2(icon_x, rect.center().y), ICON, color);
            if labelled {
                painter.galley(
                    egui::pos2(
                        rect.right() - galley.size().x,
                        rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    color,
                );
            }
        }
        if response.on_hover_text(tooltip).clicked() {
            app.dispatch_action(AppAction::SaveEdits);
        }
    }

    /// The Portrait top bar: Back, Undo, Redo and the format of a JPEG or
    /// PNG, then at the right end ⋯ and Export. Running tasks and a failed
    /// save show between them.
    pub(crate) fn show_portrait(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::TopBar);
        moduwu_design::prepare_toolbar(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            Self::show_portrait_menu(ui, app, frame);
            // Back, Undo and Redo keep the left end; Export gives up its
            // label when a long translation or a large interface size
            // leaves it no room beside them and a failed save's icon.
            let icon_button = Self::icon_edge(ui).x + ui.spacing().item_spacing.x;
            let history = 3.0 * icon_button;
            let save_failed = app.save_status() == SaveStatus::Failed;
            let beside = history + if save_failed { icon_button } else { 0.0 };
            let label_width = moduwu_design::labelled_icon_button_width(ui, tr("Export"));
            let labelled =
                ui.available_width() - beside >= label_width + ui.spacing().item_spacing.x;
            Self::show_export_button(ui, app, labelled);
            app.show_background_tasks(ui);
            if save_failed {
                Self::show_save_status(ui, app, history);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if Self::back_icon_button(ui, Self::icon_edge(ui)).clicked() {
                    app.activate_tab(AppTab::Library);
                }
                Self::show_history_controls(ui, app, false);
                // The photo's name, and with it its format, is in ⋯ where a
                // narrow bar has no room for the tag.
                if let Some(format) = app
                    .current_rendered_format()
                    .filter(|format| Self::format_tag_width(ui, *format) <= ui.available_width())
                {
                    Self::format_tag(ui, format, egui::Sense::hover()).on_hover_ui(|ui| {
                        ui.label(editing_format(format));
                    });
                }
            });
        });
    }

    /// The Portrait top bar's ⋯ menu, a compact sheet named after the open
    /// photo: its rating and flag, Photo info, History, grouped View and
    /// Edits submenus, any tool-specific actions, the tutorial and Settings.
    /// The button shows as selected while Info or History shows in the tool
    /// sheet.
    fn show_portrait_menu(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        use crate::app::SidebarTab;
        use crate::ui::sidebar::Sidebar;
        use egui_phosphor::bold as icons;

        let sheet_shown = app.develop_ui.sidebar_open
            && matches!(app.ui.sidebar_tab, SidebarTab::Info | SidebarTab::History);
        let response = moduwu_design::ghost_icon_toggle_button(
            ui,
            moduwu_design::Icon::More,
            sheet_shown,
            Self::icon_edge(ui),
            tr("More actions"),
        );
        moduwu_design::dropdown_menu(&response, |ui| {
            if app.develop.loaded_raw.is_some() || app.develop.original_raw.is_some() {
                moduwu_design::menu_title(ui, &Sidebar::open_photo_name(app));
            }
            crate::ui::library::show_current_photo_review_row(ui, app);
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Photo info")).icon(moduwu_design::Icon::Info))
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
            if ui
                .add(
                    moduwu_design::MenuItem::new(tr("History"))
                        .icon(crate::ui::icons::UiIcon::History.glyph()),
                )
                .clicked()
            {
                if app.ui.sidebar_tab == SidebarTab::History {
                    app.develop_ui.sidebar_open = true;
                } else {
                    app.dispatch_action(AppAction::SelectSidebarTab(SidebarTab::History));
                }
                ui.close();
            }
            moduwu_design::submenu(
                ui,
                moduwu_design::MenuItem::new(tr("View")).icon(icons::EYE),
                |ui| Self::show_view_menu_items(ui, app, true),
            );
            moduwu_design::submenu(
                ui,
                moduwu_design::MenuItem::new(tr("Edits")).icon(icons::COPY),
                |ui| Sidebar::show_edits_menu_items(ui, app, frame, true),
            );
            if Sidebar::has_tool_extra_actions(app) {
                ui.separator();
                Sidebar::show_tool_extra_actions(ui, app);
            }
            if app.tutorial_available() {
                ui.separator();
                if ui
                    .add(moduwu_design::MenuItem::new(tr("Show tutorial")).icon(icons::QUESTION))
                    .clicked()
                {
                    app.show_tutorial();
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Settings")).icon(moduwu_design::Icon::Gear))
                .clicked()
            {
                app.activate_tab(AppTab::Settings);
                ui.close();
            }
        });
    }

    /// View options shared between the Desktop top bar's View menu and
    /// Portrait's View submenu: Histogram, Histogram over the photo, Shadow
    /// and Highlight clipping, Preview background, and on Portrait (`portrait`)
    /// also Zoom and Full screen.
    fn show_view_menu_items(ui: &mut Ui, app: &mut CalibRawApp, portrait: bool) {
        use egui_phosphor::bold as icons;

        if moduwu_design::menu_checkbox_item(
            ui,
            &mut app.develop_ui.histogram_open,
            tr("Histogram"),
        )
        .changed()
        {
            app.persist_performance_settings();
        }
        if app.develop_ui.histogram_open
            && moduwu_design::menu_checkbox_item(
                ui,
                &mut app.develop_ui.histogram_overlay,
                tr("Histogram over the photo"),
            )
            .changed()
        {
            app.persist_performance_settings();
        }
        ui.separator();
        moduwu_design::menu_checkbox_item(
            ui,
            &mut app.preview.clipping.shadows,
            tr("Shadow clipping"),
        );
        moduwu_design::menu_checkbox_item(
            ui,
            &mut app.preview.clipping.highlights,
            tr("Highlight clipping"),
        );
        ui.separator();
        let backdrop = app.preferences.preview_backdrop;
        let picked_backdrop = moduwu_design::submenu(
            ui,
            moduwu_design::MenuItem::new(tr("Preview background"))
                .icon(icons::SWATCHES)
                .value(backdrop.label()),
            |ui| {
                let mut picked = None;
                for choice in crate::appearance::PreviewBackdrop::ALL {
                    if ui
                        .add(
                            moduwu_design::MenuItem::new(choice.label())
                                .selected(choice == backdrop),
                        )
                        .clicked()
                    {
                        picked = Some(choice);
                        ui.close();
                    }
                }
                picked
            },
        )
        .inner
        .flatten();
        if let Some(choice) = picked_backdrop {
            app.set_preview_backdrop(choice);
        }
        if portrait {
            if app.develop.loaded_raw.is_some() {
                ui.separator();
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
            ui.separator();
            if ui
                .add(
                    moduwu_design::MenuItem::new(tr("Full screen"))
                        .icon(crate::ui::icons::UiIcon::FullScreen.glyph()),
                )
                .clicked()
            {
                app.set_full_screen(true);
                ui.close();
            }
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
        // The exposure in weak text; Info holds the focal length and the
        // lens and camera.
        let dimmed_color = ui.visuals().weak_text_color();
        let fields: Vec<(String, Color32)> = [
            format_aperture(raw.aperture),
            format_shutter_speed(raw.capture_metadata.shutter_seconds),
            format_iso(raw.capture_metadata.iso_speed),
        ]
        .into_iter()
        .flatten()
        .map(|field| (field, dimmed_color))
        .collect();
        let single_field = fields.first().cloned();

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

    /// The open photo's name, the format of a JPEG or PNG and how it was
    /// taken, at the start of what is left of a left-to-right toolbar row. As
    /// room runs out the name ellipsizes down to [`PHOTO_NAME_MIN_WIDTH`],
    /// then capture fields drop from the end. A click opens Info in a popover
    /// below them.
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
        let format = app.current_rendered_format();
        let tag_width = format.map_or(0.0, |format| {
            Self::format_tag_width(ui, format) + ui.spacing().item_spacing.x
        });
        let room = (ui.available_width() - tag_width).max(0.0);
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
        if let Some(format) = format {
            response = response.union(Self::format_tag(ui, format, egui::Sense::CLICK));
        }
        if let Some(galley) = Self::capture_summary_galley(ui, app, ui.available_width()) {
            let summary = ui.add(
                egui::Label::new(galley)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            );
            response = response.union(summary);
        }
        // The name, format and summary act as one button that opens Info.
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("Image information"))
        });
        let response = response.on_hover_ui(|ui| {
            ui.label(tr("Image information"));
            if let Some(format) = format {
                ui.label(editing_format(format));
            }
        });
        if response.clicked() {
            app.develop_ui.info_open = !app.develop_ui.info_open;
        }
        let mut open = app.develop_ui.info_open;
        egui::Popup::from_response(&response)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| {
                // The rating and flag, which leave a narrow top bar.
                crate::ui::library::show_current_photo_review_row(ui, app);
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.7)
                    .show_faded(ui, |ui| crate::ui::sidebar::Sidebar::show_info(ui, app));
            });
        app.develop_ui.info_open = open;
    }

    fn format_tag_galley(ui: &Ui, format: RenderedImageFormat) -> std::sync::Arc<egui::Galley> {
        ui.painter().layout_no_wrap(
            format.label().to_owned(),
            egui::TextStyle::Small.resolve(ui.style()),
            ui.visuals().text_color(),
        )
    }

    fn format_tag_width(ui: &Ui, format: RenderedImageFormat) -> f32 {
        Self::format_tag_galley(ui, format).size().x + 2.0 * FORMAT_TAG_PADDING.x
    }

    /// A quiet tag naming the format of an open JPEG or PNG, so it is never
    /// mistaken for a RAW with its wider editing latitude.
    fn format_tag(ui: &mut Ui, format: RenderedImageFormat, sense: egui::Sense) -> egui::Response {
        let galley = Self::format_tag_galley(ui, format);
        let (rect, response) =
            ui.allocate_exact_size(galley.size() + 2.0 * FORMAT_TAG_PADDING, sense);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, editing_format(format))
        });
        ui.painter().rect_stroke(
            rect,
            moduwu_design::Metrics::of(ui.ctx()).control_radius(),
            ui.visuals().widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().galley(
            rect.center() - galley.size() * 0.5,
            galley,
            ui.visuals().text_color(),
        );
        response
    }

    /// The zoom readout ("Fit" or the photo-pixel scale) as a quiet button
    /// whose menu holds the zoom presets and a zoom slider.
    fn show_develop_zoom_menu(ui: &mut Ui, app: &mut CalibRawApp) {
        let enabled = app.preview.gpu_pipeline.is_some();
        let native_zoom = app.preview.native_zoom;
        let current_zoom = app.preview.zoom;
        let mut requested = None;
        let opacity = ui.opacity();
        let brightness = ui.ctx().animate_bool_with_time(
            egui::Id::new("develop-zoom-enabled"),
            enabled,
            photo_contents::seconds(ui.ctx(), ZOOM_FADE),
        );
        ui.add_enabled_ui(enabled, |ui| {
            let disabled = ui.visuals().disabled_alpha();
            ui.set_opacity(opacity * egui::lerp(disabled..=1.0, brightness));
            let readout = develop_zoom_readout(current_zoom, native_zoom);
            let response = moduwu_design::labelled_icon_button(
                ui,
                moduwu_design::ButtonKind::Ghost,
                None,
                &readout,
                None,
            )
            .on_hover_text(Self::zoom_help(app));
            moduwu_design::dropdown_menu(&response, |ui| {
                requested = zoom_preset_rows(ui, current_zoom, native_zoom, true);
                ui.separator();
                let reset_position = develop_zoom_to_slider(1.0);
                let mut position = develop_zoom_to_slider(current_zoom);
                let slider =
                    AdjustmentSlider::new("develop-preview-zoom", &mut position, 0.0..=1.0)
                        .decimals(5)
                        .step(0.01)
                        .reset_to(reset_position)
                        .show_inline(ui, DEVELOP_ZOOM_SLIDER_WIDTH);
                if slider.reset_requested {
                    requested = Some(ZoomRequest::Fit);
                } else if slider.changed {
                    requested = Some(ZoomRequest::To(develop_slider_to_zoom(position)));
                }
            });
        });
        if let Some(request) = requested {
            apply_zoom_request(app, request);
        }
    }

    /// The zoom button's tooltip, with the zoom shortcuts where set.
    fn zoom_help(app: &CalibRawApp) -> String {
        if app.caps().is_mobile() {
            return tr(
                "Preview zoom. 100% shows one photo pixel per screen pixel. Tap the value for \
                 Fit and 100%, or double-tap the photo to switch between them.",
            )
            .to_owned();
        }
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
    }

    /// The Develop controls to the left of Settings in a right-to-left
    /// toolbar row, rightmost first: the panel and window controls (editing
    /// sidebar, History, Full screen), a divider, Export, View options
    /// (histogram, clipping, preview background), zoom, the rating where the
    /// row is wide, Compare, Redo, Undo and the save status, which leaves
    /// room for the destination tabs, `tabs_width` wide, and the photo title.
    fn show_develop_controls(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        toolbar_width: f32,
        tabs_width: f32,
    ) {
        Self::show_sidebar_toggle(ui, app);
        Self::show_history_panel_button(ui, app);
        Self::show_full_screen_button(ui, app);
        Self::show_toolbar_divider(ui);
        Self::show_export_button(ui, app, true);
        Self::show_view_menu(ui, app);
        // A media-library photo opens without a path, so ask for the document.
        // While one opens, the zoom and the rating keep their places, so the
        // controls left of them stay where they are.
        if app.develop.loaded_raw.is_some() || photo_contents::loading(app) {
            Self::show_develop_zoom_menu(ui, app);
        }
        if toolbar_width >= TOOLBAR_COMPACT_DEVELOP_REVIEW_WIDTH {
            let opacity = ui.opacity();
            photo_contents::fade_in(ui);
            crate::ui::library::show_current_photo_review(ui, app, false);
            ui.set_opacity(opacity);
        }
        Self::show_compare_toggle(ui, app, toolbar_width >= TOOLBAR_COMPACT_COMPARE_WIDTH);
        Self::show_history_controls(ui, app, app.caps().is_desktop());
        // A cut-off photo title keeps at least an icon button's width.
        let title = Self::group_gap(ui) + Self::icon_edge(ui).x;
        let beside = tabs_width + title + 2.0 * ui.spacing().item_spacing.x;
        Self::show_save_status(ui, app, beside);
    }

    /// A subtle vertical rule separating window/panel chrome from photo
    /// actions in the Develop top bar.
    fn show_toolbar_divider(ui: &mut Ui) {
        let height = Self::icon_edge(ui).y;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, height), egui::Sense::hover());
        let stroke = egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()));
        ui.painter()
            .vline(rect.center().x, rect.y_range().shrink(6.0), stroke);
    }

    /// View options in the Develop top bar: Histogram, Histogram over the
    /// photo, Shadow and Highlight clipping, and Preview background.
    fn show_view_menu(ui: &mut Ui, app: &mut CalibRawApp) {
        let active = app.preview.clipping.enabled();
        let response = moduwu_design::ghost_icon_toggle_button(
            ui,
            egui_phosphor::bold::EYE,
            active,
            Self::icon_edge(ui),
            tr("View options"),
        );
        moduwu_design::dropdown_menu(&response, |ui| Self::show_view_menu_items(ui, app, false));
    }

    /// The edge of the top bar's icon buttons: 34 pt, 30 at compact density.
    fn icon_edge(ui: &Ui) -> egui::Vec2 {
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        if metrics.touch_layout {
            egui::Vec2::splat(metrics.toolbar_icon_edge)
        } else if metrics.density.is_compact() {
            egui::Vec2::splat(30.0)
        } else {
            egui::Vec2::splat(34.0)
        }
    }

    /// Space between the destination tabs and the photo title: the panel
    /// padding. The controls to the right keep one item spacing between
    /// neighbours ([`Self::show_develop_controls`]).
    fn group_gap(ui: &Ui) -> f32 {
        if moduwu_design::Metrics::of(ui.ctx()).density.is_compact() {
            10.0
        } else {
            14.0
        }
    }

    /// Shows or hides the editing panel. A quiet icon: the panel itself
    /// shows whether it is open, and the accent marks selections only.
    fn show_sidebar_toggle(ui: &mut Ui, app: &mut CalibRawApp) {
        let open = app.develop_ui.sidebar_open;
        if moduwu_design::ghost_icon_button(
            ui,
            crate::ui::icons::UiIcon::Sidebar.glyph(),
            Self::icon_edge(ui),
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

    /// Shows or hides the left History & Info panel on the History tab.
    /// Photo info stays accessible by clicking the photo title (and through
    /// the left panel's History | Info switch or its shortcut).
    fn show_history_panel_button(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::app::{ShortcutAction, SidePanelTab};
        if !crate::ui::layout::develop_side_panel_fits(ui.ctx()) {
            return;
        }
        let showing = app.develop_ui.side_panel_open;
        let tip = if showing {
            tr("Hide history")
        } else {
            tr("Show history")
        };
        let tip = match app.preferences.shortcuts.label(ShortcutAction::ShowHistory) {
            Some(keys) => format!("{tip} ({keys})"),
            None => tip.to_owned(),
        };
        if moduwu_design::ghost_icon_toggle_button(
            ui,
            crate::ui::icons::UiIcon::History.glyph(),
            showing,
            Self::icon_edge(ui),
            &tip,
        )
        .clicked()
        {
            app.toggle_develop_side_panel(SidePanelTab::History);
        }
    }

    /// Turns Full screen on, quiet like the panel toggles beside it.
    fn show_full_screen_button(ui: &mut Ui, app: &mut CalibRawApp) {
        let tip = match app
            .preferences
            .shortcuts
            .label(crate::app::ShortcutAction::FullScreen)
        {
            Some(keys) => format!("{} ({keys})", tr("Full screen")),
            None => tr("Full screen").to_owned(),
        };
        if moduwu_design::ghost_icon_button(
            ui,
            crate::ui::icons::UiIcon::FullScreen.glyph(),
            Self::icon_edge(ui),
            &tip,
        )
        .clicked()
        {
            app.set_full_screen(true);
        }
    }

    /// Opens the Export panel. It is the screen's primary button until the
    /// panel shows, whose own Export… then is, so it shows as selected.
    fn show_export_button(ui: &mut Ui, app: &mut CalibRawApp, labelled: bool) {
        use moduwu_design::ButtonKind;
        let panel_open =
            app.develop_ui.sidebar_open && app.ui.sidebar_tab == crate::app::SidebarTab::Export;
        let kind = if panel_open {
            ButtonKind::Selected
        } else {
            ButtonKind::Primary
        };
        let response = if labelled {
            moduwu_design::labelled_icon_button(
                ui,
                kind,
                Some(moduwu_design::Icon::Export),
                tr("Export"),
                None,
            )
        } else {
            // The labelled button's height, without its label: named for
            // assistive technology and in a tooltip instead.
            let width = moduwu_design::labelled_icon_button_width(ui, "");
            let response = moduwu_design::labelled_icon_button(
                ui,
                kind,
                Some(moduwu_design::Icon::Export),
                "",
                Some(width),
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("Export"))
            });
            response.on_hover_text(tr("Export"))
        };
        anchors::mark(ui, Anchor::ExportButton, response.rect);
        if response.clicked() {
            app.dispatch_action(AppAction::SelectSidebarTab(crate::app::SidebarTab::Export));
        }
    }

    /// Compare, labelled where the row has room: switches Compare on or off
    /// in the chosen layout. The caret after it, or a right-click on it,
    /// opens Compare's menu.
    fn show_compare_toggle(ui: &mut Ui, app: &mut CalibRawApp, labelled: bool) {
        let on = app.compare.is_on() || app.preview.original_visible();
        let tooltip = if on {
            tr("Show edited preview")
        } else if app.compare.reference().is_some() {
            tr("Compare with the reference photo")
        } else if app.preferences.compare_layout == crate::app::CompareLayout::Full {
            tr("Show original preview")
        } else {
            tr("Compare with the original")
        };
        let tooltip = match app
            .preferences
            .shortcuts
            .label(crate::app::ShortcutAction::Compare)
        {
            Some(shortcut) => format!("{tooltip} ({shortcut})"),
            None => tooltip.to_owned(),
        };
        let icon = moduwu_design::Icon::Compare;
        let edge = Self::icon_edge(ui);
        let enabled = app.preview.gpu_pipeline.is_some();
        // A right-to-left row: the caret first, so it follows the button.
        let (button, caret) = ui
            .add_enabled_ui(enabled, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let caret = moduwu_design::ghost_icon_button(
                    ui,
                    moduwu_design::Icon::CaretDown,
                    egui::vec2((edge.x * 0.5).round(), edge.y),
                    tr("Compare options"),
                );
                let button = if labelled {
                    let kind = if on {
                        moduwu_design::ButtonKind::Selected
                    } else {
                        moduwu_design::ButtonKind::Secondary
                    };
                    moduwu_design::labelled_icon_button(ui, kind, Some(icon), tr("Compare"), None)
                        .on_hover_text(tooltip)
                } else {
                    moduwu_design::ghost_icon_toggle_button(ui, icon, on, edge, &tooltip)
                };
                (button, caret)
            })
            .inner;
        anchors::mark(ui, Anchor::Compare, button.rect.union(caret.rect));
        if button.clicked() {
            app.toggle_compare();
        }
        moduwu_design::dropdown_menu(&caret, |ui| {
            crate::ui::compare::compare_menu_rows(ui, app);
        });
        moduwu_design::context_menu(&button, |ui| {
            crate::ui::compare::compare_menu_rows(ui, app);
        });
    }

    /// Settings, at the right end of the desktop toolbar; on while Settings
    /// shows, when it returns to the tab Settings opened from.
    fn show_settings_button(ui: &mut Ui, app: &mut CalibRawApp) {
        if moduwu_design::neutral_icon_toggle_button(
            ui,
            moduwu_design::Icon::Gear,
            app.ui.active_tab == AppTab::Settings,
            Self::icon_edge(ui),
            tr("Settings"),
        )
        .clicked()
        {
            app.toggle_settings();
        }
    }
}
