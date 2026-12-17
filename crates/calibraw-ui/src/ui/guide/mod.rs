//! Tutorials and feature popups.
//!
//! A tutorial ([`tour`]) belongs to a screen: the first time the screen
//! opens it dims the app ([`overlay`]) and points at the screen's main
//! parts, a few at a time. Views mark those parts ([`anchors`]) as they draw
//! them. A feature popup ([`popup`]) explains one control beside it while
//! the pointer rests on it. Slides ([`slides`]) explain what a picker offers,
//! one thing a slide, where nothing rests on a control. When they start and
//! what the user's answers change is the app's (`app::guide`).
//!
//! The springs ([`motion`]) and the paging controls ([`paging`]) are
//! presentation that would belong in Moduwu; they move there once Moduwu
//! takes them.

pub(crate) mod anchors;
mod clip;
mod media;
pub(crate) mod motion;
pub(crate) mod overlay;
pub(crate) mod paging;
pub(crate) mod popup;
pub(crate) mod slides;
pub(crate) mod tour;

pub(crate) use anchors::Anchor;
pub(crate) use popup::{explain, Explainer, PopupState};

use eframe::egui::{self, Rect};

/// Paints the card that callouts and popups show their text on: the theme's
/// window, with its shadow.
fn paint_card(painter: &egui::Painter, visuals: &egui::Visuals, rect: Rect, radius: f32) {
    painter.add(visuals.popup_shadow.as_shape(rect, radius));
    painter.rect(
        rect,
        radius,
        visuals.window_fill,
        visuals.window_stroke,
        egui::StrokeKind::Inside,
    );
}
