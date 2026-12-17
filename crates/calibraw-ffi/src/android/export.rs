//! Direct exports to picked destinations and MediaStore publishing.

use super::*;

#[derive(Debug)]
pub(super) struct DirectExportTarget {
    pub(super) descriptor: TransferredFileDescriptor,
    pub(super) uri: String,
    /// Where the export goes under its requested name. MediaStore numbers a
    /// taken name, so publishing reports the final location when it can.
    location: String,
}

#[derive(Debug)]
pub(super) struct TransferredFileDescriptor {
    _file: File,
    raw_fd: i32,
}

impl TransferredFileDescriptor {
    pub(super) fn from_java(raw_fd: i32, invalid_descriptor_message: &str) -> Result<Self, String> {
        if raw_fd < 0 {
            return Err(invalid_descriptor_message.to_owned());
        }
        // SAFETY: Java detached this descriptor and transferred its sole
        // ownership to Rust; this File closes it exactly once.
        let file = unsafe { File::from_raw_fd(raw_fd) };
        Ok(Self {
            _file: file,
            raw_fd,
        })
    }

    pub(super) fn proc_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.raw_fd))
    }
}

#[derive(Debug)]
struct PendingExportDescriptor {
    pub(super) descriptor: TransferredFileDescriptor,
    pub(super) uri: String,
    location: String,
}

impl PendingExportDescriptor {
    pub(super) fn parse(encoded: &str) -> Result<Self, String> {
        let mut fields = encoded.splitn(3, '\t');
        let raw_fd = fields
            .next()
            .ok_or_else(|| "Android export descriptor is missing its fd".to_owned())?
            .parse::<i32>()
            .map_err(|error| format!("invalid Android export fd: {error}"))?;
        let descriptor = TransferredFileDescriptor::from_java(
            raw_fd,
            "Android export descriptor returned a negative fd",
        )?;
        let uri = fields
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Android export descriptor is missing its URI".to_owned())?
            .to_owned();
        let location = fields
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Android export descriptor is missing its location".to_owned())?
            .to_owned();
        Ok(Self {
            descriptor,
            uri,
            location,
        })
    }
}

pub fn prepare_direct_export(
    app: &AndroidApp,
    display_name: &str,
    mime_type: &str,
) -> Result<Option<(PathBuf, File)>, String> {
    let encoded = with_export_publisher(app, |env, export_publisher| {
        let display_name = env.new_string(display_name)?;
        let mime_type = env.new_string(mime_type)?;
        let value = env.call_method(
            export_publisher,
            jni::jni_str!("createPendingExport"),
            jni::jni_sig!((JString, JString) -> JString),
            &[JValue::Object(&display_name), JValue::Object(&mime_type)],
        )?;
        java_string(env, value)
    })
    .map_err(|error| {
        format!("could not create Android MediaStore export destination: {error:#}")
    })?;
    if encoded.is_empty() {
        return Ok(None);
    }
    let PendingExportDescriptor {
        descriptor,
        uri,
        location,
    } = PendingExportDescriptor::parse(&encoded)?;
    let file = match descriptor._file.try_clone() {
        Ok(file) => file,
        Err(error) => {
            drop(descriptor);
            let _ = finish_pending_export(app, &uri, false);
            return Err(format!(
                "could not duplicate Android export descriptor: {error}"
            ));
        }
    };
    let path = descriptor.proc_path();
    let target = DirectExportTarget {
        descriptor,
        uri,
        location,
    };
    direct_exports()
        .lock()
        .map_err(|_| "Android direct-export state is poisoned".to_owned())?
        .insert(path.clone(), target);
    Ok(Some((path, file)))
}

/// Publishes a finished direct export and returns where it is, under the name
/// MediaStore gave it.
pub fn finalize_direct_export(app: &AndroidApp, path: &Path) -> Result<PublishedExport, String> {
    let target = direct_exports()
        .lock()
        .map_err(|_| "Android direct-export state is poisoned".to_owned())?
        .remove(path)
        .ok_or_else(|| "Android direct-export destination is no longer available".to_owned())?;
    let DirectExportTarget {
        descriptor,
        uri,
        location,
        ..
    } = target;
    drop(descriptor);
    match finish_pending_export(app, &uri, true) {
        Ok(published) if !published.is_empty() => Ok(PublishedExport {
            location: published,
            uri,
        }),
        Ok(_) => Ok(PublishedExport { location, uri }),
        Err(error) => {
            let _ = finish_pending_export(app, &uri, false);
            Err(error)
        }
    }
}

pub fn cancel_direct_export(app: &AndroidApp, path: &Path) {
    let target = direct_exports()
        .lock()
        .ok()
        .and_then(|mut targets| targets.remove(path));
    if let Some(target) = target {
        let DirectExportTarget {
            descriptor, uri, ..
        } = target;
        drop(descriptor);
        if let Err(error) = finish_pending_export(app, &uri, false) {
            log::warn!("could not delete failed Android direct export: {error}");
        }
    }
}

