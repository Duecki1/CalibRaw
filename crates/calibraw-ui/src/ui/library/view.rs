use super::*;
use crate::app::AppTab;
use crate::i18n::{tr, tr_fmt};
use crate::ui::guide::{anchors, Anchor};
use crate::ui::photo_flight::{self, PhotoTile};
use moduwu_design::{ButtonKind, Icon, Metrics, ScrollFade};

pub(crate) struct Library;

impl Library {
    pub(crate) fn show_folder_sidebar(ui: &mut Ui, app: &mut CalibRawApp) {
        crate::ui::keyboard_focus::ui_region(
            ui,
            crate::ui::keyboard_focus::FocusRegion::Navigation,
        );
        let action_in_progress = sources::local_action_in_progress(app);
        let folders_available = sources::local_folders_available(app);
        let can_create_folder = sources::can_create_local_folder(app);
        let mut requested_toolbar_action = None;

        let caps = app.caps();
        let button_size = egui::Vec2::splat(if caps.is_mobile() {
            48.0
        } else {
            Metrics::of(ui.ctx()).control_height
        });
        moduwu_design::toolbar_row(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if moduwu_design::ghost_icon_button(
                    ui,
                    Icon::Close,
                    button_size,
                    tr("Close folder sidebar"),
                )
                .clicked()
                {
                    app.set_library_folder_sidebar_open(false);
                }
                let more = moduwu_design::ghost_icon_button(
                    ui,
                    Icon::More,
                    button_size,
                    tr("More actions"),
                );
                moduwu_design::dropdown_menu(&more, |ui| {
                    moduwu_design::menu_title(ui, tr("Folders"));
                    for (enabled, label, icon, action) in [
                        (
                            can_create_folder,
                            tr("Create folder here"),
                            egui_phosphor::bold::FOLDER_PLUS,
                            LocalFolderToolbarAction::New,
                        ),
                        (
                            folders_available,
                            tr("Refresh folders"),
                            egui_phosphor::bold::ARROW_CLOCKWISE,
                            LocalFolderToolbarAction::Refresh,
                        ),
                    ] {
                        if ui
                            .add_enabled(
                                enabled && !action_in_progress,
                                moduwu_design::MenuItem::new(label).icon(icon),
                            )
                            .clicked()
                        {
                            requested_toolbar_action = Some(action);
                            ui.close();
                        }
                    }
                    if let Some(folder) = app.library.shown_folder() {
                        if pin_menu_item(ui, &app.library.pinned, &folder) {
                            app.library.toggle_pinned_folder(folder);
                        }
                    }
                });
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    moduwu_design::toolbar_title(ui, tr("Folders"));
                });
            });
        });
        if caps.has_folders() {
            let add = ui.add_enabled_ui(!action_in_progress, |ui| {
                moduwu_design::labelled_icon_button(
                    ui,
                    ButtonKind::Secondary,
                    Some(Icon::Folder),
                    tr("Open folder"),
                    Some(ui.available_width()),
                )
            });
            if add.inner.clicked() {
                app.open_library_folder_dialog();
            }
            ui.add_space(moduwu_design::SPACE_XS);
        }
        moduwu_design::section_divider(ui);
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .show(ui, |ui| {
                ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);
                // Scrolling can round its contents wider than the docked panel.
                let rect = ui.available_rect_before_wrap();
                let mut scroll_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                egui::ScrollArea::vertical()
                    .id_salt("library-folder-sidebar-content")
                    .auto_shrink([false, false])
                    .show_faded(&mut scroll_ui, |ui| {
                        sources::show_local_folder_tree(ui, app, action_in_progress);
                    });
                ui.advance_cursor_after_rect(rect);
            });

        anchors::mark(ui, Anchor::LibraryFolders, ui.min_rect());
        if let Some(action) = requested_toolbar_action {
            sources::apply_local_toolbar_action(app, action, ui.ctx());
        }
        sources::show_sidebar_dialogs(ui, app);
    }

    pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        app.library.resume_thumbnail_decoding();
        app.library.poll(ui.ctx());
        app.run_library_developed_renders();

        let caps = app.caps();
        // A phone opens Folders as a page; the desktop shell shows a column.
        if app.folders_page_open() {
            Self::show_folder_sidebar(ui, app);
            sources::show_page_dialogs(ui, app);
            return;
        }

        let mut open_asset: Option<LibraryAsset> = None;
        let mut opened_tile = None;
        let mut library_action = None;

        if app.library.quick_preview_open() {
            app.library
                .follow_document(super::review::shown_document_id(app));
            let visible = app.library.visible_entry_indices();
            show_quick_preview(ui, app, visible, &mut open_asset, &mut library_action);
            app.library.request_focus_work(ui.ctx());
            if let Some(action) = library_action {
                apply_library_action(ui, app, frame, action);
            }
            sources::show_page_dialogs(ui, app);
            show_library_action_overlays(ui, app, frame);
            if let Some(asset) = open_asset {
                app.open_photo(asset.locator, frame);
            }
            return;
        }

        let in_linked_folder = app.library.linked_folder_label().is_some();
        let phone = app.shell() == crate::ui::layout::Shell::Phone;
        // The desktop shell's top bar has the header and chose this frame.
        let narrow = if phone {
            narrow_library(ui.available_width())
        } else {
            library_toolbar_narrow(ui.ctx())
        };
        // A phone's narrow library moves search and Sort & filter from the
        // header into a bar at the bottom, beside Add photos.
        let bottom_bar = caps.has_media_library() && narrow && phone;
        show_grid_header(ui, app, narrow, bottom_bar);
        app.library
            .follow_document(super::review::shown_document_id(app));
        let visible = app.library.visible_entry_indices();
        app.library.retain_visible_selection(&visible);
        if app.library.photo_filter.active() {
            ui.horizontal_wrapped(|ui| {
                ui.weak(tr_fmt(
                    "Showing {count} of {photo_count} · {summary}",
                    &[
                        ("count", &visible.len()),
                        ("photo_count", &app.library.photo_count()),
                        ("summary", &app.library.photo_filter.summary()),
                    ],
                ));
                if moduwu_design::labelled_icon_button(
                    ui,
                    ButtonKind::Ghost,
                    None,
                    tr("Clear filters"),
                    None,
                )
                .clicked()
                {
                    app.library.photo_filter = LibraryPhotoFilter::default();
                }
            });
        }

        ui.add_space(moduwu_design::SPACE_XS);

        // Whether an empty state offers Add photos, which then replaces the
        // floating one.
        let mut empty_adds_photos = false;
        if app.library.location.is_none() {
            if caps.has_folders() {
                if show_library_empty_state(
                    ui,
                    tr("Build your photo library"),
                    tr("Choose a folder to browse its photos."),
                    Some((Some(Icon::Folder), tr("Open folder"))),
                )
                .is_some_and(|response| response.clicked())
                {
                    app.open_library_folder_dialog();
                }
            } else {
                let action = show_library_empty_state(
                    ui,
                    tr("Your library is ready"),
                    tr("Import photos to start editing."),
                    Some((Some(Icon::Plus), tr("Add photos"))),
                );
                empty_adds_photos = true;
                if let Some(response) = action {
                    add_photos_menu(&response, app, frame);
                }
            }
        } else if app.library.scanning && !app.library.catalog_ready {
            show_library_loading_state(ui, tr("Loading photos…"));
        } else if app.library.catalog_ready && app.library.entries.is_empty() {
            empty_adds_photos = show_folder_without_photos(ui, app, frame);
        } else if visible.is_empty()
            && app.library.photo_filter.possibly_soft()
            && app.library.focus_progress(false).is_some()
        {
            // None found yet.
            show_library_loading_state(ui, tr("Checking the focus…"));
        } else if visible.is_empty() {
            if show_library_empty_state(
                ui,
                tr("No matching photos"),
                tr("Change the filename or the filters to show more photos."),
                Some((None, tr("Clear search & filters"))),
            )
            .is_some_and(|response| response.clicked())
            {
                app.library.clear_search();
                app.library.photo_filter = LibraryPhotoFilter::default();
            }
        } else {
            let clearance = if caps.has_media_library() && !app.library.is_selecting() {
                bottom_actions_clearance(ui, bottom_bar)
            } else {
                0.0
            };
            show_thumbnail_grid(
                ui,
                app,
                visible,
                clearance,
                &mut open_asset,
                &mut opened_tile,
                &mut library_action,
            );
        }

        app.library.request_focus_work(ui.ctx());

        show_library_selection_action_bar(ui, app, &mut library_action);

        if let Some(action) = library_action {
            apply_library_action(ui, app, frame, action);
        }

        sources::show_page_dialogs(ui, app);
        show_library_action_overlays(ui, app, frame);

        if caps.has_media_library() && !app.library.is_selecting() {
            let add_photos = !empty_adds_photos;
            if bottom_bar {
                // Hidden while there is nothing to search; kept when a search
                // or filter hides every photo.
                let search = app.library.location.is_some() && !app.library.entries.is_empty();
                show_bottom_bar(ui, app, frame, search, add_photos, in_linked_folder);
            } else if add_photos {
                show_add_photos_action(ui, app, frame, in_linked_folder);
            }
        }
        if let Some(asset) = open_asset {
            if caps.has_media_library() {
                app.library.clear_selection();
            }
            app.open_photo(asset.locator, frame);
            // Unless something kept the photo from opening.
            if app.ui.active_tab == AppTab::Develop {
                photo_flight::launch(ui.ctx(), opened_tile);
            }
        }
    }
}

