use crate::job_stop::ensure_running;
use anyhow::{Context, Result};
use calibraw_core::file_ops::{replace_file, sync_file, sync_parent_directory};
use ring::digest::{Context as Sha256Context, SHA256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const IO_BUFFER_BYTES: usize = 256 * 1024;
static NEXT_PARTIAL_ARTIFACT_ID: AtomicU64 = AtomicU64::new(0);

/// What this process found when it last hashed each file, with the file's
/// modification time then (`None` where the platform reports none).
/// [`artifact_is_present`] counts a mismatched file as missing until it
/// changes or hashes correctly, so a corrupt model is downloaded again.
/// [`verify_artifact`] does not read a matched file again while its size and
/// modification time are unchanged: the FLUX weights alone are 4 GB.
static HASHED: Mutex<BTreeMap<PathBuf, (Option<SystemTime>, HashOutcome)>> =
    Mutex::new(BTreeMap::new());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HashOutcome {
    /// The file hashed to this pinned digest.
    Matched(&'static str),
    Mismatched,
}

/// Entries are inserted and replaced whole, so a panic elsewhere leaves the
/// map usable.
fn hashed() -> MutexGuard<'static, BTreeMap<PathBuf, (Option<SystemTime>, HashOutcome)>> {
    HASHED.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ModelArtifact {
    pub(crate) name: &'static str,
    pub(crate) url: Option<&'static str>,
    pub(crate) sha256: &'static str,
    pub(crate) bytes: u64,
    /// File name in its cache folder.
    pub(crate) cache_filename: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DownloadOptions {
    pub(crate) connect_timeout: Duration,
    pub(crate) response_timeout: Duration,
    pub(crate) body_timeout: Duration,
    pub(crate) attempts: usize,
    pub(crate) resume: bool,
}

pub(crate) fn ensure_artifact<F, C>(
    path: &Path,
    artifact: ModelArtifact,
    options: DownloadOptions,
    progress: F,
    cancellation: C,
) -> Result<()>
where
    F: FnMut(u64, u64),
    C: FnMut() -> Result<()>,
{
    match verify_artifact(path, artifact) {
        Ok(()) => return Ok(()),
        Err(error) => {
            // A cancelled check says nothing about the file.
            ensure_running()?;
            if path.exists() {
                log::warn!(
                    "replacing invalid {} cache {}: {error:#}",
                    artifact.name,
                    path.display()
                );
            }
        }
    }

    download_artifact(path, artifact, options, progress, cancellation)?;
    verify_artifact(path, artifact).with_context(|| format!("verify published {}", artifact.name))
}

pub(crate) fn install_artifact_from_reader<R, C>(
    path: &Path,
    artifact: ModelArtifact,
    reader: &mut R,
    mut cancellation: C,
) -> Result<()>
where
    R: Read,
    C: FnMut() -> Result<()>,
{
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create model cache {}", parent.display()))?;
    }
    let partial = PartialArtifact::new(path);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial.path())
        .with_context(|| format!("create {}", partial.path().display()))?;
    let downloaded = copy_download(
        reader,
        &mut file,
        0,
        artifact,
        &mut |_, _| {},
        &mut cancellation,
    )
    .map_err(TransferError::into_anyhow)?;
    sync_file(&file).with_context(|| format!("flush {}", artifact.name))?;
    anyhow::ensure!(
        downloaded == artifact.bytes,
        "{} size mismatch: received {downloaded}, expected {}",
        artifact.name,
        artifact.bytes
    );
    verify_artifact(partial.path(), artifact)?;
    cancellation()?;
    partial
        .publish(path)
        .with_context(|| format!("publish {} to {}", artifact.name, path.display()))
}

/// Whether the file at `path` is `artifact`, by its SHA-256. It also fails once
/// the job on this thread is cancelled, which says nothing about the file.
pub(crate) fn verify_artifact(path: &Path, artifact: ModelArtifact) -> Result<()> {
    let metadata = fs::metadata(path)
        .with_context(|| format!("read {} metadata {}", artifact.name, path.display()))?;
    anyhow::ensure!(
        metadata.is_file(),
        "{} cache is not a regular file",
        artifact.name
    );
    anyhow::ensure!(
        metadata.len() == artifact.bytes,
        "{} size mismatch: found {}, expected {}",
        artifact.name,
        metadata.len(),
        artifact.bytes
    );
    let modified = metadata.modified().ok();
    let matched = (modified, HashOutcome::Matched(artifact.sha256));
    // Without a modification time a replaced file could not be told apart.
    if modified.is_some() && hashed().get(path) == Some(&matched) {
        return Ok(());
    }
    // A phone reads a large model for seconds.
    let matches = sha256_file_hex(path, ensure_running)? == artifact.sha256;
    let outcome = if matches {
        matched
    } else {
        (modified, HashOutcome::Mismatched)
    };
    hashed().insert(path.to_owned(), outcome);
    anyhow::ensure!(
        matches,
        "{} SHA-256 mismatch (expected {})",
        artifact.name,
        artifact.sha256
    );
    Ok(())
}

/// Whether `path` is a file of `artifact`'s size that this process has not
/// found to hash wrongly. It reads only metadata, unlike [`verify_artifact`],
/// which reads the whole file: hundreds of megabytes, seconds on a phone.
pub(crate) fn artifact_is_present(path: &Path, artifact: ModelArtifact) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != artifact.bytes {
        return false;
    }
    let modified = metadata.modified().ok();
    hashed()
        .get(path)
        .is_none_or(|&(hashed_modified, outcome)| {
            outcome != HashOutcome::Mismatched || hashed_modified != modified
        })
}

