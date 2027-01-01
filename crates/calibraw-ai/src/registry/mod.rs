//! Every published model: what is downloaded, how its session is set up and
//! how long it stays loaded. Download URLs, SHA-256 pins and cache file names
//! are on-disk state; change them only together with a new artifact.

pub(crate) mod artifact;
pub(crate) mod install;
mod previous;

use crate::config::{MemoryClass, CAPABILITIES};
use crate::pipeline::BIG_LAMA_INPUT_EDGE;
use crate::placement::quirks::WebGpuCpuNodes;
use crate::placement::{CpuFallbackProfile, SessionOptions};
use crate::slot::ModelRetention;
use artifact::{DownloadOptions, ModelArtifact};
use install::ModelInstallSpec;
use std::time::Duration;

/// A published model; each has one [`ModelSpec`] and its own session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiModel {
    BiRefNet,
    BiRefNetLow,
    BiRefNetFp16,
    BiRefNetLowFp16,
    SkySeg,
    Depth,
    SamEncoder,
    SamDecoder,
    SamHqEncoder,
    SamHqDecoder,
    CascadePsp,
    BigLama,
    FluxEncoder,
    FluxTransformer,
    FluxDecoder,
    GreycardFastBayer,
    GreycardFastXTrans,
    GreycardBestBayer,
    GreycardBestXTrans,
    PersonDetector,
    BodyParts,
    AutoWhiteBalance,
}

impl AiModel {
    pub(crate) const fn spec(self) -> &'static ModelSpec {
        match self {
            Self::BiRefNet => &BIREFNET,
            Self::BiRefNetLow => &BIREFNET_LOW,
            Self::BiRefNetFp16 => &BIREFNET_FP16,
            Self::BiRefNetLowFp16 => &BIREFNET_LOW_FP16,
            Self::SkySeg => &SKYSEG,
            Self::Depth => &DEPTH,
            Self::SamEncoder => &SAM_ENCODER,
            Self::SamDecoder => &SAM_DECODER,
            Self::SamHqEncoder => &SAM_HQ_ENCODER,
            Self::SamHqDecoder => &SAM_HQ_DECODER,
            Self::CascadePsp => &CASCADE_PSP,
            Self::BigLama => &BIG_LAMA,
            Self::FluxEncoder => &FLUX_ENCODER,
            Self::FluxTransformer => &FLUX_TRANSFORMER,
            Self::FluxDecoder => &FLUX_DECODER,
            Self::GreycardFastBayer => &GREYCARD_FAST_BAYER,
            Self::GreycardFastXTrans => &GREYCARD_FAST_XTRANS,
            Self::GreycardBestBayer => &GREYCARD_BEST_BAYER,
            Self::GreycardBestXTrans => &GREYCARD_BEST_XTRANS,
            Self::PersonDetector => &PERSON_DETECTOR,
            Self::BodyParts => &BODY_PARTS,
            Self::AutoWhiteBalance => &AUTO_WHITE_BALANCE,
        }
    }

    /// The session options its jobs use on this device: the spec's, except
    /// that with `MemoryClass::Constrained` the depth models run on the CPU,
    /// in the lean session every model gets there (`placement::session`),
    /// beside the RAW preview. The quality ratings place models with these
    /// too (`suitability`).
    pub(crate) const fn session_options(self) -> SessionOptions {
        let options = self.spec().session;
        match (self, CAPABILITIES.memory) {
            (Self::Depth, MemoryClass::Constrained) => options.cpu_only(),
            _ => options,
        }
    }
}

/// What a local model is used for, independent of where in the UI it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiFeature {
    Subject,
    Sky,
    SceneDepth,
    Object,
    Remove,
    Denoise,
    People,
    AutoWhiteBalance,
}

impl AiFeature {
    pub const ALL: [Self; 8] = [
        Self::Subject,
        Self::Sky,
        Self::SceneDepth,
        Self::Object,
        Self::Remove,
        Self::Denoise,
        Self::People,
        Self::AutoWhiteBalance,
    ];
}

pub(crate) struct ModelSpec {
    pub(crate) id: AiModel,
    pub(crate) feature: AiFeature,
    pub(crate) artifact: ModelArtifact,
    pub(crate) source: ModelSource,
    pub(crate) input: InputShape,
    /// Session settings; `model_name` names the model in diagnostics, provider
    /// statuses and the GPU job record.
    pub(crate) session: SessionOptions,
    /// How long the session stays loaded where the platform keeps sessions
    /// warm; the model code applies the platform's limits.
    pub(crate) retention: ModelRetention,
}

impl ModelSpec {
    /// What the app shows about this model.
    pub(crate) const fn info(&self) -> ModelInfo {
        ModelInfo {
            name: self.artifact.name,
            download_label: match self.source {
                ModelSource::Download { progress_label, .. } => progress_label,
                ModelSource::Package { .. } => self.artifact.name,
            },
            cache_filename: self.artifact.cache_filename,
            download_bytes: self.artifact.bytes,
            sha256: self.artifact.sha256,
            input: self.input,
        }
    }
}

/// Where a model file comes from.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ModelSource {
    /// Downloaded on its own from `ModelArtifact::url`.
    Download {
        options: DownloadOptions,
        progress_label: &'static str,
    },
    /// Extracted from a denoise package, where it is stored as `member`.
    Package { member: &'static str },
}

