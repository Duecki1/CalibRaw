//! Focus view: one photo in place of the grid, with its focus point marked and
//! shown at 100% beside it, to go through a folder photo by photo.
//!
//! It shows the picture the camera stored, before edits, at full size. The
//! photos before and after are read ahead, so stepping to them does not wait.
//! Until a photo is read, its small preview or its thumbnail stands in.
//!
//! The photo shown is the library's active one: the grid's keys, ratings and
//! photo actions apply to it, and the grid returns to it.

use super::*;
use crate::ui::components::loading_wave::paint_loading_wave;
use crate::ui::focus_marks::{self, Outlines};
use crate::ui::library::keys::{photo_action, review_from_keyboard, take_grid_key, GridKey};
use crate::ui::library::review::{compact_review_editor, full_review_editor};
use crate::ui::swipe::{self, SwipeRule};
use calibraw_core::pipeline::load_raw_small_preview;
use egui::emath::GuiRounding as _;
use moduwu_design::{ButtonKind, Icon, Metrics};

/// Which photos are read, the most wanted first, as steps from the one shown.
const READ_AHEAD: [isize; 5] = [0, 1, -1, 2, 3];
/// As many of them where memory is constrained.
const CONSTRAINED_READ_AHEAD: usize = 3;
/// What a picture and its textures are taken to need before one has been read:
/// about what 33 megapixels do on a 4K screen.
const USUAL_PICTURE_BYTES: u64 = 200 * 1024 * 1024;
/// The pictures together may take this share of the memory.
const MEMORY_SHARE: u64 = 8;
const CONSTRAINED_MEMORY_SHARE: u64 = 16;
const MAX_PICTURE_MEMORY: u64 = 2 * 1024 * 1024 * 1024;
/// Workers that read them; reading one also uses the shared thread pool.
const PICTURE_WORKERS: usize = 2;

/// The longest edge of the small preview that stands in for a RAW until its
/// picture is read. Many cameras store one of 1616 or 1620 pixels.
const PREVIEW_EDGE: u32 = 1600;
/// For how many of the photos being read something stands in: the one shown and
/// the next.
const STAND_INS: usize = 2;
/// A preview lies over the whole photo if its shape differs from the photo's by
/// no more than this share.
const SHAPE_TOLERANCE: f32 = 0.02;

/// The photo at 100% is uploaded in squares of this many pixels, as they come
/// into view.
const TILE_EDGE: u32 = 512;
/// Squares uploaded per frame. Each copies and converts 1 MB on the UI thread.
const TILES_PER_FRAME: usize = 6;
/// Squares kept while the photo is moved around.
const MAX_KEPT_TILES: usize = 96;

/// The inset's edge as a share of the canvas, and its bounds, in points.
const INSET_SHARE: f32 = 0.36;
const INSET_EDGES: std::ops::RangeInclusive<f32> = 110.0..=320.0;
/// The least canvas edge that has room for the inset.
const MIN_CANVAS_FOR_INSET: f32 = 260.0;
/// Below this width the controls take a row above and one below the photo.
const NARROW_WIDTH: f32 = 860.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Zoom {
    /// The whole photo.
    Fit,
    /// One pixel of the picture per pixel of the screen, around the place that
    /// the person chose, in fractions of the photo, or else its focus point.
    /// The place is kept through a burst, to compare it in every frame.
    Full { chosen: Option<[f32; 2]> },
}

impl Zoom {
    const AT_FOCUS: Self = Self::Full { chosen: None };

    fn is_full(self) -> bool {
        matches!(self, Self::Full { .. })
    }
}

pub(in crate::ui::library) struct FocusView {
    zoom: Zoom,
    /// Whether the outlines and the box show.
    marks: bool,
    /// The photo shown last, and its position in the grid.
    shown: Option<LibraryAsset>,
    position: usize,
    fitted_edge: u32,
    memory: u64,
    read_ahead: usize,
    pictures: Vec<(PhotoVersion, Result<Picture, String>)>,
    /// [`Picture::byte_len`] of the largest picture read since the photo shown changed. It
    /// decides how many are read, also after it was dropped to make room.
    largest_picture: u64,
    /// Squares of the shown photo by their place in it.
    tiles: HashMap<[u32; 2], egui::TextureHandle>,
    /// The photo last shown whose picture has been read, and the picture's size.
    last_read: Option<(LibraryAsset, [u32; 2])>,
    /// What stands in for photos still being read; `None` for one that has no
    /// preview.
    previews: Vec<(PhotoVersion, Option<egui::TextureHandle>)>,
    /// `None` while Develop is shown.
    readers: Option<Readers>,
}

/// The workers that read photos for the view.
struct Readers {
    pictures: WantedWorkers<PictureJob, LoadedPicture>,
    /// On a thread of their own, as they are wanted at once.
    previews: WantedWorkers<PhotoVersion, Option<egui::ColorImage>>,
}

