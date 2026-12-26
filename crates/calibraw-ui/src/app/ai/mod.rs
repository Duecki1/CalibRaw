use super::*;
use calibraw_ai::models::masks::{AiMaskModel, AiMaskProgress, AiMaskResult};
use calibraw_ai::models::object::ObjectMaskProgress;
use calibraw_ai::models::subject::SubjectModelPrecision;
use tasks::{generated_feature, generated_model};

fn generated_mask_model(kind: MaskKind) -> Option<AiMaskModel> {
    match kind {
        MaskKind::Subject | MaskKind::Background => Some(AiMaskModel::Subject),
        MaskKind::Sky => Some(AiMaskModel::Sky),
        MaskKind::DepthRange => Some(AiMaskModel::Depth),
        _ => None,
    }
}

const AI_MASK_SOURCE_MAX_EDGE: u32 = 4096;
const AI_MASK_SOURCE_MAX_PIXELS: u64 = 12_000_000;
/// Constrained-memory mask-source edge when system memory allows running the
/// capture beside the open previews (e.g. 8–12 GB phones).
pub(super) const AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_HIGH: u32 = 2048;
/// Constrained-memory mask-source edge when previews are released first for AI
/// models (e.g. 4 GB tablets like Lenovo Tab M11): 1536×1024 holds ~6.3 MiB of
/// RGBA8 after the temporary capture graph drops while still exceeding BiRefNet
/// and SAM's 1024 px input.
pub(super) const AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_LOW: u32 = 1536;
/// Minimum dedicated mask-source edge attempted if a larger temporary graph
/// exceeds the GPU working-set budget.
pub(super) const AI_MASK_SOURCE_FALLBACK_EDGE: u32 = 1024;

pub(super) fn ai_mask_source_proxy_edge(width: u32, height: u32, max_edge: u32) -> u32 {
    let longest = width.max(height).max(1);
    let shortest = width.min(height).max(1);
    let pixel_limited_edge = ((AI_MASK_SOURCE_MAX_PIXELS as f64 * longest as f64 / shortest as f64)
        .sqrt()
        .floor() as u32)
        .max(1);
    longest
        .min(max_edge.max(1))
        .min(AI_MASK_SOURCE_MAX_EDGE)
        .min(pixel_limited_edge)
}

mod consent;
mod generated;
mod models;
mod object;
mod people;
mod preview_memory;
mod source;
mod state;
mod tasks;
mod update;

pub(in crate::app) use object::ObjectJobTarget;
pub(crate) use object::ObjectTarget;
pub(crate) use people::PeopleState;
pub(crate) use source::MaskSourceCapture;
pub(in crate::app) use source::{render_mask_source, CaptureError, MaskSourceUse};
pub(crate) use update::AiUpdate;
