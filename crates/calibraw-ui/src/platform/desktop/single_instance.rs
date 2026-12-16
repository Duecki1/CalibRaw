//! Hands files to the CalibRaw window that is already running.
//!
//! The first CalibRaw of a session serves a name (a D-Bus name on Linux, a
//! named pipe on Windows). A later launch that carries files ("Open with", a
//! double-click) sends them there and ends before it opens a window. A launch
//! without files, one with `--new-window`, and one that cannot reach the
//! running instance open a window of their own, as before. macOS needs none of
//! this: LaunchServices sends documents to the running app itself.

use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::time::Duration;

/// How long a launch tries to hand its files over before it opens them itself.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const HAND_OFF_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a process restarted after GPU loss waits for the one it replaces
/// to give up the name, and how often it tries.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const RESTART_SERVE_WAIT: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "linux", target_os = "windows"))]
const RESTART_SERVE_INTERVAL: Duration = Duration::from_millis(100);

pub(super) enum Claim {
    /// This process opens the window. It serves the name while the guard
    /// lives; `None` when it does not (another instance does, or it failed).
    Primary(Option<Server>),
    /// The running instance took the files; this process ends.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        allow(dead_code, reason = "macOS never hands off")
    )]
    HandedOff,
}

/// Decides whether this launch opens a window. `app_id` names the D-Bus
/// service on Linux.
pub(super) fn claim(app_id: &str, paths: &[PathBuf], new_window: bool) -> Claim {
    if new_window {
        return Claim::Primary(None);
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        // The process GPU loss replaced may still hold the name; it is
        // about to end, so wait for it instead of handing over.
        if std::env::var_os(super::RESTARTED_AFTER_GPU_LOSS).is_some() {
            let deadline = std::time::Instant::now() + RESTART_SERVE_WAIT;
            loop {
                match serve(app_id) {
                    Ok(server) => return Claim::Primary(Some(server)),
                    Err(Serve::Taken) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(RESTART_SERVE_INTERVAL);
                    }
                    Err(Serve::Taken) => return Claim::Primary(None),
                    Err(Serve::Failed(error)) => {
                        log::warn!("Not serving other launches: {error}");
                        return Claim::Primary(None);
                    }
                }
            }
        }
        match serve(app_id) {
            Ok(server) => Claim::Primary(Some(server)),
            Err(Serve::Taken) if paths.is_empty() => Claim::Primary(None),
            Err(Serve::Taken) => match hand_off(app_id, paths) {
                Ok(()) => Claim::HandedOff,
                Err(error) => {
                    log::warn!("Could not hand the files to the running CalibRaw: {error}");
                    Claim::Primary(None)
                }
            },
            Err(Serve::Failed(error)) => {
                log::warn!("Not serving other launches: {error}");
                Claim::Primary(None)
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (app_id, paths);
        Claim::Primary(None)
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
enum Serve {
    /// Another process serves the name.
    Taken,
    Failed(String),
}

/// The paths as this process resolves them, for a process with another
/// working directory.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn absolute_paths(paths: &[PathBuf]) -> std::io::Result<Vec<PathBuf>> {
    paths.iter().map(std::path::absolute).collect()
}

// --- Linux: org.freedesktop.Application on the session bus ---

#[cfg(target_os = "linux")]
pub(super) struct Server {
    _connection: zbus::blocking::Connection,
}

/// The D-Bus interface the Desktop Entry Specification defines for
/// applications ("D-Bus Activation"):
/// <https://specifications.freedesktop.org/desktop-entry-spec/latest/dbus.html>.
#[cfg(target_os = "linux")]
struct ApplicationService;

#[cfg(target_os = "linux")]
type PlatformData = std::collections::HashMap<String, zbus::zvariant::OwnedValue>;

/// The interface name, and the `platform_data` key the specification
/// defines for the launch's Wayland activation token.
#[cfg(target_os = "linux")]
const APPLICATION_INTERFACE: &str = "org.freedesktop.Application";
#[cfg(target_os = "linux")]
const ACTIVATION_TOKEN_KEY: &str = "activation-token";

// Runs on zbus's executor thread, so a busy UI does not hold the sender up.
#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.freedesktop.Application")]
impl ApplicationService {
    fn activate(&self, platform_data: PlatformData) -> zbus::fdo::Result<()> {
        deliver(&[], &platform_data)
    }

    fn open(&self, uris: Vec<String>, platform_data: PlatformData) -> zbus::fdo::Result<()> {
        let paths = uris
            .iter()
            .filter_map(|uri| {
                let path = super::files::path_from_file_uri(uri);
                if path.is_none() {
                    log::info!("Ignoring {uri:?}, which is not a local file");
                }
                path
            })
            .collect::<Vec<_>>();
        deliver(&paths, &platform_data)
    }

    /// CalibRaw exports no actions.
    fn activate_action(
        &self,
        action_name: String,
        _parameter: Vec<zbus::zvariant::OwnedValue>,
        _platform_data: PlatformData,
    ) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported(format!(
            "CalibRaw has no action {action_name:?}"
        )))
    }
}

