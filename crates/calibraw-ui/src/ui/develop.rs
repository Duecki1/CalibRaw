use crate::app::{CalibRawApp, ShortcutAction};
use crate::i18n::{tr, tr_fmt};
use crate::ui::library::photo_actions_menu;
use crate::ui::library::{
    apply_library_action, current_document_id, current_photo_asset, load_desktop_reference_preview,
    take_review_key, FilmstripItem, LibraryLocator,
};
use eframe::egui::{self, Align2, Color32, FontId, Sense, Stroke, StrokeKind, Ui};
use egui_phosphor::bold;
use moduwu_design::MenuItem;
use std::collections::HashSet;
use std::sync::{mpsc, Mutex, OnceLock};

/// Space above the filmstrip's thumbnails, in points; the space below them
/// is [`FILMSTRIP_BOTTOM_MARGIN`].
const FILMSTRIP_TOP_MARGIN: i8 = 8;
const FILMSTRIP_BOTTOM_MARGIN: i8 = 12;
/// Space before the first and after the last thumbnail, in points.
const FILMSTRIP_SIDE_MARGIN: i8 = 12;
/// Room inside the scroll area around the thumbnails, in points, for the
/// selection ring (a 2 point gap, then 3 points of ring), which the scroll
/// area would otherwise clip.
const FILMSTRIP_RING_ROOM: i8 = 6;
const FILMSTRIP_GAP: f32 = 8.0;
/// Corner radius of a filmstrip thumbnail, in points.
const FILMSTRIP_THUMBNAIL_RADIUS: f32 = 6.0;
const FILMSTRIP_PRELOAD_POINTS: f32 = 360.0;
const FILMSTRIP_HOVER_ANIMATION_SECONDS: f32 = 0.18;
/// The name strip shown over a hovered thumbnail: its height, opacity, text
/// size and side padding.
const FILMSTRIP_NAME_STRIP_HEIGHT: f32 = 16.0;
const FILMSTRIP_NAME_STRIP_ALPHA: u8 = 170;
const FILMSTRIP_NAME_SIZE: f32 = 10.0;
const FILMSTRIP_NAME_PADDING: f32 = 4.0;
const SPLIT_GAP: f32 = 8.0;
const SPLIT_MIN_PANE_WIDTH: f32 = 160.0;
const SPLIT_HANDLE_HIT_SLOP: f32 = 5.0;
const REFERENCE_BADGE: Color32 = Color32::from_rgb(214, 171, 72);
const REFERENCE_PREVIEW_EDGE: u32 = 2048;
static REFERENCE_PREVIEW_SERIAL: OnceLock<Mutex<()>> = OnceLock::new();

pub(crate) struct Develop;

/// Height of the docked filmstrip in points: 84 at comfortable density and
/// 62 at compact, the thumbnails filling it between its margins.
pub(crate) fn filmstrip_height(ctx: &egui::Context) -> f32 {
    if moduwu_design::Metrics::of(ctx).density.is_compact() {
        62.0
    } else {
        84.0
    }
}

/// Height of a filmstrip thumbnail in points.
fn filmstrip_card_height(ctx: &egui::Context) -> f32 {
    filmstrip_height(ctx) - f32::from(FILMSTRIP_TOP_MARGIN + FILMSTRIP_BOTTOM_MARGIN)
}

/// Opens the folder photo before or after the open one, as the library
/// shows them; media-library photos have no neighbours here.
fn open_adjacent_photo(app: &mut CalibRawApp, forward: bool, frame: &eframe::Frame) {
    let Some(current_path) = app.develop.current_path.as_deref() else {
        return;
    };
    if let Some(path) = app.library.adjacent_library_path(current_path, forward) {
        app.switch_to_path(path, frame);
    }
}