/// The floating Add photos action of media-library platforms, in the
/// bottom-right corner: primary unless the library shows a linked folder,
/// where importing copies photos into a folder kept elsewhere.
fn show_add_photos_action(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame, linked: bool) {
    let margin = Metrics::of(ui.ctx()).floating_action_margin;
    let bounds = ui.max_rect().shrink(margin);
    let mut action = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bounds)
            .layout(egui::Layout::right_to_left(egui::Align::Max)),
    );
    let kind = if linked {
        ButtonKind::Secondary
    } else {
        ButtonKind::Primary
    };
    let response = add_photos_button(&mut action, kind, true);
    add_photos_menu(&response, app, frame);
}

/// The Add photos button, as large as a field: the library's main action
/// on media-library platforms.
fn add_photos_button(ui: &mut Ui, kind: ButtonKind, labelled: bool) -> egui::Response {
    if labelled {
        moduwu_design::large_labelled_icon_button(
            ui,
            kind,
            Some(Icon::Plus),
            tr("Add photos"),
            None,
        )
    } else {
        moduwu_design::large_icon_button(ui, kind, Icon::Plus, tr("Add photos"))
    }
}

/// Narrowest the bottom bar's search gets before Add photos gives up its
/// label for it.
const MIN_BOTTOM_BAR_SEARCH_WIDTH: f32 = 100.0;

/// Width below which a phone's library header has no room for search and
/// the View and Sort & filter menus beside the title.
const NARROW_LIBRARY_WIDTH: f32 = 660.0;

fn narrow_library(width: f32) -> bool {
    width < NARROW_LIBRARY_WIDTH
}

/// Vertical space between the bottom bar's frame and its controls.
pub(super) const BOTTOM_BAR_INNER_MARGIN_Y: i8 = 4;

/// Order of the library's bars at the bottom, below dialogs and menus. Within
/// one order egui puts the area that reappeared last on top, and an action
/// that ends the selection brings a bar back after its dialog opened.
pub(super) const BOTTOM_BAR_ORDER: egui::Order = egui::Order::Middle;

/// Height the bottom bar, or the floating Add photos action without one,
/// covers at the bottom of the library, which the grid leaves free at the
/// end of its scrolling content.
fn bottom_actions_clearance(ui: &Ui, bottom_bar: bool) -> f32 {
    let frame = if bottom_bar {
        2.0 * f32::from(BOTTOM_BAR_INNER_MARGIN_Y)
    } else {
        0.0
    };
    moduwu_design::labelled_icon_button_height(ui.ctx())
        + frame
        + 2.0 * Metrics::of(ui.ctx()).floating_action_margin
}