/// The input a model sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputShape {
    /// The photo or crop scaled to `edge` x `edge` pixels.
    Square { edge: u32 },
    /// `tile` x `tile` pixel tiles that overlap their neighbours by `overlap`
    /// pixels on each side.
    Tiled { tile: u32, overlap: u32 },
    /// Encoder features plus prompts in the encoder's `edge` x `edge` frame,
    /// and the previous mask at `mask_edge` x `mask_edge`.
    Prompted { edge: u32, mask_edge: u32 },
    /// The photo or crop scaled to `width` x `height` pixels, whatever its
    /// aspect ratio.
    Stretched { width: u32, height: u32 },
    /// The photo or crop scaled to `edge` pixels on its longer side, keeping
    /// its aspect ratio, with each side rounded to a multiple of `multiple`.
    Fitted { edge: u32, multiple: u32 },
}

impl InputShape {
    /// Longest edge the model sees, in pixels: the whole input, one tile,
    /// or the frame prompts are placed in.
    pub const fn edge(self) -> u32 {
        match self {
            Self::Square { edge } | Self::Prompted { edge, .. } | Self::Fitted { edge, .. } => edge,
            Self::Tiled { tile, .. } => tile,
            Self::Stretched { width, height } => {
                if width > height {
                    width
                } else {
                    height
                }
            }
        }
    }
}

/// What the app shows about a published model and where it caches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// Name in consent text and progress.
    pub name: &'static str,
    /// Label of its download progress.
    pub download_label: &'static str,
    /// File name in the model folder.
    pub cache_filename: &'static str,
    pub download_bytes: u64,
    /// Lowercase hexadecimal SHA-256 of the file.
    pub sha256: &'static str,
    pub input: InputShape,
}

const MIB: u64 = 1 << 20;

const MASK_MODEL_DOWNLOAD: DownloadOptions = DownloadOptions {
    connect_timeout: Duration::from_secs(45),
    response_timeout: Duration::from_secs(60),
    body_timeout: Duration::from_secs(60 * 60),
    attempts: 5,
    resume: true,
};
const SAM_DOWNLOAD: DownloadOptions = DownloadOptions {
    connect_timeout: Duration::from_secs(45),
    response_timeout: Duration::from_secs(60),
    body_timeout: Duration::from_secs(30 * 60),
    attempts: 5,
    resume: true,
};
const BIG_LAMA_DOWNLOAD: DownloadOptions = DownloadOptions {
    connect_timeout: Duration::from_secs(30),
    response_timeout: Duration::from_secs(60),
    body_timeout: Duration::from_secs(30 * 60),
    attempts: 5,
    resume: true,
};
const DENOISE_DOWNLOAD: DownloadOptions = DownloadOptions {
    connect_timeout: Duration::from_secs(45),
    response_timeout: Duration::from_secs(60),
    body_timeout: Duration::from_secs(30 * 60),
    attempts: 5,
    resume: true,
};

/// Peak GPU memory of inference at the model's input size, `mib` MiB, for
/// `SessionOptions::gpu_memory_bytes`. Measured on an NVIDIA GeForce RTX
/// 4070 Ti (driver 615.71, Linux, Vulkan) with ONNX Runtime 1.30.0 and its
/// WebGPU plugin 0.4.0, set up as `placement` sets up sessions (bucketed
/// buffer cache, `quirks::WebGpuCpuNodes` on the CPU): the most GPU memory
/// the process held while creating the session and running it three times,
/// sampled through NVML every 5 ms, less the 15 MiB it held with only the
/// provider's device, rounded up to 100 MiB. Direct3D 12 and Metal are
/// assumed to need about as much. Placement adds a margin. Peaks with
/// released buffers (`GpuBuffers::Released`) are the device's used memory
/// above idle during one parity-harness run of the model's case
/// (`crates/calibraw-ai/tests/parity.rs`), sampled the same way; they are
/// given only where they are lower than the cached peak.
const fn measured_peak(mib: u64) -> u64 {
    mib * MIB
}

/// The CPU nodes are for `BIREFNET_FP16` and the files folded ones replaced
/// (`previous`); folded graphs have none of them. migration: remove in v1.9.0
/// here, and set them in `BIREFNET_FP16` alone.
const fn birefnet_session(peak: u64, released_peak: u64) -> SessionOptions {
    SessionOptions::new("BiRefNet")
        .with_gpu_memory(peak)
        .with_released_gpu_memory(released_peak)
        .with_webgpu_cpu_nodes(WebGpuCpuNodes::BiRefNetDecoderSplits)
}

