//! The keyboard focus across the screen.
//!
//! The focus moves as Android moves it (AOSP `ViewRootImpl`
//! `performFocusNavigation` and `FocusFinder`, frameworks/base, Apache-2.0):
//! the focused control takes a key first, and only a Tab or an arrow it leaves
//! unused moves the focus ([`end_frame`]). egui's own moves, which follow the
//! order widgets are created in, are cancelled ([`begin_frame`]).
//!
//! - The arrows move to the nearest control in their direction, anywhere on
//!   the screen, and stop at its edge ([`nearest_in_direction`]). A control
//!   scrolled out of view is reached only from its own group. A text
//!   field keeps them, as a control that uses the arrows keeps them in
//!   Microsoft's keyboard guidelines ("Keyboard interactions", Windows app
//!   design).
//! - Tab and Shift+Tab, and F6 and Shift+F6, move between groups of controls
//!   in reading order and wrap around, as a composite takes one tab stop in
//!   the WAI-ARIA Authoring Practices ("Developing a Keyboard Interface").
//!   Views divide the screen into [`FocusRegion`]s, registering each one's
//!   rect every frame ([`region`]); the controls of a region are a group, and
//!   a key surface is one of its own. A group is entered at the control last
//!   focused there, or else at its first in reading order.
//! - In a dialog or menu, Tab and Shift+Tab walk each of its controls in
//!   reading order and wrap, as Microsoft's guidelines cycle the focus in a
//!   popup.
//! - With nothing focused, the content surface (the Library's grid, the
//!   photo) stands in for the focus; without one, the first move focuses the
//!   first control, as Android focuses its default view.
//!
//! A key surface ([`surface`]) is one focusable widget over content that takes
//! keys as a whole: the library grid, the filmstrip and the photo. It consumes
//! the arrows it uses, so an arrow past the content's edge moves the focus on.
//! While a surface or nothing has the focus, every shortcut works
//! ([`KeyFocus::Photo`]); while another control has it, that control keeps the
//! keys that move and edit ([`KeyFocus::Control`]). Escape first leaves a
//! focused control: the press that clears egui's focus does nothing else.
//!
//! The state is view-local and kept in egui's memory.

use crate::app::KeyFocus;
use eframe::egui;

/// A part of the screen whose controls Tab moves to as one group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusRegion {
    TopBar,
    /// The Library's folders, or Settings' categories.
    Navigation,
    /// Develop's tool rail.
    ToolRail,
    /// Develop's tool panel or sheet, and Settings' page.
    Panel,
    /// Develop's floating mask list or strip.
    MaskList,
    /// The photo in Develop, the grid in the Library.
    Content,
    Filmstrip,
    /// Develop's History and Info panel.
    SidePanel,
    /// The bars at the bottom of a screen.
    BottomBar,
}

#[derive(Clone, Default)]
struct FocusState {
    /// The regions registered this frame.
    regions: Vec<(FocusRegion, egui::Rect)>,
    /// The key surfaces shown this frame, and the region each fills.
    surfaces: Vec<(egui::Id, FocusRegion)>,
    /// The key surfaces shown last frame, for [`key_focus`] before this
    /// frame's are shown.
    previous_surfaces: Vec<egui::Id>,
    /// The control last focused in each group.
    remembered: Vec<(Group, egui::Id)>,
    /// Whether a control of the screen, not a surface, a dialog or a menu,
    /// had the focus at the end of the last frame.
    control_focused: bool,
}

fn state_id() -> egui::Id {
    egui::Id::new("keyboard-focus")
}

fn with_state<R>(ctx: &egui::Context, f: impl FnOnce(&mut FocusState) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default::<FocusState>(state_id())))
}

/// Registers `region` at `rect` for this frame.
pub(crate) fn region(ctx: &egui::Context, region: FocusRegion, rect: egui::Rect) {
    with_state(ctx, |state| state.regions.push((region, rect)));
}

/// Registers `region` over what `ui` may still fill, for a view that fills
/// its region.
pub(crate) fn ui_region(ui: &egui::Ui, region_kind: FocusRegion) {
    region(
        ui.ctx(),
        region_kind,
        ui.max_rect().intersect(ui.clip_rect()),
    );
}

