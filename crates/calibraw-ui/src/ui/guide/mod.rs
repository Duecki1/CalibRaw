//! Tutorials and feature popups.
//!
//! A tutorial ([`tour`]) belongs to a screen: the first time the screen
//! opens it dims the app ([`overlay`]) and points at the screen's main
//! parts, a few at a time. Views mark those parts ([`anchors`]) as they draw
//! them. A feature popup ([`popup`]) explains one control beside it while
//! the pointer rests on it. When they start and what the user's answers
//! change is the app's (`app::guide`).
//!
//! The springs ([`motion`]) and the tutorial's bar are presentation that
//! would belong in Moduwu; they move there once Moduwu takes them.

pub(crate) mod anchors;
mod clip;
mod motion;
pub(crate) mod overlay;
pub(crate) mod popup;
pub(crate) mod tour;

pub(crate) use anchors::Anchor;
pub(crate) use popup::{explain, Explainer, PopupState};