/// Queues the paths and raises the window with the sender's activation token.
#[cfg(target_os = "linux")]
fn deliver(paths: &[PathBuf], platform_data: &PlatformData) -> zbus::fdo::Result<()> {
    if !super::open_requests::push_paths(paths) {
        return Err(zbus::fdo::Error::Failed("CalibRaw is closing".to_owned()));
    }
    if let Some(token) = platform_data
        .get(ACTIVATION_TOKEN_KEY)
        .and_then(|value| value.downcast_ref::<String>().ok())
    {
        super::wayland_activation::activate(&token);
    }
    Ok(())
}

/// The object path the specification derives from the bus name: `/`, then
/// the name with `.` replaced by `/` and `-` by `_`.
#[cfg(target_os = "linux")]
fn object_path(app_id: &str) -> String {
    format!("/{}", app_id.replace('.', "/").replace('-', "_"))
}

#[cfg(target_os = "linux")]
fn serve(app_id: &str) -> Result<Server, Serve> {
    // The interface is served before the name is requested, so no call can
    // arrive before it exists. `DoNotQueue`: a name another process owns
    // fails at once (`NameTaken`) instead of waiting in the bus's queue for
    // that process to end, which zbus's builder would do.
    let served = zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.serve_at(object_path(app_id), ApplicationService))
        .and_then(zbus::blocking::connection::Builder::build)
        .and_then(|connection| {
            connection
                .request_name_with_flags(app_id, zbus::fdo::RequestNameFlags::DoNotQueue.into())
                .map(|_| connection)
        });
    match served {
        Ok(connection) => Ok(Server {
            _connection: connection,
        }),
        Err(zbus::Error::NameTaken) => Err(Serve::Taken),
        Err(error) => Err(Serve::Failed(error.to_string())),
    }
}

#[cfg(target_os = "linux")]
fn hand_off(app_id: &str, paths: &[PathBuf]) -> anyhow::Result<()> {
    let uris = absolute_paths(paths)?
        .iter()
        .map(|path| super::files::file_uri(path))
        .collect::<Vec<_>>();
    // The launcher's Wayland activation token passes to the running window,
    // which the compositor raises only with it.
    let mut platform_data = std::collections::HashMap::new();
    if let Ok(token) = std::env::var("XDG_ACTIVATION_TOKEN") {
        platform_data.insert(ACTIVATION_TOKEN_KEY, zbus::zvariant::Value::from(token));
    }
    zbus::blocking::connection::Builder::session()?
        .method_timeout(HAND_OFF_TIMEOUT)
        .build()?
        .call_method(
            Some(app_id),
            object_path(app_id),
            Some(APPLICATION_INTERFACE),
            "Open",
            &(uris, platform_data),
        )?;
    if let Ok(startup_id) = std::env::var("DESKTOP_STARTUP_ID") {
        if let Err(error) = end_x11_startup(&startup_id) {
            log::info!("Could not end the launch's X11 startup notification: {error}");
        }
    }
    Ok(())
}

