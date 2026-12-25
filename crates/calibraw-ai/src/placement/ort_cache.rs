//! Local memory-mapped `.ort` session cache for CPU ONNX Runtime sessions.
//!
//! Loading an `.onnx` model on CPU parses protobuf, runs graph optimizers,
//! and allocates heap copies of every weight tensor. Saving the optimized
//! graph in ONNX Runtime's FlatBuffers `.ort` format once and reloading it
//! with `session.use_memory_mapped_ort_model=1` and
//! `session.use_ort_model_bytes_for_initializers=1` (documented in ORT's
//! `onnxruntime_session_options_config_keys.h`) lets the OS map weights
//! directly from disk and skip graph optimization, cutting CPU load time by
//! 3x–30x and peak load RSS by hundreds of MiB with bit-identical outputs.
//!
//! WebGPU sessions do not use this cache: the WebGPU plugin rejects ORT-format
//! graphs optimized for CPU kernels and expects tensors on WebGPU buffers.
//! Models with external data files (such as FLUX's transformer, > 2 GiB) are
//! also skipped because FlatBuffers cannot serialize buffers above 2 GiB.

use crate::config::{MemoryClass, CAPABILITIES};
use crate::registry::AiModel;
use anyhow::Result;
use ort::session::builder::{GraphOptimizationLevel, SessionBuilder};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MIB: u64 = 1 << 20;

/// Schema version mixed into cache keys; bump if the saved session options
/// change in a way that alters the `.ort` graph.
const CACHE_SCHEMA_VERSION: &str = "calibraw-ort-cache-v1";

/// Folder inside each model's parent directory holding generated `.ort` files.
const CACHE_DIR_NAME: &str = "ort-cache";

/// Largest `.onnx` file we serialize into `.ort`: FlatBuffers caps a single
/// buffer at 2 GiB, so anything above 1 GiB (or with external data) stays on
/// `.onnx`.
const MAX_CACHEABLE_SOURCE_BYTES: u64 = 1 << 30;

/// Total size cap of `.ort` files in a cache directory before older entries
/// are pruned. Sized on desktop to hold a full active model set without
/// evicting recently-used models in a FIFO cascade.
const MAX_CACHE_BYTES: u64 = match CAPABILITIES.memory {
    MemoryClass::Constrained => 1536 * MIB,
    MemoryClass::Standard => 5120 * MIB,
};

/// System RAM kept free beyond the `.ort` flatbuffer serialization peak.
const CREATE_MEMORY_RESERVE: u64 = match CAPABILITIES.memory {
    MemoryClass::Constrained => 512 * MIB,
    MemoryClass::Standard => 1024 * MIB,
};

/// Age after which an orphaned `.tmp.*.ort` file from a crashed process is
/// removed during cache maintenance.
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A cache slot for one CPU session configuration of an `.onnx` model.
pub(super) struct OrtCacheEntry {
    dir: PathBuf,
    path: PathBuf,
    model_prefix: String,
    source_bytes: u64,
}

impl OrtCacheEntry {
    /// Resolves the `.ort` cache entry for `model` at `source`, or `None` if
    /// this model should not be cached (external data, too large, already
    /// `.ort`, or unreadable metadata). `opt_tag` distinguishes CPU graph
    /// optimization profiles so each produces its own immutable `.ort` file.
    pub(super) fn resolve(model: AiModel, source: &Path, opt_tag: &'static str) -> Option<Self> {
        if model == AiModel::FluxTransformer {
            return None;
        }
        if source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ort"))
        {
            return None;
        }
        let metadata = fs::metadata(source).ok()?;
        let source_bytes = metadata.len();
        if !metadata.is_file() || source_bytes == 0 || source_bytes > MAX_CACHEABLE_SOURCE_BYTES {
            return None;
        }
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let parent = source.parent()?;
        let file_name = source.file_name()?.to_string_lossy();
        let stem = sanitize_stem(source.file_stem()?.to_string_lossy().as_ref());
        let runtime_tag = crate::runtime::loaded_runtime_cache_tag();
        let key = cache_key(
            &file_name,
            source_bytes,
            modified.as_secs(),
            modified.subsec_nanos(),
            &runtime_tag,
            opt_tag,
        );
        let dir = parent.join(CACHE_DIR_NAME);
        let model_prefix = format!("{stem}-");
        let path = dir.join(format!("{model_prefix}{key}.ort"));
        Some(Self {
            dir,
            path,
            model_prefix,
            source_bytes,
        })
    }

    /// Path to an existing non-empty cached `.ort` file, if present.
    pub(super) fn existing_path(&self) -> Option<&Path> {
        let meta = fs::metadata(&self.path).ok()?;
        (meta.is_file() && meta.len() > 0).then_some(self.path.as_path())
    }

    /// Removes a broken cached `.ort` file so the next load rebuilds it.
    pub(super) fn invalidate(&self) {
        let _ = fs::remove_file(&self.path);
    }

    /// Whether this device has enough free memory to serialize the `.ort`
    /// flatbuffer alongside loading the `.onnx` model. ORT's
    /// `FlatBufferBuilder` transiently holds the full graph while saving on
    /// top of the loaded session (measured up to 4.1 GiB peak RSS for an
    /// 850 MiB HQ-SAM 2 `.onnx` file), so low-RAM desktops as well as mobile
    /// devices skip creation when free memory is tight.
    pub(super) fn may_create(&self) -> bool {
        let needed = self
            .source_bytes
            .saturating_mul(4)
            .saturating_add(CREATE_MEMORY_RESERVE);
        calibraw_core::system_memory::available_memory_bytes()
            .is_none_or(|available| available >= needed)
    }

