//! When a screen's tutorial starts and ends, when feature popups may show,
//! and what the user's answers change. What they show is `ui::guide`'s.
//!
//! A tutorial starts the first time its screen has settled with nothing in
//! front of it, or at once from a panel's "Show tutorial". A dialog that
//! opens over it stacks above it, and the tutorial waits under it on its
//! page; it closes when its screen goes.

use super::*;
use crate::i18n::tr;
use crate::ui::guide::overlay::{self, TourEvent, TourMotion, TourView};
use crate::ui::guide::tour::{Device, Page, Tour};
use crate::ui::guide::{anchors, popup, PopupState};
use std::collections::BTreeSet;

/// How long a screen stays as it is before its tutorial starts, in seconds,
/// so a tutorial waits for a screen still opening and skips one passed
/// through.
const SETTLE_SECONDS: f64 = 0.5;
/// How long the selected mask's tutorial waits after the last press, in
/// seconds, so it does not open between the strokes of a mask being drawn.
const MASK_EDIT_SETTLE_SECONDS: f64 = 2.5;
/// Windows narrower than this, in points, get one spot to a tutorial's
/// page, as phones do.
const NARROW_WIDTH: f32 = 600.0;

/// The tutorial and popup choices saved in settings.
#[derive(Debug)]
pub(crate) struct GuidePreferences {
    pub(crate) tutorials_enabled: bool,
    /// Keys of the tutorials already shown. Kept as strings, so keys written
    /// by other versions survive a save.
    pub(crate) seen: BTreeSet<String>,
    pub(crate) popups_enabled: bool,
}

/// The tutorial shown or about to start, and the feature popup.
#[derive(Default)]
pub(crate) struct GuideState {
    tour: Option<ActiveTour>,
    /// The screen's tutorial, waiting for the screen to settle since the
    /// time given.
    pending: Option<(Tour, f64)>,
    /// The tutorial "Show tutorial" asked for in the pass given, which
    /// starts once nothing is in front of its screen and its views have
    /// marked what it points at for a whole pass.
    requested: Option<(Tour, u64)>,
    popup: PopupState,
}

impl GuideState {
    pub(crate) fn tour_open(&self) -> bool {
        self.tour.is_some()
    }
}

/// A tutorial on screen.
struct ActiveTour {
    tour: Tour,
    /// What its pages were made for; they are made again when it changes.
    device: Device,
    pages: Vec<Page>,
    page: usize,
    /// Closed by the user or because its screen went: it fades out.
    closing: bool,
    motion: TourMotion,
}

/// Whether a view drew something `page` points at.
fn page_shows(ctx: &egui::Context, page: &Page) -> bool {
    page.iter().any(|spot| anchors::marked(ctx, spot.anchor))
}

impl CalibRawApp {
    /// Before any view draws: whether views mark what tutorials point at,
    /// which of it should be scrolled into view, and whether controls offer
    /// feature popups.
    pub(in crate::app) fn begin_guide_frame(&mut self, ctx: &egui::Context) {
        let tour = self.ui.guide.tour.as_ref();
        let marking = tour.is_some()
            || self.ui.guide.requested.is_some()
            || self
                .screen_tour()
                .is_some_and(|tour| self.offers_tour(tour));
        anchors::set_marking(ctx, marking);
        let wanted = tour
            .filter(|tour| !tour.closing)
            .and_then(|tour| tour.pages.get(tour.page))
            .into_iter()
            .flatten()
            .map(|spot| spot.anchor);
        anchors::set_wanted(ctx, wanted);
        popup::set_enabled(
            ctx,
            self.preferences.guide.popups_enabled
                && !moduwu_design::Metrics::of(ctx).touch_layout
                && tour.is_none(),
        );
    }

    /// After every view and dialog: starts the screen's tutorial when it
    /// may, shows the tutorial or the feature popup and applies the answers.
    pub(in crate::app) fn show_guide(&mut self, ctx: &egui::Context) {
        self.follow_screen(ctx);
        self.start_tour_when_ready(ctx);
        let in_front = self.dialog_open(ctx) || self.adjusting_photos() || other_modal_open(ctx);
        self.show_tour(ctx, in_front);
        let allowed = !self.ui.guide.tour_open() && !in_front;
        popup::show(ctx, &mut self.ui.guide.popup, allowed);
    }

    /// The tutorial of the screen shown, if it has one.
    fn screen_tour(&self) -> Option<Tour> {
        match self.ui.active_tab {
            AppTab::Library => Some(Tour::Library),
            AppTab::Develop => match self.ui.sidebar_tab {
                SidebarTab::Adjustments => Some(Tour::Edit),
                SidebarTab::Presets => Some(Tour::Presets),
                SidebarTab::Crop => Some(Tour::Crop),
                SidebarTab::Masks if self.masks.stack.masks.is_empty() => Some(Tour::Masks),
                SidebarTab::Masks => Some(Tour::MaskEdit),
                SidebarTab::Inpainting => Some(Tour::Retouch),
                SidebarTab::Export => Some(Tour::Export),
                SidebarTab::Info => None,
            },
            AppTab::Settings => None,
        }
    }