/// Ends the X11 startup notification the launcher began for this launch,
/// which no window of this process will end, so the launch feedback (a busy
/// cursor, a taskbar entry) stops now instead of at the launcher's timeout.
/// The running window comes forward through winit's `focus_window`.
///
/// Startup Notification Protocol,
/// <https://specifications.freedesktop.org/startup-notification/latest/>:
/// the launchee sends `remove: ID=<id>` ("Startup notification"); a message
/// goes to the root window as client messages of format 8 with
/// PropertyChangeMask, the first of type `_NET_STARTUP_INFO_BEGIN` and the rest
/// `_NET_STARTUP_INFO`, each carrying the next 20 bytes, the last ending in the
/// message's one nul byte, and each naming a window the sender created for it
/// ("X Messages"); a value is quoted with `"` and `\` escapes a byte
/// ("Key-value strings").
///
/// Under Wayland the running window is a Wayland window (winit prefers
/// Wayland when `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is set,
/// `vendor/winit/src/platform_impl/linux/mod.rs`), raised with the activation
/// token instead, so this does nothing there and starts no Xwayland.
#[cfg(target_os = "linux")]
fn end_x11_startup(startup_id: &str) -> anyhow::Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{
        ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, WindowClass,
    };

    if ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .into_iter()
        .any(|variable| std::env::var_os(variable).is_some_and(|value| !value.is_empty()))
    {
        return Ok(());
    }
    let mut message = b"remove: ID=\"".to_vec();
    for &byte in startup_id.as_bytes() {
        if matches!(byte, b'"' | b'\\') {
            message.push(b'\\');
        }
        message.push(byte);
    }
    message.extend_from_slice(b"\"\0");

    let (connection, screen) = x11rb::xcb_ffi::XCBConnection::connect(None)?;
    let root = connection
        .setup()
        .roots
        .get(screen)
        .ok_or_else(|| anyhow::anyhow!("the X server has no screen {screen}"))?
        .root;
    let begin = connection
        .intern_atom(false, b"_NET_STARTUP_INFO_BEGIN")?
        .reply()?
        .atom;
    let more = connection
        .intern_atom(false, b"_NET_STARTUP_INFO")?
        .reply()?
        .atom;
    // Only identifies the message: never mapped, and takes no input.
    let window = connection.generate_id()?;
    connection.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )?;
    for (index, chunk) in message.chunks(20).enumerate() {
        let mut data = [0u8; 20];
        data[..chunk.len()].copy_from_slice(chunk);
        let kind = if index == 0 { begin } else { more };
        connection.send_event(
            false,
            root,
            EventMask::PROPERTY_CHANGE,
            ClientMessageEvent::new(8, window, kind, data),
        )?;
    }
    // A checked request: the server has handled every request before it
    // once it answers, so the messages are out before this process ends.
    connection.destroy_window(window)?.check()?;
    let _ = connection.flush();
    Ok(())
}

// --- Windows: a named pipe per session ---

#[cfg(target_os = "windows")]
pub(super) struct Server;

/// macOS never serves: LaunchServices routes documents to the running app.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) enum Server {}

#[cfg(target_os = "windows")]
mod pipe {
    //! A sender writes one message: a version byte, the length of the body in
    //! bytes (u32, little-endian), then the body: each path as UTF-16 code
    //! units, each path ended by a 0 unit. The server answers with one byte,
    //! [`QUEUED`], once the window has queued the paths, and closes the pipe
    //! without an answer when the window is closing. The sender waits for
    //! that answer and opens its own window without it.
    //!
    //! Named pipes: <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createnamedpipew>
    //! and <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-connectnamedpipe>.
    //!
    //! The pipe namespace is one for the whole machine, so any account can
    //! create the name first. The server's pipe is owned by its user and only
    //! that user may open it; a sender writes only to a pipe its own user owns.

    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{
        GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_SUCCESS, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    const MESSAGE_VERSION: u8 = 1;
    /// The longest body a message carries. A sender leaves out the paths
    /// after the ones that fit; one path always fits (at most 32,767 UTF-16
    /// units and its 0 unit).
    const MAX_BODY_BYTES: u32 = 64 * 1024;
    /// The server's answer once the paths are queued.
    const QUEUED: u8 = 1;

    /// The pipe of this logon session. The session id only keeps sessions
    /// apart; it does not reserve the name, which any account can create
    /// first (see [`UserSid::owns`] for how a sender tells).
    fn name() -> Result<Vec<u16>, String> {
        let mut session = 0u32;
        // SAFETY: `session` is a valid place for the session id to be written.
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(format!(r"\\.\pipe\de.duecki.calibraw.open-{session}")
            .encode_utf16()
            .chain([0])
            .collect())
    }

    /// The user this process runs as: the `TokenUser` of its access token,
    /// <https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation>.
    struct UserSid {
        /// A `TOKEN_USER` and the SID it points to; `u64` elements align it.
        token_user: Vec<u64>,
    }

    impl UserSid {
        fn of_this_process() -> std::io::Result<Self> {
            let mut token = std::ptr::null_mut();
            // SAFETY: `GetCurrentProcess` gives a pseudo handle that needs no
            // closing; `token` is a valid place for the handle.
            // <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openprocesstoken>
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: the call succeeded, so `token` is a handle this process
            // owns and nothing else closes.
            let token = unsafe { OwnedHandle::from_raw_handle(token) };
            let mut length = 0u32;
            // SAFETY: a null buffer of length 0 only asks for the size, which
            // the call writes to `length` as it fails.
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            };
            let mut token_user = vec![0u64; (length as usize).div_ceil(8)];
            // SAFETY: `token_user` has at least `length` writable bytes,
            // aligned for `TOKEN_USER`.
            if unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    token_user.as_mut_ptr().cast(),
                    length,
                    &mut length,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { token_user })
        }

