//! The keyboard focus across the screen.
//!
//! Views divide the screen into [`FocusRegion`]s, registering each one's rect
//! every frame ([`region`]). F6 and Shift+F6 move the focus to the next and
//! previous region: to the control last focused there, or else to its first.
//! Tab and Shift+Tab walk every control, as egui does. The arrows move between
//! controls only within a region: egui's move by position is undone when it
//! leaves the region, and F6 crosses instead.
//!
//! A key surface ([`surface`]) is one focusable widget over content that takes
//! keys as a whole: the library grid, the filmstrip and the photo. While a
//! surface or nothing has the focus, every shortcut works
//! ([`KeyFocus::Photo`]); while another control has it, that control keeps the
//! keys that move and edit ([`KeyFocus::Control`]). Escape first leaves a
//! focused control: the press that clears egui's focus does nothing else.
//!
//! The state is view-local and kept in egui's memory.

use crate::app::KeyFocus;
use eframe::egui;

/// A part of the screen that F6 moves the focus to. F6 visits the regions
/// shown in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
    /// The regions registered this frame and the last.
    regions: Vec<(FocusRegion, egui::Rect)>,
    previous_regions: Vec<(FocusRegion, egui::Rect)>,
    /// The key surfaces shown this frame and the last.
    surfaces: Vec<egui::Id>,
    previous_surfaces: Vec<egui::Id>,
    /// The control last focused in each region.
    remembered: Vec<(FocusRegion, egui::Id)>,
    /// The control focused at the end of the last frame.
    last_focused: Option<egui::Id>,
    /// Whether an unmodified arrow was pressed during the last frame, which
    /// egui may have answered by moving the focus.
    arrow_pressed: bool,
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
        state.surfaces.contains(&focused) || state.previous_surfaces.contains(&focused)
    });
    if on_surface {
        KeyFocus::Photo
    } else {
        KeyFocus::Control
    }
}

/// A key surface over `rect`, labelled `label` for accessibility: focusable,
/// but not clickable, so the content below it takes the pointer. While it has
/// the focus, the arrows stay with its content instead of moving the focus,
/// and a ring shows it. Returns its response.
pub(crate) fn surface(
    ui: &egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    label: &str,
) -> egui::Response {
    let response = ui.interact(rect, id, egui::Sense::FOCUSABLE);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, label));
    with_state(ui.ctx(), |state| state.surfaces.push(id));
    if response.has_focus() {
        // egui applies the filter from the next frame on, which may be the
        // first with the focus here; an arrow then also cancels its move.
        let arrow = ui.input(|input| {
            [
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
            ]
            .into_iter()
            .any(|key| input.key_pressed(key))
        });
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
            if arrow {
                memory.move_focus(egui::FocusDirection::None);
            }
        });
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

/// Runs before the views and the shortcuts: undoes an arrow's move of the
/// focus out of its region, takes the Escape that left a control, and moves
/// the focus between regions on F6.
pub(crate) fn begin_frame(ctx: &egui::Context) {
    with_state(ctx, |state| {
        state.previous_regions = std::mem::take(&mut state.regions);
        state.previous_surfaces = std::mem::take(&mut state.surfaces);
    });
    let state = with_state(ctx, |state| state.clone());
    let focused = ctx.memory(|memory| memory.focused());
    let widgets = previous_widgets(ctx, &state);
    let region_of = |id: egui::Id| {
        widgets
            .iter()
            .find(|widget| widget.id == id)
            .and_then(|widget| widget.region)
    };

    // egui's move by position does not know the regions.
    if let (true, Some(before), Some(now)) = (state.arrow_pressed, state.last_focused, focused) {
        let (from, to) = (region_of(before), region_of(now));
        if now != before && from.is_some() && to.is_some() && from != to {
            ctx.memory_mut(|memory| memory.request_focus(before));
        }
    }

    // egui clears the focus on Escape before the frame. A control in a
    // region was left: the press is spent. A surface keeps its Escape, as do
    // dialogs and menus, which lie in no region, and a menu or dialog opened
    // over the control closes on it.
    let overlay = overlay_open(ctx);
    if let (Some(before), None, false) = (state.last_focused, focused, overlay) {
        if region_of(before).is_some() && !state.previous_surfaces.contains(&before) {
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
    }

    if overlay {
        return;
    }
    // `consume_key` ignores an extra Shift, so Shift+F6 is taken first.
    let backwards = ctx.input_mut(|input| {
        if input.consume_key(egui::Modifiers::SHIFT, egui::Key::F6) {
            Some(true)
        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::F6) {
            Some(false)
        } else {
            None
        }
    });
    if let Some(backwards) = backwards {
        let current = ctx.memory(|memory| memory.focused()).and_then(region_of);
        if let Some(target) = next_region_target(&state, &widgets, current, backwards) {
            ctx.memory_mut(|memory| memory.request_focus(target));
        }
    }
}

/// Runs after the views: remembers the focused control of each region and
/// whether an arrow may move the focus during egui's end of the frame.
pub(crate) fn end_frame(ctx: &egui::Context) {
    let focused = ctx.memory(|memory| memory.focused());
    let region = focused.and_then(|id| {
        let rect = ctx.viewport(|viewport| {
            let widget = viewport.this_pass.widgets.get(id)?;
            in_region_layer(widget.layer_id).then_some(widget.interact_rect)
        })?;
        with_state(ctx, |state| region_at(&state.regions, rect.center()))
    });
    let arrow_pressed = ctx.input(|input| {
        input.raw.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::ArrowLeft
                        | egui::Key::ArrowRight
                        | egui::Key::ArrowUp
                        | egui::Key::ArrowDown,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none()
            )
        })
    });
    with_state(ctx, |state| {
        if let (Some(region), Some(id)) = (region, focused) {
            state
                .remembered
                .retain(|(remembered, _)| *remembered != region);
            state.remembered.push((region, id));
        }
        state.last_focused = focused;
        state.arrow_pressed = arrow_pressed;
    });
}

