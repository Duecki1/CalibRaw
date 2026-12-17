//! `cargo xtask file-types [--update]`: keeps the file types the packages
//! register for "Open with" in step with the extensions CalibRaw opens.
//!
//! The extensions are read from `SUPPORTED_RAW_EXTENSIONS` and
//! `SUPPORTED_RENDERED_EXTENSIONS` in calibraw-core's source (xtask does not
//! link calibraw-core, which builds LibRaw). Each must have an entry in
//! [`FILE_TYPES`], and each entry an extension there, so adding a format
//! forces a packaging decision. From the table it generates:
//!
//! - the `MimeType=` line of each Linux desktop file (and checks that `Exec=`
//!   takes the files as `%F`);
//! - `packaging/windows/file-associations.iss`, the installer's registry
//!   entries.
//!
//! macOS claims the system's type categories in the bundle's `Info.plist`
//! (`build-macos.yml`) and has no generated part. Without `--update` the
//! command fails when a file differs from what it would write.

use crate::process::workspace_root;
use crate::rust_source::RustSource;
use crate::{Result, XtaskError};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const RAW_SOURCE: &str = "crates/calibraw-core/src/pipeline/raw_loader.rs";
const RAW_LIST: &str = "SUPPORTED_RAW_EXTENSIONS";
const RENDERED_SOURCE: &str = "crates/calibraw-core/src/pipeline/source_format.rs";
const RENDERED_LIST: &str = "SUPPORTED_RENDERED_EXTENSIONS";

const DESKTOP_FILES: &[&str] = &[
    "packaging/linux/de.duecki.calibraw.desktop",
    "packaging/linux/io.github.Duecki1.CalibRaw.desktop",
];
/// `%F`: a list of local files (Desktop Entry Specification, "The Exec key").
const DESKTOP_EXEC: &str = "Exec=calibraw %F";
const WINDOWS_ASSOCIATIONS: &str = "packaging/windows/file-associations.iss";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    CameraRaw,
    Image,
}

impl Kind {
    /// The Windows ProgID and the type's name in Explorer.
    fn prog_id(self) -> (&'static str, &'static str) {
        match self {
            Self::CameraRaw => ("CalibRaw.RawPhoto", "Camera RAW photo"),
            Self::Image => ("CalibRaw.Image", "Image"),
        }
    }
}