/// The bar at the bottom of a phone's narrow library, within reach of the
/// thumb: the filename `search` with Sort & filter, and `add_photos`. It
/// stays above the on-screen keyboard while the search is typed into, and
/// gives way to the selection bar while selecting.
fn show_bottom_bar(
    ui: &Ui,
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
    search: bool,
    add_photos: bool,
    linked: bool,
) {
    if !search && !add_photos {
        return;
    }
    let margin = Metrics::of(ui.ctx()).floating_action_margin;
    let bounds = ui.max_rect();
    let bottom = bounds
        .bottom()
        .min(moduwu_design::unobscured_content_rect(ui.ctx()).bottom());
    let inner_margin =
        egui::Margin::symmetric(moduwu_design::SPACE_SM as i8, BOTTOM_BAR_INNER_MARGIN_Y);
    let inner_width = (bounds.width() - 2.0 * margin - inner_margin.sum().x + 2.0).max(1.0);
    let bar = egui::Area::new(egui::Id::new("library-bottom-bar"))
        .order(BOTTOM_BAR_ORDER)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(bounds.center().x, bottom - margin))
        .movable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(inner_margin)
                .show(ui, |ui| {
                    ui.set_width(inner_width);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = moduwu_design::SPACE_SM;
                        if add_photos {
                            let kind = if linked {
                                ButtonKind::Secondary
                            } else {
                                ButtonKind::Primary
                            };
                            let gap = ui.spacing().item_spacing.x;
                            let button = moduwu_design::labelled_icon_button_height(ui.ctx());
                            let label_room = ui.available_width()
                                - moduwu_design::labelled_icon_button_width(ui, tr("Add photos"))
                                - 2.0 * gap
                                - button;
                            let labelled = !search || label_room >= MIN_BOTTOM_BAR_SEARCH_WIDTH;
                            let response = add_photos_button(ui, kind, labelled);
                            add_photos_menu(&response, app, frame);
                        }
                        if search {
                            show_sort_filter_button(ui, app);
                            let width = ui.available_width().max(1.0);
                            show_filename_search(ui, app, width);
                        }
                    });
                });
        });
    crate::ui::keyboard_focus::region(
        ui.ctx(),
        crate::ui::keyboard_focus::FocusRegion::BottomBar,
        bar.response.rect,
    );
}

/// The Sort & filter button of a narrow library, whose menu also holds the
/// View options.
fn show_sort_filter_button(ui: &mut Ui, app: &mut CalibRawApp) {
    let mut sort = app.library.sort_order();
    let mut view = app.library.view();
    let mut filter = app.library.photo_filter.clone();
    let mut stack = app.library.stacks_raw_companions();
    sort_filter_popup(
        ui,
        &mut sort,
        &mut filter,
        &|equipment| app.library.equipment_names(equipment),
        &mut stack,
        SortFilterButton::Icon(&mut view),
    );
    app.set_library_sort_order(sort);
    app.set_library_view(view);
    app.library.photo_filter = filter;
    app.set_library_stack_raw_companions(stack);
}

/// What Add photos, `response`, does: import (copy) photos, or link a
/// folder where the platform can, chosen in a sheet; with nothing to choose
/// it imports at once. Link a folder also stays in the Folders sheet.
fn add_photos_menu(response: &egui::Response, app: &mut CalibRawApp, frame: &eframe::Frame) {
    if !app.caps().linked_folders {
        if response.clicked() {
            app.open_file_dialog(frame);
        }
        return;
    }
    moduwu_design::dropdown_menu(response, |ui| {
        moduwu_design::menu_title(ui, tr("Add photos"));
        if ui
            .add(
                moduwu_design::MenuItem::new(tr("Import photos"))
                    .icon(egui_phosphor::bold::DOWNLOAD_SIMPLE),
            )
            .on_hover_text(tr("Copy photos into the library"))
            .clicked()
        {
            app.open_file_dialog(frame);
            ui.close();
        }
        if ui
            .add(
                moduwu_design::MenuItem::new(tr("Link a folder"))
                    .icon(egui_phosphor::bold::FOLDER_OPEN),
            )
            .on_hover_text(tr("Edit photos where they are"))
            .clicked()
        {
            app.library.media.link_dialog = true;
            ui.close();
        }
    });
}

/// Narrowest desktop-shell top bar that holds the library's search and its
/// Size and Sort & filter menus beside the tabs and the title; a narrower
/// one leaves search and Sort & filter to a row above the grid.
const NARROW_LIBRARY_TOOLBAR_WIDTH: f32 = 900.0;

fn library_toolbar_narrow_id() -> egui::Id {
    egui::Id::new("library-toolbar-narrow")
}

impl Library {
    /// The library's start of the desktop shell's top bar, after the tabs in
    /// a left-to-right row: the folder sidebar toggle while the column is
    /// closed, then the folder's title, which ellipsizes in what is left.
    pub(crate) fn show_toolbar_title(ui: &mut Ui, app: &mut CalibRawApp, icon_edge: egui::Vec2) {
        show_folder_sidebar_toggle(ui, app, icon_edge);
        let title = library_header_title(app);
        // Strong body text, like Develop's photo name in the same bar.
        show_header_title(ui, app, egui::RichText::new(&title).strong(), &title);
    }

    /// The library's controls at the end of the desktop shell's top bar, a
    /// right-to-left row, rightmost first: Refresh, Select, Quick preview, then
    /// the Sort & filter and Size menus and search where the bar is `toolbar_width`
    /// wide enough ([`NARROW_LIBRARY_TOOLBAR_WIDTH`]). `title_room` is what
    /// the row keeps free for the tabs before the title.
    pub(crate) fn show_toolbar_controls(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        toolbar_width: f32,
        icon_edge: egui::Vec2,
        title_room: f32,
    ) {
        let narrow = toolbar_width < NARROW_LIBRARY_TOOLBAR_WIDTH;
        // The grid, drawn after the bar this frame, puts what the bar leaves
        // out in a row of its own.
        ui.ctx()
            .data_mut(|data| data.insert_temp(library_toolbar_narrow_id(), narrow));
        // The desktop shell has Settings in the bar, which leaves Refresh as
        // More's only item: a button of its own.
        let refresh = ui
            .add_enabled_ui(
                app.library.location.is_some() && !app.library.scanning,
                |ui| {
                    moduwu_design::ghost_icon_button(
                        ui,
                        egui_phosphor::bold::ARROW_CLOCKWISE,
                        icon_edge,
                        tr("Refresh library"),
                    )
                },
            )
            .inner;
        if refresh.clicked() {
            app.library.refresh(ui.ctx());
        }
        show_header_controls(ui, app, icon_edge, narrow, false, title_room);
    }
}

/// Whether the desktop shell's top bar left search and Sort & filter out
/// this frame ([`Library::show_toolbar_controls`]).
fn library_toolbar_narrow(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(library_toolbar_narrow_id()))
        .unwrap_or(false)
}

/// Opens the folder sidebar, shown while it is closed.
fn show_folder_sidebar_toggle(ui: &mut Ui, app: &mut CalibRawApp, size: egui::Vec2) {
    if app.library.folder_sidebar_open() {
        return;
    }
    let toggle = moduwu_design::ghost_icon_button(ui, Icon::Panel, size, tr("Open folder sidebar"));
    anchors::mark(ui, Anchor::LibraryFolders, toggle.rect);
    if toggle.clicked() {
        app.set_library_folder_sidebar_open(true);
    }
}