impl Readers {
    fn start(library: &LibraryState, context: &egui::Context) -> Self {
        let count = if library.platform.caps().constrained_memory() {
            1
        } else {
            PICTURE_WORKERS
        };
        let platform = Arc::clone(&library.platform);
        let decode_gate = Arc::clone(&library.decode_gate);
        let preview_platform = Arc::clone(&library.platform);
        let preview_gate = Arc::clone(&library.decode_gate);
        Self {
            pictures: WantedWorkers::start(
                "calibraw-focus-view",
                count,
                context,
                move |job: &PictureJob| {
                    let _decoding = decode_gate
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let picture = job.photo.read_picture(&*platform)?;
                    Ok(LoadedPicture {
                        fitted: color_image(&picture.fitted(job.fitted_edge)),
                        outlines: focus_marks::outline_images(
                            &picture.sharp_edges(job.fitted_edge),
                        ),
                        picture,
                    })
                },
            ),
            previews: WantedWorkers::start(
                "calibraw-focus-preview",
                1,
                context,
                move |photo: &PhotoVersion| {
                    let _decoding = preview_gate
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    photo.read(&*preview_platform, read_preview)
                },
            ),
        }
    }
}

#[derive(Clone, PartialEq)]
struct PictureJob {
    photo: PhotoVersion,
    fitted_edge: u32,
}

/// What a worker reads of a photo.
struct LoadedPicture {
    picture: FocusPicture,
    fitted: egui::ColorImage,
    outlines: Vec<egui::ColorImage>,
}

struct Picture {
    picture: FocusPicture,
    fitted: egui::TextureHandle,
    outlines: Outlines,
}

impl Picture {
    /// The memory it takes with its textures.
    fn byte_len(&self) -> u64 {
        (self.picture.byte_len() + self.fitted.byte_size() + self.outlines.byte_len()) as u64
    }
}

impl FocusView {
    /// Whether a photo is being read that is shown now or next.
    pub(super) fn is_reading(&self) -> bool {
        self.readers
            .as_ref()
            .is_some_and(|readers| readers.pictures.busy())
    }

    /// Frees the photos while Develop is shown, and with the workers the ones
    /// they still read.
    pub(super) fn release(&mut self) {
        self.readers = None;
        self.pictures.clear();
        self.previews.clear();
        self.tiles.clear();
    }

    /// Takes over one photo that has been read. Its textures are uploaded with
    /// the frame, so more wait for the next one.
    pub(super) fn poll(&mut self, context: &egui::Context) {
        let Some(readers) = &self.readers else {
            return;
        };
        let upload =
            |image| context.load_texture("focus-view-photo", image, egui::TextureOptions::LINEAR);
        if let Some((photo, preview)) = readers.previews.receive() {
            context.request_repaint();
            // Without one, the photo's thumbnail stands in.
            self.previews
                .push((photo, preview.ok().flatten().map(upload)));
        }
        let Some((job, result)) = readers.pictures.receive() else {
            return;
        };
        context.request_repaint();
        let picture = result.map(|loaded| Picture {
            fitted: upload(loaded.fitted),
            outlines: Outlines::upload(context, "focus-view-outlines", loaded.outlines),
            picture: loaded.picture,
        });
        self.pictures.retain(|(photo, _)| photo.id != job.photo.id);
        self.pictures.push((job.photo, picture));
    }

    /// Reads the photo at `position` of the `visible` ones and those around
    /// it, and drops the others.
    fn read_around(
        &mut self,
        library: &mut LibraryState,
        visible: &[usize],
        position: usize,
        context: &egui::Context,
    ) {
        self.largest_picture = self
            .pictures
            .iter()
            .filter_map(|(_, picture)| Some(picture.as_ref().ok()?.byte_len()))
            .fold(self.largest_picture, u64::max);
        let usual = match self.largest_picture {
            0 => USUAL_PICTURE_BYTES,
            largest => largest,
        };
        let count = usize::try_from(self.memory / usual)
            .unwrap_or(usize::MAX)
            .clamp(1, self.read_ahead);
        let around: Vec<(usize, PhotoVersion)> = READ_AHEAD[..count]
            .iter()
            .filter_map(|&step| visible.get(position.checked_add_signed(step)?))
            .map(|&index| (index, PhotoVersion::of(&library.entries[index].asset)))
            .collect();
        self.pictures
            .retain(|(photo, _)| around.iter().any(|(_, wanted)| wanted == photo));
        let mut missing = around;
        missing.retain(|(_, photo)| !self.pictures.iter().any(|(kept, _)| kept == photo));

        let awaited = &missing[..missing.len().min(STAND_INS)];
        self.previews
            .retain(|(photo, _)| missing.iter().any(|(_, wanted)| wanted == photo));
        let previews = awaited
            .iter()
            .map(|(_, photo)| photo)
            .filter(|photo| !self.previews.iter().any(|(kept, _)| kept == *photo))
            .cloned()
            .collect();
        // The grid, which loads and drops the thumbnails, is not drawn.
        if !awaited.is_empty() {
            let awaited: HashSet<usize> = awaited.iter().map(|(index, _)| *index).collect();
            for &index in &awaited {
                library.touch_and_request_thumbnail(index, context);
            }
            library.evict_old_textures(&awaited);
        }
        let missing = missing
            .into_iter()
            .map(|(_, photo)| PictureJob {
                photo,
                fitted_edge: self.fitted_edge,
            })
            .collect();
        let readers = self
            .readers
            .get_or_insert_with(|| Readers::start(library, context));
        readers.previews.want(previews);
        readers.pictures.want(missing);
    }

