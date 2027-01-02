use super::artifact::{
    artifact_is_present, ensure_artifact, verify_artifact, DownloadOptions, ModelArtifact,
};
use super::{ModelSource, ModelSpec};
use crate::job_stop::ensure_running;
use crate::jobs::ModelFiles;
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

/// What the model folder holds of a model, or of the models of one feature:
/// the one that is furthest from current.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelPresence {
    Current,
    /// The file the current one replaced ([`ModelFiles::Previous`]).
    /// migration: remove in v1.9.0, with `registry::previous`.
    Previous,
    Missing,
}

impl ModelPresence {
    /// For models without a previous file.
    pub const fn current_if(present: bool) -> Self {
        if present {
            Self::Current
        } else {
            Self::Missing
        }
    }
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

    /// [`Self::is_present`], telling the model's previous file apart from no
    /// usable file.
    pub(crate) fn presence(&self, path: &Path) -> ModelPresence {
        if self.previous_present(path).is_some() {
            ModelPresence::Previous
        } else {
            ModelPresence::current_if(self.is_present(path))
        }
    }

    /// The previous file, where `path` holds it: its size differs from the
    /// current one's.
    fn previous_present(&self, path: &Path) -> Option<ModelArtifact> {
        self.previous_artifact()
            .filter(|&previous| artifact_is_present(path, previous))
    }

    /// Makes sure `path` holds a verified copy `files` allows, which
    /// downloads only with [`ModelFiles::Download`]. A model extracted from a
    /// package is only verified.
    pub(crate) fn ensure_installed<F, C>(
        &self,
        path: &Path,
        files: ModelFiles,
        progress: F,
        cancellation: C,
    ) -> Result<()>
    where
        F: FnMut(ModelDownloadProgress),
        C: FnMut() -> Result<()>,
    {
        if files == ModelFiles::Previous {
            if let Some(previous) = self.previous_present(path) {
                calibraw_core::diagnostics::record(format!(
                    "{} runs from the file it had before its update",
                    previous.name
                ));
                return verify_installed(path, previous);
            }
        }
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
        .ensure_installed(path, files.may_download(), progress, cancellation)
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
    verify_artifact(path, artifact).map_err(|error| match ensure_running() {
        Ok(()) => anyhow::anyhow!(
            "the pinned {} is unavailable or invalid ({error:#}); consent to its download again",
            artifact.name
        ),
        Err(cancelled) => cancelled,
    })
}