/// The BiRefNet General-Lite subject model: 1024 x 1024 input, 244 MB.
/// `birefnet-lowQ.onnx` with its deformable convolutions rewritten by
/// `packaging/models/birefnet_gridsample.py` and its constants folded by
/// `fold_graph.py`. The original export peaks near 6.5 GB and overruns GPU
/// memory under DirectML; the rewritten one peaks near 2 GB and matches it to
/// float32 rounding. Folding keeps the output, apart from rounding on some
/// CPUs, and cuts a load from 10 to 3 s on a Tab M11. The cache filename
/// predates both; the changed SHA-256 replaces older downloads.
const BIREFNET: ModelSpec = ModelSpec {
    id: AiModel::BiRefNet,
    feature: AiFeature::Subject,
    artifact: ModelArtifact {
        name: "BiRefNet General-Lite",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/1b36c7392c8b0017312595f831ec9d73a112c412/models/briefnet/birefnet-lowQ-gridsample-folded.onnx"),
        sha256: "a2eaae2859c41b3a7bb44203daea05adfa7594c5ba3d74124d458717fc42ae35",
        bytes: 243_991_469,
        cache_filename: "birefnet-general-lite.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "BiRefNet General-Lite",
    },
    input: InputShape::Square { edge: 1024 },
    // The file before folding measured 4557 MiB, 3536 MiB with released
    // buffers; beside it the folded one needs 73 and 92 MiB more.
    // CPU peak, also before folding: 5093 MiB with ONNX Runtime 1.24.2 on
    // Apple Silicon, sequential execution, two threads, no arena or weight
    // prepacking and memory patterns disabled. Rounded up; placement adds a
    // margin before admitting the session against iOS's process memory
    // allowance.
    session: birefnet_session(measured_peak(4700), measured_peak(3700))
        .with_cpu_memory(5300 * MIB),
    retention: ModelRetention::WhileWarm,
};

/// The same checkpoint exported at 768 x 768 by
/// `packaging/models/birefnet_export.py` and then rewritten and folded like
/// `BIREFNET`, so its operators match. About half the inference cost;
/// boundaries are softer and small details may drop.
const BIREFNET_LOW: ModelSpec = ModelSpec {
    id: AiModel::BiRefNetLow,
    feature: AiFeature::Subject,
    artifact: ModelArtifact {
        name: "BiRefNet General-Lite 768",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/1b36c7392c8b0017312595f831ec9d73a112c412/models/briefnet/birefnet-lite-768-gridsample-folded.onnx"),
        sha256: "2b4ac2a22dfe411d3ba572c29d7f078b6da7cc9b0f3cd68f880888f2b15662e5",
        bytes: 215_510_255,
        cache_filename: "birefnet-general-lite-768.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "BiRefNet General-Lite 768",
    },
    input: InputShape::Square { edge: 768 },
    // The file before folding measured 3018 MiB, 2192 MiB with released
    // buffers; beside it the folded one needs 38 and 15 MiB more.
    // CPU peak: 4643 MiB under the same configuration as BIREFNET above.
    session: birefnet_session(measured_peak(3100), measured_peak(2300))
        .with_cpu_memory(4800 * MIB),
    retention: ModelRetention::WhileWarm,
};

/// `BIREFNET` before folding, converted by
/// `packaging/models/birefnet_fp16.py` for GPU sessions. Needs about two
/// thirds of the GPU memory on WebGPU; on CUDA its masks matched float32 with
/// an IoU of 0.9989. No quality uses it (`SubjectMaskQuality::float16_on_gpu`).
const BIREFNET_FP16: ModelSpec = ModelSpec {
    id: AiModel::BiRefNetFp16,
    feature: AiFeature::Subject,
    artifact: ModelArtifact {
        name: "BiRefNet General-Lite",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/921ca44f562a5987306a1024d4db6ae77aa0fe86/models/briefnet/birefnet-lowQ-gridsample-fp16.onnx"),
        sha256: "4966ed930390ec1570f4d6be7d003f2e6a275ffa26d3a8f34c80982a56b16ff3",
        bytes: 114_115_335,
        cache_filename: "birefnet-general-lite-fp16.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "BiRefNet General-Lite (GPU)",
    },
    input: InputShape::Square { edge: 1024 },
    // Measured 2886 MiB, 2623 MiB with released buffers.
    session: birefnet_session(measured_peak(2900), measured_peak(2700)),
    retention: ModelRetention::WhileWarm,
};

/// `BIREFNET_LOW` converted by `packaging/models/birefnet_fp16.py` for GPU
/// sessions; masks match float32 with an IoU of 0.9982. Its output equals
/// that of the conversion made before folding, on the CPU and on WebGPU.
const BIREFNET_LOW_FP16: ModelSpec = ModelSpec {
    id: AiModel::BiRefNetLowFp16,
    feature: AiFeature::Subject,
    artifact: ModelArtifact {
        name: "BiRefNet General-Lite 768",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/4229da45f87c6739f8ffc999d76e976d4b6146c9/models/briefnet/birefnet-lite-768-gridsample-folded-fp16.onnx"),
        sha256: "2e13ab18531ed31551bdab03e1c5fd2a7eb8aa00a3a2303bb4496959e746a655",
        bytes: 108_349_015,
        cache_filename: "birefnet-general-lite-768-fp16.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "BiRefNet General-Lite 768 (GPU)",
    },
    input: InputShape::Square { edge: 768 },
    // Measured 1751 MiB, 1556 MiB with released buffers.
    session: birefnet_session(measured_peak(1800), measured_peak(1600)),
    retention: ModelRetention::WhileWarm,
};

const SKYSEG: ModelSpec = ModelSpec {
    id: AiModel::SkySeg,
    feature: AiFeature::Sky,
    artifact: ModelArtifact {
        name: "SkySeg U2Net",
        url: Some(
            "https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/2e3b45d63bde617ddbff6369ee997859eed25e5e/models/skyseg/skyseg.onnx",
        ),
        sha256: "ab9c34c64c3d821220a2886a4a06da4642ffa14d5b30e8d5339056a089aa1d39",
        bytes: 175_997_079,
        cache_filename: "skyseg-u2net-fp32.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "SkySeg U2Net",
    },
    input: InputShape::Square { edge: 320 },
    // Measured 650 MiB.
    session: SessionOptions::new("SkySeg U2Net").with_gpu_memory(measured_peak(700)),
    retention: ModelRetention::WhileWarm,
};