impl Develop {
    /// The previous and next photo keys (← and → by default) open those
    /// photos; rating and flag keys change the open photo, and with Shift also
    /// open the next one. The clipping key (J) shows or hides both clipping
    /// indicators, the backdrop key (B) switches to the next preview
    /// background, and the Compare key (`\`) shows or hides the original.
    pub(crate) fn handle_shortcuts(
        context: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        if !app.navigation_shortcuts_allowed(context) {
            return;
        }

        if let Some(key) = take_review_key(context, &app.preferences.shortcuts) {
            if let Some(asset) = current_photo_asset(app) {
                app.review_photos_from_keyboard(vec![asset], key.change);
                if key.advance {
                    open_adjacent_photo(app, true, frame);
                }
            }
            return;
        }

        let shortcuts = &app.preferences.shortcuts;
        let pressed = context.input_mut(|input| {
            shortcuts.take(
                input,
                &[
                    ShortcutAction::ToggleClipping,
                    ShortcutAction::NextPreviewBackground,
                    ShortcutAction::Compare,
                    ShortcutAction::PreviousPhoto,
                    ShortcutAction::NextPhoto,
                ],
            )
        });
        match pressed {
            Some(ShortcutAction::ToggleClipping) => {
                let state = &mut app.preview.clipping;
                let show = !(state.shadows || state.highlights);
                state.shadows = show;
                state.highlights = show;
            }
            Some(ShortcutAction::NextPreviewBackground) => {
                app.set_preview_backdrop(app.preferences.preview_backdrop.next());
            }
            // Like the Compare button, which needs a preview to compare.
            Some(ShortcutAction::Compare) if app.preview.gpu_pipeline.is_some() => {
                app.toggle_original_preview();
            }
            Some(ShortcutAction::PreviousPhoto) => open_adjacent_photo(app, false, frame),
            Some(ShortcutAction::NextPhoto) => open_adjacent_photo(app, true, frame),
            _ => {}
        }
    }

