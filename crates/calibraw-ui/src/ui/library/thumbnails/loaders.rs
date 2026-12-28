//! Loading thumbnails and reference previews from desktop files and media-library photos.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::photo_label;
use crate::sidecar::xmp_review::{self, XmpReview, XmpSidecarName};
use crate::sidecar::SidecarSummary;
use calibraw_core::display_metadata_cache::XmpSidecarStamps;
use calibraw_core::pipeline::RawDisplayMetadata;

/// The photo Compare compares the edit with: its developed thumbnail when
/// that is large enough (folder photos), otherwise its saved edits rendered at
/// `maximum_edge` with `renderer`, or the camera's preview when it has none or
/// they cannot render.
pub(crate) fn load_reference_preview(
    photo: &SidecarTarget,
    maximum_edge: u32,
    renderer: Option<(&crate::app::SavedEditsGpu, &crate::app::SavedEditsSettings)>,
    platform: &dyn Platform,
    decode_gate: &RwLock<()>,
) -> Result<RawThumbnail, String> {
    if maximum_edge == 0 {
        return Err(tr("reference preview edge must be non-zero").to_owned());
    }

    if let SidecarTarget::Desktop(file) = photo {
        match crate::sidecar::load_developed_thumbnail_cache(file, maximum_edge) {
            Ok(Some(thumbnail))
                if maximum_edge <= THUMBNAIL_EDGE
                    || thumbnail.width.max(thumbnail.height)
                        >= maximum_edge.saturating_mul(3) / 4 =>
            {
                return Ok(thumbnail);
            }
            Ok(_) => {}
            Err(error) => log::warn!(
                "could not use the developed thumbnail of {}: {error}",
                photo_label(photo)
            ),
        }
    }
    if let Some((gpu, settings)) = renderer {
        let render = crate::app::EditedRenderJob {
            photo,
            maximum_edge,
            source_corrections: true,
            gpu,
            settings,
            platform,
            decode_gate,
            cancel: &AtomicBool::new(false),
        }
        .run();
        match render {
            Ok(crate::app::EditedRender::Rendered { thumbnail, .. }) => return Ok(thumbnail),
            Ok(crate::app::EditedRender::Unedited | crate::app::EditedRender::Cancelled) => {}
            Err(error) => log::warn!(
                "could not render the edits of reference photo {}: {error}",
                photo_label(photo)
            ),
        }
    }

    let _decoding = decode_gate
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let failed = |error: &dyn std::fmt::Display| {
        tr_fmt(
            "could not render reference preview: {error}",
            &[("error", &error.to_string())],
        )
    };
    match photo {
        SidecarTarget::Desktop(file) => load_raw_thumbnail(file.path(), maximum_edge)
            .map_err(|error| failed(&format!("{error:#}"))),
        SidecarTarget::Android(photo) => {
            let mut thumbnail = None;
            platform
                .read_library_photo(&photo.raw_uri, &photo.display_name, &mut |path| {
                    let read = load_raw_thumbnail(path, maximum_edge)
                        .map_err(|error| format!("{error:#}"))?;
                    thumbnail = Some(read);
                    Ok(())
                })
                .map_err(|error| failed(&error))?;
            thumbnail.ok_or_else(|| failed(&"the photo could not be read"))
        }
    }
}

pub(crate) fn load_desktop_cached_thumbnail(
    file: &PhotoFile,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    match crate::sidecar::load_developed_thumbnail_cache(file, maximum_edge) {
        Ok(Some(thumbnail)) => return Ok(Some(thumbnail)),
        Ok(None) => {}
        Err(error) => log::warn!(
            "could not use developed loading thumbnail for {}: {error}",
            file.path().display()
        ),
    }
    calibraw_core::thumbnail_cache::load_desktop_raw_thumbnail(file.path(), maximum_edge)
}