/// The SHA-256 of the file at `path`, as lowercase hexadecimal digits. It reads
/// the whole file and ends with the error `cancellation` returns meanwhile.
pub(crate) fn sha256_file_hex(
    path: &Path,
    mut cancellation: impl FnMut() -> Result<()>,
) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256Context::new(&SHA256);
    let mut buffer = vec![0u8; IO_BUFFER_BYTES];
    loop {
        cancellation()?;
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("hash {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finish().as_ref()))
}

fn download_artifact<F, C>(
    path: &Path,
    artifact: ModelArtifact,
    options: DownloadOptions,
    mut progress: F,
    mut cancellation: C,
) -> Result<()>
where
    F: FnMut(u64, u64),
    C: FnMut() -> Result<()>,
{
    let url = artifact
        .url
        .with_context(|| format!("{} has no download URL", artifact.name))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create model cache {}", parent.display()))?;
    }

    let partial = PartialArtifact::new(path);
    let attempts = options.attempts.max(1);
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(options.connect_timeout))
        .timeout_recv_response(Some(options.response_timeout))
        .timeout_recv_body(Some(options.body_timeout))
        .build();
    let agent: ureq::Agent = config.into();
    let mut last_error: Option<anyhow::Error> = None;

    for attempt in 0..attempts {
        cancellation()?;
        let mut downloaded = if options.resume {
            fs::metadata(partial.path())
                .map(|metadata| metadata.len())
                .unwrap_or(0)
        } else {
            0
        };
        if downloaded > artifact.bytes {
            partial
                .remove()
                .with_context(|| format!("remove oversized partial {} download", artifact.name))?;
            downloaded = 0;
        }
        if downloaded > 0 {
            let complete = verify_artifact(partial.path(), artifact).is_ok();
            cancellation()?;
            if complete {
                partial.publish(path).with_context(|| {
                    format!("publish resumed {} to {}", artifact.name, path.display())
                })?;
                return Ok(());
            }
            if downloaded == artifact.bytes {
                partial.remove().with_context(|| {
                    format!("remove corrupt complete partial {} download", artifact.name)
                })?;
                downloaded = 0;
            }
        }
        if downloaded > 0 {
            progress(downloaded, artifact.bytes);
        }

        let response_result = if options.resume && downloaded > 0 {
            let range = format!("bytes={downloaded}-");
            agent.get(url).header("Range", range.as_str()).call()
        } else {
            agent.get(url).call()
        };
        let mut response = match response_result {
            Ok(response) => response,
            Err(error) => {
                last_error = Some(anyhow::Error::new(error).context(format!(
                    "download {} (attempt {}/{attempts})",
                    artifact.name,
                    attempt + 1
                )));
                if attempt + 1 < attempts {
                    retry_backoff(attempt, &mut cancellation)?;
                    continue;
                }
                break;
            }
        };

        let resuming = options.resume && downloaded > 0 && response.status().as_u16() == 206;
        if downloaded > 0 && !resuming {
            downloaded = 0;
        }
        let declared_remaining = response.body().content_length();
        let declared_total = match declared_remaining {
            Some(length) if resuming => Some(
                downloaded
                    .checked_add(length)
                    .context("model response length overflow")?,
            ),
            Some(length) => Some(length),
            None => None,
        };
        if let Some(total) = declared_total {
            anyhow::ensure!(
                total == artifact.bytes,
                "{} server declared {total} total bytes, expected {}",
                artifact.name,
                artifact.bytes
            );
        }
        let partial_exists = partial.path().exists();
        let mut open = OpenOptions::new();
        open.write(true);
        if resuming {
            open.append(true);
        } else if partial_exists {
            open.truncate(true);
        } else {
            open.create_new(true);
        }
        let mut file = open.open(partial.path()).with_context(|| {
            format!(
                "open partial {} download {}",
                artifact.name,
                partial.path().display()
            )
        })?;
        let mut reader = response.body_mut().as_reader();
        let transfer = copy_download(
            &mut reader,
            &mut file,
            downloaded,
            artifact,
            &mut progress,
            &mut cancellation,
        );
        downloaded = match transfer {
            Ok(downloaded) => downloaded,
            Err(TransferError::Fatal(error)) => return Err(error),
            Err(TransferError::Retry(error)) => {
                let _ = file.sync_data();
                last_error = Some(error.context(format!(
                    "read {} download (attempt {}/{attempts})",
                    artifact.name,
                    attempt + 1
                )));
                if attempt + 1 < attempts {
                    retry_backoff(attempt, &mut cancellation)?;
                    continue;
                }
                break;
            }
        };

        sync_file(&file).with_context(|| format!("flush {}", artifact.name))?;
        if downloaded < artifact.bytes {
            last_error = Some(anyhow::anyhow!(
                "{} download ended early at {downloaded} / {} bytes",
                artifact.name,
                artifact.bytes
            ));
            if attempt + 1 < attempts {
                retry_backoff(attempt, &mut cancellation)?;
                continue;
            }
            break;
        }

        match verify_artifact(partial.path(), artifact) {
            Ok(()) => {
                cancellation()?;
                partial
                    .publish(path)
                    .with_context(|| format!("publish {} to {}", artifact.name, path.display()))?;
                return Ok(());
            }
            Err(error) => {
                last_error = Some(error);
                partial.remove().with_context(|| {
                    format!("remove corrupt partial {} download", artifact.name)
                })?;
                if attempt + 1 < attempts {
                    retry_backoff(attempt, &mut cancellation)?;
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("download {} failed", artifact.name)))
}

enum TransferError {
    Retry(anyhow::Error),
    Fatal(anyhow::Error),
}

impl TransferError {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Retry(error) | Self::Fatal(error) => error,
        }
    }
}