    /// Shows or hides the filmstrip: a neutral toggle at the bottom right of
    /// the photo `canvas`, on the filmstrip's edge whether it is open or not.
    pub(crate) fn show_filmstrip_toggle(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        canvas: egui::Rect,
    ) {
        let size = moduwu_design::toolbar_icon_size();
        let margin = moduwu_design::SPACE_SM;
        let origin = canvas.right_bottom() - size - egui::vec2(margin, margin);
        let open = app.develop_ui.filmstrip_open;
        egui::Area::new(egui::Id::new("develop-filmstrip-toggle"))
            .order(egui::Order::Middle)
            .fixed_pos(origin)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .corner_radius(moduwu_design::Metrics::of(ui.ctx()).control_radius())
                    .show(ui, |ui| {
                        if moduwu_design::neutral_icon_toggle_button(
                            ui,
                            crate::ui::icons::UiIcon::Filmstrip.glyph(),
                            open,
                            size,
                            if open {
                                tr("Hide filmstrip")
                            } else {
                                tr("Show filmstrip")
                            },
                        )
                        .clicked()
                        {
                            app.set_develop_filmstrip_open(!open);
                        }
                    });
            });
    }

    pub(crate) fn show_filmstrip(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        app.library.poll(ui.ctx());
        sync_reference_texture(app, ui.ctx());
        // The filmstrip is the lower end of the canvas surface, whose frame
        // paints the backdrop around the thumbnails.
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: FILMSTRIP_SIDE_MARGIN - FILMSTRIP_RING_ROOM,
                right: FILMSTRIP_SIDE_MARGIN - FILMSTRIP_RING_ROOM,
                top: FILMSTRIP_TOP_MARGIN - FILMSTRIP_RING_ROOM,
                bottom: FILMSTRIP_BOTTOM_MARGIN - FILMSTRIP_RING_ROOM,
            })
            .show(ui, |ui| {
                ui.set_min_height(
                    filmstrip_card_height(ui.ctx()) + 2.0 * f32::from(FILMSTRIP_RING_ROOM),
                );
                show_filmstrip_contents(ui, app, frame);
            });
    }

    pub(crate) fn show_preview(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        if app.develop_ui.reference.path.is_none() {
            app.show_preview(ui, frame, None);
            return;
        }

        sync_reference_texture(app, ui.ctx());
        let available = ui.available_size();
        if available.x <= 0.0 || available.y <= 0.0 {
            return;
        }

        let (split_rect, _) = ui.allocate_exact_size(available, Sense::hover());
        let usable_width = (split_rect.width() - SPLIT_GAP).max(0.0);
        if usable_width < 2.0 {
            return;
        }
        let min_ratio = (SPLIT_MIN_PANE_WIDTH / usable_width).min(0.45);
        let max_ratio = 1.0 - min_ratio;
        app.develop_ui.reference.split_ratio = app
            .develop_ui
            .reference
            .split_ratio
            .clamp(min_ratio, max_ratio);

        let divider_left = split_rect.left() + usable_width * app.develop_ui.reference.split_ratio;
        let initial_divider_rect = egui::Rect::from_min_max(
            egui::pos2(divider_left, split_rect.top()),
            egui::pos2(divider_left + SPLIT_GAP, split_rect.bottom()),
        );
        let divider_response = ui
            .interact(
                egui::Rect::from_min_max(
                    egui::pos2(
                        initial_divider_rect.left() - SPLIT_HANDLE_HIT_SLOP,
                        initial_divider_rect.top(),
                    ),
                    egui::pos2(
                        initial_divider_rect.right() + SPLIT_HANDLE_HIT_SLOP,
                        initial_divider_rect.bottom(),
                    ),
                ),
                ui.make_persistent_id("develop-reference-split-divider"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if divider_response.dragged() {
            if let Some(pointer) = ui.ctx().input(|input| input.pointer.interact_pos()) {
                let ratio = (pointer.x - split_rect.left() - SPLIT_GAP * 0.5) / usable_width;
                app.develop_ui.reference.split_ratio = ratio.clamp(min_ratio, max_ratio);
            }
        }
        if moduwu_design::double_tapped(&divider_response) {
            app.develop_ui.reference.split_ratio = 0.5;
        }

        let pane_width = usable_width * app.develop_ui.reference.split_ratio;
        let left_rect = egui::Rect::from_min_max(
            split_rect.min,
            egui::pos2(split_rect.left() + pane_width, split_rect.bottom()),
        );
        let right_rect = egui::Rect::from_min_max(
            egui::pos2(left_rect.right() + SPLIT_GAP, split_rect.top()),
            split_rect.max,
        );
        let divider_rect = egui::Rect::from_min_max(
            egui::pos2(left_rect.right(), split_rect.top()),
            egui::pos2(right_rect.left(), split_rect.bottom()),
        );
        let divider_color = if divider_response.hovered() || divider_response.dragged() {
            ui.visuals().widgets.hovered.bg_stroke.color
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        ui.painter().rect_filled(divider_rect, 0.0, divider_color);

        let mut reference_ui = ui.new_child(egui::UiBuilder::new().max_rect(left_rect));
        reference_ui.shrink_clip_rect(left_rect);
        show_reference_pane(&mut reference_ui, app);

        let mut develop_ui = ui.new_child(egui::UiBuilder::new().max_rect(right_rect));
        develop_ui.shrink_clip_rect(right_rect);
        app.show_preview(&mut develop_ui, frame, None);
    }
}

fn show_filmstrip_contents(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let filmstrip = app.library.filmstrip_entry_indices();
    let count = filmstrip.len();
    if count == 0 {
        ui.centered_and_justified(|ui| {
            ui.label(
                egui::RichText::new(tr("No photos in the active folder"))
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
        });
        return;
    }

    let card_height = filmstrip_card_height(ui.ctx());
    let active_id = current_document_id(app);
    let reference_path = app.develop_ui.reference.path.clone();
    let center_request = active_id.as_ref().and_then(|id| {
        if app.develop_ui.filmstrip_centered.as_ref() == Some(id) {
            None
        } else {
            app.library
                .filmstrip_index(id)
                .and_then(|index| filmstrip.binary_search(&index).ok())
                .map(|position| (position, id.clone()))
        }
    });
    let mut centered_id = None;
    let mut open_asset = None;
    let mut library_action = None;
    let mut protected_indices = HashSet::new();
    let mut cards_width = 0.0;
    let filmstrip_cards = filmstrip
        .iter()
        .map(|&index| {
            let width = app.library.filmstrip_item_aspect(index) * card_height;
            let card = (cards_width, width);
            cards_width += width + FILMSTRIP_GAP;
            card
        })
        .collect::<Vec<_>>();
    let ring_room = f32::from(FILMSTRIP_RING_ROOM);
    cards_width = (cards_width - FILMSTRIP_GAP).max(0.0) + 2.0 * ring_room;

    ui.scope(|ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        // A thin floating bar, so the thumbnails keep the strip's height;
        // the edge fade still shows that more photos follow.
        let fade = ui.spacing().scroll.fade;
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            fade,
            ..egui::style::ScrollStyle::thin()
        };

        egui::ScrollArea::horizontal()
            .scroll_source(egui::scroll_area::ScrollSource::default())
            .wheel_scroll_multiplier(egui::vec2(1.35, 1.0))
            .id_salt("develop-filmstrip-scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let content_height = ui.available_height().max(card_height);
                let (content_rect, _) = ui.allocate_exact_size(
                    egui::vec2(cards_width.max(1.0), content_height),
                    Sense::hover(),
                );
                let items_left = content_rect.left() + ring_room;

                if let Some((position, id)) = center_request.as_ref() {
                    let index = filmstrip[*position];
                    let (offset, width) = filmstrip_cards[*position];
                    let x = items_left + offset;
                    let y = content_rect.center().y - card_height * 0.5;
                    let active_rect =
                        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, card_height));
                    ui.scroll_to_rect(active_rect, Some(egui::Align::Center));
                    centered_id = Some(id.clone());
                    protected_indices.insert(index);
                    app.library.touch_and_request_thumbnail(index, ui.ctx());
                    ui.ctx().request_repaint();
                }

                let items_origin_in_content = items_left - ui.max_rect().left();
                let preload = viewport.expand(FILMSTRIP_PRELOAD_POINTS);
                let relative_left =
                    (preload.left() - items_origin_in_content).clamp(0.0, cards_width.max(0.0));
                let relative_right =
                    (preload.right() - items_origin_in_content).clamp(0.0, cards_width.max(0.0));
                let first = filmstrip_cards.partition_point(|(offset, width)| {
                    offset + width + FILMSTRIP_GAP < relative_left
                });
                let last = filmstrip_cards
                    .partition_point(|(offset, _)| *offset <= relative_right)
                    .min(count);

                for (position, &(offset, width)) in
                    filmstrip_cards.iter().enumerate().take(last).skip(first)
                {
                    let index = filmstrip[position];
                    protected_indices.insert(index);
                    app.library.touch_and_request_thumbnail(index, ui.ctx());
                    let Some(item) = app.library.filmstrip_item(index) else {
                        continue;
                    };

                    let x = items_left + offset;
                    let y = content_rect.center().y - card_height * 0.5;
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, card_height));
                    let active = active_id.as_ref() == Some(&item.asset.id);
                    let item_path = item.asset.desktop_path();
                    let reference = item_path.is_some() && reference_path.as_deref() == item_path;
                    let response = filmstrip_thumbnail(ui, &item, rect, active, reference);

                    if response.clicked() && !response.secondary_clicked() && !active {
                        open_asset = Some(item.asset.clone());
                    }

                    moduwu_design::context_menu(&response, |ui| {
                        let assets = [item.asset.clone()];
                        if let Some(action) =
                            photo_actions_menu(ui, app, &assets, Some(&item.asset))
                        {
                            library_action = Some(action);
                        }
                        // Reference previews are decoded from a file path.
                        let Some(path) = item_path else {
                            return;
                        };
                        ui.separator();
                        let label = if reference {
                            tr("Clear Reference Image")
                        } else {
                            tr("Set as Reference Image")
                        };
                        let reference_item =
                            MenuItem::new(label).icon(bold::SQUARE_SPLIT_HORIZONTAL);
                        if ui.add(reference_item).clicked() {
                            if reference {
                                app.develop_ui.reference.clear();
                            } else {
                                set_reference_image(app, &item, path.to_owned(), ui.ctx());
                            }
                            ui.close();
                        }
                    });
                }
            });
    });

    if let Some(id) = centered_id {
        app.develop_ui.filmstrip_centered = Some(id);
    }

    app.library.evict_old_textures(&protected_indices);

    if let Some(action) = library_action {
        apply_library_action(ui, app, frame, action);
    }
    if let Some(asset) = open_asset {
        match asset.locator {
            LibraryLocator::Desktop(path) => app.switch_to_path(path, frame),
            LibraryLocator::Android { uri } => {
                app.open_android_library_document(&uri, &asset.display_name);
            }
        }
    }
}