/// Where the keyboard is, for shortcuts that share keys with controls. A text
/// field is not considered: shortcuts wait for it to lose the focus.
pub(crate) fn key_focus(ctx: &egui::Context) -> KeyFocus {
    let Some(focused) = ctx.memory(|memory| memory.focused()) else {
        return KeyFocus::Photo;
    };
    let on_surface = with_state(ctx, |state| {
        state.surfaces.iter().any(|(id, _)| *id == focused)
            || state.previous_surfaces.contains(&focused)
    });
    if on_surface {
        KeyFocus::Photo
    } else {
        KeyFocus::Control
    }
}

/// A key surface filling `region` at `rect`, labelled `label` for
/// accessibility: focusable, but not clickable, so the content below it takes
/// the pointer. A ring shows it while it has the focus. Returns its response.
pub(crate) fn surface(
    ui: &egui::Ui,
    region_kind: FocusRegion,
    id: egui::Id,
    rect: egui::Rect,
    label: &str,
) -> egui::Response {
    region(ui.ctx(), region_kind, rect);
    let response = ui.interact(rect, id, egui::Sense::FOCUSABLE);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, label));
    with_state(ui.ctx(), |state| state.surfaces.push((id, region_kind)));
    if response.has_focus() {
        paint_focus_ring(ui, id, rect);
    }
    response
}

/// The ring a focused key surface shows inside its `rect`, drawn like the
/// focus of Moduwu's controls. It goes on a layer of its own above the
/// surface's content, which is drawn after the surface.
fn paint_focus_ring(ui: &egui::Ui, id: egui::Id, rect: egui::Rect) {
    let visuals = ui.visuals();
    let layer = egui::LayerId::new(egui::Order::Middle, id.with("focus-ring"));
    ui.ctx().layer_painter(layer).rect_stroke(
        rect.shrink(1.0),
        moduwu_design::Metrics::of(ui.ctx()).control_radius(),
        egui::Stroke::new(2.0, moduwu_design::selection_outline(visuals)),
        egui::StrokeKind::Inside,
    );
}

/// Runs before the views and the shortcuts: cancels egui's move of the focus,
/// which [`end_frame`] makes instead, and takes the Escape that left a
/// control.
pub(crate) fn begin_frame(ctx: &egui::Context) {
    let control_focused = with_state(ctx, |state| {
        state.regions.clear();
        state.previous_surfaces = std::mem::take(&mut state.surfaces)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        state.control_focused
    });
    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));

    // egui clears the focus on Escape before the frame. A control of the
    // screen was left: the press is spent. A surface keeps its Escape, as do
    // dialogs and menus, and a menu or dialog opened over the control closes
    // on it.
    let cleared = ctx.memory(|memory| memory.focused()).is_none();
    if control_focused && cleared && !overlay_open(ctx) {
        ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
}

/// Runs after the views: moves the focus on the Tabs and arrows no control
/// used, and remembers the focused control of its group.
pub(crate) fn end_frame(ctx: &egui::Context) {
    for step in take_steps(ctx) {
        let focused = ctx.memory(|memory| memory.focused());
        if let Some(target) = Controls::read(ctx).target(focused, step) {
            ctx.memory_mut(|memory| memory.request_focus(target));
            moduwu_design::request_scroll_into_view(ctx, target, None);
        }
    }

    // Most frames nothing has the focus, and the controls are not read.
    let focused = ctx.memory(|memory| memory.focused()).and_then(|id| {
        let controls = Controls::read(ctx);
        Some((controls.scope, controls.get(id)?))
    });
    with_state(ctx, |state| {
        state.control_focused = false;
        if let Some((Scope::Screen, control)) = focused {
            state.control_focused = !matches!(control.group, Group::Surface(_));
            state
                .remembered
                .retain(|(group, _)| *group != control.group);
            state.remembered.push((control.group, control.id));
        }
    });
}