    /// Prepares a unique temporary `.ort` path inside the cache directory so
    /// ORT can write the serialized graph atomically without exposing a half-
    /// written file or mutating any active mapping.
    pub(super) fn begin_write(&self) -> Option<PendingOrtWrite<'_>> {
        if let Err(error) = fs::create_dir_all(&self.dir) {
            log::warn!(
                "could not create ORT cache directory {}: {error}",
                self.dir.display()
            );
            return None;
        }
        let file_name = self.path.file_name()?.to_string_lossy();
        let pid = std::process::id();
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = self.dir.join(format!("{file_name}.tmp.{pid}.{seq}.ort"));
        Some(PendingOrtWrite {
            entry: self,
            temp_path,
            committed: false,
        })
    }
}

/// Configures `builder` to load an `.ort` file via memory-mapped I/O with
/// initializers pointing directly at the mapped flatbuffer bytes.
pub(super) fn configure_mmap_load(builder: SessionBuilder) -> Result<SessionBuilder> {
    builder
        .with_optimization_level(GraphOptimizationLevel::Disable)
        .map_err(|error| anyhow::anyhow!("disable optimization for cached ORT model: {error}"))?
        .with_config_entry("session.load_model_format", "ORT")
        .map_err(|error| anyhow::anyhow!("set ORT load model format: {error}"))?
        .with_config_entry("session.use_memory_mapped_ort_model", "1")
        .map_err(|error| anyhow::anyhow!("enable memory-mapped ORT model: {error}"))?
        .with_config_entry("session.use_ort_model_bytes_for_initializers", "1")
        .map_err(|error| anyhow::anyhow!("enable ORT zero-copy initializers: {error}"))
}

/// Configures `builder` to serialize its optimized graph to `temp_path` in
/// ORT format while loading the `.onnx` model.
pub(super) fn configure_ort_save(
    builder: SessionBuilder,
    temp_path: &Path,
) -> Result<SessionBuilder> {
    builder
        .with_config_entry("session.save_model_format", "ORT")
        .map_err(|error| anyhow::anyhow!("set ORT save model format: {error}"))?
        .with_optimized_model_path(temp_path)
        .map_err(|error| anyhow::anyhow!("set optimized ORT model output path: {error}"))
}

/// RAII handle for an in-progress `.ort` write: removes the temporary file if
/// dropped before [`Self::finish`].
pub(super) struct PendingOrtWrite<'a> {
    entry: &'a OrtCacheEntry,
    temp_path: PathBuf,
    committed: bool,
}

impl PendingOrtWrite<'_> {
    pub(super) fn temp_path(&self) -> &Path {
        &self.temp_path
    }

    /// Publishes the completed `.ort` file atomically and prunes stale or
    /// over-budget entries in the cache directory. Never fails the caller.
    pub(super) fn finish(mut self) {
        let non_empty = fs::metadata(&self.temp_path).is_ok_and(|meta| meta.len() > 0);
        if !non_empty {
            return;
        }
        let published = match fs::rename(&self.temp_path, &self.entry.path) {
            Ok(()) => {
                self.committed = true;
                true
            }
            Err(error) => {
                // On Windows, `rename` fails when another thread already
                // published the exact same immutable cache file.
                if self.entry.path.is_file() {
                    true
                } else {
                    log::warn!(
                        "could not publish ORT cache file {}: {error}",
                        self.entry.path.display()
                    );
                    false
                }
            }
        };
        if published {
            prune_cache(&self.entry.dir, &self.entry.path, &self.entry.model_prefix);
        }
    }
}

impl Drop for PendingOrtWrite<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

/// Removes outdated `.ort` files for the same model, expired temp files, and
/// oldest entries from other models if total size exceeds `MAX_CACHE_BYTES`.
/// Never touches `keep` so an active memory mapping stays valid.
fn prune_cache(dir: &Path, keep: &Path, model_prefix: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let keep_name = keep.file_name();
    let kept_bytes = fs::metadata(keep).map_or(0, |meta| meta.len());
    let mut others: Vec<(PathBuf, u64, SystemTime)> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name() == keep_name {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if name.contains(".tmp.") {
            if now.duration_since(modified).unwrap_or_default() >= STALE_TEMP_AGE {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        if !name.ends_with(".ort") {
            continue;
        }
        if name.starts_with(model_prefix) {
            // An older version of the same model (changed mtime/runtime/opt).
            let _ = fs::remove_file(&path);
            continue;
        }
        others.push((path, meta.len(), modified));
    }

    let mut total_bytes =
        kept_bytes.saturating_add(others.iter().map(|(_, size, _)| *size).sum::<u64>());
    if total_bytes <= MAX_CACHE_BYTES {
        return;
    }
    others.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in others {
        if total_bytes <= MAX_CACHE_BYTES {
            break;
        }
        // Best-effort: on Windows, a file currently mapped by another session
        // returns a sharing violation and is simply skipped.
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

fn cache_key(
    file_name: &str,
    file_bytes: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    runtime_tag: &str,
    opt_tag: &str,
) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(CACHE_SCHEMA_VERSION.as_bytes());
    ctx.update(&[0]);
    ctx.update(file_name.as_bytes());
    ctx.update(&[0]);
    ctx.update(&file_bytes.to_le_bytes());
    ctx.update(&mtime_secs.to_le_bytes());
    ctx.update(&mtime_nanos.to_le_bytes());
    ctx.update(runtime_tag.as_bytes());
    ctx.update(&[0]);
    ctx.update(std::env::consts::OS.as_bytes());
    ctx.update(&[0]);
    ctx.update(std::env::consts::ARCH.as_bytes());
    ctx.update(&[0]);
    ctx.update(opt_tag.as_bytes());
    let digest = ctx.finish();
    hex::encode(&digest.as_ref()[..8])
}

fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "model".to_owned()
    } else {
        cleaned
    }
}