/// Depth Anything 3 Metric Large (Apache-2.0), exported by
/// `packaging/models/da3metric_large_export.py` with per-head attention
/// (`attention_blocks.py heads 16 16`). Predicts canonical metric depth
/// (`predicted_depth`, `[1, H, W]`) and raw sky score (`sky`, `[1, H, W]`)
/// from an ImageNet-normalized NCHW image whose sides are multiples of 14.
/// Weights of 4096 values or more are stored as float16 and cast back to
/// float32 in the graph; CPU sessions keep them unfolded
/// (`CpuFallbackProfile::UnfoldedWeights`) so peak CPU RAM above idle stays
/// at 1.0–1.5 GiB across 504/756/1008 px, while GPU sessions fold them once
/// at load. Each quality supplies its measured peak in `models/depth.rs`
/// (2000 / 2600 / 3600 MiB GPU, 1100 / 1300 / 1600 MiB CPU).
const DEPTH: ModelSpec = ModelSpec {
    id: AiModel::Depth,
    feature: AiFeature::SceneDepth,
    artifact: ModelArtifact {
        name: "DA3Metric-Large",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/e7cec353f4683b57b8e545e7a8a88bec51b2c3c8/models/da3/da3metric-large-fp16-weights-heads.onnx"),
        sha256: "47ef68ac39ea00a3771d51e2b11d9b084cdf372c4c5db504b8d9954a89c08fce",
        bytes: 673_074_648,
        cache_filename: "da3metric-large-fp16-weights.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "DA3Metric-Large",
    },
    input: InputShape::Fitted {
        edge: 1008,
        multiple: 14,
    },
    // Highest-quality peak measured at 1008 × 672: 3550 MiB on WebGPU (bucket
    // cache), 1545 MiB above idle on CPU with unfolded weights. Lower qualities
    // override these peaks via `SceneDepthQuality::session_options`.
    session: SessionOptions::new("DA3Metric-Large")
        .with_gpu_memory(measured_peak(3600))
        .with_shared_memory_gpu_memory(measured_peak(5200))
        .with_cpu_memory(1600 * MIB)
        .with_cpu_fallback_profile(CpuFallbackProfile::UnfoldedWeightsBasic),
    retention: ModelRetention::WhileWarm,
};

/// SAM 2.1 Hiera Tiny's image encoder with its constants folded by
/// `packaging/models/fold_graph.py`, which keeps its output, apart from
/// rounding on some CPUs, and cuts a load from 4.5 to 0.9 s on a Tab M11.
const SAM_ENCODER: ModelSpec = ModelSpec {
    id: AiModel::SamEncoder,
    feature: AiFeature::Object,
    artifact: ModelArtifact {
        name: "SAM 2.1 encoder",
        url: Some(concat!(
            "https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/",
            "1b36c7392c8b0017312595f831ec9d73a112c412/",
            "models/sam2/sam2.1-hiera-tiny.encoder-folded.onnx"
        )),
        sha256: "af3c299ddac56d8a338b9c1210cb36b1c8f54eece428c59efe0a12b66b3f09e0",
        bytes: 134_226_874,
        cache_filename: "sam2.1-hiera-tiny.encoder.onnx",
    },
    source: ModelSource::Download {
        options: SAM_DOWNLOAD,
        progress_label: "SAM 2.1 encoder",
    },
    input: InputShape::Square { edge: 1024 },
    // The file before folding measured 2088 MiB; with released buffers
    // 1388 MiB, the decoder's session included. Beside it the folded one
    // needs 16 and 60 MiB more.
    session: SessionOptions::new("SAM 2.1 encoder")
        .with_gpu_memory(measured_peak(2200))
        .with_released_gpu_memory(measured_peak(1500))
        .with_cpu_fallback_profile(CpuFallbackProfile::SamEncoder),
    retention: ModelRetention::WhileWarm,
};

const SAM_DECODER: ModelSpec = ModelSpec {
    id: AiModel::SamDecoder,
    feature: AiFeature::Object,
    artifact: ModelArtifact {
        name: "SAM 2.1 decoder",
        url: Some(concat!(
            "https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/",
            "91085ce0ec322a4a7cbd20059688690218e52f9a/",
            "models/sam2/sam2.1-hiera-tiny.decoder.onnx"
        )),
        sha256: "c40f5aa7d37b681cd500481a85d44839fd81c93dce1e86271a2c866470d22105",
        bytes: 16_519_561,
        cache_filename: "sam2.1-hiera-tiny.decoder.onnx",
    },
    source: ModelSource::Download {
        options: SAM_DOWNLOAD,
        progress_label: "SAM 2.1 decoder",
    },
    input: InputShape::Prompted {
        edge: SAM_ENCODER.input.edge(),
        mask_edge: 256,
    },
    // Runs ~2.5x–3x faster on CPU (40–100 ms) than WebGPU even on discrete
    // GPUs (see `suitability.rs`), avoids WebGPU hangs on integrated Vulkan
    // drivers, and consumes no GPU memory beside the encoder.
    session: SessionOptions::new("SAM 2.1 decoder").cpu_only(),
    retention: ModelRetention::WhileWarm,
};