fn set_reference_image(
    app: &mut CalibRawApp,
    item: &FilmstripItem,
    path: std::path::PathBuf,
    context: &egui::Context,
) {
    app.develop_ui.reference.path = Some(path);
    app.develop_ui.reference.label = Some(item.asset.display_name.clone());
    app.develop_ui.reference.texture = item.texture.clone();
    app.develop_ui.reference.texture_size = item.thumbnail_size;
    app.develop_ui.reference.high_quality = false;
    app.develop_ui.reference.error = None;
    app.develop_ui.reference.loading_path = None;
    app.develop_ui.reference.preview_receiver = None;
    start_reference_preview_load(app, context);
}

fn start_reference_preview_load(app: &mut CalibRawApp, context: &egui::Context) {
    let Some(path) = app.develop_ui.reference.path.clone() else {
        return;
    };
    if app.develop_ui.reference.high_quality
        || app.develop_ui.reference.loading_path.as_ref() == Some(&path)
    {
        return;
    }

    let (sender, receiver) = mpsc::channel();
    let decode_gate = app.library.decode_gate();
    let gpu = app.library.saved_edits_gpu().cloned();
    let settings = app.saved_edits_settings();
    let platform = std::sync::Arc::clone(&app.platform);
    let repaint = context.clone();
    let worker_path = path.clone();
    let spawn_result = std::thread::Builder::new()
        .name("calibraw-reference-preview".to_owned())
        .spawn(move || {
            let reference_serial = REFERENCE_PREVIEW_SERIAL.get_or_init(|| Mutex::new(()));
            let _reference_guard = reference_serial
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = load_desktop_reference_preview(
                &worker_path,
                REFERENCE_PREVIEW_EDGE,
                gpu.as_ref().map(|gpu| (gpu, &settings)),
                &*platform,
                &decode_gate,
            );
            let _ = sender.send((worker_path, result));
            repaint.request_repaint();
        });

    match spawn_result {
        Ok(_) => {
            app.develop_ui.reference.loading_path = Some(path);
            app.develop_ui.reference.preview_receiver = Some(receiver);
        }
        Err(error) => {
            app.develop_ui.reference.error = Some(tr_fmt(
                "could not start reference preview worker: {error}",
                &[("error", &error)],
            ));
        }
    }
}

