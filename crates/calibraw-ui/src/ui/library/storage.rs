use super::*;
use crate::i18n::{tr, tr_fmt};

/// The photos of `assets`, each with the version it shows.
pub(super) fn photos_of(assets: &[LibraryAsset]) -> Vec<SidecarTarget> {
    assets.iter().map(|asset| asset.locator.clone()).collect()
}

/// `asset` as the same version of `renamed`, its photo file's new name and
/// address.
pub(super) fn renamed_library_asset(asset: &LibraryAsset, renamed: &SidecarTarget) -> LibraryAsset {
    let locator = renamed.with_copy(asset.virtual_copy());
    let display_name = locator.file_name().into_owned();
    LibraryAsset {
        id: LibraryAssetId::from(&locator),
        display_path: Path::new(&asset.display_path)
            .with_file_name(&display_name)
            .display()
            .to_string(),
        display_name,
        locator,
        metadata: asset.metadata.clone(),
    }
}

impl LibraryState {
    /// What deleting `assets` asks about. Deleting a photo takes its virtual
    /// copies with it, so those among `assets` are not deleted on their own.
    pub(super) fn confirm_delete(
        &self,
        mut assets: Vec<LibraryAsset>,
    ) -> LibraryDeleteConfirmation {
        let originals = assets
            .iter()
            .filter(|asset| asset.virtual_copy().is_none())
            .map(|asset| asset.id.clone())
            .collect::<HashSet<_>>();
        let goes_with_original = |asset: &LibraryAsset| {
            asset.virtual_copy().is_some()
                && originals.contains(&LibraryAssetId::from(&asset.locator.with_copy(None)))
        };
        assets.retain(|asset| !goes_with_original(asset));
        LibraryDeleteConfirmation {
            assets,
            lost_copies: self
                .entries
                .iter()
                .filter(|entry| goes_with_original(&entry.asset))
                .count(),
        }
    }
}

/// Why a confirmed delete left a photo in place.
#[derive(Debug)]
pub(super) enum DeleteAssetError {
    /// The system trash refused a folder photo. It is untouched, so it can
    /// still be deleted permanently once the person agrees.
    NotRecycled(String),
    Failed(String),
}

/// Closes the open photo if deleting `photo` deletes its edits: that virtual
/// copy, or any version of a photo file. Returns which one it was.
pub(super) fn close_for_deletion(
    app: &mut CalibRawApp,
    photo: &SidecarTarget,
) -> Option<SidecarTarget> {
    if photo.copy().is_some() {
        app.close_if_open(photo).then(|| photo.clone())
    } else {
        app.close_open_version_of(photo)
    }
}

/// How a photo in a folder is deleted. A media library has no trash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Deletion {
    Trash,
    /// Without the trash. Only for photos the trash refused, after the person
    /// confirmed it.
    Permanent,
}

/// A photo that was to be deleted, and whether it was.
pub(super) type DeletedAsset = (LibraryAsset, Result<(), DeleteAssetError>);

/// Deletes the photo of `asset` with everything that belongs to it, or the
/// virtual copy it shows alone. It must not be open ([`close_for_deletion`]).
/// For workers.
pub(super) fn delete_library_asset(
    asset: &LibraryAsset,
    deletion: Deletion,
    platform: &dyn Platform,
) -> Result<(), DeleteAssetError> {
    match &asset.locator {
        SidecarTarget::Desktop(photo) => {
            let files = DeletedFiles::of(photo).map_err(DeleteAssetError::Failed)?;
            match deletion {
                Deletion::Trash => files.recycle().map_err(DeleteAssetError::NotRecycled),
                Deletion::Permanent => files.remove().map_err(DeleteAssetError::Failed),
            }
        }
        SidecarTarget::Android(LibraryPhoto {
            raw_uri,
            display_name,
            copy: Some(copy),
        }) => platform
            .delete_virtual_copy(raw_uri, display_name, *copy)
            .map_err(DeleteAssetError::Failed),
        SidecarTarget::Android(photo) => platform
            .delete_library_document(&photo.raw_uri, &photo.display_name)
            .map_err(DeleteAssetError::Failed),
    }
}

#[derive(Debug)]
pub(super) struct MaterializedLibraryAsset {
    /// The file, with the version of its edits the asset shows.
    pub(super) photo: PhotoFile,
    pub(super) display_name: String,
    /// The file is a copy, deleted with its sidecar when this drops.
    temporary: bool,
}

impl Drop for MaterializedLibraryAsset {
    fn drop(&mut self) {
        if !self.temporary {
            return;
        }
        let _ = fs::remove_file(self.photo.path());
        let _ = fs::remove_file(crate::sidecar::sidecar_path_for_raw(&self.photo));
    }
}