        fn sid(&self) -> PSID {
            // SAFETY: `GetTokenInformation` filled the buffer with a
            // `TOKEN_USER`, whose SID lies in the same buffer.
            unsafe { (*self.token_user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }

        /// Whether this user owns the pipe at the other end of `pipe`.
        /// A process can make only itself, or a group of its token marked as
        /// owner, the owner of an object; only the restore privilege
        /// (administrators and backup operators) sets any other owner:
        /// <https://learn.microsoft.com/en-us/windows/win32/secauthz/owner-of-a-new-object>,
        /// <https://devblogs.microsoft.com/oldnewthing/20050818-09/?p=34533>.
        /// The pipe's owner, from the handle like a file's:
        /// <https://learn.microsoft.com/en-us/windows/win32/secauthz/finding-the-owner-of-a-file-object-in-c-->.
        fn owns(&self, pipe: &std::fs::File) -> std::io::Result<bool> {
            let mut owner: PSID = std::ptr::null_mut();
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `pipe` is an open handle with READ_CONTROL (part of
            // FILE_GENERIC_READ); the out pointers are valid, and the
            // unrequested parts take null.
            // <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo>
            let code = unsafe {
                GetSecurityInfo(
                    pipe.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION,
                    &mut owner,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut descriptor,
                )
            };
            if code != ERROR_SUCCESS {
                return Err(std::io::Error::from_raw_os_error(code as i32));
            }
            // SAFETY: both SIDs are valid: `owner` points into `descriptor`,
            // which is freed only afterwards, with `LocalFree` as the
            // documentation says.
            unsafe {
                let same = EqualSid(owner, self.sid()) != 0;
                LocalFree(descriptor);
                Ok(same)
            }
        }
    }

    /// A security descriptor that makes this user the owner of the pipe and
    /// lets no one else open it: `O:<sid>D:P(A;;GA;;;<sid>)` in SDDL
    /// (<https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>,
    /// <https://learn.microsoft.com/en-us/windows/win32/secauthz/ace-strings>).
    /// GENERIC_ALL includes FILE_CREATE_PIPE_INSTANCE, which the server needs
    /// for each further instance
    /// (<https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights>).
    struct PipeSecurity(PSECURITY_DESCRIPTOR);

    // SAFETY: the descriptor is self-relative memory this value alone owns
    // and frees; the pipe calls only read it.
    unsafe impl Send for PipeSecurity {}

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            // SAFETY: allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`,
            // which says to free it with `LocalFree`.
            unsafe { LocalFree(self.0) };
        }
    }

    impl PipeSecurity {
        fn only_for(user: &UserSid) -> std::io::Result<Self> {
            let mut string = std::ptr::null_mut();
            // SAFETY: `user.sid()` is a valid SID; `string` receives a
            // NUL-terminated string to free with `LocalFree`.
            // <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertsidtostringsidw>
            if unsafe { ConvertSidToStringSidW(user.sid(), &mut string) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: `string` is NUL-terminated and stays valid until the
            // `LocalFree` below.
            let sid = unsafe {
                let length = (0..).take_while(|&i| *string.add(i) != 0).count();
                let sid = String::from_utf16_lossy(std::slice::from_raw_parts(string, length));
                LocalFree(string.cast());
                sid
            };
            let sddl = format!("O:{sid}D:P(A;;GA;;;{sid})")
                .encode_utf16()
                .chain([0])
                .collect::<Vec<u16>>();
            let mut descriptor = std::ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated; the size output is optional.
            // <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertstringsecuritydescriptortosecuritydescriptorw>
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(descriptor))
        }
    }