/// HQ-SAM 2's image encoder: SAM 2.1 Hiera Large, whose weights HQ-SAM 2
/// leaves unchanged, exported by CalibRaw (`packaging/models/sam2_hq_export.py`)
/// with the interface of `SAM_ENCODER`, for the Medium and High object-mask
/// qualities.
const SAM_HQ_ENCODER: ModelSpec = ModelSpec {
    id: AiModel::SamHqEncoder,
    feature: AiFeature::Object,
    artifact: ModelArtifact {
        name: "HQ-SAM 2 encoder",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/753f14c11fec6ef823dafdf28f072e0a3f66c759/models/sam2/sam2.1-hq-hiera-large.encoder.onnx"),
        sha256: "2e7fe8ea2f31bf4d4c93a876686d1a55229db1b11b9c8a8b850b6e0d4f1861e8",
        bytes: 852_451_121,
        cache_filename: "sam2.1-hq-hiera-large.encoder.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "HQ-SAM 2 encoder",
    },
    input: InputShape::Square { edge: 1024 },
    // Measured 3867 MiB.
    session: SessionOptions::new("HQ-SAM 2 encoder")
        .with_gpu_memory(measured_peak(3900))
        .with_cpu_fallback_profile(CpuFallbackProfile::SamEncoder),
    retention: ModelRetention::WhileWarm,
};

/// HQ-SAM 2's prompt encoder and HQ mask decoder, exported with
/// `SAM_HQ_ENCODER`; the inputs and outputs of `SAM_DECODER`. Each of its
/// three masks is SAM's multimask logits plus the HQ token's, HQ-SAM 2's
/// default output.
const SAM_HQ_DECODER: ModelSpec = ModelSpec {
    id: AiModel::SamHqDecoder,
    feature: AiFeature::Object,
    artifact: ModelArtifact {
        name: "HQ-SAM 2 decoder",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/753f14c11fec6ef823dafdf28f072e0a3f66c759/models/sam2/sam2.1-hq-hiera-large.decoder.onnx"),
        sha256: "74cfc6af9893e93c5bf922000a62ed206a5c26f3183c56dff74e1f1d62b0bf59",
        bytes: 17_284_719,
        cache_filename: "sam2.1-hq-hiera-large.decoder.onnx",
    },
    source: ModelSource::Download {
        options: SAM_DOWNLOAD,
        progress_label: "HQ-SAM 2 decoder",
    },
    input: InputShape::Prompted {
        edge: SAM_HQ_ENCODER.input.edge(),
        mask_edge: 256,
    },
    // Runs ~2.4x faster on CPU (50–130 ms) than WebGPU even on discrete GPUs
    // (see `suitability.rs`), avoids WebGPU hangs on integrated Vulkan
    // drivers, and consumes no GPU memory beside the encoder.
    session: SessionOptions::new("HQ-SAM 2 decoder").cpu_only(),
    retention: ModelRetention::WhileWarm,
};

/// One pass of CascadePSP's refinement network, exported by CalibRaw
/// (`packaging/models/cascadepsp_export.py`) for the High object-mask
/// quality, which runs it three times for CascadePSP's fast mode. Inputs
/// `image` (ImageNet-normalized RGB), `mask`, `guide_coarse` and
/// `guide_medium` (in [-1, 1]); outputs `coarse` and `medium`, the next
/// pass's guides, and `refined`, the object's probability. Each side may be
/// any multiple of 48. The crop's long side is scaled to at most `edge`, less
/// where the input would have more pixels than 720 x 720
/// (`models/object/cascade.rs`).
const CASCADE_PSP: ModelSpec = ModelSpec {
    id: AiModel::CascadePsp,
    feature: AiFeature::Object,
    artifact: ModelArtifact {
        name: "CascadePSP",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/753f14c11fec6ef823dafdf28f072e0a3f66c759/models/cascadepsp/cascadepsp.onnx"),
        sha256: "79f545988962b30cb7c6c472dc5140ad748774ff6c22edd894a90a05025ff0da",
        bytes: 270_715_102,
        cache_filename: "cascadepsp.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "CascadePSP",
    },
    input: InputShape::Fitted {
        edge: 912,
        multiple: 48,
    },
    // Measured at 720 x 720, the most pixels it is given, the three passes
    // in one session: 6508 MiB.
    session: SessionOptions::new("CascadePSP").with_gpu_memory(measured_peak(6600)),
    retention: ModelRetention::OneShot,
};

/// Carve/LaMa-ONNX's port of the original PyTorch big-lama inpainting model,
/// with its batch size fixed at 1 and its constants folded by
/// `packaging/models/fold_graph.py`: the output matches to float32 rounding,
/// and a CPU load falls from 4.5 to 0.3 s on a desktop.
const BIG_LAMA: ModelSpec = ModelSpec {
    id: AiModel::BigLama,
    feature: AiFeature::Remove,
    artifact: ModelArtifact {
        name: "Big-LaMa Places2 ONNX",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/b7d55c683ba1bf1e8502de53c8b905f9a4aca22b/models/lama/lama_fp32-folded.onnx"),
        sha256: "b01e35df38407b1893436a02fd8a5e1e695196c63c724fdb986e0184f7f90cd4",
        bytes: 209_075_706,
        cache_filename: "big-lama-places2-fp32-512.onnx",
    },
    source: ModelSource::Download {
        options: BIG_LAMA_DOWNLOAD,
        progress_label: "Big-LaMa Remove model",
    },
    input: InputShape::Square {
        edge: BIG_LAMA_INPUT_EDGE,
    },
    // Measured 850 MiB cached (699 MiB with released buffers); the Remove
    // job's own wgpu memory is not included.
    session: SessionOptions::new("Big-LaMa Remove")
        .with_gpu_memory(measured_peak(900))
        .with_released_gpu_memory(measured_peak(700)),
    retention: ModelRetention::WhileWarm,
};