    /// Notes that `asset` is shown now, at `position`. Another photo starts at
    /// its own focus, unless it continues the burst.
    fn note_shown(&mut self, asset: &LibraryAsset, position: usize) {
        self.position = position;
        // Kept as it is now: its date may have been read since the last frame.
        let last = self.shown.replace(asset.clone());
        if last
            .as_ref()
            .is_some_and(|last| PhotoVersion::of(last).is_current(asset))
        {
            return;
        }
        let keeps_place = last.is_some_and(|last| {
            last.id == asset.id
                || bursts::continues_burst(&last, asset)
                || bursts::continues_burst(asset, &last)
        });
        if !keeps_place && self.zoom.is_full() {
            self.zoom = Zoom::AT_FOCUS;
        }
        self.tiles.clear();
        self.largest_picture = 0;
    }

    /// Notes the size of the picture shown of `asset`.
    fn note_size(&mut self, asset: &LibraryAsset, size: [u32; 2]) {
        let known = self.last_read.as_ref().is_some_and(|(read, known)| {
            read.id == asset.id
                && read.metadata.dimensions_hint == asset.metadata.dimensions_hint
                && *known == size
        });
        if !known {
            self.last_read = Some((asset.clone(), size));
        }
    }

    /// The size that the picture of `asset` will have: that of the last one, if
    /// its photo is as large and of the same kind. A RAW's picture may be smaller
    /// than its photo.
    fn expected_size(&self, asset: &LibraryAsset) -> Option<[u32; 2]> {
        let (read, size) = self.last_read.as_ref()?;
        let photo = asset.metadata.dimensions_hint?;
        let read_photo = read.metadata.dimensions_hint?;
        let turned = |[width, height]: [u32; 2]| [height, width];
        if !bursts::same_kind(read, asset) {
            None
        } else if photo == read_photo {
            Some(*size)
        } else {
            (photo == turned(read_photo)).then(|| turned(*size))
        }
    }

    fn toggle_zoom(&mut self) {
        self.zoom = match self.zoom {
            Zoom::Fit => Zoom::AT_FOCUS,
            Zoom::Full { .. } => Zoom::Fit,
        };
    }
}

impl LibraryState {
    pub(crate) fn focus_view_open(&self) -> bool {
        self.focus.view.is_some()
    }

    /// Notes the first photo in the grid's view, and whether the active one is
    /// in view too, for where Focus view starts.
    pub(in crate::ui::library) fn note_grid_view(&mut self, first: Option<usize>, active: bool) {
        self.focus.first_in_grid = first
            .filter(|_| !active)
            .map(|index| self.entries[index].asset.id.clone());
    }

    /// Shows the active photo, or else the first, in Focus view. On touch
    /// screens, where scrolling is how a photo is looked for, one out of the
    /// grid's view gives way to the first in it.
    pub(crate) fn open_focus_view(&mut self, context: &egui::Context) {
        if self.focus.view.is_some() {
            return;
        }
        let first_in_grid = self.focus.first_in_grid.take();
        if let Some(first) = first_in_grid.filter(|_| self.platform.caps().is_mobile()) {
            self.activate_id(first);
        }
        let constrained = self.platform.caps().constrained_memory();
        let total = calibraw_core::system_memory::total_memory_bytes().unwrap_or_default();
        let (share, read_ahead) = if constrained {
            (CONSTRAINED_MEMORY_SHARE, CONSTRAINED_READ_AHEAD)
        } else {
            (MEMORY_SHARE, READ_AHEAD.len())
        };
        // Enough for the whole screen, whatever the window's size becomes.
        let (screen, texture_limit) = context.input(|input| {
            let screen = input
                .viewport()
                .monitor_size
                .unwrap_or_else(|| input.content_rect().size());
            (
                screen.max_elem() * input.pixels_per_point(),
                input.max_texture_side,
            )
        });
        let largest_edge = focus_marks::maximum_edge(constrained, texture_limit);
        self.focus.view = Some(FocusView {
            zoom: Zoom::Fit,
            marks: true,
            shown: None,
            position: 0,
            fitted_edge: (screen as u32).max(1024).min(largest_edge),
            memory: (total / share).min(MAX_PICTURE_MEMORY),
            read_ahead,
            pictures: Vec::new(),
            largest_picture: 0,
            last_read: None,
            tiles: HashMap::new(),
            previews: Vec::new(),
            readers: None,
        });
        self.focus.photos_changed();
        context.request_repaint();
    }

    /// Returns to the grid, at the photo shown.
    pub(crate) fn close_focus_view(&mut self) {
        if self.focus.view.take().is_some() {
            if let Some(active) = self.active_asset_id().cloned() {
                self.activate_id(active);
            }
        }
    }
}

/// What a control or a gesture of the view asks for.
#[derive(Clone, Copy, Debug)]
enum ViewAction {
    Close,
    Previous,
    Next,
    ToggleMarks,
    ToggleZoom,
    Open,
    Review(ReviewChange),
}

