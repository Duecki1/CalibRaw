//! Whether a canvas gesture is running: a stroke, a shape drag, colour
//! sampling or an effect handle. The one answer every surface over the photo
//! asks for before it clears out of the way.
//!
//! A tool claims the press it works with ([`claim_photo`]). Once that press
//! has moved a few points, the surfaces fade and take no part in the stroke
//! until it ends, so a tap, or the hold that shows the original, leaves them
//! as they are. Only their opacity changes: layout, the viewport and the
//! detail render stay, so the photo cannot move under the finger.
//!
//! Two lesser claims last as long as the press of a dragged control, to keep
//! the photo readable while its effect changes.
//!
//! Every claim names the press it was made for, and [`begin_frame`] drops the
//! claims of any other, so no state outlives its gesture.

use eframe::egui;

/// How far a press travels, in points, before it is a gesture; the hold that
/// shows the original gives up at the same distance.
const MOVE_DISTANCE: f32 = 12.0;
/// How long the surfaces take to fade out and to return, in seconds.
const FADE_OUT: f32 = 0.1;
const FADE_IN: f32 = 0.15;

#[derive(Clone, Copy)]
struct State {
    /// The overlay Develop layout, where the tool surfaces lie over the photo.
    overlay: bool,
    /// The press a canvas tool works with, as its start time.
    photo: Option<f64>,
    /// That press has moved far enough to be a gesture.
    moved: bool,
    /// The press of a dragged control that hides shape guides.
    guides: Option<f64>,
    /// The press of a dragged control that shows the brush ring at the
    /// photo's centre.
    ring: Option<f64>,
    /// The surfaces' opacity this frame: 1 at rest, 0 while a gesture runs.
    opacity: f32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            overlay: false,
            photo: None,
            moved: false,
            guides: None,
            ring: None,
            opacity: 1.0,
        }
    }
}

fn state_id() -> egui::Id {
    egui::Id::new("canvas-gesture")
}

fn state(ctx: &egui::Context) -> State {
    ctx.data(|data| data.get_temp(state_id()))
        .unwrap_or_default()
}

fn update(ctx: &egui::Context, change: impl FnOnce(&mut State)) {
    let mut state = state(ctx);
    change(&mut state);
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

/// Updates the state from this frame's input, before anything draws.
/// `overlay` says the overlay Develop layout shows.
pub(crate) fn begin_frame(ctx: &egui::Context, overlay: bool) {
    // A second finger turns a gesture into navigation.
    let (press, travel) = ctx.input(|input| {
        let down = input.pointer.primary_down() && input.multi_touch().is_none();
        let press = input.pointer.press_start_time().filter(|_| down);
        let travel = input
            .pointer
            .press_origin()
            .zip(input.pointer.latest_pos())
            .map_or(0.0, |(from, to)| from.distance(to));
        (press, travel)
    });
    let mut next = state(ctx);
    let current = |claim: Option<f64>| claim.filter(|&claim| Some(claim) == press);
    next.overlay = overlay;
    next.photo = current(next.photo);
    next.guides = current(next.guides);
    next.ring = current(next.ring);
    next.moved = next.photo.is_some() && (next.moved || travel > MOVE_DISTANCE);
    // The animation runs towards its target at the pace of the way it goes.
    next.opacity = ctx.animate_bool_with_time(
        state_id().with("opacity"),
        !next.moved,
        crate::ui::guide::motion::seconds(ctx, if next.moved { FADE_OUT } else { FADE_IN }),
    );
    ctx.data_mut(|data| data.insert_temp(state_id(), next));
}

/// The press now down, which a claim is made for.
fn current_press(ctx: &egui::Context) -> Option<f64> {
    ctx.input(|input| input.pointer.press_start_time())
}

/// A canvas tool works with the current press.
pub(crate) fn claim_photo(ctx: &egui::Context) {
    let Some(press) = current_press(ctx) else {
        return;
    };
    if state(ctx).photo != Some(press) {
        update(ctx, |state| {
            state.photo = Some(press);
            state.moved = false;
        });
    }
}

/// The canvas gesture was cancelled while its press is still down.
pub(crate) fn release_photo(ctx: &egui::Context) {
    update(ctx, |state| {
        state.photo = None;
        state.moved = false;
    });
}

/// A canvas gesture is running: surfaces over the photo are cleared, and the
/// stroke continues where they were.
pub(crate) fn clears_surfaces(ctx: &egui::Context) -> bool {
    state(ctx).moved
}

/// As [`clears_surfaces`] in the overlay layout, whose surfaces cover parts
/// of the canvas the tools otherwise leave alone.
pub(crate) fn uncovers_canvas(ctx: &egui::Context) -> bool {
    let state = state(ctx);
    state.overlay && state.moved
}

/// The opacity of a surface that only the overlay layout puts over the photo,
/// for what paints without a `Ui` of its own.
pub(crate) fn surface_opacity(ctx: &egui::Context) -> f32 {
    let state = state(ctx);
    if state.overlay {
        state.opacity
    } else {
        1.0
    }
}

/// Fades a surface of the overlay layout, such as its sheet; the docked
/// panels beside the photo stay.
pub(crate) fn fade_surface(ui: &mut egui::Ui) {
    let opacity = surface_opacity(ui.ctx());
    ui.multiply_opacity(opacity);
}

/// Fades the mask list or side strip, which floats over the photo in every
/// layout.
pub(crate) fn fade_mask_list(ui: &mut egui::Ui) {
    let opacity = state(ui.ctx()).opacity;
    ui.multiply_opacity(opacity);
}

/// A dragged control changed its value: hide the shape guides until it is
/// released. Does nothing for a value changed otherwise, such as by a key.
pub(crate) fn claim_hide_guides(ctx: &egui::Context) {
    let press = current_press(ctx).filter(|_| super::interaction::control_dragged(ctx));
    if press.is_some() && state(ctx).guides != press {
        update(ctx, |state| state.guides = press);
        ctx.request_repaint();
    }
}

/// Shape outlines and handles are out of the way of a dragged adjustment.
pub(crate) fn hides_guides(ctx: &egui::Context) -> bool {
    state(ctx).guides.is_some()
}

/// A dragged control changed the brush's size, feather, opacity or flow: show
/// the brush ring at the photo's centre until it is released.
pub(crate) fn claim_brush_ring(ctx: &egui::Context) {
    let press = current_press(ctx).filter(|_| super::interaction::control_dragged(ctx));
    if press.is_some() && state(ctx).ring != press {
        update(ctx, |state| state.ring = press);
        ctx.request_repaint();
    }
}

/// The brush ring shows at the photo's centre rather than under the pointer.
pub(crate) fn centres_brush_ring(ctx: &egui::Context) -> bool {
    state(ctx).ring.is_some()
}