/// RF-DETR-Seg Medium (Apache-2.0), exported by
/// `packaging/models/rfdetr_seg_export.py`: finds the people in a photo and
/// outlines them coarsely, which decides whose a body part is. It takes the
/// photo stretched to 432 x 432 and returns, for 200 queries, a box, COCO
/// class logits and 108 x 108 mask logits over the whole photo. Medium
/// rather than Nano or Small: within 7 MB of their download and 0.1 s of
/// their CPU time, it found twice the people Small found in a street crowd.
const PERSON_DETECTOR: ModelSpec = ModelSpec {
    id: AiModel::PersonDetector,
    feature: AiFeature::People,
    artifact: ModelArtifact {
        name: "RF-DETR-Seg Medium",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/c5c35260ea369a190bbce39140a47db9e53bace6/models/rfdetr/rfdetr-seg-medium.onnx"),
        sha256: "7978ac93bbdb40c8eef0c7074a5296e7b2fbc7962dcd8a6eb4bcc6e141e484dd",
        bytes: 130_088_310,
        cache_filename: "rfdetr-seg-medium.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "RF-DETR-Seg Medium",
    },
    input: InputShape::Square { edge: 432 },
    // Measured 403 MiB.
    session: SessionOptions::new("RF-DETR-Seg Medium").with_gpu_memory(measured_peak(500)),
    retention: ModelRetention::WhileWarm,
};

/// Sapiens2-0.4B body-part segmentation (Sapiens2 License), exported by
/// `packaging/models/sapiens2_seg_export.py`: 29 classes per pixel of one
/// person's crop, stretched to 768 x 1024. Its weights are stored as float16
/// and cast to float32 when the session is created, so it computes in
/// float32 from half the download; computing in float16 on WebGPU missed the
/// parity harness's IoU. Its attention runs in 24 blocks of query rows
/// (`packaging/models/attention_blocks.py`), whose score tensors WebGPU
/// reuses within a run.
const BODY_PARTS: ModelSpec = ModelSpec {
    id: AiModel::BodyParts,
    feature: AiFeature::People,
    artifact: ModelArtifact {
        name: "Sapiens2 0.4B body parts",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/93678e607609278ef3204f8a9bdab8665ccc1cc4/models/sapiens2/sapiens2-seg-0.4b-fp16-weights-blocks.onnx"),
        sha256: "042d4e5aed8380d1e6ecafbd716370f8f5c4d1dc9bc1a73d1bed022d68ef6a5a",
        bytes: 826_237_739,
        cache_filename: "sapiens2-seg-0.4b-fp16-weights.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "Sapiens2 0.4B body parts",
    },
    input: InputShape::Stretched {
        width: 768,
        height: 1024,
    },
    // Measured 3436 MiB as the device's used memory above idle with
    // RF-DETR-Seg loaded beside it; 4550 MiB with whole score tensors.
    // On shared-memory GPUs, host-side fp16→fp32 weight unfolding (~1.6 GiB)
    // and GPU buffers (~3.5 GiB) draw from the same system RAM (~5.1 GiB).
    // CPU sessions keep float16 weights unfolded (`UnfoldedWeightsAll`),
    // cutting load time and peak CPU RAM by over 1 GiB.
    session: SessionOptions::new("Sapiens2 0.4B body parts")
        .with_gpu_memory(measured_peak(3500))
        .with_shared_memory_gpu_memory(measured_peak(5100))
        .with_cpu_fallback_profile(CpuFallbackProfile::UnfoldedWeightsAll),
    retention: ModelRetention::WhileWarm,
};

// The two sensors share a download per quality. Check the original ONNX
// digests as well as the ZIP before using either model.
pub(crate) const GREYCARD_FAST_PACKAGE: ModelInstallSpec = ModelInstallSpec {
    artifact: ModelArtifact {
        name: "Greycard Fast",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/d602d7c85d44ec9ac598c9c689b3300fa84243b9/models/greycard/greycard-fast-1.zip"),
        sha256: "41f5f8b8f0bdab815b737c7359d278dfb54f38c26ccee4490f902ce2e3556487",
        bytes: 9_223_095,
        cache_filename: "greycard-fast-1.zip",
    },
    download: DENOISE_DOWNLOAD,
    progress_label: "Greycard Fast denoise models",
};

pub(crate) const GREYCARD_BEST_PACKAGE: ModelInstallSpec = ModelInstallSpec {
    artifact: ModelArtifact {
        name: "Greycard Best",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/d602d7c85d44ec9ac598c9c689b3300fa84243b9/models/greycard/greycard-best-1.zip"),
        sha256: "43d135241033c1bfc8a7b58ba0c316dc050f25c4ea15532adaa915904b9e1b12",
        bytes: 37_810_827,
        cache_filename: "greycard-best-1.zip",
    },
    download: DENOISE_DOWNLOAD,
    progress_label: "Greycard Best denoise models",
};