/// A local file with the photo and its sidecar: the photo itself for a
/// folder photo, a temporary copy for a media-library photo.
pub(super) fn materialize_library_asset(
    asset: &LibraryAsset,
    platform: &dyn Platform,
) -> Result<MaterializedLibraryAsset, String> {
    match &asset.locator {
        SidecarTarget::Desktop(photo) => Ok(MaterializedLibraryAsset {
            photo: photo.clone(),
            display_name: asset.display_name.clone(),
            temporary: false,
        }),
        SidecarTarget::Android(source) => {
            let raw_path =
                platform.materialize_library_document(&source.raw_uri, &source.display_name)?;
            // Deletes the copies also when staging the sidecar fails.
            let materialized = MaterializedLibraryAsset {
                // The copy on disk holds this version's edits as its own.
                photo: PhotoFile::original(raw_path),
                display_name: asset.display_name.clone(),
                temporary: true,
            };
            let sidecar = platform.materialize_raw_sidecar(source)?;
            if let Some(sidecar) = sidecar {
                let destination = crate::sidecar::sidecar_path_for_raw(&materialized.photo);
                let copy_result = fs::copy(&sidecar, &destination)
                    .map(|_| ())
                    .map_err(|error| {
                        tr_fmt(
                            "could not stage {display_name} sidecar: {error}",
                            &[("display_name", &asset.display_name), ("error", &error)],
                        )
                    });
                let _ = fs::remove_file(sidecar);
                copy_result?;
            }
            Ok(materialized)
        }
    }
}

pub(super) fn asset_is_at_destination(
    asset: &LibraryAsset,
    destination: &LibraryTransferDestination,
) -> bool {
    match destination {
        LibraryTransferDestination::LocalFolder(folder) => asset
            .desktop_path()
            .and_then(Path::parent)
            .is_some_and(|parent| parent == folder.as_path()),
        LibraryTransferDestination::LocalLibrary => false,
    }
}

pub(super) fn duplicate_destination(
    asset: &LibraryAsset,
) -> Result<LibraryTransferDestination, String> {
    match &asset.locator {
        SidecarTarget::Desktop(photo) => {
            let parent = photo
                .path()
                .parent()
                .ok_or_else(|| tr("Library asset has no destination folder").to_owned())?;
            Ok(LibraryTransferDestination::LocalFolder(parent.to_owned()))
        }
        SidecarTarget::Android(_) => Ok(LibraryTransferDestination::LocalLibrary),
    }
}

#[derive(Debug)]
pub(super) enum ImportedLibraryAsset {
    Desktop(PathBuf),
    Android(crate::platform::ImportedLibraryDocument),
}

/// Copies the photo to `destination`: every version of it when `all_versions`,
/// which only a photo in a folder can have beside it, else the edits the asset
/// shows, as the new photo's own. Fails once `steps` are cancelled, leaving no
/// copy in a folder.
pub(super) fn import_materialized_library_asset(
    materialized: &MaterializedLibraryAsset,
    destination: &LibraryTransferDestination,
    all_versions: bool,
    platform: &dyn Platform,
    steps: &JobSteps,
) -> Result<ImportedLibraryAsset, String> {
    match destination {
        LibraryTransferDestination::LocalFolder(folder) => {
            let raw_path = materialized.photo.path();
            let versions = if all_versions {
                BundledVersions::all(raw_path)?
            } else {
                BundledVersions::only(&materialized.photo)
            };
            let destination = copy_raw_bundle_to_folder(
                raw_path,
                std::ffi::OsStr::new(&materialized.display_name),
                folder,
                &versions,
                steps,
            )?;
            Ok(ImportedLibraryAsset::Desktop(destination))
        }
        LibraryTransferDestination::LocalLibrary => platform
            .import_local_library_document(materialized.photo.path(), &materialized.display_name)
            .map(ImportedLibraryAsset::Android),
    }
}

/// Carries a media-library photo's developed thumbnail over to its copy;
/// folder copies take theirs along with the sidecar.
pub(super) fn preserve_imported_thumbnail(
    asset: &LibraryAsset,
    imported: &ImportedLibraryAsset,
    platform: &dyn Platform,
) -> Result<(), String> {
    match imported {
        ImportedLibraryAsset::Desktop(_) => Ok(()),
        ImportedLibraryAsset::Android(imported) => {
            let SidecarTarget::Android(source) = &asset.locator else {
                return Err(tr("Library asset is not available from Android storage").to_owned());
            };
            platform.copy_library_developed_thumbnail_cache(source, &imported.uri)
        }
    }
}

/// Removes the photo file of `asset`, with every version of it, once it was
/// moved elsewhere.
pub(super) fn remove_moved_photo(asset: &LibraryAsset) -> Result<(), String> {
    let path = asset
        .desktop_path()
        .ok_or_else(|| tr("Library asset is not available from desktop storage").to_owned())?;
    DeletedFiles::of(&PhotoFile::original(path))?.remove()
}

pub(super) fn rollback_imported_library_asset(
    imported: ImportedLibraryAsset,
    platform: &dyn Platform,
) {
    match imported {
        ImportedLibraryAsset::Desktop(path) => {
            let removed =
                DeletedFiles::of(&PhotoFile::original(&path)).and_then(DeletedFiles::remove);
            if let Err(error) = removed {
                log::warn!(
                    "could not roll back imported Library bundle {}: {error}",
                    path.display()
                );
            }
        }
        ImportedLibraryAsset::Android(imported) => {
            if let Err(error) =
                platform.delete_imported_library_document(&imported.uri, &imported.display_name)
            {
                log::warn!("could not roll back imported Android Library bundle: {error}");
            }
        }
    }
}
