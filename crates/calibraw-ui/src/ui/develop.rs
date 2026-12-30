use crate::app::{
    AppAction, CalibRawApp, CompareLayout, CompareOrientation, GamepadCommand, KeyFocus,
    ShortcutAction, SidePanelTab, SidebarTab,
};
use crate::i18n::tr;
use crate::photo_label::photo_name;
use crate::ui::library::photo_actions_menu;
use crate::ui::library::{
    apply_library_action, current_photo_asset, paint_copy_badge, paint_edit_badge,
    paint_glyph_badge, paint_label_strip, paint_review_badge, shown_document_id, take_review_key,
    BadgeSlots, Corner, EditBadge, FilmstripItem, LibraryAsset, LibraryAssetId, BADGE_EDGE,
    MIN_BADGE_TILE_WIDTH,
};
use crate::ui::swipe::Swipe;
use crate::ui::{photo_contents, photo_flight};
use eframe::egui::{self, Align2, Color32, FontId, Sense, Stroke, StrokeKind, Ui};
use moduwu_design::ScrollFade;
use std::collections::HashSet;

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

/// Opens the photo before or after the open one, or the one opening, as the
/// library shows them: for the previous and next photo keys and a swipe
/// across the photo.
pub(crate) fn open_adjacent_photo(
    ctx: &egui::Context,
    app: &mut CalibRawApp,
    forward: bool,
    frame: &eframe::Frame,
) {
    // The media-library photo the platform is still handing over, which
    // the next tap or swipe replaces, comes before any load.
    let shown = match &app.android.library_open {
        Some(open) => {
            let photo = open.next.as_ref().unwrap_or(&open.requested);
            Some(LibraryAssetId::Android {
                raw_uri: photo.raw_uri.clone(),
                copy: photo.copy,
            })
        }
        None => shown_document_id(app),
    };
    let Some(shown) = shown else {
        return;
    };
    // Cloned to let go of the library before the photo opens.
    if let Some(asset) = app.library.adjacent_library_asset(&shown, forward).cloned() {
        open_library_asset(ctx, app, asset, frame);
    }
}

/// Opens the photo that a `swipe` across the photo asks for, on phones and
/// tablets. On a desktop the drag was a mouse's, which turns nothing here.
pub(crate) fn follow_touch_swipe(
    ctx: &egui::Context,
    app: &mut CalibRawApp,
    swipe: Option<Swipe>,
    frame: &eframe::Frame,
) {
    if let Some(swipe) = swipe.filter(|_| app.caps().is_mobile()) {
        open_adjacent_photo(ctx, app, swipe.forward(), frame);
    }
}

/// Opens `asset` from Develop: a folder photo at the current zoom and
/// position. The photo fades in where the last one was
/// ([`photo_flight::switch`]).
fn open_library_asset(
    ctx: &egui::Context,
    app: &mut CalibRawApp,
    asset: LibraryAsset,
    frame: &eframe::Frame,
) {
    app.switch_to_photo(asset.locator, frame);
    // Unless the photo was open already or something kept it from opening.
    if photo_contents::loading(app) {
        photo_flight::switch(ctx);
    }
}

impl Develop {
    /// The previous and next photo keys (← and → by default) open those
    /// photos; rating and flag keys change the open photo, and with Shift also
    /// open the next one. The clipping key (J) shows or hides both clipping
    /// indicators, the focus key (K) the focus, the backdrop key (B) switches to the next preview
    /// background, the Compare key (`\`) switches Compare on or off, and
    /// the layout keys (Y, Shift+Y, Alt+Y) show Side by side, Split view and
    /// Side by side top and bottom, or switch Compare off again. In Retouch,
    /// the next-source key (`/`) makes the latest Clone or Heal stroke again
    /// from the next source found for it. In Crop, the overlay keys (O and
    /// Shift+O) show the next overlay over the crop and turn it. The Full
    /// screen key (F) turns Full screen on or off, and Escape ends it. While
    /// a brush is in use, the brush keys (`[`, `]` and Shift with them) and
    /// the digits change its size, feather and opacity in place of the rating
    /// keys.
    /// A controller's triggers open the previous and next photo wherever the
    /// focus is, unless a text field, dialog or menu has the keyboard.
    pub(crate) fn handle_gamepad_commands(
        context: &egui::Context,
        app: &mut CalibRawApp,
        frame: &mut eframe::Frame,
        commands: &[GamepadCommand],
    ) {
        if commands.is_empty() || app.shortcut_focus(context).is_none() {
            return;
        }
        for command in commands {
            let forward = *command == GamepadCommand::NextPhoto;
            open_adjacent_photo(context, app, forward, frame);
        }
    }

    pub(crate) fn handle_shortcuts(
        context: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        // Only typing in a text field stops these keys. A focused control
        // keeps the keys that move and edit (`KeyFocus::Control`).
        let Some(focus) = app.shortcut_focus(context) else {
            return;
        };
        app.handle_brush_keys(context, focus);
        if app.ui.sidebar_tab == SidebarTab::Inpainting
            && Self::handle_stroke_keys(context, app, focus)
        {
            return;
        }
        if app.full_screen()
            && focus == KeyFocus::Photo
            && context
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            app.set_full_screen(false);
            return;
        }