// Tile and margin in full-resolution sensor samples. The core and
// margin span whole CFA periods and strides of both networks.
const GREYCARD_INPUT: InputShape = InputShape::Tiled {
    tile: 672,
    overlap: 96,
};

const GREYCARD_FAST_BAYER: ModelSpec = ModelSpec {
    id: AiModel::GreycardFastBayer,
    feature: AiFeature::Denoise,
    artifact: ModelArtifact {
        name: "Greycard Fast Bayer",
        url: None,
        sha256: "319d024a39d3e31c95e99c91bb5c089691707cbf13f4f077c1c6e49d10235c49",
        bytes: 4_932_834,
        cache_filename: "denoise-v19.onnx",
    },
    source: ModelSource::Package {
        member: "denoise-v19.onnx",
    },
    input: GREYCARD_INPUT,
    // Measured on WebGPU: ~460 MiB cached (`bucket`), ~790 MiB released
    // (`disabled`). Fixed-shape one-shot tiles prefer `bucket` on GPU and a
    // small ~275 MiB arena on CPU.
    session: SessionOptions::new("Greycard Fast Bayer")
        .with_gpu_memory(measured_peak(500))
        .with_released_gpu_memory(measured_peak(800))
        .with_prefer_cached_gpu_buffers()
        .with_prefer_cpu_arena(),
    retention: ModelRetention::OneShot,
};

const GREYCARD_FAST_XTRANS: ModelSpec = ModelSpec {
    id: AiModel::GreycardFastXTrans,
    feature: AiFeature::Denoise,
    artifact: ModelArtifact {
        name: "Greycard Fast X-Trans",
        url: None,
        sha256: "ee4100d7899ee523b73b4c1dcc874455d088969ef04484f3c6f7b3fd34a0138f",
        bytes: 4_959_937,
        cache_filename: "xtrans-fast.onnx",
    },
    source: ModelSource::Package {
        member: "xtrans-fast.onnx",
    },
    input: GREYCARD_INPUT,
    // Measured on WebGPU: ~560 MiB cached (`bucket`), ~1050 MiB released
    // (`disabled`).
    session: SessionOptions::new("Greycard Fast X-Trans")
        .with_gpu_memory(measured_peak(600))
        .with_released_gpu_memory(measured_peak(1100))
        .with_prefer_cached_gpu_buffers()
        .with_prefer_cpu_arena(),
    retention: ModelRetention::OneShot,
};

const GREYCARD_BEST_BAYER: ModelSpec = ModelSpec {
    id: AiModel::GreycardBestBayer,
    feature: AiFeature::Denoise,
    artifact: ModelArtifact {
        name: "Greycard Best Bayer",
        url: None,
        sha256: "c20aed71a45b2a984570e09d8456c54ce8eff43a334b54c7ebb480c21518f9be",
        bytes: 20_297_204,
        cache_filename: "denoise-v20.onnx",
    },
    source: ModelSource::Package {
        member: "denoise-v20.onnx",
    },
    input: GREYCARD_INPUT,
    // Measured on WebGPU: ~1470–1570 MiB cached (`bucket`), ~1620–1810 MiB
    // released (`disabled`).
    session: SessionOptions::new("Greycard Best Bayer")
        .with_gpu_memory(measured_peak(1600))
        .with_released_gpu_memory(measured_peak(1900))
        .with_prefer_cached_gpu_buffers(),
    retention: ModelRetention::OneShot,
};

const GREYCARD_BEST_XTRANS: ModelSpec = ModelSpec {
    id: AiModel::GreycardBestXTrans,
    feature: AiFeature::Denoise,
    artifact: ModelArtifact {
        name: "Greycard Best X-Trans",
        url: None,
        sha256: "3b483e25841561db314c9f864df3c6179271a9c278f18bdf83e25d9ac02654f0",
        bytes: 20_345_043,
        cache_filename: "xtrans-best.onnx",
    },
    source: ModelSource::Package {
        member: "xtrans-best.onnx",
    },
    input: GREYCARD_INPUT,
    // Measured on WebGPU: ~1780–1810 MiB cached (`bucket`), ~1950–2200 MiB
    // released (`disabled`).
    session: SessionOptions::new("Greycard Best X-Trans")
        .with_gpu_memory(measured_peak(1900))
        .with_released_gpu_memory(measured_peak(2200))
        .with_prefer_cached_gpu_buffers(),
    retention: ModelRetention::OneShot,
};

// Both output sizes share the exact same five files. The transformer
// resolves its external data by filename next to the graph.
const FLUX_DOWNLOAD: DownloadOptions = DownloadOptions {
    body_timeout: Duration::from_secs(3 * 60 * 60),
    ..BIG_LAMA_DOWNLOAD
};