/// Select and Quick preview, unless it is `quick_preview_in_more`
/// ([`quick_preview_in_more`]), then search and the View and Sort & filter menus
/// unless the header is `narrow`, in a right-to-left row whose start keeps
/// `title_room` free. Buttons without a label are `toolbar_size`.
fn show_header_controls(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    toolbar_size: egui::Vec2,
    narrow: bool,
    quick_preview_in_more: bool,
    title_room: f32,
) {
    let has_location = app.library.location.is_some();
    let mobile = app.caps().is_mobile();
    if has_location {
        let selecting = app.library.is_selecting();
        let quick_preview = app.library.quick_preview_open();
        // Quick preview has no tiles to select.
        if ui
            .add_enabled_ui(!app.library.entries.is_empty() && !quick_preview, |ui| {
                if mobile {
                    // Beside Size and Sort & filter it is as large as
                    // they are; a narrow header holds icons only.
                    let button = if narrow {
                        moduwu_design::labelled_icon_button
                    } else {
                        moduwu_design::large_labelled_icon_button
                    };
                    button(
                        ui,
                        if selecting {
                            ButtonKind::Selected
                        } else {
                            ButtonKind::Ghost
                        },
                        Some(Icon::Check),
                        tr("Select"),
                        None,
                    )
                } else {
                    moduwu_design::ghost_icon_toggle_button(
                        ui,
                        egui_phosphor::bold::CHECK_SQUARE_OFFSET,
                        selecting,
                        toolbar_size,
                        tr("Select photos"),
                    )
                }
            })
            .inner
            .clicked()
        {
            if selecting {
                app.library.clear_selection();
            } else {
                app.library.begin_selection();
            }
        }
        if !quick_preview_in_more {
            let enabled = !app.library.entries.is_empty();
            let open = ui
                .add_enabled_ui(enabled, |ui| {
                    if mobile {
                        moduwu_design::large_labelled_icon_button(
                            ui,
                            if quick_preview {
                                ButtonKind::Selected
                            } else {
                                ButtonKind::Ghost
                            },
                            Some(Icon::Eye),
                            tr("Quick preview"),
                            None,
                        )
                    } else {
                        let name = tr("Quick preview");
                        let shortcut = app
                            .preferences
                            .shortcuts
                            .label(crate::app::ShortcutAction::QuickPreview);
                        let tip = shortcut
                            .map_or_else(|| name.to_owned(), |keys| format!("{name} ({keys})"));
                        moduwu_design::ghost_icon_toggle_button(
                            ui,
                            Icon::Eye,
                            quick_preview,
                            toolbar_size,
                            &tip,
                        )
                    }
                })
                .inner;
            anchors::mark(ui, Anchor::LibraryQuickPreview, open.rect);
            if open.clicked() {
                if quick_preview {
                    app.library.close_quick_preview();
                } else {
                    app.open_quick_preview();
                }
            }
        }
    }

    if has_location && !narrow {
        let mut sort = app.library.sort_order();
        let mut view = app.library.view();
        let mut filter = app.library.photo_filter.clone();
        let mut stack = app.library.stacks_raw_companions();
        sort_filter_popup(
            ui,
            &mut sort,
            &mut filter,
            &|equipment| app.library.equipment_names(equipment),
            &mut stack,
            SortFilterButton::Labelled,
        );
        view_popup(ui, &mut view);
        app.set_library_sort_order(sort);
        app.set_library_view(view);
        app.library.photo_filter = filter;
        app.set_library_stack_raw_companions(stack);
        let width = ((ui.available_width() - title_room) * 0.52).clamp(128.0, 230.0);
        show_filename_search(ui, app, width);
    }
}

/// The library's header on a phone, where it stands in for the desktop
/// shell's top bar: the folder sidebar toggle, the title, Quick preview where it
/// fits ([`quick_preview_in_more`]), Select and More, then search and the View and
/// Sort & filter menus where the library is wide enough. A `narrow` library
/// puts search and Sort & filter in a second row, or leaves them to the
/// `bottom_bar`. The desktop shell has these in its top bar and shows only the
/// rows below them here.
fn show_grid_header(ui: &mut Ui, app: &mut CalibRawApp, narrow: bool, bottom_bar: bool) {
    let has_location = app.library.location.is_some();
    let phone = app.shell() == crate::ui::layout::Shell::Phone;
    if phone {
        show_phone_header_row(ui, app, narrow);
    }
    let search_row = has_location && narrow && !bottom_bar;
    if search_row {
        moduwu_design::toolbar_row(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                show_sort_filter_button(ui, app);
                let width = ui.available_width().max(1.0);
                show_filename_search(ui, app, width);
            });
        });
    }
    // The desktop shell's grid starts at the top of its surface unless a
    // row sits above it.
    if phone || search_row {
        moduwu_design::section_divider(ui);
    }
}

/// Narrowest phone header, in points, that holds the labelled Quick preview
/// button beside search and the other menus in every language: Ukrainian has
/// the longest labels, and at this width still leaves the title its ellipsis.
const QUICK_PREVIEW_HEADER_WIDTH: f32 = 860.0;

/// Whether a phone's header `width` points wide has no room for the Quick
/// preview button, so More has it. Only touch screens label the button.
fn quick_preview_in_more(app: &CalibRawApp, width: f32, narrow: bool) -> bool {
    narrow || (app.caps().is_mobile() && width < QUICK_PREVIEW_HEADER_WIDTH)
}