/// A desktop photo's thumbnail: the developed one while it matches the
/// sidecar, otherwise the camera's preview with the sidecar's crop and
/// rotation.
pub(in crate::ui::library) fn load_desktop_library_thumbnail(
    asset: &LibraryAsset,
    deferred_metadata: &DeferredFolderMetadata,
) -> Result<LoadedLibraryThumbnail, String> {
    let SidecarTarget::Desktop(file) = &asset.locator else {
        return Err(tr("invalid desktop thumbnail request").to_owned());
    };
    let path = file.path();
    match crate::sidecar::load_developed_thumbnail_cache(file, THUMBNAIL_EDGE) {
        Ok(Some(thumbnail)) => {
            let mut loaded = loaded_library_thumbnail(thumbnail, LoadedEdits::Developed);
            loaded.display_metadata = deferred_metadata.read_pending(&asset.id, path);
            return Ok(loaded);
        }
        Ok(None) => {}
        Err(error) => log::warn!(
            "could not use developed thumbnail cache for {}: {error}",
            path.display()
        ),
    }
    let has_edits = crate::sidecar::sidecar_path_for_raw(file).is_file();
    load_desktop_raw_library_thumbnail(&asset.id, file, has_edits, deferred_metadata)
}

fn load_desktop_raw_library_thumbnail(
    asset_id: &LibraryAssetId,
    file: &PhotoFile,
    has_edits: bool,
    deferred_metadata: &DeferredFolderMetadata,
) -> Result<LoadedLibraryThumbnail, String> {
    let path = file.path();
    let (geometry, has_edits) =
        crate::sidecar::load_photo_preview_info(file).unwrap_or_else(|error| {
            log::warn!(
                "Could not read preview edits for {}: {error}",
                path.display()
            );
            (crate::pipeline::GeometryTransform::default(), has_edits)
        });
    let (thumbnail, display_metadata) =
        match calibraw_core::thumbnail_cache::load_desktop_raw_thumbnail(path, THUMBNAIL_EDGE) {
            Ok(Some(thumbnail)) => (thumbnail, deferred_metadata.read_pending(asset_id, path)),
            cached => {
                if let Err(error) = cached {
                    log::warn!(
                        "could not use RAW thumbnail cache for {}: {error}",
                        path.display()
                    );
                }
                let (thumbnail, display_metadata) = if deferred_metadata.is_pending(asset_id) {
                    let (thumbnail, metadata) =
                        load_raw_thumbnail_with_display_metadata(path, THUMBNAIL_EDGE).map_err(
                            |error| {
                                tr_fmt(
                                    "could not render a RAW preview: {error}",
                                    &[("error", &format!("{:#}", error))],
                                )
                            },
                        )?;
                    (thumbnail, deferred_metadata.complete(asset_id, metadata))
                } else {
                    let thumbnail = load_raw_thumbnail(path, THUMBNAIL_EDGE).map_err(|error| {
                        tr_fmt(
                            "could not render a RAW preview: {error}",
                            &[("error", &format!("{:#}", error))],
                        )
                    })?;
                    (thumbnail, None)
                };
                if let Err(error) =
                    calibraw_core::thumbnail_cache::save_desktop_raw_thumbnail(path, &thumbnail)
                {
                    log::warn!(
                        "could not persist RAW thumbnail cache for {}: {error}",
                        path.display()
                    );
                }
                (thumbnail, display_metadata)
            }
        };
    let thumbnail = crate::pipeline::transform_thumbnail_geometry(&thumbnail, geometry);
    let edits = if has_edits {
        LoadedEdits::Stale
    } else {
        LoadedEdits::Unedited
    };
    let mut loaded = loaded_library_thumbnail(thumbnail, edits);
    loaded.display_metadata = display_metadata;
    Ok(loaded)
}

/// A media-library photo's thumbnail: the developed one while it matches the
/// sidecar, otherwise the camera's preview with the sidecar's crop and
/// rotation, with the photo's review and edit state. Cached previews come
/// straight from the platform's cache; reading a photo waits for one of
/// `extraction`.
pub(in crate::ui::library) fn load_media_library_thumbnail(
    platform: &dyn Platform,
    folder: &DeferredFolderMetadata,
    extraction: &ExtractionPermits,
    asset: &LibraryAsset,
) -> Result<LoadedLibraryThumbnail, String> {
    let SidecarTarget::Android(photo) = &asset.locator else {
        return Err(tr("invalid Android thumbnail request").to_owned());
    };
    let photo = MediaPhoto {
        platform,
        folder,
        extraction,
        asset,
        photo,
    };
    let written_since_listing =
        platform.sidecar_written_since(photo.photo, folder.sidecar_writes_before_listing());
    let sidecar = match folder.sidecar(&asset.id) {
        PhotoSidecar::Unlisted => return photo.load_unlisted(),
        // A rating, paste or edit since the listing: what it says is out of date.
        _ if written_since_listing => photo.read_sidecar_summary(false),
        PhotoSidecar::Absent => None,
        PhotoSidecar::Summarized(summary) => Some(summary),
        PhotoSidecar::Unread(_) => photo.read_sidecar_summary(true),
    };
    let badges = photo.badges(sidecar.as_ref(), written_since_listing);
    if let Some(summary) = &sidecar {
        match platform.load_current_developed_thumbnail(
            photo.photo,
            summary.render_fingerprint,
            THUMBNAIL_EDGE,
        ) {
            Ok(Some(thumbnail)) => return Ok(photo.developed(thumbnail, Some(badges))),
            Ok(None) => {}
            Err(error) => log::warn!(
                "could not use Android developed-thumbnail cache for {}: {error}",
                asset.display_name
            ),
        }
    }
    photo.camera_preview(
        sidecar.as_ref().map(|summary| summary.geometry),
        sidecar.as_ref().is_some_and(|summary| summary.has_edits),
        Some(badges),
    )
}

