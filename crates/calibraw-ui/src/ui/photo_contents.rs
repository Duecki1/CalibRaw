//! What Develop's panels and Portrait's sheet show of the open photo. While
//! one opens, also in place of another, they have nothing of it, or defaults
//! in place of its edit, until the RAW is there. Here its contents fade in
//! then, and the controls, dim meanwhile, brighten with the photo's values.
//!
//! [`begin_frame`] is the only place time passes; everything else reads how
//! far the contents are in. Only Develop has any of this, and only while
//! animations are on ([`motion::enabled`]): everywhere else contents show as
//! soon as they are there.

use crate::app::CalibRawApp;
use crate::ui::guide::motion::{self, Clock, Spring};
use eframe::egui::{self, Ui};

/// Stiffness of the controls dimming as a photo opens, slow enough that they
/// barely dip for one that opens at once, and of their brightening.
const DIM: f32 = 8.0;
const BRIGHTEN: f32 = 22.0;
/// The controls' opacity while a photo opens.
const DIM_OPACITY: f32 = 0.4;

#[derive(Clone, Copy)]
struct Contents {
    /// How far what only an open photo has is in, 0 to 1.
    photo: Spring,
    /// How bright the controls are, 0 at [`DIM_OPACITY`] and 1 at rest.
    controls: Spring,
    /// The frame time last passed in.
    frame: u64,
}

fn contents_id() -> egui::Id {
    egui::Id::new("calibraw-photo-contents")
}

fn contents(ctx: &egui::Context) -> Option<Contents> {
    ctx.data(|data| data.get_temp(contents_id()))
}

/// A photo is opening and none is shown yet.
pub(crate) fn loading(app: &CalibRawApp) -> bool {
    app.photo_is_opening() && app.develop.loaded_raw.is_none()
}

/// Moves the contents on by this frame, before any panel draws. `develop`:
/// Develop shows, in any arrangement.
pub(crate) fn begin_frame(ctx: &egui::Context, develop: bool, loading: bool) {
    if !develop || !motion::enabled(ctx) {
        ctx.data_mut(|data| data.remove::<Contents>(contents_id()));
        return;
    }
    let target = if loading { 0.0 } else { 1.0 };
    let frame = ctx.cumulative_frame_nr();
    let mut contents = contents(ctx).unwrap_or(Contents {
        photo: Spring::at(target),
        controls: Spring::at(target),
        frame,
    });
    if loading {
        // The last photo's are gone with it.
        contents.photo = Spring::at(0.0);
    }
    // A pass egui runs again does not move them twice.
    if std::mem::replace(&mut contents.frame, frame) != frame {
        let clock = Clock::of(ctx);
        contents.photo.step(target, motion::FADE_IN, clock);
        let stiffness = if loading { DIM } else { BRIGHTEN };
        contents.controls.step(target, stiffness, clock);
    }
    if contents.photo.value() != target || contents.controls.value() != target {
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(contents_id(), contents));
}

/// How far what only an open photo has is in, from 0 to 1 at rest.
pub(crate) fn shown(ctx: &egui::Context) -> f32 {
    contents(ctx).map_or(1.0, |contents| contents.photo.value().clamp(0.0, 1.0))
}

/// Fades in what `ui` draws from here on, which only an open photo has.
pub(crate) fn fade_in(ui: &mut Ui) {
    let shown = shown(ui.ctx());
    if shown < 1.0 {
        ui.multiply_opacity(shown);
    }
}

/// Dims the controls `ui` draws from here on while a photo opens: they are at
/// their defaults until its edit is there.
pub(crate) fn dim_controls(ui: &mut Ui) {
    if let Some(contents) = contents(ui.ctx()) {
        let brightness = contents.controls.value().clamp(0.0, 1.0);
        ui.multiply_opacity(egui::lerp(DIM_OPACITY..=1.0, brightness));
    }
}

/// Gives controls that are disabled while a photo opens the `opacity` of the
/// ones around them, where [`dim_controls`] dims those already.
pub(crate) fn keep_opacity(ui: &mut Ui, opacity: f32) {
    if contents(ui.ctx()).is_some() {
        ui.set_opacity(opacity);
    }
}

/// How long an animation of `seconds` takes that only Develop shows: 0
/// everywhere else.
pub(crate) fn seconds(ctx: &egui::Context, seconds: f32) -> f32 {
    if contents(ctx).is_some() {
        motion::seconds(ctx, seconds)
    } else {
        0.0
    }
}