/// Draws Focus view over the `visible` photos of the grid.
pub(in crate::ui::library) fn show_focus_view(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    mut visible: Vec<usize>,
    open_asset: &mut Option<LibraryAsset>,
    library_action: &mut Option<LibraryAction>,
) {
    // Out of the library while it is drawn, which needs both.
    let Some(mut view) = app.library.focus.view.take() else {
        return;
    };
    // A photo that is gone, or that the filters hide now, gives way to the one
    // in its place. Without any there is nothing to show.
    let Some(last) = visible.len().checked_sub(1) else {
        return;
    };
    let position = app.library.active_position(&visible).unwrap_or_else(|| {
        let position = view.position.min(last);
        app.library.activate(&visible, position, false);
        position
    });

    let mut open = true;
    let mut target = position;
    if let Some(focus) = app.shortcut_focus(ui.ctx()) {
        let shortcuts = &app.preferences.shortcuts;
        let moves = |step| step_target(step, position, last) != position;
        if let Some(key) = take_grid_key(ui.ctx(), shortcuts, focus, moves) {
            let shown = app.library.entries[visible[position]].asset.clone();
            match key {
                GridKey::Move { step, .. } => target = step_target(step, position, last),
                GridKey::ToggleActive => view.toggle_zoom(),
                GridKey::Open => *open_asset = Some(shown),
                GridKey::StopSelecting | GridKey::FocusView => open = false,
                GridKey::FocusCrops => view.marks = !view.marks,
                GridKey::SelectAll => {}
                GridKey::Review(key) => {
                    review_from_keyboard(app, key, &visible, vec![shown], Some(position));
                    // Which can re-sort or hide photos and move on.
                    visible = app.library.visible_entry_indices();
                    target = app.library.active_position(&visible).unwrap_or(position);
                }
                GridKey::Photo(key) => {
                    if library_actions_enabled(app) {
                        *library_action =
                            photo_action(&app.library, key, Some(&shown), vec![shown.clone()]);
                    }
                }
            }
        }
    }
    let Some(last) = visible.len().checked_sub(1) else {
        return;
    };
    let position = target.min(last);
    app.library.activate(&visible, position, false);
    let index = visible[position];
    view.note_shown(&app.library.entries[index].asset, position);
    view.read_around(&mut app.library, &visible, position, ui.ctx());

    let action = show_view(ui, app, &mut view, index, [position, last]);
    let asset = &app.library.entries[index].asset;
    match action {
        None => {}
        Some(ViewAction::Close) => open = false,
        Some(ViewAction::Previous) => {
            app.library
                .activate(&visible, position.saturating_sub(1), false);
            ui.ctx().request_repaint();
        }
        Some(ViewAction::Next) => {
            app.library
                .activate(&visible, (position + 1).min(last), false);
            ui.ctx().request_repaint();
        }
        Some(ViewAction::ToggleMarks) => view.marks = !view.marks,
        Some(ViewAction::ToggleZoom) => view.toggle_zoom(),
        Some(ViewAction::Open) => *open_asset = Some(asset.clone()),
        Some(ViewAction::Review(change)) if library_actions_enabled(app) => {
            *library_action = Some(LibraryAction::Review(vec![asset.clone()], change));
        }
        Some(ViewAction::Review(_)) => {}
    }
    app.library.focus.view = Some(view);
    if !open {
        app.library.close_focus_view();
    }
}

/// Where a movement key of the grid leads in a row of photos up to `last`.
fn step_target(step: GridStep, position: usize, last: usize) -> usize {
    match step {
        GridStep::Previous | GridStep::Up | GridStep::PageUp => position.saturating_sub(1),
        GridStep::Next | GridStep::Down | GridStep::PageDown => (position + 1).min(last),
        GridStep::First => 0,
        GridStep::Last => last,
    }
}

/// The controls and the photo of the entry at `index`, which is at
/// `position` of `last` in the grid.
fn show_view(
    ui: &mut Ui,
    app: &CalibRawApp,
    view: &mut FocusView,
    index: usize,
    [position, last]: [usize; 2],
) -> Option<ViewAction> {
    let entry = &app.library.entries[index];
    let narrow = ui.available_width() < NARROW_WIDTH;
    let mut action = None;
    // As tall as its tallest button: one that stretched the row downwards would
    // leave those placed before it above the middle.
    let row = egui::vec2(ui.available_width().max(1.0), icon_size(ui).y);
    let centered = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(row, centered, |ui| {
        moduwu_design::prepare_toolbar(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !narrow {
                action = view_buttons(ui, view);
            }
            // As in Develop, whose full row is for a pointer.
            let editor = if narrow || !app.caps().has_folders() {
                compact_review_editor
            } else {
                full_review_editor
            };
            let review = editor(ui, "focus-view-review", entry.review());
            action = action.or(review.map(ViewAction::Review));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let close = moduwu_design::ghost_icon_button(
                    ui,
                    Icon::Close,
                    icon_size(ui),
                    tr("Close Focus view"),
                );
                if close.clicked() {
                    action = Some(ViewAction::Close);
                }
                if !narrow {
                    action = action
                        .or(step_button(ui, ViewAction::Previous, position > 0))
                        .or(step_button(ui, ViewAction::Next, position < last));
                }
                ui.weak(format!("{} / {}", position + 1, last + 1));
                show_title(ui, entry, narrow);
            });
        });
    });
    moduwu_design::section_divider(ui);

    let bottom_row = if narrow {
        let phone = Metrics::of(ui.ctx()).phone_layout;
        moduwu_design::rail_item_height(true, phone) + ui.spacing().item_spacing.y
    } else {
        0.0
    };
    let available = ui.available_rect_before_wrap();
    let canvas = available.with_max_y((available.bottom() - bottom_row).max(available.top() + 1.0));
    action = show_canvas(ui, app, view, entry, canvas).or(action);
    ui.advance_cursor_after_rect(canvas);
    if narrow {
        action = action.or(bottom_controls(ui, view, position, last));
    }
    action
}

