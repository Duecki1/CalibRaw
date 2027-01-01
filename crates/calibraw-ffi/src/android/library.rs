//! The Android photo library: folders, documents, import, rename and delete.

use super::*;

pub fn library_location(app: &AndroidApp) -> Result<String, String> {
    with_storage_manager(app, |env, storage_manager| {
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("rawLibraryLocation"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not locate Android RAW library: {error:#}"))
}

/// The photos of the selected folder and, with `include_subfolders`, of every
/// folder below it.
pub fn list_library_documents(
    app: &AndroidApp,
    include_subfolders: bool,
) -> Result<Vec<LibraryDocument>, String> {
    let encoded = with_storage_manager(app, |env, storage_manager| {
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("listRawLibrary"),
            jni::jni_sig!((bool) -> JString),
            &[JValue::Bool(include_subfolders)],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not list Android RAW library: {error:#}"))?;
    encoded
        .lines()
        .filter(|line| !line.is_empty())
        .map(parse_library_record)
        .collect()
}

/// One `listRawLibrary` line: the encoded URI and name, the number of the
/// virtual copy (0 for the photo's own edits), the encoded path, the byte size,
/// the modification time in seconds, the byte size and modification time in
/// milliseconds of the sidecar, the XMP sidecar named after the full name and
/// the one named after the name without its extension, each `-` and `-` when
/// the photo has none, then the encoded subfolder, empty for the listed folder
/// itself.
fn parse_library_record(line: &str) -> Result<LibraryDocument, String> {
    fn number(field: Option<&str>, what: &str) -> Result<u64, String> {
        field
            .ok_or_else(|| format!("Android library record has no {what}"))?
            .parse::<u64>()
            .map_err(|error| format!("invalid Android library {what}: {error}"))
    }
    /// A file beside the photo: its byte size and modification time.
    fn stamp<'a>(
        fields: &mut impl Iterator<Item = &'a str>,
        what: &str,
    ) -> Result<Option<calibraw_core::display_metadata_cache::FileStamp>, String> {
        Ok(match (fields.next(), fields.next()) {
            (Some("-"), Some("-")) => None,
            (bytes, modified_millis) => {
                Some(calibraw_core::display_metadata_cache::FileStamp::new(
                    number(bytes, &format!("{what} byte size"))?,
                    number(modified_millis, &format!("{what} modification time"))?
                        .saturating_mul(1_000_000),
                ))
            }
        })
    }
    let mut fields = line.split('\t');
    let uri = decode_uri_component(fields.next().unwrap_or_default())?;
    let display_name = decode_uri_component(fields.next().unwrap_or_default())?;
    let copy = parse_copy_number(fields.next().unwrap_or_default())?;
    let display_path = decode_uri_component(fields.next().unwrap_or_default())?;
    let bytes = number(fields.next(), "byte size")?;
    let modified_seconds = number(fields.next(), "modification time")?;
    let sidecar = stamp(&mut fields, "sidecar")?;
    let xmp_sidecars = calibraw_core::display_metadata_cache::XmpSidecarStamps {
        with_extension: stamp(&mut fields, "XMP sidecar")?,
        basename: stamp(&mut fields, "basename XMP sidecar")?,
    };
    let subfolder = decode_uri_component(
        fields
            .next()
            .ok_or("Android library record has no subfolder")?,
    )?;
    if fields.next().is_some() || uri.is_empty() || display_name.is_empty() {
        return Err("malformed Android library record".to_owned());
    }
    Ok(LibraryDocument {
        uri,
        display_name,
        copy,
        display_path,
        bytes,
        modified_seconds,
        sidecar,
        xmp_sidecars,
        subfolder,
    })
}

/// The virtual copy Java numbers `number`; `None` for 0, the photo's own edits.
fn parse_copy_number(number: &str) -> Result<Option<VirtualCopy>, String> {
    number
        .parse()
        .map(VirtualCopy::numbered)
        .map_err(|error| format!("invalid Android virtual copy number {number:?}: {error}"))
}

/// The virtual copies the photo's folder holds now, in order.
fn virtual_copies(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
) -> Result<Vec<VirtualCopy>, String> {
    let numbers = with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(raw_uri)?;
        let display_name = env.new_string(display_name)?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("listVirtualCopies"),
            jni::jni_sig!((JString, JString) -> JString),
            &[JValue::Object(&raw_uri), JValue::Object(&display_name)],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not list the photo's virtual copies: {error:#}"))?;
    let copies = numbers
        .lines()
        .map(parse_copy_number)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(copies.into_iter().flatten().collect())
}

/// Every version of the photo: its own edits, then its virtual copies. These
/// are left out when the folder cannot be listed, which leaves their developed
/// thumbnails behind until the cache is trimmed.
fn photo_versions(app: &AndroidApp, raw_uri: &str, display_name: &str) -> Vec<LibraryPhoto> {
    let copies = virtual_copies(app, raw_uri, display_name).unwrap_or_else(|error| {
        log::warn!("{error}");
        Vec::new()
    });
    std::iter::once(None)
        .chain(copies.into_iter().map(Some))
        .map(|copy| LibraryPhoto {
            raw_uri: raw_uri.to_owned(),
            display_name: display_name.to_owned(),
            copy,
        })
        .collect()
}

/// Gives the photo of `source` another virtual copy, which starts with the
/// edits, review and AI results of `source`, as
/// [`calibraw_core::sidecar::create_virtual_copy`] does in a folder.
pub fn create_virtual_copy(
    app: &AndroidApp,
    source: &LibraryPhoto,
) -> Result<LibraryPhoto, String> {
    let copies = virtual_copies(app, &source.raw_uri, &source.display_name)?;
    let copy = VirtualCopy::after(copies)
        .ok_or_else(|| "the photo has too many virtual copies".to_owned())?;
    let destination = LibraryPhoto {
        copy: Some(copy),
        ..source.clone()
    };
    if let Err(error) = copy_edits(app, source, &destination) {
        if let Err(cleanup) = remove_raw_sidecar(app, &destination) {
            log::warn!("could not remove an unfinished virtual copy: {cleanup}");
        }
        return Err(error);
    }
    if let Err(error) = copy_developed_thumbnail(app, source, &destination) {
        log::warn!("could not copy the developed thumbnail of a virtual copy: {error}");
    }
    Ok(destination)
}

pub fn list_library_folders(app: &AndroidApp) -> Result<Vec<LibraryFolder>, String> {
    let encoded = with_storage_manager(app, |env, storage_manager| {
        let object = env
            .call_method(
                storage_manager,
                jni::jni_str!("listRawLibraryFolders"),
                jni::jni_sig!(() -> JString),
                &[],
            )?
            .l()?;
        Ok(env.cast_local::<JString>(object)?.to_string())
    })
    .map_err(|error| format!("could not list Android RAW library folders: {error:#}"))?;
    parse_library_folders(&encoded)
}

/// The folders of the linked folder `key`, or of CalibRaw's library for an
/// empty key, whichever folder is selected.
pub fn list_folder_tree(app: &AndroidApp, key: &str) -> Result<Vec<LibraryFolder>, String> {
    let encoded = with_storage_manager(app, |env, storage_manager| {
        let key = env.new_string(key)?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("listFolderTree"),
            jni::jni_sig!((JString) -> JString),
            &[JValue::Object(&key)],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not list the folder's folders: {error:#}"))?;
    parse_library_folders(&encoded)
}

/// `{encoded path}\t{encoded name}` lines, parents first.
fn parse_library_folders(encoded: &str) -> Result<Vec<LibraryFolder>, String> {
    encoded
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split('\t');
            let path = decode_uri_component(fields.next().unwrap_or_default())?;
            let name = decode_uri_component(fields.next().unwrap_or_default())?;
            if fields.next().is_some() || path.is_empty() || name.is_empty() {
                return Err("malformed Android library folder record".to_owned());
            }
            Ok(LibraryFolder { path, name })
        })
        .collect()
}

pub fn list_linked_folders(app: &AndroidApp) -> Result<Vec<LinkedFolder>, String> {
    let encoded = with_storage_manager(app, |env, storage_manager| {
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("listLinkedFolders"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not list linked folders: {error:#}"))?;
    encoded
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split('\t');
            let key = decode_uri_component(fields.next().unwrap_or_default())?;
            let label = decode_uri_component(fields.next().unwrap_or_default())?;
            if fields.next().is_some() || key.is_empty() || label.is_empty() {
                return Err("malformed linked folder record".to_owned());
            }
            Ok(LinkedFolder { key, label })
        })
        .collect()
}

pub fn unlink_folder(app: &AndroidApp, key: &str) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        let key = env.new_string(key)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("unlinkFolder"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&key)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("{error:#}"))
}

/// Ends the running imports of several photos, which then report what they
/// imported. Only sets a flag that the import threads read.
pub fn cancel_photo_imports(app: &AndroidApp) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        env.call_method(
            storage_manager,
            jni::jni_str!("cancelPhotoImports"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("{error:#}"))
}

/// Lists from the top of a linked folder, or of the app's library for an
/// empty key.
pub fn select_library_root(app: &AndroidApp, key: &str) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        let key = env.new_string(key)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("selectRawLibraryRoot"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&key)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("{error:#}"))
}

pub fn select_library_folder(app: &AndroidApp, relative_path: &str) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        let relative_path = env.new_string(relative_path)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("selectRawLibraryFolder"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&relative_path)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not select Android RAW library folder: {error:#}"))
}

pub fn create_library_folder(
    app: &AndroidApp,
    parent_path: &str,
    name: &str,
) -> Result<String, String> {
    with_storage_manager(app, |env, storage_manager| {
        let parent_path = env.new_string(parent_path)?;
        let name = env.new_string(name)?;
        let object = env
            .call_method(
                storage_manager,
                jni::jni_str!("createRawLibraryFolder"),
                jni::jni_sig!((JString, JString) -> JString),
                &[JValue::Object(&parent_path), JValue::Object(&name)],
            )?
            .l()?;
        Ok(env.cast_local::<JString>(object)?.to_string())
    })
    .map_err(|error| format!("could not create Android RAW library folder: {error:#}"))
}

pub fn materialize_library_document(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
) -> Result<PathBuf, String> {
    let path = materialize_storage_path(
        app,
        jni::jni_str!("materializeRawLibraryDocument"),
        raw_uri,
        display_name,
    )
    .map_err(|error| format!("could not materialize Android RAW: {error:#}"))?;
    non_empty_path(path, "Android returned no RAW staging path")
}

pub(super) fn materialize_library_thumbnail(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
) -> Result<PathBuf, String> {
    let path = materialize_storage_path(
        app,
        jni::jni_str!("materializeRawLibraryThumbnail"),
        raw_uri,
        display_name,
    )
    .map_err(|error| format!("could not materialize Android RAW thumbnail: {error:#}"))?;
    non_empty_path(path, "Android returned no RAW thumbnail staging path")
}

fn materialize_storage_path(
    app: &AndroidApp,
    method: impl AsRef<jni::strings::JNIStr>,
    raw_uri: &str,
    display_name: &str,
) -> jni::errors::Result<String> {
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(raw_uri)?;
        let display_name = env.new_string(display_name)?;
        let object = env
            .call_method(
                storage_manager,
                method,
                jni::jni_sig!((JString, JString) -> JString),
                &[JValue::Object(&raw_uri), JValue::Object(&display_name)],
            )?
            .l()?;
        Ok(env.cast_local::<JString>(object)?.to_string())
    })
}

pub fn open_library_document(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        let uri = env.new_string(uri)?;
        let display_name = env.new_string(display_name)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("openRawLibraryDocument"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&uri), JValue::Object(&display_name)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android RAW library item: {error:#}"))
}

#[derive(Debug)]
pub struct ImportedLibraryDocument {
    pub uri: String,
    pub display_name: String,
}

pub fn import_local_library_document(
    app: &AndroidApp,
    raw_path: &std::path::Path,
    display_name: &str,
) -> Result<ImportedLibraryDocument, String> {
    let raw_path = raw_path
        .to_str()
        .ok_or_else(|| "Local library staging path is not valid UTF-8".to_owned())?;
    let identity = with_storage_manager(app, |env, storage_manager| {
        let raw_path = env.new_string(raw_path)?;
        let display_name = env.new_string(display_name)?;
        let object = env
            .call_method(
                storage_manager,
                jni::jni_str!("importLocalRawLibraryDocument"),
                jni::jni_sig!((JString, JString) -> JString),
                &[JValue::Object(&raw_path), JValue::Object(&display_name)],
            )?
            .l()?;
        Ok(env.cast_local::<JString>(object)?.to_string())
    })
    .map_err(|error| format!("could not import local RAW into Android library: {error:#}"))?;
    let (uri, display_name) = identity.split_once('\n').ok_or_else(|| {
        "could not import local RAW into Android library: Android returned an invalid document identity"
            .to_owned()
    })?;
    if uri.is_empty() || display_name.is_empty() {
        return Err(
            "could not import local RAW into Android library: Android returned an empty document identity"
                .to_owned(),
        );
    }
    Ok(ImportedLibraryDocument {
        uri: uri.to_owned(),
        display_name: display_name.to_owned(),
    })
}

pub fn delete_imported_library_document(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(raw_uri)?;
        let display_name = env.new_string(display_name)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("deleteImportedRawLibraryDocument"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&raw_uri), JValue::Object(&display_name)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not roll back imported Android RAW: {error:#}"))?;
    clear_developed_thumbnail_cache(
        app,
        &LibraryPhoto {
            raw_uri: raw_uri.to_owned(),
            display_name: display_name.to_owned(),
            copy: None,
        },
    );
    Ok(())
}

pub fn rename_library_document(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
    requested_name: &str,
) -> Result<String, String> {
    let destination_uri = with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(raw_uri)?;
        let display_name = env.new_string(display_name)?;
        let requested_name = env.new_string(requested_name)?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("renameRawLibraryDocument"),
            jni::jni_sig!((JString, JString, JString) -> JString),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&requested_name),
            ],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not rename Android RAW library item: {error:#}"))?;
    if destination_uri != raw_uri {
        carry_developed_thumbnails(app, raw_uri, display_name, &destination_uri, requested_name);
    }
    Ok(destination_uri)
}

/// Gives the versions of a renamed photo their developed thumbnails, which are
/// cached by URI, under its new one.
fn carry_developed_thumbnails(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
    renamed_uri: &str,
    renamed_name: &str,
) {
    for renamed in photo_versions(app, renamed_uri, renamed_name) {
        let previous = LibraryPhoto {
            raw_uri: raw_uri.to_owned(),
            display_name: display_name.to_owned(),
            copy: renamed.copy,
        };
        if let Err(error) = copy_developed_thumbnail(app, &previous, &renamed) {
            log::warn!("Renamed RAW but could not preserve its developed thumbnail: {error}");
            clear_developed_thumbnail_cache(app, &renamed);
        }
        clear_developed_thumbnail_cache(app, &previous);
    }
}

pub fn delete_library_document(
    app: &AndroidApp,
    raw_uri: &str,
    display_name: &str,
) -> Result<(), String> {
    // Listed while they are there.
    let versions = photo_versions(app, raw_uri, display_name);
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(raw_uri)?;
        let display_name = env.new_string(display_name)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("deleteRawLibraryDocument"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&raw_uri), JValue::Object(&display_name)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not delete Android RAW library item: {error:#}"))?;
    for version in &versions {
        clear_developed_thumbnail_cache(app, version);
    }
    Ok(())
}

/// Deletes the saved edits of `photo` and what was made for them. A virtual
/// copy is gone with them; the photo and its other edits stay.
pub fn remove_raw_sidecar(app: &AndroidApp, photo: &LibraryPhoto) -> Result<(), String> {
    let copy = photo.copy.map_or(0, VirtualCopy::number);
    let removed = with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("removeRawSidecar"),
            jni::jni_sig!((JString, JString, i32) -> void),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Int(copy.into()),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not remove Android RAW adjustments: {error:#}"));
    note_sidecar_written(photo);
    removed?;
    clear_developed_thumbnail_cache(app, photo);
    Ok(())
}
