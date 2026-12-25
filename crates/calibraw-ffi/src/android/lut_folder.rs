//! The LUT folder, which `LutFolderStore` reads through its document provider.
//! Everything but the picker reaches storage, so it is for workers only.

use super::{
    decode_uri_component, java_string, lut_folder_picks, take_queued, with_activity, FolderPick,
};
use android_activity::AndroidApp;
use jni::{objects::JObject, JValue};
use std::fs::File;
use std::os::fd::FromRawFd;

/// What a folder of the LUT folder directly holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutFolderListing {
    pub items: Vec<LutFolderItem>,
    /// False when the provider was still loading the folder or reported an
    /// error for part of it.
    pub complete: bool,
}

/// A subfolder or a `.cube` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutFolderItem {
    pub document_id: String,
    pub name: String,
    pub is_folder: bool,
    pub bytes: u64,
    /// Milliseconds since 1970, or 0 when the provider does not know.
    pub modified: u64,
}

pub fn open_lut_folder_picker(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openLutFolderPicker"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's folder picker: {error:#}"))
}

/// The answer to the LUT folder picker. Read access to the folder is kept
/// until [`release_lut_folder`].
pub fn take_lut_folder_pick() -> Option<FolderPick> {
    take_queued(lut_folder_picks())
}

/// Lists the folder `document_id` of the picked tree, or the tree's top
/// folder when it is `None`.
pub fn list_lut_folder(
    app: &AndroidApp,
    tree_uri: &str,
    document_id: Option<&str>,
) -> Result<LutFolderListing, String> {
    let listing = with_lut_folder(app, |env, store| {
        let tree_uri = env.new_string(tree_uri)?;
        let document_id = env.new_string(document_id.unwrap_or_default())?;
        let value = env.call_method(
            store,
            jni::jni_str!("list"),
            jni::jni_sig!((JString, JString) -> JString),
            &[JValue::Object(&tree_uri), JValue::Object(&document_id)],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not list the LUT folder: {error:#}"))?;
    let mut lines = listing.lines();
    let complete = match lines.next() {
        Some("complete") => true,
        Some("partial") => false,
        _ => return Err("malformed Android LUT folder listing".to_owned()),
    };
    Ok(LutFolderListing {
        items: lines.map(parse_item).collect::<Result<_, _>>()?,
        complete,
    })
}

/// One `LutFolderStore.list` line: "folder" or "file", the encoded document
/// id and name, the byte size and the modification time in milliseconds.
fn parse_item(line: &str) -> Result<LutFolderItem, String> {
    let malformed = || "malformed Android LUT folder record".to_owned();
    let mut fields = line.split('\t');
    let mut field = || fields.next().ok_or_else(malformed);
    let is_folder = match field()? {
        "folder" => true,
        "file" => false,
        _ => return Err(malformed()),
    };
    Ok(LutFolderItem {
        is_folder,
        document_id: decode_uri_component(field()?)?,
        name: decode_uri_component(field()?)?,
        bytes: field()?.parse().map_err(|_| malformed())?,
        modified: field()?.parse().map_err(|_| malformed())?,
    })
}

/// Opens the file `document_id` of the picked tree for reading; `None` when
/// the folder no longer has it.
pub fn open_lut_document(
    app: &AndroidApp,
    tree_uri: &str,
    document_id: &str,
) -> Result<Option<File>, String> {
    let fd = with_lut_folder(app, |env, store| {
        let tree_uri = env.new_string(tree_uri)?;
        let document_id = env.new_string(document_id)?;
        env.call_method(
            store,
            jni::jni_str!("open"),
            jni::jni_sig!((JString, JString) -> int),
            &[JValue::Object(&tree_uri), JValue::Object(&document_id)],
        )?
        .i()
    })
    .map_err(|error| format!("could not open the LUT: {error:#}"))?;
    // SAFETY: a descriptor that is not negative was detached from its Java
    // owner for this call, so this `File` is its only owner and closes it.
    Ok((fd >= 0).then(|| unsafe { File::from_raw_fd(fd) }))
}

/// Gives up the access to a tree that is no longer the LUT folder, unless it
/// is also linked for its photos.
pub fn release_lut_folder(app: &AndroidApp, tree_uri: &str) -> Result<(), String> {
    with_lut_folder(app, |env, store| {
        let tree_uri = env.new_string(tree_uri)?;
        env.call_method(
            store,
            jni::jni_str!("release"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&tree_uri)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not release the LUT folder: {error:#}"))
}

fn with_lut_folder<T>(
    app: &AndroidApp,
    operation: impl FnOnce(&mut jni::Env<'_>, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    with_activity(app, |env, activity| {
        let store = env
            .get_field(
                activity,
                jni::jni_str!("lutFolder"),
                jni::jni_sig!(de.duecki.calibraw.LutFolderStore),
            )?
            .l()?;
        operation(env, &store)
    })
}
