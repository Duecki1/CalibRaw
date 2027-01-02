pub mod pipeline {
    pub use calibraw_gpu::pipeline::*;
}

mod config;
mod job_stop;
mod jobs;
pub mod models;
mod placement;
mod registry;
mod run_times;
pub mod runtime;
mod slot;
pub mod suitability;

#[cfg(not(target_os = "android"))]
pub use config::desktop_model_root;
pub use config::{
    configure, gpu_ai_supported, update, AiConfig, AiConfigChange, GpuIdentity, RuntimeSource,
    Sha256,
};
pub use jobs::{AiDownloads, AiJobEvent, ModelFiles};
pub use placement::{
    ai_acceleration_enabled, ai_session_statuses, end_gpu_job_records, gpu_ai_activity,
    gpu_job_in_progress, take_ai_gpu_device_loss, AiSessionStatus, CpuReason, GpuAiActivity,
    GpuBuffers, GpuProvider, Placement,
};
pub use registry::install::{ModelDownloadProgress, ModelPresence};
pub use registry::{AiFeature, InputShape, ModelInfo};
pub use slot::{release_idle_gpu_session, set_warm_ai_features, AiFeatureSet};