fn icon_size(ui: &Ui) -> egui::Vec2 {
    egui::Vec2::splat(moduwu_design::labelled_icon_button_height(ui.ctx()))
}

fn step_button(ui: &mut Ui, step: ViewAction, enabled: bool) -> Option<ViewAction> {
    let (icon, label) = match step {
        ViewAction::Previous => (Icon::CaretLeft, tr("Previous photo")),
        _ => (Icon::CaretRight, tr("Next photo")),
    };
    ui.add_enabled_ui(enabled, |ui| {
        moduwu_design::ghost_icon_button(ui, icon, icon_size(ui), label)
    })
    .inner
    .clicked()
    .then_some(step)
}

/// Develop, 100% and Focus, in the order of `ui`'s layout.
fn view_buttons(ui: &mut Ui, view: &FocusView) -> Option<ViewAction> {
    let toggle = |selected: bool| {
        if selected {
            ButtonKind::Selected
        } else {
            ButtonKind::Ghost
        }
    };
    let buttons = [
        (
            ViewAction::Open,
            ButtonKind::Secondary,
            Some(Icon::Sliders),
            tr("Develop"),
        ),
        (
            ViewAction::ToggleZoom,
            toggle(view.zoom.is_full()),
            None,
            tr("100%"),
        ),
        (
            ViewAction::ToggleMarks,
            toggle(view.marks),
            Some(Icon::FocusStack),
            tr("Focus"),
        ),
    ];
    let mut action = None;
    for (pressed, kind, icon, label) in buttons {
        if moduwu_design::labelled_icon_button(ui, kind, icon, label, None).clicked() {
            action = Some(pressed);
        }
    }
    action
}

/// The controls below the photo where one row has no room for all: the photos
/// before and after at its ends, Focus, 100% and Develop sharing the middle.
fn bottom_controls(
    ui: &mut Ui,
    view: &FocusView,
    position: usize,
    last: usize,
) -> Option<ViewAction> {
    use egui_phosphor::bold as icons;

    let tools = [
        (ViewAction::ToggleMarks, FOCUS_ICON, tr("Focus"), view.marks),
        (
            ViewAction::ToggleZoom,
            icons::MAGNIFYING_GLASS_PLUS,
            tr("100%"),
            view.zoom.is_full(),
        ),
        (
            ViewAction::Open,
            icons::SLIDERS_HORIZONTAL,
            tr("Develop"),
            false,
        ),
    ];
    let phone = Metrics::of(ui.ctx()).phone_layout;
    let size = egui::vec2(
        ui.available_width(),
        moduwu_design::rail_item_height(true, phone),
    );
    let row = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, row, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let previous = step_button(ui, ViewAction::Previous, position > 0);
        let room = ui.available_width() - icon_size(ui).x;
        let column = (room / tools.len() as f32).max(1.0);
        let mut pressed = None;
        for (tool, icon, label, selected) in tools {
            ui.vertical(|ui| {
                ui.set_width(column);
                if moduwu_design::rail_item(ui, icon, Some(label), label, selected).clicked() {
                    pressed = Some(tool);
                }
            });
        }
        let next = step_button(ui, ViewAction::Next, position < last);
        pressed.or(previous).or(next)
    })
    .inner
}

/// How the photo compares with its burst, and its name.
fn show_title(ui: &mut Ui, entry: &LibraryEntry, narrow: bool) {
    let name = crate::photo_label::photo_name(&entry.asset.locator);
    if let Some(verdict) = entry.focus.verdict() {
        // A phone's row has no room for the words.
        let text = if narrow {
            verdict.icon().to_owned()
        } else {
            format!("{} {}", verdict.icon(), verdict.label())
        };
        ui.add(egui::Label::new(text).truncate())
            .on_hover_text(verdict.label());
    }
    ui.add(egui::Label::new(egui::RichText::new(&name).strong()).truncate())
        .on_hover_text(name);
}