pub fn cancel_all_direct_exports(app: &AndroidApp) {
    let targets = direct_exports()
        .lock()
        .map(|mut targets| {
            targets
                .drain()
                .map(|(_, target)| target)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for target in targets {
        let DirectExportTarget {
            descriptor, uri, ..
        } = target;
        drop(descriptor);
        if let Err(error) = finish_pending_export(app, &uri, false) {
            log::warn!("could not delete failed Android direct export: {error}");
        }
    }
}

/// Publishes (`success`) or deletes a pending MediaStore export. A published
/// export returns its final location, or an empty string when MediaStore
/// cannot report it.
fn finish_pending_export(app: &AndroidApp, uri: &str, success: bool) -> Result<String, String> {
    with_export_publisher(app, |env, export_publisher| {
        let uri = env.new_string(uri)?;
        let value = env.call_method(
            export_publisher,
            jni::jni_str!("finishPendingExport"),
            jni::jni_sig!((JString, i32) -> JString),
            &[
                JValue::Object(&uri),
                JValue::Int(if success { 1 } else { 0 }),
            ],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not finalize Android MediaStore export: {error:#}"))
}

/// Opens the Android share sheet for a published export. The sheet opens
/// asynchronously on the Android UI thread.
pub fn share_export(app: &AndroidApp, uri: &str, mime_type: &str) -> Result<(), String> {
    with_export_publisher(app, |env, export_publisher| {
        let uri = env.new_string(uri)?;
        let mime_type = env.new_string(mime_type)?;
        env.call_method(
            export_publisher,
            jni::jni_str!("shareExport"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&uri), JValue::Object(&mime_type)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open the Android share sheet: {error:#}"))
}

/// Opens the Android share sheet for several published exports, in this order. The sheet opens
/// asynchronously on the Android UI thread.
pub fn share_exports(app: &AndroidApp, uris: &[String], mime_type: &str) -> Result<(), String> {
    with_export_publisher(app, |env, export_publisher| {
        let uris = env.new_string(uris.join("\n"))?;
        let mime_type = env.new_string(mime_type)?;
        env.call_method(
            export_publisher,
            jni::jni_str!("shareExports"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&uris), JValue::Object(&mime_type)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open the Android share sheet: {error:#}"))
}

pub fn publish_image(
    app: &AndroidApp,
    path: &std::path::Path,
    display_name: &str,
    mime_type: &str,
) -> Result<(), String> {
    let path = export_cache_path(path)?;
    with_export_publisher(app, |env, export_publisher| {
        let path = env.new_string(path)?;
        let display_name = env.new_string(display_name)?;
        let mime_type = env.new_string(mime_type)?;
        env.call_method(
            export_publisher,
            jni::jni_str!("publishImage"),
            jni::jni_sig!((JString, JString, JString) -> void),
            &[
                JValue::Object(&path),
                JValue::Object(&display_name),
                JValue::Object(&mime_type),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not publish Android image: {error:#}"))
}

/// Copies a finished export beside the photo at `photo_uri`, in its linked
/// folder; the result arrives through [`take_export_publish_result`].
pub fn publish_image_beside_photo(
    app: &AndroidApp,
    path: &Path,
    display_name: &str,
    mime_type: &str,
    photo_uri: &str,
    photo_name: &str,
) -> Result<(), String> {
    let path = export_cache_path(path)?;
    with_export_publisher(app, |env, export_publisher| {
        let path = env.new_string(path)?;
        let display_name = env.new_string(display_name)?;
        let mime_type = env.new_string(mime_type)?;
        let photo_uri = env.new_string(photo_uri)?;
        let photo_name = env.new_string(photo_name)?;
        env.call_method(
            export_publisher,
            jni::jni_str!("publishImageBesidePhoto"),
            jni::jni_sig!((JString, JString, JString, JString, JString) -> void),
            &[
                JValue::Object(&path),
                JValue::Object(&display_name),
                JValue::Object(&mime_type),
                JValue::Object(&photo_uri),
                JValue::Object(&photo_name),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not save the export beside its photo: {error:#}"))
}

/// Copies a finished export into the picked folder `tree_uri`; the result
/// arrives through [`take_export_publish_result`].
pub fn publish_image_to_folder(
    app: &AndroidApp,
    path: &Path,
    display_name: &str,
    mime_type: &str,
    tree_uri: &str,
    label: &str,
) -> Result<(), String> {
    let path = export_cache_path(path)?;
    with_export_publisher(app, |env, export_publisher| {
        let path = env.new_string(path)?;
        let display_name = env.new_string(display_name)?;
        let mime_type = env.new_string(mime_type)?;
        let tree_uri = env.new_string(tree_uri)?;
        let label = env.new_string(label)?;
        env.call_method(
            export_publisher,
            jni::jni_str!("publishImageToFolder"),
            jni::jni_sig!((JString, JString, JString, JString, JString) -> void),
            &[
                JValue::Object(&path),
                JValue::Object(&display_name),
                JValue::Object(&mime_type),
                JValue::Object(&tree_uri),
                JValue::Object(&label),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not save the export in the picked folder: {error:#}"))
}

/// Whether exports of the media-library photo at `uri` can be saved beside
/// it, as a `StorageManager.photoFolderAccess` code: 0 in its linked folder,
/// 1 not as it is in CalibRaw's own library, 2 not as its folder is no longer
/// linked.
pub fn photo_folder_access(app: &AndroidApp, uri: &str, display_name: &str) -> Result<i32, String> {
    with_storage_manager(app, |env, storage_manager| {
        let uri = env.new_string(uri)?;
        let display_name = env.new_string(display_name)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("photoFolderAccess"),
            jni::jni_sig!((JString, JString) -> i32),
            &[JValue::Object(&uri), JValue::Object(&display_name)],
        )?
        .i()
    })
    .map_err(|error| format!("could not check the photo's folder: {error:#}"))
}

fn export_cache_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "Android export cache path is not valid UTF-8".to_owned())
}