const FLUX_ENCODER: ModelSpec = ModelSpec {
    id: AiModel::FluxEncoder,
    feature: AiFeature::Remove,
    artifact: ModelArtifact {
        name: "FLUX VAE encoder",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/48c2e01b7288a63a60b62f326de017bb8d7bb6bf/models/flux-remove-1/vae_encoder.onnx"),
        sha256: "dde2ce543c578b91c35e8dfbb07839b8c4cac161d25829319ccd409fc826ce5c",
        bytes: 68_956_547,
        cache_filename: "vae_encoder.onnx",
    },
    source: ModelSource::Download {
        options: FLUX_DOWNLOAD,
        progress_label: "FLUX VAE encoder",
    },
    input: InputShape::Square { edge: 512 },
    session: SessionOptions::new("FLUX VAE encoder").with_gpu_memory(1200 * MIB),
    retention: ModelRetention::OneShot,
};

const FLUX_TRANSFORMER: ModelSpec = ModelSpec {
    id: AiModel::FluxTransformer,
    feature: AiFeature::Remove,
    artifact: ModelArtifact {
        name: "FLUX removal transformer",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/48c2e01b7288a63a60b62f326de017bb8d7bb6bf/models/flux-remove-1/transformer.onnx"),
        sha256: "6fa9b31a85ea2420f947beba4505f3b78890f02bb643f1f0860ca905661c625f",
        bytes: 4_047_548,
        cache_filename: "transformer.onnx",
    },
    source: ModelSource::Download {
        options: FLUX_DOWNLOAD,
        progress_label: "FLUX removal transformer",
    },
    input: InputShape::Square { edge: 512 },
    // Inputs larger than 512px replace this with
    // `FLUX_TRANSFORMER_1024_GPU_MEMORY`.
    session: SessionOptions::new("FLUX removal transformer").with_gpu_memory(7200 * MIB),
    retention: ModelRetention::OneShot,
};

/// The transformer's GPU memory for inputs larger than 512px: up to 4096
/// result and 4096 reference tokens at 1024px, with projection rows split by
/// `packaging/models/flux_remove.py`. Measured 9883 MiB as the device's used
/// memory above idle (RTX 4070 Ti, WebGPU, models loaded one at a time),
/// sampled every 100 ms through a parity-harness run of a 1024px crop. That
/// includes the harness's own scene render.
pub(crate) const FLUX_TRANSFORMER_1024_GPU_MEMORY: u64 = measured_peak(9900);

const FLUX_DECODER: ModelSpec = ModelSpec {
    id: AiModel::FluxDecoder,
    feature: AiFeature::Remove,
    artifact: ModelArtifact {
        name: "FLUX VAE decoder",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/48c2e01b7288a63a60b62f326de017bb8d7bb6bf/models/flux-remove-1/vae_decoder.onnx"),
        sha256: "4431cd8129e1bd9636e43db0f07735648fe0f73f42fe0c75b06ffb7727e33a72",
        bytes: 99_358_749,
        cache_filename: "vae_decoder.onnx",
    },
    source: ModelSource::Download {
        options: FLUX_DOWNLOAD,
        progress_label: "FLUX VAE decoder",
    },
    input: InputShape::Square { edge: 512 },
    session: SessionOptions::new("FLUX VAE decoder").with_gpu_memory(2000 * MIB),
    retention: ModelRetention::OneShot,
};

pub(crate) const FLUX_WEIGHTS: ModelInstallSpec = ModelInstallSpec {
    artifact: ModelArtifact {
        name: "FLUX transformer weights",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/48c2e01b7288a63a60b62f326de017bb8d7bb6bf/models/flux-remove-1/transformer.onnx.data"),
        sha256: "f5a217f9073fee85f18f62665f33cc35e88f00a861b8717ea4f22375a3a22b02",
        bytes: 4_162_222_080,
        cache_filename: "transformer.onnx.data",
    },
    download: FLUX_DOWNLOAD,
    progress_label: "FLUX transformer weights",
};

pub(crate) const FLUX_PROMPT: ModelInstallSpec = ModelInstallSpec {
    artifact: ModelArtifact {
        name: "FLUX removal prompt",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/48c2e01b7288a63a60b62f326de017bb8d7bb6bf/models/flux-remove-1/remove_prompt.f32"),
        sha256: "46ef6396bd4a9c9d6d006ebefc757c83406f85e0b58ff338ddc651ad1d8e7687",
        bytes: 15_728_640,
        cache_filename: "remove_prompt.f32",
    },
    download: FLUX_DOWNLOAD,
    progress_label: "FLUX removal prompt",
};

const AUTO_WHITE_BALANCE: ModelSpec = ModelSpec {
    id: AiModel::AutoWhiteBalance,
    feature: AiFeature::AutoWhiteBalance,
    artifact: ModelArtifact {
        name: "CalibRaw Auto White Balance",
        url: Some("https://huggingface.co/Duecki/CalibRaw-Artifacts/resolve/c75e540f84631d9030257f935ad993c45e5d3c9e/models/autowb/calibraw-autowb-v5-fp16weights.onnx"),
        sha256: "90d5c37a5ea26aa023d23f88dedf61858e0df8ab44dc442bed146e8a016a55b2",
        bytes: 35_435_519,
        cache_filename: "calibraw-autowb-v5-fp16weights.onnx",
    },
    source: ModelSource::Download {
        options: MASK_MODEL_DOWNLOAD,
        progress_label: "Neutralize model",
    },
    input: InputShape::Square { edge: 256 },
    // ~52 ms warm (~216 ms cold) on CPU at 256x256 with zero GPU VRAM overhead across all platforms.
    session: SessionOptions::new("Auto White Balance").cpu_only(),
    retention: ModelRetention::OneShot,
};
