//! The motion of the tutorial overlay, the feature popups and the Portrait
//! tool sheet: critically damped springs, stepped exactly, so a value keeps
//! its velocity when its target changes mid-flight and never overshoots a
//! target it starts still towards.
//!
//! This is reusable presentation that would belong in Moduwu, which this
//! repository only reads; it moves there once Moduwu takes it.

use eframe::egui::{self, Pos2, Rect};

/// Moduwu's `style.animation_time`, which the motion here is tuned for.
const THEME_ANIMATION_TIME: f32 = 0.15;

/// The longest step a frame may take, in seconds: a stalled frame resumes
/// the motion where it was rather than jumping to its end.
const MAX_STEP: f32 = 0.05;

/// How far a value may be from its target, and how fast it may still move
/// (in units per second, divided by its stiffness), to count as settled.
const SETTLE_DISTANCE: f32 = 0.002;

/// Whether the interface animates: the style's animation time is 0 while the
/// Reduce animation setting is on ([`crate::ui::theme::apply_motion`]) and in
/// the UI review harness.
pub(crate) fn enabled(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time > 0.0
}

/// How long an animation of `seconds` takes: 0 while animations are off
/// ([`enabled`]). Every animation that does not take the style's own time
/// passes its length through this.
pub(crate) fn seconds(ctx: &egui::Context, seconds: f32) -> f32 {
    if enabled(ctx) {
        seconds
    } else {
        0.0
    }
}

/// One frame's clock for the springs: the time step, already stretched by
/// the motion scale, or `None` when animations are off and every value snaps
/// to its target.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    step: Option<f32>,
}

impl Clock {
    /// The clock of the frame `ctx` is drawing. The motion scale is the
    /// style's animation time over Moduwu's: 0 (the UI review harness, or
    /// reduced motion) snaps, larger values slow everything down alike.
    pub(crate) fn of(ctx: &egui::Context) -> Self {
        let scale = ctx.global_style().animation_time / THEME_ANIMATION_TIME;
        let dt = ctx.input(|input| input.stable_dt).min(MAX_STEP);
        Self {
            step: (scale > 0.0).then(|| dt / scale),
        }
    }
}

/// A critically damped spring on one value.
///
/// With stiffness `w` (1/s), x'' + 2w x' + w² x = 0 about the target has the
/// closed-form solution x(t) = (c1 + c2 t) e^(−wt), c1 = x0, c2 = v0 + w x0
/// (the critically damped oscillator, J. R. Taylor, *Classical Mechanics*,
/// 2005, §5.4, eq. 5.43). Stepping with it is exact for any time step, so
/// the motion does not depend on the frame rate. Started at rest it settles
/// within 1 % of the distance after about 6.6 / w seconds without
/// overshooting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Spring {
    value: f32,
    velocity: f32,
}

impl Spring {
    pub(crate) const fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    pub(crate) const fn value(self) -> f32 {
        self.value
    }

    /// Moves the value towards `target` with `stiffness` for one frame.
    pub(crate) fn step(&mut self, target: f32, stiffness: f32, clock: Clock) {
        let Some(dt) = clock.step else {
            *self = Self::at(target);
            return;
        };
        let offset = self.value - target;
        let c2 = self.velocity + stiffness * offset;
        let decay = (-stiffness * dt).exp();
        self.value = target + (offset + c2 * dt) * decay;
        // d/dt of (c1 + c2 t) e^(−wt) = (c2 − w (c1 + c2 t)) e^(−wt).
        self.velocity = (c2 - stiffness * (offset + c2 * dt)) * decay;
        if self.settled(target, stiffness) {
            *self = Self::at(target);
        }
    }

    fn settled(self, target: f32, stiffness: f32) -> bool {
        (self.value - target).abs() < SETTLE_DISTANCE
            && self.velocity.abs() < SETTLE_DISTANCE * stiffness
    }
}

/// A point on two springs, which share their stiffness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SpringPos {
    x: Spring,
    y: Spring,
}

impl SpringPos {
    pub(crate) const fn at(point: Pos2) -> Self {
        Self {
            x: Spring::at(point.x),
            y: Spring::at(point.y),
        }
    }

    pub(crate) const fn value(self) -> Pos2 {
        Pos2::new(self.x.value(), self.y.value())
    }

    /// Moves the point towards `target` with `stiffness` for one frame.
    pub(crate) fn step(&mut self, target: Pos2, stiffness: f32, clock: Clock) {
        self.x.step(target.x, stiffness, clock);
        self.y.step(target.y, stiffness, clock);
    }

    pub(crate) fn settled(self, target: Pos2, stiffness: f32) -> bool {
        // Points move in screen points: a tenth of one is invisible.
        (self.value() - target).length() < 0.1
            && self.x.velocity.hypot(self.y.velocity) < 0.1 * stiffness
    }
}

/// The edge of a [`SpringRect`] that moves first.
const LEAD_STIFFNESS: f32 = 16.0;
/// The edge that follows it, which stretches the rect along its way.
const TRAIL_STIFFNESS: f32 = 10.0;

/// A rect that moves like a selection being dragged across a desktop: along
/// each axis the edge facing the way it goes leads and the other trails, so
/// it stretches as it travels and closes up as it arrives. Opening, it is
/// dragged out from its top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SpringRect {
    min: SpringPos,
    max: SpringPos,
}

impl SpringRect {
    /// Collapsed at the top-left corner of `rect`, to be dragged open.
    pub(crate) const fn collapsed_at(rect: Rect) -> Self {
        Self {
            min: SpringPos::at(rect.min),
            max: SpringPos::at(rect.min),
        }
    }

    /// The rect as it shows, its corners in order however they move.
    pub(crate) fn value(self) -> Rect {
        Rect::from_two_pos(self.min.value(), self.max.value())
    }

    pub(crate) fn step(&mut self, target: Rect, clock: Clock) {
        let current = self.value();
        let (min, max) = (self.min.value(), self.max.value());
        // Per axis, the edge on the side the rect travels towards leads.
        let towards = target.center() - current.center();
        let stiffness = |leads: bool| {
            if leads {
                LEAD_STIFFNESS
            } else {
                TRAIL_STIFFNESS
            }
        };
        let (min_x, max_x) = (stiffness(towards.x <= 0.0), stiffness(towards.x > 0.0));
        let (min_y, max_y) = (stiffness(towards.y <= 0.0), stiffness(towards.y > 0.0));
        self.min.x.step(target.min.x, min_x, clock);
        self.min.y.step(target.min.y, min_y, clock);
        self.max.x.step(target.max.x, max_x, clock);
        self.max.y.step(target.max.y, max_y, clock);
        // A rect opening from its corner keeps that corner still.
        if min == max {
            self.min = SpringPos::at(target.min);
        }
    }

    pub(crate) fn settled(self, target: Rect) -> bool {
        self.min.settled(target.min, TRAIL_STIFFNESS)
            && self.max.settled(target.max, TRAIL_STIFFNESS)
    }
}

/// Stiffness of a fade in, settling in about 0.2 s.
pub(crate) const FADE_IN: f32 = 30.0;
/// Stiffness of a fade out, settling in about 0.12 s.
pub(crate) const FADE_OUT: f32 = 50.0;
/// Stiffness of the scrim, which opens the tutorial in about 0.25 s.
pub(crate) const SCRIM: f32 = 24.0;
/// Stiffness of what glides, such as the tutorial's buttons and a popup
/// moving to the next control.
pub(crate) const GLIDE: f32 = 16.0;