        if let Some(key) = take_review_key(context, &app.preferences.shortcuts, focus) {
            if let Some(asset) = current_photo_asset(app) {
                app.review_photos_from_keyboard(vec![asset], key.change);
                if key.advance {
                    open_adjacent_photo(context, app, true, frame);
                }
            }
            return;
        }

        let shortcuts = &app.preferences.shortcuts;
        let browse: &[ShortcutAction] = if crate::ui::preview::arrows_pan_photo(context) {
            &[]
        } else {
            &[ShortcutAction::PreviousPhoto, ShortcutAction::NextPhoto]
        };
        let pressed = context.input_mut(|input| {
            shortcuts.take(
                input,
                &[
                    ShortcutAction::ToggleClipping,
                    ShortcutAction::FocusOverlay,
                    ShortcutAction::NextPreviewBackground,
                    ShortcutAction::Compare,
                    ShortcutAction::CompareSideBySide,
                    ShortcutAction::CompareSplit,
                    ShortcutAction::CompareTopBottom,
                    ShortcutAction::NextRetouchSource,
                    ShortcutAction::NextCropOverlay,
                    ShortcutAction::TurnCropOverlay,
                    ShortcutAction::ShowHistory,
                    ShortcutAction::ShowInfo,
                    ShortcutAction::NewSnapshot,
                    ShortcutAction::FullScreen,
                ]
                .iter()
                .chain(browse)
                .copied()
                .collect::<Vec<_>>(),
                focus,
            )
        });
        match pressed {
            Some(ShortcutAction::ToggleClipping) => {
                let state = &mut app.preview.clipping;
                let show = !(state.shadows || state.highlights);
                state.shadows = show;
                state.highlights = show;
            }
            Some(ShortcutAction::FocusOverlay) => {
                let shown = &mut app.preview.focus_overlay.shown;
                *shown = !*shown;
            }
            Some(ShortcutAction::NextPreviewBackground) => {
                app.set_preview_backdrop(app.preferences.preview_backdrop.next());
            }
            Some(ShortcutAction::ShowHistory) => {
                app.toggle_develop_side_panel(SidePanelTab::History);
            }
            Some(ShortcutAction::ShowInfo) => {
                app.toggle_develop_side_panel(SidePanelTab::Info);
            }
            Some(ShortcutAction::NewSnapshot) => {
                app.dispatch_action(AppAction::NewSnapshot);
            }
            Some(ShortcutAction::FullScreen) => app.toggle_full_screen(),
            // Like the Compare button, which needs a preview to compare.
            Some(ShortcutAction::Compare) if app.preview.gpu_pipeline.is_some() => {
                app.toggle_compare();
            }
            Some(ShortcutAction::CompareSideBySide) if app.preview.gpu_pipeline.is_some() => {
                app.toggle_compare_layout(
                    CompareLayout::SideBySide,
                    Some(CompareOrientation::LeftRight),
                );
            }
            Some(ShortcutAction::CompareSplit) if app.preview.gpu_pipeline.is_some() => {
                app.toggle_compare_layout(CompareLayout::Split, None);
            }
            Some(ShortcutAction::CompareTopBottom) if app.preview.gpu_pipeline.is_some() => {
                app.toggle_compare_layout(
                    CompareLayout::SideBySide,
                    Some(CompareOrientation::TopBottom),
                );
            }
            Some(ShortcutAction::NextRetouchSource)
                if app.ui.sidebar_tab == SidebarTab::Inpainting =>
            {
                app.switch_to_next_retouch_source(frame);
            }
            Some(ShortcutAction::NextCropOverlay) if app.ui.sidebar_tab == SidebarTab::Crop => {
                app.show_next_crop_overlay();
            }
            Some(ShortcutAction::TurnCropOverlay) if app.ui.sidebar_tab == SidebarTab::Crop => {
                app.turn_crop_overlay();
            }
            Some(ShortcutAction::PreviousPhoto) => open_adjacent_photo(context, app, false, frame),
            Some(ShortcutAction::NextPhoto) => open_adjacent_photo(context, app, true, frame),
            _ => {}
        }
    }

    /// Select All selects the Retouch tool's strokes and Delete deletes the
    /// selected ones. Returns whether a key was taken.
    fn handle_stroke_keys(context: &egui::Context, app: &mut CalibRawApp, focus: KeyFocus) -> bool {
        // Full screen shows neither the history nor the strokes.
        if app.full_screen() || app.inpaint_processing() || app.inpaint_tool_strokes().is_empty() {
            return false;
        }
        let mut actions = vec![ShortcutAction::SelectAll];
        if !app.inpaint.selected_strokes.is_empty() {
            actions.push(ShortcutAction::Delete);
        }
        let shortcuts = &app.preferences.shortcuts;
        match context.input_mut(|input| shortcuts.take(input, &actions, focus)) {
            Some(ShortcutAction::SelectAll) => app.select_all_inpaint_strokes(),
            Some(ShortcutAction::Delete) => app.delete_selected_inpaint_strokes(),
            _ => return false,
        }
        true
    }

    /// Where the filmstrip toggle shows at the bottom right of the central
    /// `panel`.
    pub(crate) fn filmstrip_toggle_rect(panel: egui::Rect) -> egui::Rect {
        let size = moduwu_design::toolbar_icon_size();
        let margin = moduwu_design::SPACE_SM;
        egui::Rect::from_min_size(
            panel.right_bottom() - size - egui::vec2(margin, margin),
            size,
        )
    }

    /// Shows or hides the filmstrip: a neutral toggle at the bottom right of
    /// the photo `canvas`, on the filmstrip's edge whether it is open or not.
    pub(crate) fn show_filmstrip_toggle(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        canvas: egui::Rect,
    ) {
        let size = moduwu_design::toolbar_icon_size();
        let origin = Self::filmstrip_toggle_rect(canvas).min;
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
        // Like the photo, the filmstrip is a key surface: the previous and
        // next photo keys browse it.
        let strip = ui.max_rect().intersect(ui.clip_rect());
        crate::ui::keyboard_focus::surface(
            ui,
            crate::ui::keyboard_focus::FocusRegion::Filmstrip,
            egui::Id::new("filmstrip-key-surface"),
            strip,
            tr("Filmstrip"),
        );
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
    let active_id = shown_document_id(app);
    let reference = app
        .compare
        .reference()
        .map(|reference| reference.asset().clone());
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
    let mut compare_action = None;
    let mut protected_indices = HashSet::new();
    let mut cards_width = 0.0;
    let filmstrip_cards = filmstrip
        .iter()
        .map(|&index| {
            // Every card keeps room for one column of badges.
            let width =
                (app.library.filmstrip_item_aspect(index) * card_height).max(MIN_BADGE_TILE_WIDTH);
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
        // the edge fade still shows that more photos follow. egui's own
        // fade stays off as the theme set it.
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
            .show_viewport_faded(ui, |ui, viewport| {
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
                    let reference = reference.as_ref() == Some(&item.asset.id);
                    let always_name = app.preferences.always_show_thumbnail_details;
                    let response =
                        filmstrip_thumbnail(ui, &item, rect, active, reference, always_name);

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
                        ui.separator();
                        if let Some(action) = crate::ui::compare::filmstrip_compare_item(
                            ui,
                            reference,
                            app.preview.gpu_pipeline.is_some(),
                        ) {
                            compare_action = Some((action, item.clone()));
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
    if let Some((action, item)) = compare_action {
        crate::ui::compare::apply_filmstrip_compare(app, action, &item);
    }
    if let Some(asset) = open_asset {
        open_library_asset(ui.ctx(), app, asset, frame);
    }
}

fn filmstrip_thumbnail(
    ui: &mut Ui,
    item: &FilmstripItem,
    rect: egui::Rect,
    active: bool,
    reference: bool,
    always_name: bool,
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

    let name = photo_name(&item.asset.locator);
    filmstrip_name_hover_overlay(ui, &response, rect, &name, always_name);
    let label = item.asset.metadata.review.label;
    paint_label_strip(&painter, rect, card_radius, label);
    let response = response.on_hover_text(name);
    // In priority order: the Compare reference, the edit mark, the copy's
    // number, then the review badges. The file format shows in the name strip instead.
    let mut badges = BadgeSlots::new(rect);
    if reference {
        paint_reference_badge(ui, &mut badges);
    }
    paint_edit_badge(
        ui,
        &mut badges,
        EditBadge {
            edited: item.asset.metadata.edited,
            stale: item.developed_thumbnail_pending,
        },
    );
    paint_copy_badge(ui, &mut badges, item.asset.virtual_copy());
    if !response.hovered() {
        paint_review_badge(ui, &mut badges, item.asset.metadata.review);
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

    response
}

/// Marks the photo Compare compares with: its icon on a badge in the
/// thumbnail's upper left corner.
fn paint_reference_badge(ui: &Ui, badges: &mut BadgeSlots) {
    if let Some(slot) = badges.place(Corner::TopLeft, BADGE_EDGE) {
        paint_glyph_badge(ui.painter(), slot, crate::ui::compare::REFERENCE_ICON);
    }
}

/// While the pointer is on a thumbnail, or at all times with `always`, its
/// name runs along a dark strip at the thumbnail's lower edge, ellipsized to
/// fit; the tooltip has it whole.
fn filmstrip_name_hover_overlay(
    ui: &Ui,
    response: &egui::Response,
    rect: egui::Rect,
    name: &str,
    always: bool,
) {
    let hover_progress = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("overlay"),
        response.hovered() || always,
        crate::ui::guide::motion::seconds(ui.ctx(), FILMSTRIP_HOVER_ANIMATION_SECONDS),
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