    /// Whether the screen shows what its tutorial is about: Develop's photo
    /// with its panel open, not in full screen or comparing.
    fn screen_ready(&self) -> bool {
        match self.ui.active_tab {
            AppTab::Library => true,
            AppTab::Develop => {
                self.develop.loaded_raw.is_some()
                    && self.develop_ui.sidebar_open
                    && !self.masks.awaits_draw()
                    && !self.full_screen()
                    && !self.compare.is_on()
            }
            AppTab::Settings => false,
        }
    }

    fn offers_tour(&self, tour: Tour) -> bool {
        let guide = &self.preferences.guide;
        guide.tutorials_enabled && !guide.seen.contains(tour.key())
    }

    /// What a tutorial's wording depends on, this frame.
    fn guide_device(&self, ctx: &egui::Context) -> Device {
        let metrics = moduwu_design::Metrics::of(ctx);
        let overlay = crate::ui::layout::DevelopArrangement::current(self.caps(), ctx)
            == crate::ui::layout::DevelopArrangement::Overlay;
        Device {
            touch: metrics.touch_layout,
            overlay,
            sheet: overlay
                && ScreenLayout::from_size(ctx.content_rect().size()) == ScreenLayout::Vertical,
            narrow: metrics.phone_layout || ctx.content_rect().width() < NARROW_WIDTH,
        }
    }

    /// Nothing is in front of the screen and the user is not in the middle
    /// of something: no dialog, menu or popup, no press, no typing.
    fn screen_clear(&self, ctx: &egui::Context) -> bool {
        !self.dialog_open(ctx)
            && !self.adjusting_photos()
            && !self.android_foreground_task_active()
            && ctx.memory(|memory| memory.top_modal_layer()).is_none()
            && !egui::Popup::is_any_open(ctx)
            && !moduwu_design::menu_sheet_open(ctx)
            && !ctx.egui_wants_keyboard_input()
            && !ctx.input(|input| input.pointer.any_down() || input.any_touches())
    }