/// The first row of a phone's library header, with background tasks, and
/// Settings in More.
fn show_phone_header_row(ui: &mut Ui, app: &mut CalibRawApp, narrow: bool) {
    let title = library_header_title(app);
    let quick_preview_in_more = quick_preview_in_more(app, ui.available_width(), narrow);
    let toolbar_size = egui::Vec2::splat(if app.caps().is_mobile() {
        48.0
    } else {
        Metrics::of(ui.ctx()).control_height
    });
    moduwu_design::toolbar_row(ui, |ui| {
        show_folder_sidebar_toggle(ui, app, toolbar_size);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            app.show_background_tasks(ui);
            let more =
                moduwu_design::ghost_icon_button(ui, Icon::More, toolbar_size, tr("More actions"));
            if quick_preview_in_more {
                anchors::mark(ui, Anchor::LibraryQuickPreviewMenu, more.rect);
            }
            moduwu_design::dropdown_menu(&more, |ui| {
                use egui_phosphor::bold;
                use moduwu_design::MenuItem;
                moduwu_design::menu_title(ui, tr("Library"));
                if ui
                    .add_enabled(
                        app.library.location.is_some() && !app.library.scanning,
                        MenuItem::new(tr("Refresh library")).icon(bold::ARROW_CLOCKWISE),
                    )
                    .clicked()
                {
                    app.library.refresh(ui.ctx());
                    ui.close();
                }
                if quick_preview_in_more
                    && ui
                        .add_enabled(
                            !app.library.entries.is_empty(),
                            MenuItem::new(tr("Quick preview")).icon(Icon::Eye),
                        )
                        .clicked()
                {
                    app.open_quick_preview();
                    ui.close();
                }
                if ui
                    .add(MenuItem::new(tr("Settings")).icon(Icon::Gear))
                    .clicked()
                {
                    app.activate_tab(AppTab::Settings);
                    ui.close();
                }
            });
            show_header_controls(ui, app, toolbar_size, narrow, quick_preview_in_more, 0.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let text = egui::RichText::new(&title)
                    .strong()
                    .size(moduwu_design::PANEL_TITLE_TEXT_SIZE);
                show_header_title(ui, app, text, &title);
            });
        });
    });
}

fn show_filename_search(ui: &mut Ui, app: &mut CalibRawApp, width: f32) {
    use crate::app::ShortcutAction;
    // One ID keeps the draft and focus when the header changes rows.
    let id = egui::Id::new("library-filename-search");
    let focus_search = app.shortcut_focus(ui.ctx()).is_some_and(|focus| {
        ui.input(|input| {
            app.preferences
                .shortcuts
                .pressed(input, ShortcutAction::SearchFilenames, focus)
        })
    });
    let focused = ui.memory(|memory| memory.has_focus(id));
    let take_key =
        |key| focused && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
    let select_matches = take_key(egui::Key::Enter);
    let clear_search = take_key(egui::Key::Escape);
    let help = match app.preferences.shortcuts.label(ShortcutAction::SearchFilenames) {
        Some(shortcut) => tr_fmt(
            "Filter by filename. Separate names with commas and press Enter to select every match ({shortcut}).",
            &[("shortcut", &shortcut)],
        ),
        None => tr("Filter by filename. Separate names with commas and press Enter to select every match.").to_owned(),
    };
    let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
    let response = ui
        .add_sized(
            [width, height],
            moduwu_design::singleline_text_edit(app.library.search_query_mut())
                .id(id)
                .hint_text(format!(
                    "{} {}",
                    egui_phosphor::bold::MAGNIFYING_GLASS,
                    tr("Search")
                )),
        )
        .on_hover_text(help);
    anchors::mark(ui, Anchor::LibraryFind, response.rect);
    if focus_search {
        response.request_focus();
    }
    if select_matches {
        app.library.select_search_matches();
    }
    if clear_search {
        app.library.clear_search();
        response.surrender_focus();
    }
}

/// Narrowest the bar under a short header title gets while thumbnails load.
const HEADER_PROGRESS_MIN_WIDTH: f32 = 120.0;

/// Space between a header title and the bar under it.
const HEADER_PROGRESS_GAP: f32 = 4.0;

/// How long thumbnails load before the header shows their progress, in
/// seconds: a folder whose thumbnails are cached finishes sooner, and a bar
/// that flashes for a moment says nothing.
const HEADER_PROGRESS_DELAY: f64 = 1.5;

/// The longest gap, in seconds, between two frames that see thumbnails
/// loading for them to count as one load. Longer gaps (another tab, or no
/// load in between) start the delay again.
const HEADER_PROGRESS_FRAME_GAP: f64 = 0.5;

/// When the loading the header sees began and when it last saw it, in
/// `egui` input time (seconds).
#[derive(Clone, Copy)]
struct HeaderProgressSeen {
    since: f64,
    last: f64,
}

/// Whether thumbnails, loading this frame, have loaded long enough for the
/// header to show their progress ([`HEADER_PROGRESS_DELAY`]). Called only
/// while they load, every frame the header shows; it repaints often enough
/// meanwhile that a slow load keeps counting as one.
fn header_progress_due(ctx: &egui::Context) -> bool {
    let id = egui::Id::new("library-header-progress-seen");
    let now = ctx.input(|input| input.time);
    let seen = ctx.data_mut(|data| {
        let seen = data
            .get_temp::<HeaderProgressSeen>(id)
            .filter(|seen| now - seen.last <= HEADER_PROGRESS_FRAME_GAP)
            .map_or(
                HeaderProgressSeen {
                    since: now,
                    last: now,
                },
                |seen| HeaderProgressSeen { last: now, ..seen },
            );
        data.insert_temp(id, seen);
        seen
    });
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
        HEADER_PROGRESS_FRAME_GAP * 0.5,
    ));
    now - seen.since >= HEADER_PROGRESS_DELAY
}

/// The library's header title, `text` (plain `title`), ellipsized in what
/// is left of a left-to-right row. While thumbnails load, a progress bar
/// under it shows how far, within the row's height, so the grid below
/// stays put; its phase and percent show on hover.
fn show_header_title(ui: &mut Ui, app: &CalibRawApp, text: egui::RichText, title: &str) {
    let progress = thumbnail_progress(app);
    let Some((phase, fraction)) = progress.filter(|_| header_progress_due(ui.ctx())) else {
        ui.add(egui::Label::new(text).truncate())
            .on_hover_text(title);
        return;
    };
    let detail = format!("{phase} · {:.0}%", fraction * 100.0);
    let galley = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let room = ui.available_width().max(1.0);
    let width = galley.size().x.max(HEADER_PROGRESS_MIN_WIDTH).min(room);
    let height = galley.size().y + HEADER_PROGRESS_GAP + moduwu_design::PROGRESS_BAR_HEIGHT;
    let block = ui
        .allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = HEADER_PROGRESS_GAP;
                let label = ui.add(egui::Label::new(text).truncate());
                let bar = moduwu_design::progress_bar(ui, Some(fraction), &phase);
                label.union(bar)
            },
        )
        .inner;
    block.on_hover_text(format!("{title}\n{detail}"));
}