fn show_canvas(
    ui: &mut Ui,
    app: &CalibRawApp,
    view: &mut FocusView,
    entry: &LibraryEntry,
    canvas: egui::Rect,
) -> Option<ViewAction> {
    let id = egui::Id::new("library-focus-view-canvas");
    crate::ui::keyboard_focus::surface(
        ui,
        crate::ui::keyboard_focus::FocusRegion::Content,
        id.with("key-surface"),
        canvas,
        tr("Photo"),
    );
    let response = ui.interact(canvas, id, Sense::click_and_drag());
    let painter = ui.painter_at(canvas);
    painter.rect_filled(
        canvas,
        Metrics::of(ui.ctx()).control_radius(),
        app.preview_backdrop_color(),
    );

    // A fitted photo turns by a one-finger swipe where there is touch.
    let swiped = swipe::follow(
        ui,
        &response,
        view.zoom == Zoom::Fit
            && app.caps().is_mobile()
            && ui.input(|input| input.multi_touch().is_none()),
        SwipeRule::Pager {
            width: canvas.width(),
        },
    )
    .map(|swipe| {
        if swipe.forward() {
            ViewAction::Next
        } else {
            ViewAction::Previous
        }
    });

    let place = view
        .pictures
        .iter()
        .position(|(photo, _)| photo.is_current(&entry.asset));
    let picture = match place.map(|place| view.pictures[place].1.as_ref()) {
        Some(Ok(picture)) => picture,
        Some(Err(error)) => {
            let color = crate::ui::theme::text_on_backdrop(app.preview_backdrop_color());
            let text = tr_fmt("Could not read this photo: {error}", &[("error", error)]);
            let galley = ui.painter().layout(
                text,
                FontId::proportional(13.0),
                color,
                (canvas.width() * 0.8).max(1.0),
            );
            painter.galley(canvas.center() - galley.size() * 0.5, galley, color);
            leave_full_size(view, &response);
            return swiped;
        }
        None => {
            paint_stand_in(ui, view, entry, canvas);
            leave_full_size(view, &response);
            return swiped;
        }
    };

    let pixels_per_point = ui.ctx().pixels_per_point();
    let dimensions = picture.picture.dimensions();
    let size = egui::Vec2::from(dimensions.map(|edge| edge as f32));
    let full_size = size / pixels_per_point;
    let focus = picture.picture.analysis().area;
    let at_full_size = |frame: egui::Rect, spot: [f32; 2]| {
        full_size_rect(frame, full_size, spot).round_to_pixels(pixels_per_point)
    };
    let fitted = fitted_rect(canvas.shrink(moduwu_design::SPACE_SM), size);

    // Moving the photo and choosing the place, before it is drawn there.
    let focus_place = focus.map_or([0.5; 2], |focus| focus.center);
    let inset = has_room_for_inset(canvas).then(|| inset_rect(canvas, fitted, focus));
    match view.zoom {
        Zoom::Full { chosen } if response.dragged() => {
            // From the place shown, which the photo's edges may have moved.
            let shown = at_full_size(canvas, chosen.unwrap_or(focus_place));
            let middle = (canvas.center() - response.drag_delta() - shown.min) / full_size;
            view.zoom = Zoom::Full {
                chosen: Some([middle.x.clamp(0.0, 1.0), middle.y.clamp(0.0, 1.0)]),
            };
        }
        Zoom::Full { .. } if response.clicked() => view.zoom = Zoom::Fit,
        Zoom::Fit if response.clicked() => {
            let pointer = response.interact_pointer_pos();
            let on_inset = pointer
                .zip(inset)
                .is_some_and(|(pointer, inset)| inset.contains(pointer));
            if on_inset {
                view.zoom = Zoom::AT_FOCUS;
            } else if let Some(pointer) = pointer.filter(|pointer| fitted.contains(*pointer)) {
                let place = (pointer - fitted.min) / fitted.size();
                view.zoom = Zoom::Full {
                    chosen: Some([place.x, place.y]),
                };
            }
        }
        _ => {}
    }
    if response.clicked() {
        ui.ctx().request_repaint();
    }
    response.on_hover_cursor(match view.zoom {
        Zoom::Fit => egui::CursorIcon::ZoomIn,
        Zoom::Full { .. } => egui::CursorIcon::ZoomOut,
    });

    let photo_rect = match view.zoom {
        Zoom::Fit => fitted,
        Zoom::Full { chosen } => at_full_size(canvas, chosen.unwrap_or(focus_place)),
    };
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    painter.image(picture.fitted.id(), photo_rect, whole, Color32::WHITE);
    let mut squares = Squares {
        tiles: &mut view.tiles,
        picture: &picture.picture,
        shown: HashSet::new(),
        uploads_left: TILES_PER_FRAME,
    };
    if view.zoom.is_full() {
        squares.paint(ui.ctx(), &painter, photo_rect, canvas);
    } else if view.marks {
        let width = photo_rect.width() * pixels_per_point;
        if let Some(outlines) = picture.outlines.for_width(width) {
            painter.image(outlines, photo_rect, whole, Color32::WHITE);
        }
    }
    if let Some(focus) = focus.filter(|_| view.marks) {
        let place = |x: f32, y: f32| photo_rect.min + egui::vec2(x, y) * photo_rect.size();
        let [left, top] = std::array::from_fn(|axis| focus.center[axis] - focus.size[axis] * 0.5);
        let [right, bottom] = [left + focus.size[0], top + focus.size[1]];
        let corners = [
            place(left, top),
            place(right, top),
            place(right, bottom),
            place(left, bottom),
        ];
        focus_marks::paint_box(&painter, corners);
    }
    if let Some(inset) = inset.filter(|_| view.zoom == Zoom::Fit) {
        let caption = focus_problem(picture.picture.analysis()).unwrap_or(tr("Focus point"));
        paint_inset(
            ui,
            &mut squares,
            picture,
            inset,
            at_full_size(inset, focus_place),
            caption,
        );
    }
    let Squares { shown, .. } = squares;
    if view.tiles.len() > MAX_KEPT_TILES {
        view.tiles.retain(|place, _| shown.contains(place));
    }
    view.note_size(&entry.asset, dimensions);
    swiped
}

