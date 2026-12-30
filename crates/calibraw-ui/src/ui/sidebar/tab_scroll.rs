//! The scroll positions of the Develop panel's tabs. One place on screen shows
//! the tabs in turn, and egui keeps a scroll position for each, as every tab
//! gives the scroll area an id of its own. [`TabScroll`] handles the change
//! from one tab to the next, which egui knows nothing of.

use eframe::egui::{self, Ui};

/// The tab a place showed last, and the scroll area it showed it in.
#[derive(Clone, Copy)]
struct Shown {
    tab: egui::Id,
    area: egui::Id,
}

/// One pass of a scroll area that shows a tab at a time.
pub(super) struct TabScroll {
    place: egui::Id,
    tab: egui::Id,
    /// Whether the last pass showed another tab.
    first_pass: bool,
}

impl TabScroll {
    /// Before the scroll area at `place` shows `tab`.
    pub(super) fn begin(ctx: &egui::Context, place: &'static str, tab: egui::Id) -> Self {
        let place = egui::Id::new(place);
        let shown = ctx.data(|data| data.get_temp::<Shown>(place));
        let first_pass = shown.is_none_or(|shown| shown.tab != tab);
        if let Some(left) = shown.filter(|_| first_pass) {
            stop_fling(ctx, left.area);
        }
        Self {
            place,
            tab,
            first_pass,
        }
    }

    /// The space the portrait sheet's tab leaves at the end of its content,
    /// `ui`, for its scroll position to survive the change of tabs. The sheet
    /// moves from the last tab's height to this one's, which it learns from the
    /// tab's first pass. Until it rests it is too tall, with less to scroll, and
    /// egui would limit the position to that for good.
    pub(super) fn room_in_sheet(&self, ui: &Ui) -> f32 {
        let view = ui.clip_rect();
        // Rounding to pixels can move content that is not scrolled.
        if view.top() - ui.max_rect().top() < 1.0 {
            return 0.0;
        }
        if !self.first_pass {
            return crate::ui::develop_viewport::sheet_excess(ui.ctx());
        }
        // The height the sheet will rest at is not known yet: as much as the
        // position needs, and a point for rounding.
        let room = (view.bottom() - ui.min_rect().bottom() + 1.0).max(0.0);
        if room > 0.0 {
            ui.ctx().request_repaint();
        }
        room
    }

    /// After the scroll area, whose id is `area`.
    pub(super) fn end(self, ctx: &egui::Context, area: egui::Id) {
        let shown = Shown {
            tab: self.tab,
            area,
        };
        ctx.data_mut(|data| data.insert_temp(self.place, shown));
    }
}

/// Ends a fling in the scroll area `area`, which no longer shows. egui slows a
/// fling down only while its area shows (`State::vel`, egui 0.36.2
/// containers/scroll_area.rs), so it would go on once the tab is back.
fn stop_fling(ctx: &egui::Context, area: egui::Id) {
    use egui::scroll_area::State;
    if let Some(left) = State::load(ctx, area).filter(|left| left.velocity() != egui::Vec2::ZERO) {
        let mut state = State::default();
        state.offset = left.offset;
        state.store(ctx, area);
    }
}

fn open_at_id() -> egui::Id {
    egui::Id::new("develop-tab-opens-at")
}

/// Opens the tab the panel shows next at `offset` instead of where it was
/// left: an effect just added at its top, and one that replaces another as its
/// new style where that one was.
pub(super) fn open_next_at(ctx: &egui::Context, offset: f32) {
    ctx.data_mut(|data| data.insert_temp(open_at_id(), offset));
}

/// The offset asked for with [`open_next_at`], once.
pub(super) fn take_open_at(ctx: &egui::Context) -> Option<f32> {
    ctx.data_mut(|data| data.remove_temp::<f32>(open_at_id()))
}
