/// Flatpak document grants and host services need portal-specific handling.
pub(in crate::platform) fn is_flatpak() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/.flatpak-info").is_file() || std::env::var_os("FLATPAK_ID").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Whether `path` lies in Flatpak's document portal: a single-file grant,
/// such as a file another app passed with `--file-forwarding`. The sandbox
/// sees the portal at `/run/flatpak/doc` (flatpak's `flatpak-run.c` builds a
/// forwarded file's path as `DOCUMENT_PORTAL_SANDBOX_PATH/<doc id>/<name>`)
/// and at `$XDG_RUNTIME_DIR/doc`, the other mount of the same view.
pub(super) fn is_document_portal_path(path: &std::path::Path) -> bool {
    if !is_flatpak() {
        return false;
    }
    path.starts_with("/run/flatpak/doc")
        || std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|runtime| path.starts_with(std::path::Path::new(&runtime).join("doc")))
}

#[cfg(target_os = "linux")]
pub(in crate::platform) fn trash_file(path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::fd::AsFd;

    // The portal requires write access. Keep the file alive through the call so
    // the borrowed descriptor remains valid, without modifying its contents.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .context("Could not open file for the Trash portal")?;
    let connection = zbus::blocking::Connection::session()
        .context("Could not connect to the desktop portal session bus")?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Trash",
    )
    .context("Could not access the Trash portal")?;
    let result: u32 = proxy
        .call("TrashFile", &(zbus::zvariant::Fd::from(file.as_fd()),))
        .context("Trash portal call failed")?;
    anyhow::ensure!(result == 1, "Trash portal failed (result {result})");
    Ok(())
}

/// Asks the desktop to open `path` in an application the person picks from its
/// chooser (`ask`). The file is passed read-only: the editor saves its result
/// elsewhere, so a file in the app's cache is never the only copy of work.
#[cfg(target_os = "linux")]
pub(in crate::platform) fn open_file_with_chooser(path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::fd::AsFd;

    // Keep the file alive through the call so the borrowed descriptor remains valid.
    let file = std::fs::File::open(path).context("Could not open file for the OpenURI portal")?;
    let connection = zbus::blocking::Connection::session()
        .context("Could not connect to the desktop portal session bus")?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
    )
    .context("Could not access the OpenURI portal")?;
    let options = std::collections::HashMap::from([
        ("ask", zbus::zvariant::Value::from(true)),
        ("writable", zbus::zvariant::Value::from(false)),
    ]);
    let _request: zbus::zvariant::OwnedObjectPath = proxy
        .call(
            "OpenFile",
            &("", zbus::zvariant::Fd::from(file.as_fd()), options),
        )
        .context("OpenURI portal call failed")?;
    Ok(())
}

/// Asks the host file manager to show `path` selected. The portal itself falls
/// back to opening the folder when the host cannot select the file.
#[cfg(target_os = "linux")]
pub(in crate::platform) fn open_directory(path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::fd::AsFd;

    // Keep the file alive through the call so the borrowed descriptor remains valid.
    let file = std::fs::File::open(path).context("Could not open file for the OpenURI portal")?;
    let connection = zbus::blocking::Connection::session()
        .context("Could not connect to the desktop portal session bus")?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
    )
    .context("Could not access the OpenURI portal")?;
    let options = std::collections::HashMap::<&str, zbus::zvariant::Value>::new();
    let _request: zbus::zvariant::OwnedObjectPath = proxy
        .call(
            "OpenDirectory",
            &("", zbus::zvariant::Fd::from(file.as_fd()), options),
        )
        .context("OpenURI portal call failed")?;
    Ok(())
}
