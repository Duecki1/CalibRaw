use super::artifact::{
    artifact_is_present, ensure_artifact, verify_artifact, DownloadOptions, ModelArtifact,
};
use super::{ModelSource, ModelSpec};
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ModelInstallSpec {
    pub(crate) artifact: ModelArtifact,
    pub(crate) download: DownloadOptions,
    pub(crate) progress_label: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelDownloadProgress {
    pub label: &'static str,
    pub downloaded: u64,
    pub total: u64,
}

impl ModelSpec {
    /// Whether `path` holds the model, by its SHA-256. Reads the whole file,
    /// so the UI thread asks [`Self::is_present`] instead.
    pub(crate) fn is_installed(&self, path: &Path) -> bool {
        verify_artifact(path, self.artifact).is_ok()
    }

    /// Whether `path` holds a file of the model's size that no hash in this
    /// process found invalid: whether a job may run without downloading it.
    /// Reads only metadata, so the UI thread can ask; the job hashes the file
    /// before loading it ([`Self::ensure_installed`]), unless this process
    /// already hashed it unchanged, and reports a mismatch, after which this
    /// is false.
    pub(crate) fn is_present(&self, path: &Path) -> bool {
        artifact_is_present(path, self.artifact)
    }

    /// Downloads the model to `path` unless a verified copy is there. A model
    /// extracted from a package is only verified.
    pub(crate) fn ensure_installed<F, C>(
        &self,
        path: &Path,
        allow_download: bool,
        progress: F,
        cancellation: C,
    ) -> Result<()>
    where
        F: FnMut(ModelDownloadProgress),
        C: FnMut() -> Result<()>,
    {
        let (download, progress_label) = match self.source {
            ModelSource::Download {
                options,
                progress_label,
            } => (options, progress_label),
            ModelSource::Package { .. } => return verify_installed(path, self.artifact),
        };
        ModelInstallSpec {
            artifact: self.artifact,
            download,
            progress_label,
        }
        .ensure_installed(path, allow_download, progress, cancellation)
    }
}

impl ModelInstallSpec {
    pub(crate) fn ensure_installed<F, C>(
        self,
        path: &Path,
        allow_download: bool,
        mut progress: F,
        cancellation: C,
    ) -> Result<()>
    where
        F: FnMut(ModelDownloadProgress),
        C: FnMut() -> Result<()>,
    {
        if !allow_download {
            return verify_installed(path, self.artifact);
        }

        ensure_artifact(
            path,
            self.artifact,
            self.download,
            |downloaded, total| {
                progress(ModelDownloadProgress {
                    label: self.progress_label,
                    downloaded,
                    total,
                });
            },
            cancellation,
        )
    }
}

fn verify_installed(path: &Path, artifact: ModelArtifact) -> Result<()> {
    verify_artifact(path, artifact).map_err(|error| {
        anyhow::anyhow!(
            "the pinned {} is unavailable or invalid ({error:#}); consent to its download again",
            artifact.name
        )
    })
}
