//! A photo's Camera match: off, on with a look fitted to its reference, or
//! on and waiting for that fit.

use super::{CameraLook, MatchReference, ReferenceImage};
use serde::{Deserialize, Serialize};

/// A photo's Camera match. A look is fitted to one photo's own reference, its
/// embedded preview or an image of it the user chose ([`MatchReference`]), so
/// neither ever moves to another photo: copy and paste move only whether
/// Camera match is on and its amount ([`Self::component`],
/// [`Self::with_amount`]), and a photo that has no look of its own then waits
/// for a fit ([`Self::Pending`]), which runs when it is open.
///
/// Saved in a sidecar as the fields of [`CameraMatchFields`]: a fitted look
/// as `camera_look`, as before this state existed, a pending fit as
/// `camera_match_pending`, a chosen image as `camera_match_image` beside
/// either, nothing when off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "CameraMatchFields", into = "CameraMatchFields")]
pub enum CameraMatch {
    #[default]
    Off,
    /// On at `amount` (0–1), without a look yet: it is fitted when the photo
    /// is open, and the photo renders without one until then.
    Pending {
        amount: f32,
        reference: MatchReference,
    },
    /// On, with the look fitted to this photo's `reference` and the amount it
    /// applies.
    Fitted {
        look: CameraLook,
        reference: MatchReference,
    },
}

impl CameraMatch {
    /// On at the default amount, waiting for a fit to the embedded preview.
    pub const PENDING_DEFAULT: Self = Self::Pending {
        amount: CameraLook::DEFAULT_AMOUNT,
        reference: MatchReference::EmbeddedPreview,
    };

    /// The fitted look, which renders.
    pub fn look(&self) -> Option<&CameraLook> {
        match self {
            Self::Fitted { look, .. } => Some(look),
            Self::Off | Self::Pending { .. } => None,
        }
    }

    /// What the look is or will be fitted to, while on.
    pub fn reference(&self) -> Option<&MatchReference> {
        match self {
            Self::Off => None,
            Self::Pending { reference, .. } | Self::Fitted { reference, .. } => Some(reference),
        }
    }

    /// The image the user chose to match the photo to, if any.
    pub fn reference_image(&self) -> Option<&ReferenceImage> {
        self.reference().and_then(MatchReference::image)
    }

    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    /// What copy and paste moves: the amount while on, `None` while off.
    pub fn component(&self) -> Option<f32> {
        match self {
            Self::Off => None,
            Self::Pending { amount, .. } => Some(*amount),
            Self::Fitted { look, .. } => Some(look.amount()),
        }
    }

    /// On at `amount`: this photo's own look at it, or a fit to come when it
    /// has none, to the reference it has.
    pub fn with_amount(self, amount: f32) -> Self {
        match self {
            Self::Fitted {
                mut look,
                reference,
            } => {
                look.set_amount(amount);
                Self::Fitted { look, reference }
            }
            Self::Off => Self::Pending {
                amount: sanitized_amount(amount),
                reference: MatchReference::EmbeddedPreview,
            },
            Self::Pending { reference, .. } => Self::Pending {
                amount: sanitized_amount(amount),
                reference,
            },
        }
    }

    /// As a first open leaves it with Camera match on: at the default amount,
    /// with the look of the embedded preview, or a fit to it when this photo
    /// has none or is matched to a chosen image.
    pub fn reset(self) -> Self {
        if self.reference_image().is_some() {
            Self::PENDING_DEFAULT
        } else {
            self.with_amount(CameraLook::DEFAULT_AMOUNT)
        }
    }

    /// Waiting for a new fit at the same amount and to the same reference
    /// when a look is fitted, for an edit whose rendering changes: a look
    /// corrects the rendering it was fitted to
    /// (`ExposureParams::source_reference`) and no other.
    pub fn awaiting_refit(self) -> Self {
        match self {
            Self::Fitted { look, reference } => Self::Pending {
                amount: look.amount(),
                reference,
            },
            state => state,
        }
    }

    /// The state a finished fit of this photo to its reference leaves: a
    /// pending match takes `fitted` at its amount, or turns off when the
    /// photo had no look to match (`None`). Other states stay.
    pub fn resolved(self, fitted: Option<&CameraLook>) -> Self {
        match (self, fitted) {
            (Self::Pending { amount, reference }, Some(look)) => {
                let mut look = look.clone();
                look.set_amount(amount);
                Self::Fitted { look, reference }
            }
            (Self::Pending { .. }, None) => Self::Off,
            (state, _) => state,
        }
    }
}

fn sanitized_amount(amount: f32) -> f32 {
    if amount.is_finite() {
        amount.clamp(0.0, 1.0)
    } else {
        CameraLook::DEFAULT_AMOUNT
    }
}

/// How a sidecar stores a [`CameraMatch`], flattened into the edit state.
#[derive(Clone, Default, Serialize, Deserialize)]
struct CameraMatchFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera_look: Option<CameraLook>,
    /// The amount of a pending fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera_match_pending: Option<f32>,
    /// The image the look is fitted to in place of the embedded preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera_match_image: Option<ReferenceImage>,
}

impl From<CameraMatchFields> for CameraMatch {
    fn from(fields: CameraMatchFields) -> Self {
        let reference = fields
            .camera_match_image
            .map_or(MatchReference::EmbeddedPreview, MatchReference::Image);
        match (fields.camera_look, fields.camera_match_pending) {
            // A file holding both was not written by this version; the
            // fitted look is the one that renders.
            (Some(look), _) => Self::Fitted { look, reference },
            (None, Some(amount)) => Self::Pending {
                amount: sanitized_amount(amount),
                reference,
            },
            (None, None) => Self::Off,
        }
    }
}

impl From<CameraMatch> for CameraMatchFields {
    fn from(state: CameraMatch) -> Self {
        let image = |reference| match reference {
            MatchReference::EmbeddedPreview => None,
            MatchReference::Image(image) => Some(image),
        };
        match state {
            CameraMatch::Off => Self::default(),
            CameraMatch::Pending { amount, reference } => Self {
                camera_look: None,
                camera_match_pending: Some(amount),
                camera_match_image: image(reference),
            },
            CameraMatch::Fitted { look, reference } => Self {
                camera_look: Some(look),
                camera_match_pending: None,
                camera_match_image: image(reference),
            },
        }
    }
}
