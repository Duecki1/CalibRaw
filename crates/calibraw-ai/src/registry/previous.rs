//! The files that v1.5.1 to v1.6.1 downloaded for the models whose constants
//! were folded afterwards (`packaging/models/fold_graph.py`). The new files
//! have the same cache filenames and only load faster, so a user who cannot
//! download them, such as offline, may keep using the old ones
//! ([`crate::ModelFiles::Previous`]).
//!
//! migration: remove in v1.9.0, with `ModelFiles::Previous`,
//! `ModelPresence::Previous`, the CPU nodes of `birefnet_session` and the
//! consent dialog's button (`calibraw-ui`, `AiState::previous_models`). Old
//! files are then replaced after the usual download question.

use super::artifact::ModelArtifact;
use super::{AiModel, ModelSpec};

impl ModelSpec {
    /// The file this model had before its current one, if it still works.
    pub(crate) const fn previous_artifact(&self) -> Option<ModelArtifact> {
        let (sha256, bytes) = match self.id {
            AiModel::BiRefNet => (
                "7c0194fad87cc56371054c14e3cff16ee40b095dcae1183321e6c4b5bb8e21d4",
                223_665_266,
            ),
            AiModel::BiRefNetLow => (
                "f5c9e0044d82d9ce8023b2f3ce4b7879621361630da3ee6a78315f27f1238b85",
                204_958_552,
            ),
            AiModel::BiRefNetLowFp16 => (
                "d6d1c6dc4cb451fa1e56f3cbb1035dd803e6a4fc04e5c71ca0f373d0a71f7b44",
                104_756_493,
            ),
            AiModel::SamEncoder => (
                "667384d1e686de6828b841ac8a24db0fafa2b3452494225f82eeedac56141230",
                109_471_931,
            ),
            AiModel::BigLama => (
                "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6",
                208_044_816,
            ),
            _ => return None,
        };
        Some(ModelArtifact {
            url: None,
            sha256,
            bytes,
            ..self.artifact
        })
    }
}