/// The background thumbnail work's phase ("Previews 12/113") and completed
/// fraction in `0..=1`, while there is some.
fn thumbnail_progress(app: &CalibRawApp) -> Option<(String, f32)> {
    let progress = app.library.thumbnail_background_progress()?;
    let counts: [(&str, &dyn std::fmt::Display); 2] = [
        ("completed", &progress.completed),
        ("total", &progress.total),
    ];
    let phase = match progress.stage {
        ThumbnailStage::Previews => tr_fmt("Previews {completed}/{total}", &counts),
        ThumbnailStage::Edits => tr_fmt("Edits {completed}/{total}", &counts),
        ThumbnailStage::Focus => tr_fmt("Focus {completed}/{total}", &counts),
    };
    let fraction = (progress.completed as f32 / progress.total.max(1) as f32).clamp(0.0, 1.0);
    Some((phase, fraction))
}

fn library_header_title(app: &CalibRawApp) -> String {
    let Some(name) = selected_library_folder_name(app) else {
        return tr("Library").to_owned();
    };
    let count = app.library.photo_count();
    if app.library.linked_folder_label().is_some() {
        format!("{} {name} ({count})", egui_phosphor::bold::LINK)
    } else {
        format!("{name} ({count})")
    }
}

/// What the library shows for a folder with no photos, or one it could not
/// read. Returns whether it offers Add photos.
fn show_folder_without_photos(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) -> bool {
    let caps = app.caps();
    if app.library.linked_folder_label().is_none() {
        if caps.has_folders() {
            show_library_empty_state(
                ui,
                tr("No photos here yet"),
                tr("Choose another folder in the sidebar or add RAW, JPEG or PNG photos to this folder."),
                None,
            );
            return false;
        }
        let action = show_library_empty_state(
            ui,
            tr("No photos here yet"),
            tr("Import photos to start editing."),
            Some((Some(Icon::Plus), tr("Add photos"))),
        );
        if let Some(response) = action {
            add_photos_menu(&response, app, frame);
        }
        return true;
    }
    let media = &app.library.media;
    if media.unavailable_roots.contains(&media.root) {
        if show_library_empty_state(
            ui,
            tr("This folder is not available"),
            tr("Reconnect its storage, then try again."),
            Some((None, tr("Try again"))),
        )
        .is_some_and(|response| response.clicked())
        {
            app.library.refresh(ui.ctx());
        }
        return false;
    }
    let folder = media.folder.as_str();
    // Shown subfolders have no photos either.
    let has_subfolders = !app.library.view().include_subfolders
        && media.trees.get(&media.root).is_some_and(|tree| {
            tree.folders
                .iter()
                .any(|child| android_folder_parent(&child.path) == folder)
        });
    if !has_subfolders {
        show_library_empty_state(
            ui,
            tr("No photos here yet"),
            tr("Photos added to this folder appear here."),
            None,
        );
        return false;
    }
    // Linking a parent of the photo folders looks like a failure otherwise.
    if show_library_empty_state(
        ui,
        tr("No photos in this folder"),
        tr("Open a subfolder to see its photos."),
        Some((None, tr("Show folders"))),
    )
    .is_some_and(|response| response.clicked())
    {
        let folder = folder.to_owned();
        app.library.media.shown_tree_mut().expanded.insert(folder);
        app.set_library_folder_sidebar_open(true);
    }
    false
}

fn selected_library_folder_name(app: &CalibRawApp) -> Option<String> {
    if app.caps().has_media_library() {
        let folder = app.library.media.folder.as_str();
        return Some(if folder.is_empty() {
            app.library
                .linked_folder_label()
                .unwrap_or(tr("All photos"))
                .to_owned()
        } else {
            folder.rsplit('/').next().unwrap_or(folder).to_owned()
        });
    }
    app.library.folder.as_deref().map(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string())
    })
}

/// How close to the grid's top or bottom edge a selecting drag scrolls it,
/// and how fast at the very edge, in points per second.
const DRAG_SCROLL_EDGE: f32 = 56.0;
const DRAG_SCROLL_SPEED: f32 = 900.0;