/// Whether a dialog or menu has the keyboard, whose focus F6 leaves alone.
fn overlay_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx) || ctx.memory(|memory| memory.top_modal_layer().is_some())
}

/// A focusable widget of the last frame, with the region it lies in.
struct FocusableWidget {
    id: egui::Id,
    rect: egui::Rect,
    region: Option<FocusRegion>,
}

/// The enabled focusable widgets of the last frame. Menus, dialogs and
/// tooltips lie in no region.
fn previous_widgets(ctx: &egui::Context, state: &FocusState) -> Vec<FocusableWidget> {
    ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets.iter())
            .filter(|widget| widget.enabled && widget.sense.is_focusable())
            .map(|widget| FocusableWidget {
                id: widget.id,
                rect: widget.interact_rect,
                region: in_region_layer(widget.layer_id)
                    .then(|| region_at(&state.previous_regions, widget.interact_rect.center()))
                    .flatten(),
            })
            .collect()
    })
}

/// Panels and canvas areas belong to regions; menus, dialogs and tooltips
/// above them do not.
fn in_region_layer(layer: egui::LayerId) -> bool {
    matches!(layer.order, egui::Order::Background | egui::Order::Middle)
}

/// The region at `point`; the last registered wins where regions overlap,
/// as a later view is drawn over an earlier one.
fn region_at(regions: &[(FocusRegion, egui::Rect)], point: egui::Pos2) -> Option<FocusRegion> {
    regions
        .iter()
        .rev()
        .find(|(_, rect)| rect.contains(point))
        .map(|(region, _)| *region)
}

/// The control F6 focuses: in the next region after `current` with one (the
/// previous with `backwards`), the one last focused there, or else its first
/// from the top left.
fn next_region_target(
    state: &FocusState,
    widgets: &[FocusableWidget],
    current: Option<FocusRegion>,
    backwards: bool,
) -> Option<egui::Id> {
    let mut regions: Vec<FocusRegion> = state
        .previous_regions
        .iter()
        .map(|(region, _)| *region)
        .collect();
    regions.sort_unstable();
    regions.dedup();
    if backwards {
        regions.reverse();
    }
    let start = current
        .and_then(|current| regions.iter().position(|region| *region == current))
        .map_or(0, |index| index + 1);
    regions
        .iter()
        .cycle()
        .skip(start)
        .take(regions.len())
        .filter(|region| Some(**region) != current)
        .find_map(|region| {
            let remembered = state
                .remembered
                .iter()
                .find(|(remembered, _)| remembered == region)
                .map(|(_, id)| *id)
                .filter(|id| {
                    widgets
                        .iter()
                        .any(|widget| widget.id == *id && widget.region == Some(*region))
                });
            remembered.or_else(|| {
                widgets
                    .iter()
                    .filter(|widget| widget.region == Some(*region))
                    .min_by(|a, b| {
                        (a.rect.top(), a.rect.left())
                            .partial_cmp(&(b.rect.top(), b.rect.left()))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|widget| widget.id)
            })
        })
}