    /// Starts the screen's tutorial once the screen settled with nothing in
    /// front of it, on its first page that shows, or the one asked for at
    /// once.
    fn start_tour_when_ready(&mut self, ctx: &egui::Context) {
        if self.ui.guide.tour.is_some() {
            self.ui.guide.pending = None;
            self.ui.guide.requested = None;
            return;
        }
        let screen = self.screen_tour().filter(|_| self.screen_ready());
        if self.ui.guide.requested.map(|(tour, _)| tour) != screen {
            self.ui.guide.requested = None;
        }
        let Some(tour) = screen else {
            self.ui.guide.pending = None;
            return;
        };
        let requested = self.ui.guide.requested.map(|(_, pass)| pass);
        if (requested.is_none() && !self.offers_tour(tour)) || !self.screen_clear(ctx) {
            self.ui.guide.pending = None;
            return;
        }
        // Views mark only once a tutorial is asked for, and those drawn after
        // this one only in the next pass: one asked for waits for a whole
        // pass of marks.
        if requested.is_some_and(|pass| ctx.cumulative_pass_nr() < pass + 2) {
            ctx.request_repaint();
            return;
        }
        let device = self.guide_device(ctx);
        let pages = tour.pages(device);
        let Some(first) = pages.iter().position(|page| page_shows(ctx, page)) else {
            self.ui.guide.pending = None;
            self.ui.guide.requested = None;
            return;
        };
        if requested.is_none() {
            // A tutorial about the grid or a mask's controls waits for them,
            // and the selected mask's waits while the mask is being drawn (a
            // mask waiting to be drawn keeps the screen from being ready).
            let drawing = tour == Tour::MaskEdit
                && (self.masks.drag.is_some() || self.masks.last_brush_point.is_some());
            if drawing
                || tour
                    .needs()
                    .is_some_and(|anchor| !anchors::marked(ctx, anchor))
            {
                self.ui.guide.pending = None;
                return;
            }
            // A press restarts the wait, as the screen is not clear then.
            let settle = if tour == Tour::MaskEdit {
                MASK_EDIT_SETTLE_SECONDS
            } else {
                SETTLE_SECONDS
            };
            let now = ctx.input(|input| input.time);
            let since = match self.ui.guide.pending {
                Some((pending, since)) if pending == tour => since,
                _ => now,
            };
            self.ui.guide.pending = Some((tour, since));
            let left = settle - (now - since);
            if left > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(left));
                return;
            }
        }
        self.ui.guide.pending = None;
        self.ui.guide.requested = None;
        self.ui.guide.popup.clear();
        self.ui.guide.tour = Some(ActiveTour {
            tour,
            device,
            pages,
            page: first,
            closing: false,
            motion: TourMotion::default(),
        });
        ctx.request_repaint();
    }

    /// Keeps the shown tutorial with its screen: it closes when the screen
    /// goes, takes the wording of a rotated or resized screen, and leaves a
    /// page none of whose things show any more.
    fn follow_screen(&mut self, ctx: &egui::Context) {
        let screen = self.screen_tour().filter(|_| self.screen_ready());
        let device = self.guide_device(ctx);
        let Some(active) = self.ui.guide.tour.as_mut() else {
            return;
        };
        if active.closing {
            return;
        }
        if screen != Some(active.tour) {
            self.close_tour();
            return;
        }
        if device != active.device {
            let first = active.pages[active.page].first().map(|spot| spot.anchor);
            active.pages = active.tour.pages(device);
            active.device = device;
            active.page = active
                .pages
                .iter()
                .position(|page| page.iter().any(|spot| Some(spot.anchor) == first))
                .unwrap_or(0);
        }
        if !page_shows(ctx, &active.pages[active.page]) {
            let pages = &active.pages;
            let next = (active.page + 1..pages.len())
                .find(|&page| page_shows(ctx, &pages[page]))
                .or_else(|| {
                    (0..active.page)
                        .rev()
                        .find(|&page| page_shows(ctx, &pages[page]))
                });
            match next {
                Some(page) => active.page = page,
                None => self.close_tour(),
            }
        }
    }

    /// Draws the tutorial, paused while something is `in_front` of it.
    fn show_tour(&mut self, ctx: &egui::Context, in_front: bool) {
        let [left, top, right, _] = self
            .platform
            .system_bar_insets_points(ctx.pixels_per_point());
        let unobscured = moduwu_design::unobscured_content_rect(ctx);
        let safe = egui::Rect::from_min_max(
            unobscured.min + egui::vec2(left, top),
            unobscured.max - egui::vec2(right, 0.0),
        );
        let Some(active) = self.ui.guide.tour.as_mut() else {
            return;
        };
        let shows: Vec<usize> = (0..active.pages.len())
            .filter(|&page| page == active.page || page_shows(ctx, &active.pages[page]))
            .collect();
        let view = TourView {
            page: active.page,
            spots: &active.pages[active.page],
            position: shows
                .iter()
                .position(|&page| page == active.page)
                .unwrap_or(0),
            count: shows.len(),
            closing: active.closing,
            paused: in_front,
            safe,
        };
        let Some(event) = overlay::show(ctx, &view, &mut active.motion) else {
            return;
        };
        match event {
            TourEvent::Next => {
                let next = shows.iter().copied().find(|&page| page > active.page);
                match next {
                    Some(page) => active.page = page,
                    None => self.close_tour(),
                }
            }
            TourEvent::Back => {
                if let Some(page) = shows.iter().copied().rev().find(|&page| page < active.page) {
                    active.page = page;
                }
            }
            TourEvent::Close => self.close_tour(),
            TourEvent::DisableTutorials => {
                self.preferences.guide.tutorials_enabled = false;
                self.close_tour();
            }
            TourEvent::Finished => self.ui.guide.tour = None,
        }
    }

    /// Closes the shown tutorial, which fades out, and keeps it from
    /// starting again.
    pub(in crate::app) fn close_tour(&mut self) {
        let Some(active) = self.ui.guide.tour.as_mut() else {
            return;
        };
        if active.closing {
            return;
        }
        active.closing = true;
        let key = active.tour.key().to_owned();
        self.preferences.guide.seen.insert(key);
        self.save_guide_preferences();
        self.egui_ctx.request_repaint();
    }

    /// Whether the screen shown has a tutorial for "Show tutorial" to start.
    pub(crate) fn tutorial_available(&self) -> bool {
        self.screen_tour().is_some()
    }

    /// Starts the screen's tutorial, as "Show tutorial" asks: in the next
    /// frame, once the menu that asked has closed.
    pub(crate) fn show_tutorial(&mut self) {
        let pass = self.egui_ctx.cumulative_pass_nr();
        self.ui.guide.requested = self.screen_tour().map(|tour| (tour, pass));
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn set_tutorials_enabled(&mut self, enabled: bool) {
        if self.preferences.guide.tutorials_enabled != enabled {
            self.preferences.guide.tutorials_enabled = enabled;
            self.save_guide_preferences();
        }
    }

    pub(crate) fn set_feature_popups_enabled(&mut self, enabled: bool) {
        if self.preferences.guide.popups_enabled != enabled {
            self.preferences.guide.popups_enabled = enabled;
            self.save_guide_preferences();
        }
    }

    /// Shows every tutorial again the next time its screen opens.
    pub(crate) fn reset_seen_tutorials(&mut self) {
        if !self.preferences.guide.seen.is_empty() {
            self.preferences.guide.seen.clear();
            self.save_guide_preferences();
        }
    }

    fn save_guide_preferences(&mut self) {
        if !self.persist_performance_settings() {
            self.report_error(
                ErrorKind::Settings,
                tr("CalibRaw could not save your tutorial preferences."),
            );
        }
    }
}

/// Whether a modal other than the tutorial's was on top in the last frame,
/// such as a progress dialog.
fn other_modal_open(ctx: &egui::Context) -> bool {
    let tour = overlay::layer();
    ctx.memory(|memory| memory.top_modal_layer())
        .is_some_and(|layer| layer != tour)
}