fn sync_reference_texture(app: &mut CalibRawApp, context: &egui::Context) {
    let Some(path) = app.develop_ui.reference.path.clone() else {
        return;
    };

    let event = app
        .develop_ui
        .reference
        .preview_receiver
        .as_ref()
        .and_then(|receiver| match receiver.try_recv() {
            Ok(event) => Some(Ok(event)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(tr(
                "reference preview worker stopped unexpectedly",
            )
            .to_owned())),
        });

    if let Some(event) = event {
        app.develop_ui.reference.preview_receiver = None;
        app.develop_ui.reference.loading_path = None;
        match event {
            Ok((loaded_path, Ok(thumbnail))) if loaded_path == path => {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [thumbnail.width as usize, thumbnail.height as usize],
                    &thumbnail.rgba,
                );
                app.develop_ui.reference.texture = Some(context.load_texture(
                    format!("develop-reference-high-quality-{}", loaded_path.display()),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
                app.develop_ui.reference.texture_size = Some([thumbnail.width, thumbnail.height]);
                app.develop_ui.reference.high_quality = true;
                app.develop_ui.reference.error = None;
            }
            Ok((loaded_path, Err(error))) if loaded_path == path => {
                app.develop_ui.reference.error = Some(error);
            }
            Ok(_) => {}
            Err(error) => app.develop_ui.reference.error = Some(error),
        }
    }

    if app.develop_ui.reference.texture.is_none() {
        if let Some(index) = app.library.filmstrip_index_for_path(&path) {
            app.library.touch_and_request_thumbnail(index, context);
            if let Some(item) = app.library.filmstrip_item(index) {
                app.develop_ui.reference.label = Some(item.asset.display_name);
                app.develop_ui.reference.texture = item.texture;
                app.develop_ui.reference.texture_size = item.thumbnail_size;
            }
        }
    }

    if !app.develop_ui.reference.high_quality
        && app.develop_ui.reference.preview_receiver.is_none()
        && app.develop_ui.reference.error.is_none()
    {
        start_reference_preview_load(app, context);
    }
}

fn show_reference_pane(ui: &mut Ui, app: &mut CalibRawApp) {
    let backdrop = app.preview_backdrop_color();
    egui::Frame::new()
        .fill(backdrop)
        .stroke(Stroke::new(
            1.0,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .show(ui, |ui| {
            let available = ui.available_size();
            let (rect, _) = ui.allocate_exact_size(available, Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, backdrop);

            if let Some(texture) = app.develop_ui.reference.texture.as_ref() {
                let texture_size = app
                    .develop_ui
                    .reference
                    .texture_size
                    .map(|[width, height]| egui::vec2(width as f32, height as f32))
                    .unwrap_or_else(|| texture.size_vec2());
                let image_size = fitted_size(rect.size(), texture_size);
                let image_rect = egui::Rect::from_center_size(rect.center(), image_size);
                painter.image(
                    texture.id(),
                    image_rect,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    tr("Loading reference…"),
                    FontId::proportional(13.0),
                    crate::ui::theme::text_on_backdrop(backdrop),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            }

            if !app.develop_ui.reference.high_quality
                && app.develop_ui.reference.loading_path.is_some()
                && app.develop_ui.reference.texture.is_some()
            {
                painter.text(
                    rect.right_bottom() - egui::vec2(12.0, 12.0),
                    Align2::RIGHT_BOTTOM,
                    tr("Loading full reference preview…"),
                    FontId::proportional(10.5),
                    Color32::from_white_alpha(180),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            } else if let Some(error) = app.develop_ui.reference.error.as_deref() {
                painter.text(
                    rect.right_bottom() - egui::vec2(12.0, 12.0),
                    Align2::RIGHT_BOTTOM,
                    error,
                    FontId::proportional(10.5),
                    ui.visuals().error_fg_color,
                );
            }

            let badge_rect = egui::Rect::from_min_size(
                rect.min + egui::vec2(10.0, 10.0),
                egui::vec2(86.0, 24.0),
            );
            painter.rect_filled(badge_rect, 5.0, Color32::from_black_alpha(176));
            painter.text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                tr("Reference"),
                FontId::proportional(12.0),
                Color32::WHITE,
            );

            let close_rect = egui::Rect::from_min_size(
                egui::pos2(rect.right() - 34.0, rect.top() + 8.0),
                egui::vec2(26.0, 26.0),
            );
            let close = ui.put(close_rect, |ui: &mut egui::Ui| {
                moduwu_design::icon_button(
                    ui,
                    moduwu_design::Icon::Close,
                    close_rect.size(),
                    tr("Close"),
                )
            });
            if close.clicked() {
                app.develop_ui.reference.clear();
            }

            if let Some(label) = app.develop_ui.reference.label.as_deref() {
                let text_rect = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 10.0, rect.bottom() - 34.0),
                    egui::pos2(rect.right() - 10.0, rect.bottom() - 8.0),
                );
                painter.rect_filled(text_rect, 4.0, Color32::from_black_alpha(150));
                painter.text(
                    text_rect.left_center() + egui::vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(11.5),
                    Color32::WHITE,
                );
            }
        });
}

fn filmstrip_thumbnail(
    ui: &mut Ui,
    item: &FilmstripItem,
    rect: egui::Rect,
    active: bool,
    reference: bool,
) -> egui::Response {
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("develop-filmstrip-thumbnail", &item.asset.id)),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    let card_radius = FILMSTRIP_THUMBNAIL_RADIUS;
    let photo_rect = rect;
    let format_label = crate::ui::library::rendered_format_label(&item.asset.display_name);

    if let Some(texture) = item.texture.as_ref() {
        painter.add(
            egui::epaint::RectShape::filled(photo_rect, card_radius, Color32::WHITE).with_texture(
                texture.id(),
                cover_uv(item.thumbnail_size, photo_rect.size()),
            ),
        );
    } else {
        painter.rect_filled(photo_rect, card_radius, ui.visuals().extreme_bg_color);
        crate::ui::components::loading_wave::paint_loading_wave(ui, photo_rect, card_radius);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            format_label.unwrap_or("RAW"),
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
    }

    // The other photos dim slightly, so the open one stands out.
    if !active && !response.hovered() {
        painter.rect_filled(photo_rect, card_radius, Color32::from_black_alpha(80));
    }

    filmstrip_name_hover_overlay(ui, &response, rect, &item.asset.display_name);
    let response = response.on_hover_text(&item.asset.display_name);
    crate::ui::library::paint_edit_badge(
        ui,
        rect,
        crate::ui::library::EditBadge {
            edited: item.asset.metadata.edited,
            stale: item.developed_thumbnail_pending,
        },
    );
    // The file format shows in the name strip; a small thumbnail keeps
    // only the edit and review badges.
    if !response.hovered() {
        crate::ui::library::paint_review_badge(ui, rect, item.asset.metadata.review);
    }

    if active {
        // A 2 point gap, then a 3 point ring in the selection colour, so the
        // selection shows over photos of any colour.
        ui.painter().rect_stroke(
            rect.expand(5.0),
            card_radius + 5.0,
            Stroke::new(3.0, moduwu_design::selection_outline(ui.visuals())),
            StrokeKind::Inside,
        );
    }

    if reference {
        let ref_rect =
            egui::Rect::from_min_size(rect.min + egui::vec2(5.0, 5.0), egui::vec2(31.0, 17.0));
        painter.rect_filled(ref_rect, 3.0, Color32::from_black_alpha(190));
        painter.text(
            ref_rect.center(),
            Align2::CENTER_CENTER,
            tr("REF"),
            FontId::proportional(9.5),
            REFERENCE_BADGE,
        );
    }

    response
}

/// While the pointer is on a thumbnail, its name runs along a dark strip at
/// the thumbnail's lower edge, ellipsized to fit; the tooltip has it whole.
fn filmstrip_name_hover_overlay(ui: &Ui, response: &egui::Response, rect: egui::Rect, name: &str) {
    let hover_progress = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("overlay"),
        response.hovered(),
        FILMSTRIP_HOVER_ANIMATION_SECONDS,
        egui::emath::easing::cubic_out,
    );
    if hover_progress <= 0.0 {
        return;
    }

    let painter = ui.painter_at(rect);
    let strip = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - FILMSTRIP_NAME_STRIP_HEIGHT),
        rect.max,
    );
    let alpha = |full: u8| (f32::from(full) * hover_progress).round() as u8;
    painter.rect_filled(
        strip,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: FILMSTRIP_THUMBNAIL_RADIUS as u8,
            se: FILMSTRIP_THUMBNAIL_RADIUS as u8,
        },
        Color32::from_black_alpha(alpha(FILMSTRIP_NAME_STRIP_ALPHA)),
    );
    let text_color = Color32::from_white_alpha(alpha(255));
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        FontId::proportional(FILMSTRIP_NAME_SIZE),
        text_color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (strip.width() - 2.0 * FILMSTRIP_NAME_PADDING).max(1.0),
    );
    job.halign = egui::Align::Center;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    painter.galley(
        egui::pos2(strip.center().x, strip.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
}

fn cover_uv(source_size: Option<[u32; 2]>, target_size: egui::Vec2) -> egui::Rect {
    let Some([width, height]) = source_size.filter(|[width, height]| *width > 0 && *height > 0)
    else {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    };
    let source_aspect = width as f32 / height as f32;
    let target_aspect = target_size.x / target_size.y.max(1.0);
    if source_aspect > target_aspect {
        let visible = (target_aspect / source_aspect).clamp(0.0, 1.0);
        let inset = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(inset, 0.0), egui::pos2(1.0 - inset, 1.0))
    } else {
        let visible = (source_aspect / target_aspect).clamp(0.0, 1.0);
        let inset = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, inset), egui::pos2(1.0, 1.0 - inset))
    }
}

fn fitted_size(available: egui::Vec2, source: egui::Vec2) -> egui::Vec2 {
    if source.x <= 0.0 || source.y <= 0.0 {
        return egui::Vec2::ZERO;
    }
    let scale = (available.x / source.x)
        .min(available.y / source.y)
        .max(0.0);
    source * scale
}