/// A move of the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Tab: the next group, or in a dialog or menu the next control.
    Forward,
    Backward,
    /// An arrow: the nearest control that way.
    Toward(Direction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Takes this frame's presses of the keys that move the focus, which every
/// control and shortcut has left. A text field keeps the arrows.
fn take_steps(ctx: &egui::Context) -> Vec<Step> {
    let text_field = ctx.text_edit_focused();
    ctx.input_mut(|input| {
        let mut steps = Vec::new();
        input.events.retain(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let arrow = |direction| (modifiers.is_none() && !text_field).then_some(direction);
            let step = match key {
                egui::Key::Tab | egui::Key::F6 if modifiers.is_none() => Some(Step::Forward),
                egui::Key::Tab | egui::Key::F6 if modifiers.shift_only() => Some(Step::Backward),
                egui::Key::ArrowLeft => arrow(Step::Toward(Direction::Left)),
                egui::Key::ArrowRight => arrow(Step::Toward(Direction::Right)),
                egui::Key::ArrowUp => arrow(Step::Toward(Direction::Up)),
                egui::Key::ArrowDown => arrow(Step::Toward(Direction::Down)),
                _ => None,
            };
            steps.extend(step);
            step.is_none()
        });
        steps
    })
}

/// Whether a dialog or menu is open.
fn overlay_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx) || ctx.memory(|memory| memory.top_modal_layer().is_some())
}

/// Where the focus can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// The screen's views, in groups.
    Screen,
    /// A dialog, and the menus over it.
    Modal,
    /// A menu or other popup's layer.
    Popup(egui::LayerId),
}

/// The tab stop a control of the screen belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// A key surface, a stop of its own.
    Surface(egui::Id),
    /// The other controls of a region.
    Region(FocusRegion),
    /// The controls outside every region, and those of a dialog or menu.
    Ungrouped,
}

/// A control the focus can move to, at `rect` on the screen, which may lie
/// beyond what its scroll area shows.
#[derive(Clone, Copy, Debug)]
struct Control {
    id: egui::Id,
    rect: egui::Rect,
    /// Whether some of it shows: not clipped away, as a control scrolled out
    /// of view is.
    shown: bool,
    group: Group,
}

/// The controls the focus can move between, as this frame drew them: those
/// of the open dialog, else of the open menu, else of the screen.
struct Controls {
    scope: Scope,
    controls: Vec<Control>,
    /// The surface that stands in for the focus while nothing has it.
    content: Option<egui::Id>,
    remembered: Vec<(Group, egui::Id)>,
}

