//! The LUT folder on Android, read through its document provider.

use calibraw_core::luts::{
    FolderItem, FolderItemKind, FolderListing, LutFile, LutFolderSource, SourceFolder,
};
use calibraw_ffi::AndroidApp;
use std::fs::File;
use std::io;

/// Items are opened by their document id. The folder is only read: CalibRaw
/// asks for no access to change it.
pub(super) struct AndroidLutFolder {
    app: AndroidApp,
    tree_uri: String,
}

impl AndroidLutFolder {
    pub(super) fn new(app: AndroidApp, tree_uri: String) -> Self {
        Self { app, tree_uri }
    }
}

impl LutFolderSource for AndroidLutFolder {
    fn list(&self, folder: &SourceFolder) -> io::Result<FolderListing> {
        let listing =
            calibraw_ffi::list_lut_folder(&self.app, &self.tree_uri, folder.document.as_deref())
                .map_err(io::Error::other)?;
        Ok(FolderListing {
            items: listing
                .items
                .into_iter()
                .map(|item| FolderItem {
                    name: item.name,
                    document: Some(item.document_id),
                    kind: if item.is_folder {
                        FolderItemKind::Folder
                    } else {
                        FolderItemKind::File {
                            bytes: item.bytes,
                            modified: item.modified,
                        }
                    },
                })
                .collect(),
            complete: listing.complete,
        })
    }

    fn open(&self, file: &LutFile) -> io::Result<File> {
        let document = file.document().ok_or(io::ErrorKind::NotFound)?;
        calibraw_ffi::open_lut_document(&self.app, &self.tree_uri, document)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}