/// The justified thumbnail grid of the `visible` entries: opening, selecting,
/// keyboard moves, context menus and long-press drags.
fn show_thumbnail_grid(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    mut visible: Vec<usize>,
    // Space the last row scrolls clear of, for the bottom bar or the
    // floating Add photos action.
    bottom_clearance: f32,
    open_asset: &mut Option<LibraryAsset>,
    // The opened photo's tile, where it shows with its thumbnail.
    opened_tile: &mut Option<PhotoTile>,
    // Set from thumbnail context menus, which exist on desktop only.
    library_action: &mut Option<LibraryAction>,
) {
    let caps = app.caps();
    let available_height = ui.available_height().max(1.0);
    let gap = moduwu_design::SPACE_SM;
    // Touch layouts scroll under an overlay bar, as their platforms do. A
    // phone's edge-to-edge library lets the grid reach to the thumbnail gap
    // from the screen's edges; the desktop shell keeps it in its surface.
    let touch = Metrics::of(ui.ctx()).touch_layout;
    let edge_to_edge = app.shell() == crate::ui::layout::Shell::Phone;
    let column = ui.available_rect_before_wrap();
    let grid_rect = if edge_to_edge {
        let outset = (moduwu_design::content_margin(ui) as f32 - gap).max(0.0);
        column.expand2(egui::vec2(outset, 0.0))
    } else {
        column
    };
    let parent = ui;
    let mut grid_ui = parent.new_child(egui::UiBuilder::new().max_rect(grid_rect));
    if touch {
        grid_ui.spacing_mut().scroll = moduwu_design::overlay_scroll_style(&grid_ui);
    }
    if edge_to_edge {
        grid_ui.set_clip_rect(grid_rect.intersect(parent.ctx().content_rect()));
    }
    let ui = &mut grid_ui;
    // The grid takes its keys as a whole (`take_grid_key`), so its tiles take
    // no focus and the grid is one key surface.
    crate::ui::keyboard_focus::surface(
        ui,
        crate::ui::keyboard_focus::FocusRegion::Content,
        egui::Id::new("library-grid-key-surface"),
        grid_rect,
        tr("Photos"),
    );
    let view = app.library.view();
    let selecting = app.library.is_selecting();
    let active = app
        .library
        .active_asset_id()
        .filter(|_| app.library.shows_active_photo(caps))
        .cloned();
    let drag_selecting = app.library.drag_selecting();
    let touch_hold = moduwu_design::touch_hold(ui.ctx());
    // Touch shows no hover; its press must not grow a check under the finger.
    let pointer_hovers = caps.is_desktop() && !ui.input(|input| input.any_touches());
    let mut scroll_source = egui::scroll_area::ScrollSource::default();
    if drag_selecting {
        scroll_source.drag = egui::scroll_area::DragScroll::Never;
    }
    let mut protected_thumbnail_indices = HashSet::new();
    // A grid that reappears is put back on the photo it showed, laid out at
    // the width it had then; inside the area the width is known again.
    let pass_nr = ui.ctx().cumulative_pass_nr();
    let scanning = app.library.is_scanning();
    app.library.grid_anchor.begin_pass(pass_nr);
    let mut restore_offset = None;
    if let Some(width) = app.library.grid_anchor.restoring_width() {
        let (placements, _) = grid_layout(app, &visible, width, available_height, ui.ctx());
        restore_offset = app.library.grid_anchor.restore_offset(
            &placements,
            &visible,
            &app.library.entries,
            scanning,
        );
    }
    // Any use of the grid leaves it where the user has it. Read before the
    // area shows: a ScrollArea that scrolls clears the wheel delta it used
    // (egui 0.36.2 containers/scroll_area.rs, "Clear scroll delta so no
    // parent scroll will use it").
    let grid_used = ui.rect_contains_pointer(grid_rect)
        && ui.input(|input| input.smooth_scroll_delta.y != 0.0 || input.pointer.any_pressed());
    let mut grid_key_used = false;
    let mut scroll_area = egui::ScrollArea::vertical();
    if let Some(offset) = restore_offset {
        scroll_area = scroll_area.vertical_scroll_offset(offset);
    }
    scroll_area
        .max_height(available_height)
        .wheel_scroll_multiplier(egui::vec2(
            1.0,
            view.thumbnail_size.wheel_scroll_multiplier(),
        ))
        .scroll_source(scroll_source)
        .auto_shrink([false, false])
        .show_viewport_faded(ui, |ui, viewport| {
            // The viewport's width already excludes the solid scrollbar gutter.
            let available = ui.available_width().max(1.0);
            let (mut placements, mut grid_height) =
                grid_layout(app, &visible, available, available_height, ui.ctx());

            if let Some(focus) = app.shortcut_focus(ui.ctx()) {
                let from = app.library.active_position(&visible);
                let moves =
                    |step| grid_step_target(&placements, from, step, available_height) != from;
                if let Some(key) = take_grid_key(ui.ctx(), &app.preferences.shortcuts, focus, moves)
                {
                    grid_key_used = true;
                    apply_grid_key(
                        app,
                        key,
                        &visible,
                        &placements,
                        available_height,
                        open_asset,
                        library_action,
                    );
                    // A rating or flag can re-sort the photos.
                    visible = app.library.visible_entry_indices();
                    (placements, grid_height) =
                        grid_layout(app, &visible, available, available_height, ui.ctx());
                }
            }

            let reveal = app
                .library
                .take_reveal_active(&visible)
                .and_then(|position| placements.get(position).copied());
            let (content_rect, _) =
                ui.allocate_exact_size(egui::vec2(available, grid_height.max(1.0)), Sense::hover());
            ui.add_space(bottom_clearance);
            let correction = app.library.grid_anchor.note(
                state::GridPass {
                    placements: &placements,
                    visible: &visible,
                    viewport,
                    width: available,
                    pass_nr,
                },
                &app.library.entries,
                scanning,
            );
            if let Some(offset) = correction {
                // Where the restored offset was laid out for another width.
                let top = content_rect.min + egui::vec2(0.0, offset);
                ui.scroll_to_rect_animation(
                    egui::Rect::from_min_size(top, egui::Vec2::ZERO),
                    Some(egui::Align::Min),
                    egui::style::ScrollAnimation::none(),
                );
            }
            if let Some(rect) = reveal {
                // The reveal's animation must not be undone by the restore.
                if !viewport.contains_rect(rect) {
                    app.library.grid_anchor.end_restore();
                }
                ui.scroll_to_rect(rect.translate(content_rect.min.to_vec2()), None);
            }
            let preload_viewport = viewport.expand(600.0);
            let pointer = ui.input(|input| input.pointer.interact_pos());
            let mut drag_target = None;
            // The tiles in view, which a tutorial points at.
            let mut shown_tiles = egui::Rect::NOTHING;
            let (mut first_in_view, mut active_in_view) = (None, false);

            for (position, relative_rect) in placements.iter().copied().enumerate() {
                if !relative_rect.intersects(preload_viewport) {
                    continue;
                }
                let index = visible[position];
                protected_thumbnail_indices.insert(index);
                app.library.touch_and_request_thumbnail(index, ui.ctx());
                let in_view = relative_rect.intersects(viewport);
                if view.focus_crops {
                    app.library.want_focus_crop(index, in_view);
                }
                if !in_view {
                    continue;
                }
                let item_rect = relative_rect.translate(content_rect.min.to_vec2());
                shown_tiles = shown_tiles.union(item_rect);
                let entry = &app.library.entries[index];
                let asset_id = entry.asset.id.clone();
                if viewport.contains(relative_rect.center()) {
                    first_in_view = first_in_view.or(Some(index));
                    active_in_view |= app.library.active_asset_id() == Some(&asset_id);
                }
                let selected = app.library.is_selected(&asset_id);
                let ThumbnailTile {
                    response,
                    mut badges,
                } = thumbnail_tile(
                    ui,
                    entry,
                    item_rect,
                    selecting.then_some(selected),
                    view.focus_crops,
                );
                // Browsing with a pointer, hovering shows the details and
                // rating controls; the setting shows them on every tile, by
                // touch too. Selecting, the review badge stays, so a tap
                // anywhere on the tile selects.
                let always_details = app.preferences.always_show_thumbnail_details;
                if (pointer_hovers || always_details) && !selecting {
                    if let Some(action) = thumbnail_hover_overlay(
                        ui,
                        item_rect,
                        entry,
                        app.library.stacked_formats(&asset_id),
                        &mut badges,
                        always_details,
                        view.focus_crops,
                    ) {
                        *library_action = Some(action);
                        continue;
                    }
                } else {
                    paint_review_badge(ui, &mut badges, entry.review());
                }
                paint_thumbnail_selection(
                    ui,
                    item_rect,
                    selected,
                    active.as_ref() == Some(&asset_id),
                );
                let check_clicked = (selecting
                    || (pointer_hovers && ui.rect_contains_pointer(item_rect)))
                    && thumbnail_check_circle(ui, entry, item_rect, selected).clicked();

                if drag_selecting && pointer.is_some_and(|pointer| item_rect.contains(pointer)) {
                    drag_target = Some(asset_id.clone());
                }
                // Only where the tile shows: the sidebar, a dialog or the
                // tutorial can cover part of the grid.
                let long_pressed = touch_hold.long_press_at.is_some_and(|origin| {
                    item_rect.intersect(ui.clip_rect()).contains(origin)
                        && ui.ctx().layer_id_at(origin) == Some(ui.layer_id())
                });
                // Lifting a finger after a long press is no tap: the long
                // press already selected.
                let tapped = !touch_hold.suppress_tap;
                if long_pressed {
                    app.library.begin_drag_selection(&asset_id);
                } else if tapped && check_clicked {
                    app.library.toggle_selected(&asset_id);
                } else if tapped && response.clicked() {
                    let modifiers = ui.input(|input| input.modifiers);
                    if modifiers.shift {
                        app.library.select_range_to(&asset_id, &visible);
                    } else if modifiers.command || modifiers.ctrl || selecting {
                        app.library.toggle_selected(&asset_id);
                    } else {
                        *open_asset = Some(app.library.entries[index].asset.clone());
                    }
                }
                // Opened by this tap or by the keyboard, before the tiles.
                if open_asset.as_ref().is_some_and(|open| open.id == asset_id) {
                    *opened_tile = photo_tile(
                        ui.ctx(),
                        &app.library.entries[index],
                        item_rect,
                        ui.clip_rect(),
                    );
                }
                // egui opens menus on its own, longer hold; a long press
                // that selected has done its job.
                if caps.is_desktop() && tapped {
                    show_thumbnail_context_menu(app, &response, index, library_action);
                }
            }
            anchors::mark_rect(
                ui.ctx(),
                Anchor::LibraryGrid,
                shown_tiles.intersect(ui.clip_rect()),
            );
            app.library.note_grid_view(first_in_view, active_in_view);

            if drag_selecting {
                if let Some(target) = drag_target {
                    app.library.drag_selection_to(&target, &visible);
                }
                scroll_near_edges(ui, pointer);
            }
        });
    if grid_used || grid_key_used {
        app.library.grid_anchor.end_restore();
    }
    if drag_selecting && !ui.input(|input| input.pointer.any_down()) {
        app.library.end_drag_selection();
    }
    app.library.evict_old_textures(&protected_thumbnail_indices);
    app.library.evict_focus_crops(&protected_thumbnail_indices);
    parent.advance_cursor_after_rect(column);
}