impl Controls {
    fn read(ctx: &egui::Context) -> Self {
        let state = with_state(ctx, |state| state.clone());
        // Enabled focusable widgets the input reaches, in screen points, and
        // whether their clipped rect shows.
        let widgets: Vec<(egui::Id, egui::LayerId, egui::Rect, bool)> = ctx
            .viewport(|viewport| {
                viewport
                    .this_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, widgets)| widgets.iter())
                    .filter(|widget| widget.enabled && widget.sense.is_focusable())
                    .map(|widget| {
                        (
                            widget.id,
                            widget.layer_id,
                            widget.rect,
                            widget.interact_rect.is_positive(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .filter(|(id, layer, _, _)| {
                ctx.memory(|memory| memory.allows_interaction(*layer))
                    && !moduwu_design::passed_over_in_navigation(ctx, *id)
            })
            .map(|(id, layer, rect, shown)| {
                let rect = ctx
                    .layer_transform_to_global(layer)
                    .map_or(rect, |transform| transform * rect);
                (id, layer, rect, shown)
            })
            .filter(|(_, _, rect, _)| rect.is_positive())
            .collect();

        let modal = ctx.memory(|memory| memory.top_modal_layer().is_some());
        let popup = if !modal && egui::Popup::is_any_open(ctx) {
            // The menu shown last is drawn on top.
            let layers: Vec<egui::LayerId> = ctx.memory(|memory| memory.layer_ids().collect());
            layers.into_iter().rev().find(|layer| {
                layer.order >= egui::Order::Foreground
                    && widgets
                        .iter()
                        .any(|(_, widget_layer, _, _)| widget_layer == layer)
            })
        } else {
            None
        };
        let scope = match (modal, popup) {
            (true, _) => Scope::Modal,
            (false, Some(layer)) => Scope::Popup(layer),
            (false, None) => Scope::Screen,
        };

        let controls: Vec<Control> = widgets
            .into_iter()
            .filter(|(_, layer, _, _)| match scope {
                Scope::Popup(popup) => *layer == popup,
                Scope::Screen | Scope::Modal => true,
            })
            .map(|(id, _, rect, shown)| Control {
                id,
                rect,
                shown,
                group: match scope {
                    Scope::Screen => group_of(&state, id, rect),
                    Scope::Modal | Scope::Popup(_) => Group::Ungrouped,
                },
            })
            .collect();
        let content = state
            .surfaces
            .iter()
            .find(|(_, region)| *region == FocusRegion::Content)
            .map(|(id, _)| *id)
            .filter(|id| controls.iter().any(|control| control.id == *id));
        Self {
            scope,
            controls,
            content,
            remembered: state.remembered,
        }
    }

    fn get(&self, id: egui::Id) -> Option<Control> {
        self.controls
            .iter()
            .find(|control| control.id == id)
            .copied()
    }

    /// The control `step` moves the focus to from `focused`, if it moves. A
    /// focused control outside the scope, under a dialog or menu, is as good
    /// as none. An arrow reaches a control scrolled out of view only from its
    /// own group, whose scroll area then reveals it: from elsewhere, the
    /// hidden control would be picked for where it lies under another view.
    fn target(&self, focused: Option<egui::Id>, step: Step) -> Option<egui::Id> {
        let from = focused
            .and_then(|id| self.get(id))
            .or_else(|| self.content.and_then(|id| self.get(id)));
        let Some(from) = from else {
            return self.first();
        };
        let target = match step {
            Step::Toward(direction) => nearest_in_direction(
                from.rect,
                self.controls
                    .iter()
                    .filter(|control| {
                        control.id != from.id && (control.shown || control.group == from.group)
                    })
                    .map(|control| (control.id, control.rect)),
                direction,
            ),
            Step::Forward | Step::Backward => {
                let backward = step == Step::Backward;
                match self.scope {
                    Scope::Screen => self.next_group_entry(from.group, backward),
                    Scope::Modal | Scope::Popup(_) => self.next_control(from.id, backward),
                }
            }
        };
        target.filter(|target| Some(*target) != focused)
    }

    /// The first control: of the first group on the screen, or of a dialog or
    /// menu.
    fn first(&self) -> Option<egui::Id> {
        match self.scope {
            Scope::Screen => self.groups().first().and_then(|group| self.entry(*group)),
            Scope::Modal | Scope::Popup(_) => self.in_reading_order(|_| true).first().copied(),
        }
    }

    /// The ids of the controls `keep` keeps, in reading order.
    fn in_reading_order(&self, keep: impl Fn(&Control) -> bool) -> Vec<egui::Id> {
        let kept: Vec<&Control> = self
            .controls
            .iter()
            .filter(|control| keep(control))
            .collect();
        let rects: Vec<egui::Rect> = kept.iter().map(|control| control.rect).collect();
        reading_order(&rects)
            .into_iter()
            .map(|index| kept[index].id)
            .collect()
    }

    /// The control after `from` in reading order, or before it `backward`,
    /// wrapping around.
    fn next_control(&self, from: egui::Id, backward: bool) -> Option<egui::Id> {
        let order = self.in_reading_order(|_| true);
        let index = order.iter().position(|id| *id == from)?;
        order
            .get(wrapping_step(index, order.len(), backward))
            .copied()
    }

    /// The groups of the screen in reading order of their controls' bounds.
    fn groups(&self) -> Vec<Group> {
        let mut groups: Vec<(Group, egui::Rect)> = Vec::new();
        for control in &self.controls {
            match groups.iter_mut().find(|(group, _)| *group == control.group) {
                Some((_, bounds)) => *bounds = bounds.union(control.rect),
                None => groups.push((control.group, control.rect)),
            }
        }
        let rects: Vec<egui::Rect> = groups.iter().map(|(_, rect)| *rect).collect();
        reading_order(&rects)
            .into_iter()
            .map(|index| groups[index].0)
            .collect()
    }

    /// Where the focus enters the group after `from`'s, or before it
    /// `backward`, wrapping around.
    fn next_group_entry(&self, from: Group, backward: bool) -> Option<egui::Id> {
        let groups = self.groups();
        let index = groups.iter().position(|group| *group == from)?;
        self.entry(groups[wrapping_step(index, groups.len(), backward)])
    }

    /// The control last focused in `group`, or else its first.
    fn entry(&self, group: Group) -> Option<egui::Id> {
        self.remembered
            .iter()
            .find(|(remembered, _)| *remembered == group)
            .map(|(_, id)| *id)
            .filter(|id| self.get(*id).is_some_and(|control| control.group == group))
            .or_else(|| {
                self.in_reading_order(|control| control.group == group)
                    .first()
                    .copied()
            })
    }
}

/// The index after `index` among `len`, or before it `backward`, wrapping
/// around.
fn wrapping_step(index: usize, len: usize, backward: bool) -> usize {
    if backward {
        index.checked_sub(1).unwrap_or(len - 1)
    } else {
        (index + 1) % len
    }
}

/// The group of the control `id` at `rect`: a surface's own, or the
/// smallest region holding its centre, as a floating bar or list lies over a
/// larger region. A control scrolled out of its region lies beyond it, in
/// line with it across the scroll: it belongs to the nearest region it lines
/// up with.
fn group_of(state: &FocusState, id: egui::Id, rect: egui::Rect) -> Group {
    if state.surfaces.iter().any(|(surface, _)| *surface == id) {
        return Group::Surface(id);
    }
    let center = rect.center();
    let holding = state
        .regions
        .iter()
        .filter(|(_, region)| region.contains(center))
        .min_by(|(_, a), (_, b)| a.area().total_cmp(&b.area()));
    let lined_up = || {
        state
            .regions
            .iter()
            .filter(|(_, region)| {
                region.x_range().contains(center.x) || region.y_range().contains(center.y)
            })
            .min_by(|(_, a), (_, b)| {
                a.distance_sq_to_pos(center)
                    .total_cmp(&b.distance_sq_to_pos(center))
                    .then(a.area().total_cmp(&b.area()))
            })
    };
    holding
        .or_else(lined_up)
        .map_or(Group::Ungrouped, |(region, _)| Group::Region(*region))
}

/// Indices of `rects` in reading order: rows from the top, each from the
/// left. A port of `FocusFinder.FocusSorter.sort` (AOSP frameworks/base,
/// core/java/android/view/FocusFinder.java, Apache-2.0): sorted by top edge,
/// then bottom; a row lasts while the next rect starts above the lowest bottom
/// of the row so far; each row is sorted by left edge, then right. Both sorts
/// are stable, as Java's object sort is.
fn reading_order(rects: &[egui::Rect]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rects.len()).collect();
    order.sort_by(|a, b| {
        let (a, b) = (rects[*a], rects[*b]);
        a.top()
            .total_cmp(&b.top())
            .then(a.bottom().total_cmp(&b.bottom()))
    });
    let sort_row = |row: &mut [usize]| {
        row.sort_by(|a, b| {
            let (a, b) = (rects[*a], rects[*b]);
            a.left()
                .total_cmp(&b.left())
                .then(a.right().total_cmp(&b.right()))
        });
    };
    let mut row_start = 0;
    let mut row_bottom = f32::NEG_INFINITY;
    for index in 0..order.len() {
        let rect = rects[order[index]];
        if index > row_start && rect.top() >= row_bottom {
            sort_row(&mut order[row_start..index]);
            row_start = index;
            row_bottom = rect.bottom();
        } else {
            row_bottom = row_bottom.max(rect.bottom());
        }
    }
    sort_row(&mut order[row_start..]);
    order
}

/// The candidate nearest `source` toward `direction`, or none past the edge.
/// A port of `FocusFinder.isBetterCandidate` and its helpers (AOSP
/// frameworks/base, core/java/android/view/FocusFinder.java, Apache-2.0),
/// in points for Android's pixels: a candidate lies at least partly that way;
/// one in the source's beam (overlapping it across the direction) beats one
/// outside it; otherwise the lower of 13 × major² + minor² wins, the major
/// distance running along the direction between facing edges and the minor
/// across it between centres.
fn nearest_in_direction(
    source: egui::Rect,
    candidates: impl Iterator<Item = (egui::Id, egui::Rect)>,
    direction: Direction,
) -> Option<egui::Id> {
    let mut best: Option<(egui::Id, egui::Rect)> = None;
    for (id, rect) in candidates {
        let better = match best {
            None => is_candidate(source, rect, direction),
            Some((_, best_rect)) => is_better_candidate(direction, source, rect, best_rect),
        };
        if better {
            best = Some((id, rect));
        }
    }
    best.map(|(id, _)| id)
}

fn is_better_candidate(
    direction: Direction,
    source: egui::Rect,
    rect1: egui::Rect,
    rect2: egui::Rect,
) -> bool {
    if !is_candidate(source, rect1, direction) {
        return false;
    }
    if !is_candidate(source, rect2, direction) {
        return true;
    }
    if beam_beats(direction, source, rect1, rect2) {
        return true;
    }
    if beam_beats(direction, source, rect2, rect1) {
        return false;
    }
    let weighted = |rect| {
        let major = major_axis_distance(direction, source, rect);
        let minor = minor_axis_distance(direction, source, rect);
        13.0 * major * major + minor * minor
    };
    weighted(rect1) < weighted(rect2)
}

/// Whether `rect1` beats `rect2` by lying in `source`'s beam where `rect2`
/// does not. Toward the sides that always wins; up and down it wins unless
/// `rect2` lies wholly nearer.
fn beam_beats(
    direction: Direction,
    source: egui::Rect,
    rect1: egui::Rect,
    rect2: egui::Rect,
) -> bool {
    let rect1_in_beam = beams_overlap(direction, source, rect1);
    let rect2_in_beam = beams_overlap(direction, source, rect2);
    if rect2_in_beam || !rect1_in_beam {
        return false;
    }
    if !is_to_direction_of(direction, source, rect2) {
        return true;
    }
    if matches!(direction, Direction::Left | Direction::Right) {
        return true;
    }
    major_axis_distance(direction, source, rect1)
        < major_axis_distance_to_far_edge(direction, source, rect2)
}

/// Whether `dest` lies at least partly toward `direction` from `source`.
fn is_candidate(source: egui::Rect, dest: egui::Rect, direction: Direction) -> bool {
    match direction {
        Direction::Left => {
            (source.right() > dest.right() || source.left() >= dest.right())
                && source.left() > dest.left()
        }
        Direction::Right => {
            (source.left() < dest.left() || source.right() <= dest.left())
                && source.right() < dest.right()
        }
        Direction::Up => {
            (source.bottom() > dest.bottom() || source.top() >= dest.bottom())
                && source.top() > dest.top()
        }
        Direction::Down => {
            (source.top() < dest.top() || source.bottom() <= dest.top())
                && source.bottom() < dest.bottom()
        }
    }
}

/// Whether `rect1` and `rect2` overlap across `direction`.
fn beams_overlap(direction: Direction, rect1: egui::Rect, rect2: egui::Rect) -> bool {
    match direction {
        Direction::Left | Direction::Right => {
            rect2.bottom() > rect1.top() && rect2.top() < rect1.bottom()
        }
        Direction::Up | Direction::Down => {
            rect2.right() > rect1.left() && rect2.left() < rect1.right()
        }
    }
}

/// Whether `dest` lies wholly toward `direction` from `source`.
fn is_to_direction_of(direction: Direction, source: egui::Rect, dest: egui::Rect) -> bool {
    match direction {
        Direction::Left => source.left() >= dest.right(),
        Direction::Right => source.right() <= dest.left(),
        Direction::Up => source.top() >= dest.bottom(),
        Direction::Down => source.bottom() <= dest.top(),
    }
}

/// From `source`'s edge toward `direction` to `dest`'s nearest edge, at
/// least zero.
fn major_axis_distance(direction: Direction, source: egui::Rect, dest: egui::Rect) -> f32 {
    let distance = match direction {
        Direction::Left => source.left() - dest.right(),
        Direction::Right => dest.left() - source.right(),
        Direction::Up => source.top() - dest.bottom(),
        Direction::Down => dest.top() - source.bottom(),
    };
    distance.max(0.0)
}

/// From `source`'s edge toward `direction` to `dest`'s far edge, at least
/// one, to break ties with [`major_axis_distance`].
fn major_axis_distance_to_far_edge(
    direction: Direction,
    source: egui::Rect,
    dest: egui::Rect,
) -> f32 {
    let distance = match direction {
        Direction::Left => source.left() - dest.left(),
        Direction::Right => dest.right() - source.right(),
        Direction::Up => source.top() - dest.top(),
        Direction::Down => dest.bottom() - source.bottom(),
    };
    distance.max(1.0)
}

/// Between the centres of `source` and `dest` across `direction`.
fn minor_axis_distance(direction: Direction, source: egui::Rect, dest: egui::Rect) -> f32 {
    match direction {
        Direction::Left | Direction::Right => (source.center().y - dest.center().y).abs(),
        Direction::Up | Direction::Down => (source.center().x - dest.center().x).abs(),
    }
}