/// Shows the photo whole again after a click at 100%: all that a click does
/// while there is no picture to choose a place on.
fn leave_full_size(view: &mut FocusView, response: &egui::Response) {
    if response.clicked() && view.zoom.is_full() {
        view.zoom = Zoom::Fit;
        response.ctx.request_repaint();
    }
}

/// The small preview of a RAW that holds one. For a worker.
fn read_preview(path: &Path) -> Result<Option<egui::ColorImage>, String> {
    let preview = load_raw_small_preview(path, PREVIEW_EDGE);
    let preview = preview.map_err(|error| format!("{error:#}"))?;
    Ok(preview.as_ref().map(color_image))
}

/// The photo's preview, or else its thumbnail, until its picture is read. The
/// loading wave runs in the inset only, which leaves the photo clear. The focus
/// point may not be known yet, and is taken to be the middle then.
fn paint_stand_in(ui: &Ui, view: &FocusView, entry: &LibraryEntry, canvas: egui::Rect) {
    let preview = view
        .previews
        .iter()
        .find(|(photo, _)| photo.is_current(&entry.asset))
        .and_then(|(_, preview)| preview.as_ref());
    let texture = preview.or(entry.texture.as_ref());
    let points = |size: [u32; 2]| egui::Vec2::from(size.map(|edge| edge.max(1) as f32));
    let size = match preview {
        Some(preview) => preview.size_vec2(),
        None => entry
            .thumbnail_size
            .or(entry.layout_size)
            .map_or(egui::vec2(3.0, 2.0), points),
    };
    let focus = entry.focus.area();
    // The thumbnail of an edited photo may show a part of it.
    let whole = preview.is_some() || entry.edits == ThumbnailEdits::Unedited;
    let photo = view.expected_size(&entry.asset).map(points);
    let photo = photo.filter(|photo| {
        let shapes = (photo.x / photo.y) / (size.x / size.y);
        whole && (shapes - 1.0).abs() <= SHAPE_TOLERANCE
    });
    let place = match view.zoom {
        Zoom::Full {
            chosen: Some(place),
        } => place,
        _ => focus.map_or([0.5; 2], |focus| focus.center),
    };
    let rect = match photo {
        // Where the photo will be, so it only becomes clear.
        Some(photo) if view.zoom.is_full() => {
            let pixels_per_point = ui.ctx().pixels_per_point();
            full_size_rect(canvas, photo / pixels_per_point, place)
                .round_to_pixels(pixels_per_point)
        }
        _ => fitted_rect(canvas.shrink(moduwu_design::SPACE_SM), size),
    };
    let shown = rect.intersect(canvas);
    let painter = ui.painter_at(canvas);
    if let Some(texture) = texture {
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        painter.image(texture.id(), rect, whole, Color32::WHITE);
    } else {
        paint_loading_wave(ui, shown, 0.0);
    }
    if view.zoom == Zoom::Fit && has_room_for_inset(canvas) {
        let inset = inset_rect(canvas, rect, focus);
        painter.rect_filled(inset, 0.0, ui.visuals().extreme_bg_color);
        paint_loading_wave(ui, inset, 0.0);
        paint_caption(&painter, inset, tr("Loading…"));
        paint_inset_frame(&painter, inset);
    } else {
        paint_caption(&painter, shown, tr("Loading…"));
    }
}

fn has_room_for_inset(canvas: egui::Rect) -> bool {
    canvas.size().min_elem() >= MIN_CANVAS_FOR_INSET
}

/// What `rect` shows, along its bottom edge.
fn paint_caption(painter: &egui::Painter, rect: egui::Rect, caption: &str) {
    let text = painter.layout(
        caption.to_owned(),
        FontId::proportional(11.0),
        Color32::WHITE,
        (rect.width() - 2.0 * moduwu_design::SPACE_SM).max(1.0),
    );
    let padding = egui::vec2(moduwu_design::SPACE_SM, moduwu_design::SPACE_XXS);
    let strip = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - text.size().y - 2.0 * padding.y),
        rect.max,
    );
    painter.rect_filled(strip, 0.0, Color32::from_black_alpha(150));
    painter.galley(strip.min + padding, text, Color32::WHITE);
}

fn paint_inset_frame(painter: &egui::Painter, inset: egui::Rect) {
    painter.rect_stroke(
        inset,
        0.0,
        Stroke::new(1.0, Color32::from_white_alpha(200)),
        StrokeKind::Inside,
    );
}

