//! A platform for tests: chosen capabilities, scripted media-library
//! contents, and a record of the services the code under test called.

use super::service::{ImportedLibraryDocument, LibraryDocument, LibraryFolder, Platform};
use super::PlatformCaps;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) struct FakePlatform {
    caps: PlatformCaps,
    pub(crate) library_documents: Mutex<Vec<LibraryDocument>>,
    pub(crate) library_folders: Mutex<Vec<LibraryFolder>>,
    /// The answer to `notification_permission_unasked`.
    pub(crate) notifications_unasked: AtomicBool,
    /// One line per service called, in order.
    pub(crate) calls: Mutex<Vec<String>>,
}

impl FakePlatform {
    pub(crate) fn new(caps: PlatformCaps) -> Arc<Self> {
        Arc::new(Self {
            caps,
            library_documents: Mutex::new(Vec::new()),
            library_folders: Mutex::new(Vec::new()),
            notifications_unasked: AtomicBool::new(false),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl Platform for FakePlatform {
    fn caps(&self) -> PlatformCaps {
        self.caps
    }

    fn notification_permission_unasked(&self) -> bool {
        self.notifications_unasked.load(Ordering::Relaxed)
    }

    fn release_free_memory(&self) {
        self.record("release_free_memory".to_owned());
    }

    fn performance_settings_path(&self) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }

    fn model_root(&self) -> PathBuf {
        std::env::temp_dir().join("calibraw-test-models")
    }

    fn library_location(&self) -> Result<String, String> {
        Ok("Library".to_owned())
    }

    fn list_library_documents(
        &self,
        _include_subfolders: bool,
    ) -> Result<Vec<LibraryDocument>, String> {
        Ok(self.library_documents.lock().unwrap().clone())
    }

    fn list_library_folders(&self) -> Result<Vec<LibraryFolder>, String> {
        Ok(self.library_folders.lock().unwrap().clone())
    }

    fn extract_library_preview(
        &self,
        uri: &str,
        _display_name: &str,
        _bytes: u64,
        _modified_seconds: u64,
        maximum_edge: u32,
        read_display_metadata: bool,
    ) -> Result<
        (
            crate::pipeline::RawThumbnail,
            Option<crate::pipeline::RawDisplayMetadata>,
        ),
        String,
    > {
        let path = uri
            .strip_prefix("file://")
            .map(Path::new)
            .ok_or_else(|| "No local preview for this document".to_owned())?;
        if read_display_metadata {
            crate::pipeline::load_raw_thumbnail_with_display_metadata(path, maximum_edge)
                .map_err(|error| error.to_string())
        } else {
            crate::pipeline::load_raw_thumbnail(path, maximum_edge)
                .map(|thumbnail| (thumbnail, None))
                .map_err(|error| error.to_string())
        }
    }

    fn read_library_photo(
        &self,
        uri: &str,
        _display_name: &str,
        read: &mut dyn FnMut(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let path = uri
            .strip_prefix("file://")
            .ok_or_else(|| "No local file for this document".to_owned())?;
        read(Path::new(path))
    }

    fn select_library_folder(&self, relative_path: &str) -> Result<(), String> {
        self.record(format!("select_library_folder {relative_path}"));
        Ok(())
    }

    fn open_library_document(&self, uri: &str, display_name: &str) -> Result<(), String> {
        self.record(format!("open_library_document {uri} {display_name}"));
        Ok(())
    }

    /// Records the imported name and size; the file is left where it was.
    fn import_local_library_document(
        &self,
        raw_path: &Path,
        display_name: &str,
    ) -> Result<ImportedLibraryDocument, String> {
        let bytes = std::fs::metadata(raw_path)
            .map_err(|error| error.to_string())?
            .len();
        self.record(format!(
            "import_local_library_document {display_name} {bytes}"
        ));
        Ok(ImportedLibraryDocument {
            uri: format!("content://calibraw.test/{display_name}"),
            display_name: display_name.to_owned(),
        })
    }
}
