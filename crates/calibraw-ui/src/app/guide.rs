//! When a screen's tutorial starts and ends, when feature popups may show,
//! and what the user's answers change. What they show is `ui::guide`'s.
//!
//! A tutorial starts the first time its screen has settled with nothing in
//! front of it, or at once from a panel's "Show tutorial". A dialog that
//! opens over it stacks above it, and the tutorial waits under it on its
//! page; it closes when its screen goes.
//!
//! A picker's slides show over it the first time it opens, and again from its
//! info button, on platforms that have them.

use super::*;
use crate::i18n::tr;
use crate::ui::guide::overlay::{self, TourMotion, TourView};
use crate::ui::guide::paging::{GuideEvent, Paging};
use crate::ui::guide::slides::{self, Deck, SlidesMotion, SlidesView};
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
    stage: Stage,
    popup: PopupState,
}

impl GuideState {
    /// Whether a tutorial or slides show.
    pub(crate) fn tour_open(&self) -> bool {
        self.shown().is_some() || self.slides_open()
    }

    /// Whether slides show, which are in front of the picker they explain.
    pub(crate) fn slides_open(&self) -> bool {
        matches!(self.stage, Stage::Slides(_))
    }

    fn shown(&self) -> Option<&ActiveTour> {
        match &self.stage {
            Stage::Shown(active) => Some(active),
            _ => None,
        }
    }

    fn shown_mut(&mut self) -> Option<&mut ActiveTour> {
        match &mut self.stage {
            Stage::Shown(active) => Some(active),
            _ => None,
        }
    }
}

/// How far the screen's tutorial has got.
#[derive(Default)]
enum Stage {
    /// None is due, or something is in its way.
    #[default]
    Idle,
    /// The screen's tutorial waits for the screen to settle, since the input
    /// time given.
    Settling {
        tour: Tour,
        since: f64,
    },
    /// "Show tutorial" asked for it in the pass given. It starts once nothing
    /// is in front of its screen and its views have marked what it points at
    /// for a whole pass.
    Requested {
        tour: Tour,
        pass: u64,
    },
    Shown(Box<ActiveTour>),
    Slides(Box<ActiveSlides>),
}

/// A picker's slides on screen.
struct ActiveSlides {
    deck: Deck,
    /// The user asked for them.
    asked: bool,
    page: usize,
    /// Closed by the user: they fade out.
    closing: bool,
    motion: SlidesMotion,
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

impl ActiveTour {
    /// `tour` on its first page that shows; `None` where none does.
    fn open(ctx: &egui::Context, tour: Tour, device: Device) -> Option<Self> {
        let pages = tour.pages(device);
        let page = pages.iter().position(|page| page_shows(ctx, page))?;
        Some(Self {
            tour,
            device,
            pages,
            page,
            closing: false,
            motion: TourMotion::default(),
        })
    }

    /// Makes the pages again for `device` if it changed, staying on the page
    /// about the same thing.
    fn adapt(&mut self, device: Device) {
        if device == self.device {
            return;
        }
        let first = self.pages[self.page].first().map(|spot| spot.anchor);
        self.pages = self.tour.pages(device);
        self.device = device;
        self.page = self
            .pages
            .iter()
            .position(|page| page.iter().any(|spot| Some(spot.anchor) == first))
            .unwrap_or(0);
    }

    /// The pages before the one shown that show, nearest last.
    fn before<'a>(&'a self, ctx: &'a egui::Context) -> impl DoubleEndedIterator<Item = usize> + 'a {
        (0..self.page).filter(|&page| page_shows(ctx, &self.pages[page]))
    }

    /// The pages after the one shown that show, nearest first.
    fn after<'a>(&'a self, ctx: &'a egui::Context) -> impl Iterator<Item = usize> + 'a {
        (self.page + 1..self.pages.len()).filter(|&page| page_shows(ctx, &self.pages[page]))
    }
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
        let tour = self.ui.guide.shown();
        let marking = match self.ui.guide.stage {
            Stage::Shown(_) | Stage::Requested { .. } => true,
            Stage::Slides(_) => false,
            Stage::Idle | Stage::Settling { .. } => self
                .screen_tour()
                .is_some_and(|tour| self.offers_tour(tour)),
        };
        let wanted = tour
            .filter(|tour| !tour.closing)
            .into_iter()
            .flat_map(|tour| &tour.pages[tour.page])
            .map(|spot| spot.anchor);
        anchors::begin_frame(ctx, marking, wanted);
        popup::set_enabled(
            ctx,
            self.preferences.guide.popups_enabled
                && !moduwu_design::Metrics::of(ctx).touch_layout
                && !self.ui.guide.tour_open(),
        );
        slides::set_enabled(ctx, self.caps().picker_slides);
    }