/// Every extension CalibRaw opens, with the shared-mime-info type it claims
/// on Linux. The types are those `freedesktop.org.xml` and KDE's `kde6.xml`
/// (shared-mime-info packages) give the extension's glob. `None`: the
/// extension has no glob, so the desktop types the file by content (a
/// TIFF-structured RAW is `image/tiff`), or its glob belongs to an unrelated
/// format (`cap` is a packet capture, `sti` an Impress template), which
/// CalibRaw must not claim. Windows registers every extension: there it only
/// adds CalibRaw to "Open with".
const FILE_TYPES: &[(&str, Kind, Option<&str>)] = &[
    ("3fr", Kind::CameraRaw, None),
    ("ari", Kind::CameraRaw, None),
    ("arw", Kind::CameraRaw, Some("image/x-sony-arw")),
    ("bay", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("bmq", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("cap", Kind::CameraRaw, None),
    ("cine", Kind::CameraRaw, None),
    ("cr2", Kind::CameraRaw, Some("image/x-canon-cr2")),
    ("cr3", Kind::CameraRaw, Some("image/x-canon-cr3")),
    ("crw", Kind::CameraRaw, Some("image/x-canon-crw")),
    ("cs1", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("dc2", Kind::CameraRaw, None),
    ("dcr", Kind::CameraRaw, Some("image/x-kodak-dcr")),
    ("dcs", Kind::CameraRaw, None),
    ("dng", Kind::CameraRaw, Some("image/x-adobe-dng")),
    ("drf", Kind::CameraRaw, None),
    ("eip", Kind::CameraRaw, None),
    ("erf", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("fff", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("gpr", Kind::CameraRaw, None),
    ("iiq", Kind::CameraRaw, None),
    ("k25", Kind::CameraRaw, Some("image/x-kodak-k25")),
    ("kc2", Kind::CameraRaw, None),
    ("kdc", Kind::CameraRaw, Some("image/x-kodak-kdc")),
    ("mdc", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("mef", Kind::CameraRaw, None),
    ("mos", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("mrw", Kind::CameraRaw, Some("image/x-minolta-mrw")),
    ("nef", Kind::CameraRaw, Some("image/x-nikon-nef")),
    ("nefx", Kind::CameraRaw, None),
    ("nrw", Kind::CameraRaw, Some("image/x-nikon-nrw")),
    ("obm", Kind::CameraRaw, None),
    ("orf", Kind::CameraRaw, Some("image/x-olympus-orf")),
    ("pef", Kind::CameraRaw, Some("image/x-pentax-pef")),
    ("ptx", Kind::CameraRaw, None),
    ("pxn", Kind::CameraRaw, None),
    ("qtk", Kind::CameraRaw, None),
    ("raf", Kind::CameraRaw, Some("image/x-fuji-raf")),
    ("raw", Kind::CameraRaw, Some("image/x-panasonic-rw")),
    ("rdc", Kind::CameraRaw, Some("image/x-kde-raw")),
    ("rw2", Kind::CameraRaw, Some("image/x-panasonic-rw2")),
    ("rwl", Kind::CameraRaw, None),
    ("rwz", Kind::CameraRaw, None),
    ("sr2", Kind::CameraRaw, Some("image/x-sony-sr2")),
    ("srf", Kind::CameraRaw, Some("image/x-sony-srf")),
    ("srw", Kind::CameraRaw, None),
    ("sti", Kind::CameraRaw, None),
    ("tif", Kind::Image, Some("image/tiff")),
    ("tiff", Kind::Image, Some("image/tiff")),
    ("jpg", Kind::Image, Some("image/jpeg")),
    ("jpeg", Kind::Image, Some("image/jpeg")),
    ("jpe", Kind::Image, Some("image/jpeg")),
    ("png", Kind::Image, Some("image/png")),
];

/// The type every camera RAW type above is a `sub-class-of` in
/// shared-mime-info, claimed as well so a RAW type added there later is
/// offered too (darktable's desktop file does the same).
const LINUX_PARENT_TYPES: &[&str] = &["image/x-dcraw"];

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let update = match args.as_slice() {
        [] => false,
        [flag] if flag == "--update" => true,
        _ => {
            return Err(XtaskError::usage(
                "usage: cargo xtask file-types [--update]",
            ))
        }
    };
    let root = workspace_root();
    check_table(&root)?;

    let mime_line = mime_type_line();
    let mut stale = Vec::new();
    for file in DESKTOP_FILES {
        let path = root.join(file);
        let text = fs::read_to_string(&path)?;
        if !text.lines().any(|line| line == DESKTOP_EXEC) {
            return Err(XtaskError::new(format!(
                "{file}: the desktop file must run `{DESKTOP_EXEC}`"
            )));
        }
        let expected = with_mime_type_line(&text, &mime_line);
        if expected != text {
            stale.push((path, *file, expected));
        }
    }
    let windows = windows_associations();
    let windows_path = root.join(WINDOWS_ASSOCIATIONS);
    if fs::read_to_string(&windows_path).ok().as_deref() != Some(windows.as_str()) {
        stale.push((windows_path, WINDOWS_ASSOCIATIONS, windows));
    }

    if stale.is_empty() {
        println!("file-types: packaging matches the supported extensions");
        return Ok(());
    }
    for (path, file, expected) in stale {
        if update {
            fs::write(&path, expected)?;
            println!("updated {file}");
        } else {
            println!("FAIL  {file} differs from the supported extensions");
        }
    }
    if update {
        Ok(())
    } else {
        Err(XtaskError::new(
            "packaging file types are out of date; run `cargo xtask file-types --update`",
        ))
    }
}

/// Fails unless [`FILE_TYPES`] lists exactly the extensions the code opens.
fn check_table(root: &Path) -> Result<()> {
    let mut code = string_list(root, RAW_SOURCE, RAW_LIST)?;
    code.extend(string_list(root, RENDERED_SOURCE, RENDERED_LIST)?);
    let code = code.into_iter().collect::<BTreeSet<_>>();
    let table = FILE_TYPES
        .iter()
        .map(|(extension, _, _)| (*extension).to_owned())
        .collect::<BTreeSet<_>>();
    let missing = code.difference(&table).cloned().collect::<Vec<_>>();
    let extra = table.difference(&code).cloned().collect::<Vec<_>>();
    if missing.is_empty() && extra.is_empty() {
        return Ok(());
    }
    let mut message = String::new();
    if !missing.is_empty() {
        let _ = write!(
            message,
            "CalibRaw opens {} but xtask/src/file_types.rs FILE_TYPES has no entry for it; \
             add one with the file type it registers as. ",
            missing.join(", ")
        );
    }
    if !extra.is_empty() {
        let _ = write!(
            message,
            "FILE_TYPES lists {}, which CalibRaw does not open; remove it.",
            extra.join(", ")
        );
    }
    Err(XtaskError::new(message.trim_end().to_owned()))
}

/// The string literals of `const NAME: ... = &[...]` in `file`.
fn string_list(root: &Path, file: &str, name: &str) -> Result<Vec<String>> {
    let source = RustSource::new(fs::read_to_string(root.join(file))?);
    let structural = source.structural();
    let not_found = || XtaskError::new(format!("{file}: cannot find the list `const {name}`"));
    let declaration = structural
        .find(&format!("const {name}:"))
        .ok_or_else(not_found)?;
    let equals = declaration + structural[declaration..].find('=').ok_or_else(not_found)?;
    let open = equals + structural[equals..].find('[').ok_or_else(not_found)?;
    let close = source.matching_close(open).ok_or_else(not_found)?;
    // Literal delimiters stay in the structural view; their contents do not.
    let quotes = structural[open..close]
        .match_indices('"')
        .map(|(offset, _)| open + offset)
        .collect::<Vec<_>>();
    Ok(quotes
        .chunks_exact(2)
        .map(|pair| source.text()[pair[0] + 1..pair[1]].to_owned())
        .collect())
}

/// `MimeType=` with every type claimed, sorted, each ended by `;`.
fn mime_type_line() -> String {
    let types = FILE_TYPES
        .iter()
        .filter_map(|(_, _, mime)| *mime)
        .chain(LINUX_PARENT_TYPES.iter().copied())
        .collect::<BTreeSet<_>>();
    let mut line = String::from("MimeType=");
    for mime in types {
        line.push_str(mime);
        line.push(';');
    }
    line
}

/// `text` with its `MimeType=` line replaced by `line`, or `line` added at
/// the end of the desktop file.
fn with_mime_type_line(text: &str, line: &str) -> String {
    let mut lines = text
        .lines()
        .filter(|existing| !existing.starts_with("MimeType="))
        .collect::<Vec<_>>();
    lines.push(line);
    let mut result = lines.join("\n");
    result.push('\n');
    result
}

/// The installer's registry entries, after the Inno Setup FAQ "Creating File
/// Associations" (<https://jrsoftware.org/isfaq.php>): a ProgID per kind,
/// `OpenWithProgids` and `SupportedTypes` per extension, all under `HKA`
/// (the current user's or the machine's classes, as the install mode
/// decides). The `Capabilities` key and its `RegisteredApplications` entry
/// list CalibRaw in Settings > Default apps (Microsoft, "Default Programs",
/// <https://learn.microsoft.com/en-us/windows/win32/shell/default-programs>).
/// None of it makes CalibRaw the default for a type.
fn windows_associations() -> String {
    let mut iss = String::from(
        "; Generated by `cargo xtask file-types`; do not edit.\n\
         ; Included by calibraw.iss.\n\n[Registry]\n",
    );
    for kind in [Kind::CameraRaw, Kind::Image] {
        let (prog_id, name) = kind.prog_id();
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\Classes\{prog_id}"; ValueType: string; ValueName: ""; ValueData: "{name}"; Flags: uninsdeletekey"#
        );
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\Classes\{prog_id}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{{app}}\calibraw.exe,0""#
        );
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\Classes\{prog_id}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{{app}}\calibraw.exe"" ""%1""""#
        );
    }
    iss.push_str(
        r#"Root: HKA; Subkey: "Software\Classes\Applications\calibraw.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "CalibRaw"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\CalibRaw"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\CalibRaw\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "CalibRaw"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\CalibRaw\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "RAW photo editor"
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "CalibRaw"; ValueData: "Software\CalibRaw\Capabilities"; Flags: uninsdeletevalue
"#,
    );
    for (extension, kind, _) in FILE_TYPES {
        let (prog_id, _) = kind.prog_id();
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\Classes\.{extension}\OpenWithProgids"; ValueType: string; ValueName: "{prog_id}"; ValueData: ""; Flags: uninsdeletevalue"#
        );
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\Classes\Applications\calibraw.exe\SupportedTypes"; ValueType: string; ValueName: ".{extension}"; ValueData: """#
        );
        let _ = writeln!(
            iss,
            r#"Root: HKA; Subkey: "Software\CalibRaw\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{extension}"; ValueData: "{prog_id}""#
        );
    }
    iss
}