fn copy_download<R, W, F, C>(
    reader: &mut R,
    writer: &mut W,
    mut downloaded: u64,
    artifact: ModelArtifact,
    progress: &mut F,
    cancellation: &mut C,
) -> std::result::Result<u64, TransferError>
where
    R: Read,
    W: Write,
    F: FnMut(u64, u64),
    C: FnMut() -> Result<()>,
{
    let mut buffer = vec![0u8; IO_BUFFER_BYTES];
    loop {
        cancellation().map_err(TransferError::Fatal)?;
        let read = reader
            .read(&mut buffer)
            .map_err(|error| TransferError::Retry(anyhow::Error::new(error)))?;
        if read == 0 {
            return Ok(downloaded);
        }
        downloaded = downloaded
            .checked_add(read as u64)
            .context("model download byte count overflow")
            .map_err(TransferError::Fatal)?;
        if downloaded > artifact.bytes {
            return Err(TransferError::Fatal(anyhow::anyhow!(
                "{} download exceeded the {}-byte limit",
                artifact.name,
                artifact.bytes
            )));
        }
        writer
            .write_all(&buffer[..read])
            .with_context(|| format!("write {}", artifact.name))
            .map_err(TransferError::Fatal)?;
        progress(downloaded, artifact.bytes);
    }
}

fn retry_backoff<C>(attempt: usize, cancellation: &mut C) -> Result<()>
where
    C: FnMut() -> Result<()>,
{
    let mut remaining = Duration::from_secs(1u64 << attempt.min(3));
    while !remaining.is_zero() {
        cancellation()?;
        let sleep_for = remaining.min(Duration::from_millis(100));
        std::thread::sleep(sleep_for);
        remaining = remaining.saturating_sub(sleep_for);
    }
    cancellation()
}

struct PartialArtifact(PathBuf);

impl PartialArtifact {
    fn new(destination: &Path) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let extension = destination
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("model");
        let temporary_id = NEXT_PARTIAL_ARTIFACT_ID.fetch_add(1, Ordering::Relaxed);
        Self(destination.with_extension(format!(
            "{extension}.{}.{}.{}.part",
            std::process::id(),
            nonce,
            temporary_id
        )))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn remove(&self) -> std::io::Result<()> {
        match fs::remove_file(&self.0) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn publish(&self, destination: &Path) -> std::io::Result<()> {
        replace_file(&self.0, destination)?;
        let parent = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        sync_parent_directory(parent)
    }
}

impl Drop for PartialArtifact {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_ARTIFACT: ModelArtifact = ModelArtifact {
        name: "test model",
        url: None,
        sha256: "7702832f291b1ad6d8269d712184a9ddc87c9bac3833fa10b3f2140830fb4c47",
        bytes: 17,
        cache_filename: "model.onnx",
    };

    #[test]
    fn retry_backoff_observes_cancellation_before_sleeping() {
        let mut checks = 0;
        let error = retry_backoff(3, &mut || {
            checks += 1;
            anyhow::bail!("background task cancelled")
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("cancelled"));
        assert_eq!(checks, 1);
    }

    #[test]
    fn cancellation_does_not_publish_verified_partial() {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("model.onnx");
        let mut source = std::io::Cursor::new(b"valid model bytes");
        let mut checks = 0;
        let error = install_artifact_from_reader(&destination, TEST_ARTIFACT, &mut source, || {
            checks += 1;
            anyhow::ensure!(checks < 2, "background task cancelled");
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("cancelled"));
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}