    /// After every view and dialog: starts the screen's tutorial when it
    /// may, shows the tutorial or the feature popup and applies the answers.
    pub(in crate::app) fn show_guide(&mut self, ctx: &egui::Context) {
        let in_front = self.dialog_open(ctx)
            || self.adjusting_photos()
            || other_modal_open(ctx)
            || crate::ui::photo_flight::arriving(ctx);
        self.follow_screen(ctx);
        self.open_slides(ctx);
        if !self.ui.guide.tour_open() {
            self.ui.guide.stage = self.next_stage(ctx, in_front);
            if self.ui.guide.tour_open() {
                self.ui.guide.popup.clear();
                ctx.request_repaint();
            }
        }
        self.show_tour(ctx, in_front);
        self.show_slides(ctx, in_front);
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
                SidebarTab::Info | SidebarTab::History => None,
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

    /// The user is not in the middle of something: no task, menu or popup,
    /// no press, no typing.
    fn user_idle(&self, ctx: &egui::Context) -> bool {
        !self.android_foreground_task_active()
            && !egui::Popup::is_any_open(ctx)
            && !moduwu_design::menu_sheet_open(ctx)
            && !ctx.egui_wants_keyboard_input()
            && !ctx.input(|input| input.pointer.any_down() || input.any_touches())
    }

    /// What a tutorial not shown yet does this frame. One asked for starts at
    /// once; the screen's own starts once the screen has settled with nothing
    /// `in_front` of it. Either opens on its first page that shows.
    fn next_stage(&self, ctx: &egui::Context, in_front: bool) -> Stage {
        let Some(tour) = self.screen_tour().filter(|_| self.screen_ready()) else {
            return Stage::Idle;
        };
        let clear = !in_front && self.user_idle(ctx);
        match self.ui.guide.stage {
            Stage::Requested { tour: asked, pass } if asked == tour => {
                // Views mark only once a tutorial is asked for, and those
                // drawn after this one only in the next pass: one asked for
                // waits for a whole pass of marks.
                let marked = ctx.cumulative_pass_nr() >= pass + 2;
                if clear && !marked {
                    ctx.request_repaint();
                }
                if !clear || !marked {
                    return Stage::Requested { tour, pass };
                }
            }
            ref stage => {
                if !clear || !self.offers_tour(tour) || !self.tour_may_start(ctx, tour) {
                    return Stage::Idle;
                }
                // A press restarts the wait, as the user is not idle then.
                let now = ctx.input(|input| input.time);
                let since = match *stage {
                    Stage::Settling {
                        tour: settling,
                        since,
                    } if settling == tour => since,
                    _ => now,
                };
                let settle = if tour == Tour::MaskEdit {
                    MASK_EDIT_SETTLE_SECONDS
                } else {
                    SETTLE_SECONDS
                };
                let left = settle - (now - since);
                if left > 0.0 {
                    ctx.request_repaint_after(Duration::from_secs_f64(left));
                    return Stage::Settling { tour, since };
                }
            }
        }
        ActiveTour::open(ctx, tour, self.guide_device(ctx))
            .map_or(Stage::Idle, |active| Stage::Shown(Box::new(active)))
    }

    /// Whether the screen's own tutorial finds what it is about: one about
    /// the grid or a mask's controls waits for them, and the selected mask's
    /// waits while the mask is being drawn (a mask waiting to be drawn keeps
    /// the screen from being ready).
    fn tour_may_start(&self, ctx: &egui::Context, tour: Tour) -> bool {
        let drawing = tour == Tour::MaskEdit
            && (self.masks.drag.is_some() || self.masks.last_brush_point.is_some());
        let shows = match tour.needs() {
            Some(anchor) => anchors::marked(ctx, anchor),
            None => tour
                .pages(self.guide_device(ctx))
                .iter()
                .any(|page| page_shows(ctx, page)),
        };
        !drawing && shows
    }

    /// Keeps the shown tutorial with its screen: it closes when the screen
    /// goes, takes the wording of a rotated or resized screen, and leaves a
    /// page none of whose things show any more.
    fn follow_screen(&mut self, ctx: &egui::Context) {
        let screen = self.screen_tour().filter(|_| self.screen_ready());
        let device = self.guide_device(ctx);
        let Some(active) = self.ui.guide.shown_mut().filter(|active| !active.closing) else {
            return;
        };
        if screen != Some(active.tour) {
            self.close_tour();
            return;
        }
        active.adapt(device);
        if page_shows(ctx, &active.pages[active.page]) {
            return;
        }
        let nearest = active
            .after(ctx)
            .next()
            .or_else(|| active.before(ctx).next_back());
        match nearest {
            Some(page) => active.page = page,
            None => self.close_tour(),
        }
    }

    /// The part of the window clear of system bars and the keyboard.
    pub(in crate::app) fn unobscured_area(&self, ctx: &egui::Context) -> egui::Rect {
        let [left, top, right, _] = self
            .platform
            .system_bar_insets_points(ctx.pixels_per_point());
        // The bars count from the window's edges: egui's content rect already
        // leaves them out on iOS, but not on Android.
        let window = ctx.viewport_rect();
        let unobscured = moduwu_design::unobscured_content_rect(ctx);
        egui::Rect::from_min_max(
            unobscured.min.max(window.min + egui::vec2(left, top)),
            unobscured.max.min(window.max - egui::vec2(right, 0.0)),
        )
    }

    /// Draws the tutorial, paused while something is `in_front` of it.
    fn show_tour(&mut self, ctx: &egui::Context, in_front: bool) {
        let safe = self.unobscured_area(ctx);
        let click_turns = self.caps().is_desktop();
        let Some(active) = self.ui.guide.shown_mut() else {
            return;
        };
        let position = active.before(ctx).count();
        let view = TourView {
            page: active.page,
            spots: &active.pages[active.page],
            paging: Paging {
                position,
                count: position + 1 + active.after(ctx).count(),
                takes_input: !active.closing && !in_front,
                can_disable: true,
                click_turns,
            },
            closing: active.closing,
            safe,
        };
        let Some(event) = overlay::show(ctx, &view, &mut active.motion) else {
            return;
        };
        match event {
            GuideEvent::Next => {
                let next = active.after(ctx).next();
                match next {
                    Some(page) => active.page = page,
                    None => self.close_tour(),
                }
            }
            GuideEvent::Back => {
                let back = active.before(ctx).next_back();
                active.page = back.unwrap_or(active.page);
            }
            GuideEvent::Close => self.close_tour(),
            GuideEvent::DisableTutorials => self.disable_tutorials(),
            GuideEvent::Finished => self.ui.guide.stage = Stage::Idle,
        }
    }

    /// Opens the slides a picker asked for: those the user asked for, or the
    /// picker's own the first time it opens.
    fn open_slides(&mut self, ctx: &egui::Context) {
        let Some(slides::Request { deck, asked }) = slides::take_request(ctx) else {
            return;
        };
        let guide = &self.preferences.guide;
        let due = guide.tutorials_enabled && !guide.seen.contains(deck.key);
        if self.ui.guide.tour_open() || !(asked || due) {
            return;
        }
        self.ui.guide.stage = Stage::Slides(Box::new(ActiveSlides {
            deck,
            asked,
            page: 0,
            closing: false,
            motion: SlidesMotion::default(),
        }));
    }

    /// Draws the slides, paused while something is `in_front` of them.
    fn show_slides(&mut self, ctx: &egui::Context, in_front: bool) {
        let safe = self.unobscured_area(ctx);
        let click_turns = self.caps().is_desktop();
        let Stage::Slides(active) = &mut self.ui.guide.stage else {
            return;
        };
        let count = active.deck.slides.len();
        let view = SlidesView {
            slides: &active.deck.slides,
            paging: Paging {
                position: active.page,
                count,
                takes_input: !active.closing && !in_front,
                can_disable: !active.asked,
                click_turns,
            },
            closing: active.closing,
            safe,
        };
        match slides::show(ctx, &view, &mut active.motion) {
            None => {}
            Some(GuideEvent::Next) if active.page + 1 < count => active.page += 1,
            Some(GuideEvent::Back) => active.page = active.page.saturating_sub(1),
            Some(GuideEvent::Next | GuideEvent::Close) => self.close_tour(),
            Some(GuideEvent::DisableTutorials) => self.disable_tutorials(),
            Some(GuideEvent::Finished) => self.ui.guide.stage = Stage::Idle,
        }
    }

    /// Closes what shows and offers no more tutorials.
    fn disable_tutorials(&mut self) {
        self.preferences.guide.tutorials_enabled = false;
        self.close_tour();
    }

    /// Closes the shown tutorial or slides, which fade out, and keeps them
    /// from starting again by themselves.
    pub(in crate::app) fn close_tour(&mut self) {
        let key = match &mut self.ui.guide.stage {
            Stage::Shown(active) if !active.closing => {
                active.closing = true;
                active.tour.key()
            }
            Stage::Slides(active) if !active.closing => {
                active.closing = true;
                active.deck.key
            }
            _ => return,
        };
        self.preferences.guide.seen.insert(key.to_owned());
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
        let Some(tour) = self.screen_tour().filter(|_| !self.ui.guide.tour_open()) else {
            return;
        };
        let pass = self.egui_ctx.cumulative_pass_nr();
        self.ui.guide.stage = Stage::Requested { tour, pass };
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

/// Whether a modal other than the tutorial's and the slides' was on top in the
/// last frame, such as a progress dialog.
fn other_modal_open(ctx: &egui::Context) -> bool {
    let own = [overlay::layer(), slides::layer()];
    ctx.memory(|memory| memory.top_modal_layer())
        .is_some_and(|layer| !own.contains(&layer))
}