    /// One instance of the pipe, waiting for a sender, or the error code.
    /// The first instance claims the name: creating it fails with
    /// `ERROR_ACCESS_DENIED` while another process owns an instance.
    fn create_instance(
        name: &[u16],
        first: bool,
        security: &PipeSecurity,
    ) -> Result<OwnedHandle, u32> {
        let first_flag = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0,
            bInheritHandle: 0,
        };
        // SAFETY: `name` is a NUL-terminated UTF-16 string, and `attributes`
        // and the descriptor it points to outlive the call.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | first_flag,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                // Room for the one-byte answer.
                1,
                MAX_BODY_BYTES,
                0,
                &attributes,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            // SAFETY: reads this thread's last error, set by the failed call.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: `handle` is a valid pipe handle that nothing else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    pub(super) fn serve() -> Result<super::Server, super::Serve> {
        let name = name().map_err(super::Serve::Failed)?;
        let security = UserSid::of_this_process()
            .and_then(|user| PipeSecurity::only_for(&user))
            .map_err(|error| super::Serve::Failed(error.to_string()))?;
        let first = create_instance(&name, true, &security).map_err(|code| match code {
            ERROR_ACCESS_DENIED => super::Serve::Taken,
            code => super::Serve::Failed(format!(
                "could not create the open-request pipe (error {code})"
            )),
        })?;
        std::thread::Builder::new()
            .name("calibraw-open-requests".to_owned())
            .spawn(move || listen(&name, &security, first))
            .map_err(|error| super::Serve::Failed(error.to_string()))?;
        Ok(super::Server)
    }

    /// Takes one sender after another. The next instance exists before the
    /// current one is read, so the name never disappears while CalibRaw runs.
    fn listen(name: &[u16], security: &PipeSecurity, mut waiting: OwnedHandle) {
        loop {
            // SAFETY: `waiting` is a valid pipe handle opened without
            // FILE_FLAG_OVERLAPPED, which takes no OVERLAPPED structure.
            let failure = if unsafe {
                ConnectNamedPipe(waiting.as_raw_handle(), std::ptr::null_mut())
            } != 0
            {
                None
            } else {
                // SAFETY: reads this thread's last error, set by the failed call.
                match unsafe { GetLastError() } {
                    // A sender that connected before the call.
                    ERROR_PIPE_CONNECTED => None,
                    code => Some(code),
                }
            };
            let next = match create_instance(name, false, security) {
                Ok(next) => next,
                Err(code) => {
                    log::warn!("Stopped serving other launches: pipe error {code}");
                    return;
                }
            };
            let sender = std::mem::replace(&mut waiting, next);
            match failure {
                None => {}
                // The sender connected, wrote and closed before the call
                // (CPython's multiprocessing PipeListener.accept, Issue
                // 14725). A sender keeps the pipe open until it has the
                // answer, so this one gave up and opens its own window;
                // opening its files here as well would open them twice.
                Some(ERROR_NO_DATA) => {
                    log::info!("A launch left before its files were read");
                    continue;
                }
                Some(code) => {
                    log::warn!(
                        "A launch could not connect to hand its files over: pipe error {code}"
                    );
                    continue;
                }
            }
            let mut pipe = std::fs::File::from(sender);
            let paths = match read_message(&mut pipe) {
                Ok(Some(paths)) => paths,
                Ok(None) => {
                    log::warn!("Ignoring a malformed open request");
                    continue;
                }
                Err(error) => {
                    log::warn!("Could not read the files another launch handed over: {error}");
                    continue;
                }
            };
            // Without the answer, once the window is closing, the sender
            // opens its own window.
            if super::super::open_requests::push_paths(&paths) {
                // `sync_all` is FlushFileBuffers, which waits until the
                // sender has read the answer, as Microsoft's multithreaded
                // pipe server does before it lets an instance go:
                // <https://learn.microsoft.com/en-us/windows/win32/ipc/multithreaded-pipe-server>.
                if let Err(error) = pipe.write_all(&[QUEUED]).and_then(|()| pipe.sync_all()) {
                    log::info!("The launch that handed files over left before the answer: {error}");
                }
            }
        }
    }

    /// The paths of one message; `None` for a malformed one.
    fn read_message(pipe: &mut impl Read) -> std::io::Result<Option<Vec<PathBuf>>> {
        let mut header = [0u8; 5];
        pipe.read_exact(&mut header)?;
        let [version, length @ ..] = header;
        let length = u32::from_le_bytes(length);
        if version != MESSAGE_VERSION || length > MAX_BODY_BYTES {
            return Ok(None);
        }
        let Ok(length) = usize::try_from(length) else {
            return Ok(None);
        };
        let mut body = vec![0u8; length];
        pipe.read_exact(&mut body)?;
        Ok(decode(&body))
    }

    fn decode(body: &[u8]) -> Option<Vec<PathBuf>> {
        if !body.len().is_multiple_of(2) {
            return None;
        }
        let units = body
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        let (last, paths) = units.split_last()?;
        (*last == 0).then(|| {
            paths
                .split(|&unit| unit == 0)
                .map(|path| PathBuf::from(OsString::from_wide(path)))
                .collect()
        })
    }

    pub(super) fn hand_off(paths: &[PathBuf]) -> std::io::Result<()> {
        let name = name().map_err(std::io::Error::other)?;
        let mut body = Vec::new();
        for path in super::absolute_paths(paths)? {
            let start = body.len();
            for unit in path.as_os_str().encode_wide().chain([0]) {
                body.extend_from_slice(&unit.to_le_bytes());
            }
            // Lossless: `usize` has at least 32 bits on Windows.
            if body.len() > MAX_BODY_BYTES as usize {
                log::info!("Handing over only the paths that fit in one request");
                body.truncate(start);
                break;
            }
        }
        let length = u32::try_from(body.len()).map_err(std::io::Error::other)?;
        let mut message = vec![MESSAGE_VERSION];
        message.extend_from_slice(&length.to_le_bytes());
        message.extend_from_slice(&body);
        let user = UserSid::of_this_process()?;
        // The pipe path without its terminating NUL, for `OpenOptions`.
        let path = OsString::from_wide(&name[..name.len() - 1]);
        let deadline = std::time::Instant::now() + super::HAND_OFF_TIMEOUT;
        let mut pipe = loop {
            // Identification only: without it the server, which may be
            // another account's until `owns` says otherwise, could act as
            // this user (`SecurityImpersonation` is the default,
            // <https://learn.microsoft.com/en-us/windows/win32/ipc/impersonating-a-named-pipe-client>;
            // `security_qos_flags` adds SECURITY_SQOS_PRESENT,
            // <https://doc.rust-lang.org/std/os/windows/fs/trait.OpenOptionsExt.html#tymethod.security_qos_flags>).
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&path)
            {
                Ok(pipe) => break pipe,
                // Every instance is taken for a moment; the server is
                // creating the next one.
                Err(error)
                    if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => return Err(error),
            }
        };
        // Another account may have created the name first; the paths are
        // written only to a CalibRaw of this user.
        if !user.owns(&pipe)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "another user owns the open-request pipe",
            ));
        }
        // Lets the running window come to the front when it opens the files:
        // the foreground process may pass that right on, here only to the
        // server.
        // <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-allowsetforegroundwindow>,
        // <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid>.
        let mut server = 0u32;
        // SAFETY: `pipe` is an open pipe handle; `server` is a valid place
        // for the id.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } != 0 {
            // SAFETY: plain call without pointers.
            unsafe { AllowSetForegroundWindow(server) };
        } else {
            log::info!(
                "The running CalibRaw may stay behind: {}",
                std::io::Error::last_os_error()
            );
        }
        // Synchronous pipe calls take no timeout, so they run on a thread of
        // their own. One that outlives the deadline ends with the process.
        let (answer_sender, answer) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("calibraw-hand-off".to_owned())
            .spawn(move || {
                let mut reply = [0u8; 1];
                // `read` gives 0 when the server closed the pipe unanswered.
                let queued = pipe
                    .write_all(&message)
                    .and_then(|()| pipe.read(&mut reply))
                    .map(|read| read == 1 && reply[0] == QUEUED);
                let _ = answer_sender.send(queued);
            })?;
        match answer.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(std::io::Error::other("the running CalibRaw is closing")),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the running CalibRaw did not answer",
            )),
        }
    }
}

#[cfg(target_os = "windows")]
fn serve(_app_id: &str) -> Result<Server, Serve> {
    pipe::serve()
}

#[cfg(target_os = "windows")]
fn hand_off(_app_id: &str, paths: &[PathBuf]) -> std::io::Result<()> {
    pipe::hand_off(paths)
}