/// The photo at 100% around its focus point, in a corner of the canvas.
fn paint_inset(
    ui: &Ui,
    squares: &mut Squares<'_>,
    picture: &Picture,
    inset: egui::Rect,
    photo_rect: egui::Rect,
    caption: &str,
) {
    let painter = ui.painter_at(inset);
    painter.rect_filled(inset, 0.0, Color32::BLACK);
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    painter.image(picture.fitted.id(), photo_rect, whole, Color32::WHITE);
    squares.paint(ui.ctx(), &painter, photo_rect, inset);
    paint_caption(&painter, inset, caption);
    paint_inset_frame(&painter, inset);
}

/// The squares of the shown photo at 100% that are on the GPU.
struct Squares<'a> {
    tiles: &'a mut HashMap<[u32; 2], egui::TextureHandle>,
    picture: &'a FocusPicture,
    /// The squares drawn this frame.
    shown: HashSet<[u32; 2]>,
    uploads_left: usize,
}

impl Squares<'_> {
    /// Draws the part of the photo at `photo_rect`, one of its pixels per
    /// pixel of the screen, that lies in `frame`. A square not uploaded yet
    /// shows what is under it, and is uploaded in one of the next frames.
    fn paint(
        &mut self,
        context: &egui::Context,
        painter: &egui::Painter,
        photo_rect: egui::Rect,
        frame: egui::Rect,
    ) {
        let part = photo_rect.intersect(frame);
        if !part.is_positive() {
            return;
        }
        let size = self.picture.dimensions();
        let point = photo_rect.size() / egui::Vec2::from(size.map(|edge| edge as f32));
        let square = |at: f32, start: f32, point: f32| ((at - start) / point) as u32 / TILE_EDGE;
        let first = [
            square(part.left(), photo_rect.left(), point.x),
            square(part.top(), photo_rect.top(), point.y),
        ];
        let last = [
            square(part.right(), photo_rect.left(), point.x),
            square(part.bottom(), photo_rect.top(), point.y),
        ];
        for row in first[1]..=last[1] {
            for column in first[0]..=last[0] {
                let origin = [column * TILE_EDGE, row * TILE_EDGE];
                if origin[0] >= size[0] || origin[1] >= size[1] {
                    continue;
                }
                self.shown.insert(origin);
                if !self.tiles.contains_key(&origin) {
                    if self.uploads_left == 0 {
                        context.request_repaint();
                        continue;
                    }
                    self.uploads_left -= 1;
                    let pixels = self.picture.region(origin, [TILE_EDGE; 2]);
                    let texture = context.load_texture(
                        "focus-view-square",
                        color_image(&pixels),
                        egui::TextureOptions::LINEAR,
                    );
                    self.tiles.insert(origin, texture);
                }
                let Some(texture) = self.tiles.get(&origin) else {
                    continue;
                };
                let origin = egui::vec2(origin[0] as f32, origin[1] as f32);
                let rect = egui::Rect::from_min_size(
                    photo_rect.min + origin * point,
                    texture.size_vec2() * point,
                );
                let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                painter.image(texture.id(), rect, whole, Color32::WHITE);
            }
        }
    }
}

/// `size` scaled to fit in `frame`, in its middle.
fn fitted_rect(frame: egui::Rect, size: egui::Vec2) -> egui::Rect {
    let scale = (frame.size() / size).min_elem().max(f32::EPSILON);
    egui::Rect::from_center_size(frame.center(), size * scale)
}

/// Where a photo `size` points large lies so that `spot`, in fractions of it,
/// is in the middle of `frame`, moved so that it fills the frame where it is
/// large enough.
fn full_size_rect(frame: egui::Rect, size: egui::Vec2, spot: [f32; 2]) -> egui::Rect {
    let along = |start: f32, length: f32, size: f32, spot: f32| {
        if size <= length {
            start + (length - size) * 0.5
        } else {
            (start + length * 0.5 - spot * size).clamp(start + length - size, start)
        }
    };
    egui::Rect::from_min_size(
        egui::pos2(
            along(frame.left(), frame.width(), size.x, spot[0]),
            along(frame.top(), frame.height(), size.y, spot[1]),
        ),
        size,
    )
}

/// The inset's place: the bottom right corner of the canvas, or the bottom
/// left where it would cover the focus point.
fn inset_rect(canvas: egui::Rect, photo: egui::Rect, focus: Option<FocusArea>) -> egui::Rect {
    let edge =
        (canvas.size().min_elem() * INSET_SHARE).clamp(*INSET_EDGES.start(), *INSET_EDGES.end());
    let bounds = canvas.shrink(moduwu_design::SPACE_SM);
    let right = egui::Rect::from_min_size(
        bounds.max - egui::Vec2::splat(edge),
        egui::Vec2::splat(edge),
    );
    let covers_focus = focus.is_some_and(|focus| {
        right.intersects(egui::Rect::from_center_size(
            photo.min + egui::Vec2::from(focus.center) * photo.size(),
            egui::Vec2::from(focus.size) * photo.size(),
        ))
    });
    if covers_focus {
        right.translate(egui::vec2(bounds.left() - right.left(), 0.0))
    } else {
        right
    }
}