/// One media-library photo while its thumbnail loads.
struct MediaPhoto<'a> {
    platform: &'a dyn Platform,
    folder: &'a DeferredFolderMetadata,
    extraction: &'a ExtractionPermits,
    asset: &'a LibraryAsset,
    /// `asset`'s photo.
    photo: &'a LibraryPhoto,
}

impl MediaPhoto<'_> {
    /// For platforms that list no sidecars: the sidecar is read every time.
    fn load_unlisted(&self) -> Result<LoadedLibraryThumbnail, String> {
        let display_name = self.asset.display_name.as_str();
        match self
            .platform
            .load_developed_thumbnail_cache(self.photo, THUMBNAIL_EDGE)
        {
            Ok(Some(thumbnail)) => {
                let badges = self
                    .platform
                    .load_sidecar_metadata(self.photo)
                    .unwrap_or_else(|error| {
                        log::warn!(
                            "could not inspect Android review sidecar for {display_name}: {error}"
                        );
                        None
                    })
                    .map(|metadata| SidecarBadges {
                        review: metadata.review,
                        edited: metadata.edited,
                    });
                return Ok(self.developed(thumbnail, badges));
            }
            Ok(None) => {}
            Err(error) => log::warn!(
                "could not use Android developed-thumbnail cache for {display_name}: {error}"
            ),
        }
        let sidecar = self
            .platform
            .load_sidecar(self.photo)
            .unwrap_or_else(|error| {
                log::warn!("could not inspect Android edit sidecar for {display_name}: {error}");
                None
            });
        self.camera_preview(
            sidecar.as_ref().map(|sidecar| sidecar.edits.geometry),
            sidecar
                .as_ref()
                .is_some_and(|sidecar| crate::sidecar::edit_state_has_adjustments(&sidecar.edits)),
            sidecar.map(|sidecar| SidecarBadges {
                review: sidecar.review,
                edited: sidecar.edited,
            }),
        )
    }

    /// The tile's badges: the edit state `sidecar` gives (`None`: the photo
    /// has none) and the photo's review, its sidecar's combined with what its
    /// XMP records as the settings say. With `written_since_listing`, the
    /// folder cache predates what the app wrote, so XMP is read again.
    fn badges(
        &self,
        sidecar: Option<&SidecarSummary>,
        written_since_listing: bool,
    ) -> SidecarBadges {
        let sidecar_review = sidecar.map(|summary| summary.review);
        let review = if self.photo.copy.is_some() {
            // XMP describes the photo, not its virtual copies.
            sidecar_review
        } else {
            xmp_review::resolve_review_from(sidecar_review, |preferred| {
                Some(self.xmp_review(preferred, written_since_listing))
            })
        }
        .unwrap_or_default();
        SidecarBadges {
            review,
            edited: sidecar.is_some_and(|summary| summary.edited),
        }
    }

    /// The review the photo's XMP records, `preferred` sidecar name first:
    /// from the folder cache, or read, and recorded when the cache lacked it
    /// for what it is read from now.
    fn xmp_review(&self, preferred: XmpSidecarName, written_since_listing: bool) -> XmpReview {
        match self.folder.xmp(&self.asset.id) {
            PhotoXmp::Read(review) if !written_since_listing => review,
            PhotoXmp::Unread(sources) if !written_since_listing => {
                let review = self.read_xmp_review(preferred, Some(sources.sidecars()));
                // The settings may have changed since the listing.
                if sources.preferred() == preferred {
                    self.folder.record_xmp(&self.asset.id, review.clone());
                }
                review
            }
            // The app may have written an XMP sidecar the listing does not show.
            PhotoXmp::Read(_) | PhotoXmp::Unread(_) | PhotoXmp::Unknown => {
                self.read_xmp_review(preferred, None)
            }
        }
    }

    /// Reads only the XMP sidecars `listed` shows, when it is given.
    fn read_xmp_review(
        &self,
        preferred: XmpSidecarName,
        listed: Option<XmpSidecarStamps>,
    ) -> XmpReview {
        // Reads the photo itself when no XMP sidecar records a review.
        let _permit = self.extraction.acquire();
        self.platform.read_xmp_review(
            &self.photo.raw_uri,
            &self.photo.display_name,
            preferred,
            listed,
        )
    }

    /// Reads the photo's sidecar. With `record`, its summary is kept under the
    /// stamp the listing gave, which it must still have: not after the app
    /// wrote it since.
    fn read_sidecar_summary(&self, record: bool) -> Option<crate::sidecar::SidecarSummary> {
        match self.platform.load_sidecar_summary(self.photo) {
            Ok(Some(summary)) => {
                if record {
                    self.folder.record_sidecar(&self.asset.id, summary.clone());
                }
                Some(summary)
            }
            // Removed since the folder was listed.
            Ok(None) => None,
            Err(error) => {
                log::warn!(
                    "could not inspect Android edit sidecar for {}: {error}",
                    self.asset.display_name
                );
                None
            }
        }
    }

    fn developed(
        &self,
        thumbnail: RawThumbnail,
        badges: Option<SidecarBadges>,
    ) -> LoadedLibraryThumbnail {
        let mut loaded = loaded_library_thumbnail(thumbnail, LoadedEdits::Developed);
        loaded.badges = badges;
        loaded.display_metadata = self.pending_display_metadata();
        loaded
    }

    /// The camera's embedded preview, from the cache or read out of the photo.
    fn camera_preview(
        &self,
        geometry: Option<crate::pipeline::GeometryTransform>,
        has_edits: bool,
        badges: Option<SidecarBadges>,
    ) -> Result<LoadedLibraryThumbnail, String> {
        let (thumbnail, display_metadata) = self.embedded_preview()?;
        let thumbnail = match geometry {
            Some(geometry) => crate::pipeline::transform_thumbnail_geometry(&thumbnail, geometry),
            None => thumbnail,
        };
        let edits = if has_edits {
            LoadedEdits::Stale
        } else {
            LoadedEdits::Unedited
        };
        let mut loaded = loaded_library_thumbnail(thumbnail, edits);
        loaded.badges = badges;
        loaded.display_metadata = display_metadata;
        Ok(loaded)
    }

    fn embedded_preview(&self) -> Result<(RawThumbnail, Option<RawDisplayMetadata>), String> {
        let metadata = &self.asset.metadata;
        match self.platform.load_cached_library_preview(
            &self.photo.raw_uri,
            &self.photo.display_name,
            metadata.bytes,
            metadata.modified_seconds,
            THUMBNAIL_EDGE,
        ) {
            Ok(Some(thumbnail)) => return Ok((thumbnail, self.pending_display_metadata())),
            Ok(None) => {}
            Err(error) => log::warn!(
                "discarding the cached preview of {}: {error}",
                self.asset.display_name
            ),
        }
        let pending = self.folder.is_pending(&self.asset.id);
        let (thumbnail, read) = {
            let _permit = self.extraction.acquire();
            self.platform.extract_library_preview(
                &self.photo.raw_uri,
                &self.photo.display_name,
                metadata.bytes,
                metadata.modified_seconds,
                THUMBNAIL_EDGE,
                pending,
            )?
        };
        let display_metadata = if pending {
            self.folder.complete(&self.asset.id, read)
        } else {
            read
        };
        Ok((thumbnail, display_metadata))
    }

    /// Reads the display metadata the folder cache lacks, on its own; `None`
    /// when the cache has it.
    fn pending_display_metadata(&self) -> Option<RawDisplayMetadata> {
        if !self.folder.is_pending(&self.asset.id) {
            return None;
        }
        let read = {
            let _permit = self.extraction.acquire();
            self.platform
                .load_library_display_metadata(&self.photo.raw_uri, &self.photo.display_name)
        };
        let read = read.map_err(|error| log::warn!("{error}")).ok();
        self.folder.complete(&self.asset.id, read)
    }
}