/// The grid of the `visible` entries laid out `width` points wide: each
/// tile's rect relative to the content's top-left, and the content height.
fn grid_layout(
    app: &CalibRawApp,
    visible: &[usize],
    width: f32,
    available_height: f32,
    ctx: &egui::Context,
) -> (Vec<egui::Rect>, f32) {
    let view = app.library.view();
    let gap = moduwu_design::SPACE_SM;
    let target_thumbnail_height = responsive_thumbnail_target_height(
        width,
        available_height,
        // The display's own density: a larger interface size already
        // enlarges the thumbnails it lays out.
        ctx.native_pixels_per_point()
            .unwrap_or_else(|| ctx.pixels_per_point()),
        app.caps().is_mobile(),
    ) * view.thumbnail_size.scale();
    if view.square_thumbnails {
        square_thumbnail_layout(visible.len(), width, target_thumbnail_height, gap)
    } else {
        justified_thumbnail_layout(
            &app.library.entries,
            visible,
            width,
            target_thumbnail_height,
            gap,
        )
    }
}

/// Right-click on a thumbnail. While selecting, the menu applies to the
/// selection, which a right-clicked photo joins; otherwise to that photo.
fn show_thumbnail_context_menu(
    app: &mut CalibRawApp,
    response: &egui::Response,
    index: usize,
    library_action: &mut Option<LibraryAction>,
) {
    if response.secondary_clicked() && app.library.is_selecting() {
        let id = app.library.entries[index].asset.id.clone();
        if !app.library.is_selected(&id) {
            app.library.add_to_selection(&id);
        }
    }
    moduwu_design::context_menu(response, |ui| {
        let anchor = &app.library.entries[index].asset;
        let assets = if app.library.is_selecting() {
            app.library.selected_assets()
        } else {
            vec![anchor.clone()]
        };
        if let Some(action) = photo_actions_menu(ui, app, &assets, Some(anchor)) {
            *library_action = Some(action);
        }
    });
}

/// Scrolls the grid while a selecting drag holds the finger near its top
/// or bottom edge, faster the closer it is.
fn scroll_near_edges(ui: &mut Ui, pointer: Option<egui::Pos2>) {
    let Some(pointer) = pointer else {
        return;
    };
    let visible = ui.clip_rect();
    let toward_top = (visible.top() + DRAG_SCROLL_EDGE - pointer.y) / DRAG_SCROLL_EDGE;
    let toward_bottom = (pointer.y - (visible.bottom() - DRAG_SCROLL_EDGE)) / DRAG_SCROLL_EDGE;
    // Positive moves the content down, showing what is above.
    let direction = if toward_top > 0.0 {
        toward_top.min(1.0)
    } else if toward_bottom > 0.0 {
        -toward_bottom.min(1.0)
    } else {
        return;
    };
    let step = direction * DRAG_SCROLL_SPEED * ui.input(|input| input.stable_dt);
    ui.scroll_with_delta(egui::vec2(0.0, step));
    ui.ctx().request_repaint();
}

fn show_library_loading_state(ui: &mut Ui, message: &str) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(28.0));
            ui.add_space(moduwu_design::SPACE_SM);
            ui.label(message);
        });
    });
}

/// A centred empty state: `title`, `description` and, given an `action` (its
/// icon and label), a primary button whose response it returns.
fn show_library_empty_state(
    ui: &mut Ui,
    title: &str,
    description: &str,
    action: Option<(Option<Icon>, &str)>,
) -> Option<egui::Response> {
    let mut action_response = None;
    ui.add_space((ui.available_height() - 124.0).max(0.0) * 0.5);
    ui.vertical_centered(|ui| {
        let text_width = ui.available_width().clamp(1.0, 420.0);
        ui.label(
            egui::RichText::new(title)
                .strong()
                .size(moduwu_design::PANEL_TITLE_TEXT_SIZE),
        );
        ui.add_space(moduwu_design::SPACE_XS);
        ui.add_sized(
            [text_width, 0.0],
            egui::Label::new(
                egui::RichText::new(description).color(ui.visuals().weak_text_color()),
            )
            .wrap()
            .halign(egui::Align::Center),
        );
        if let Some((icon, label)) = action {
            ui.add_space(moduwu_design::SPACE_MD);
            action_response = Some(moduwu_design::large_labelled_icon_button(
                ui,
                ButtonKind::Primary,
                icon,
                label,
                None,
            ));
        }
    });
    action_response
}
