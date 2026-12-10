//! The X server's keymap on X11, through a connection of our own:
//! libxkbcommon-x11 reads the core keyboard's keymap once, and the XKB state
//! request tells the group in use, asked at most every [`GROUP_CHECK`].

use super::xkb::{Context, Keymap};
use crate::platform::keyboard_layout::KeyboardLayout;
use std::time::{Duration, Instant};
use x11rb::protocol::xkb::{ConnectionExt as _, ID};
use x11rb::xcb_ffi::XCBConnection;
use xkbcommon_dl::x11::xkb_x11_setup_xkb_extension_flags;
use xkbcommon_dl::xkb_keymap_compile_flags;

/// How often the group in use is asked for. A switch shows in labels within
/// this time.
const GROUP_CHECK: Duration = Duration::from_millis(500);

pub(super) struct X11Keymap {
    connection: XCBConnection,
    /// One per group of the keymap.
    layouts: Vec<KeyboardLayout>,
    group: usize,
    checked: Option<Instant>,
}

impl X11Keymap {
    /// `None` without an X server, the XKB extension or libxkbcommon-x11.
    pub(super) fn start() -> Option<Self> {
        let xkb_x11 = xkbcommon_dl::x11::xkbcommon_x11_option()?;
        let xkb = xkbcommon_dl::xkbcommon_option()?;
        let (connection, _) = XCBConnection::connect(None).ok()?;
        let raw = connection.get_raw_xcb_connection();
        // SAFETY: `raw` is the live connection `connection` owns, for the
        // calls below; null output pointers are allowed.
        let keymap = unsafe {
            let ready = (xkb_x11.xkb_x11_setup_xkb_extension)(
                raw,
                xkbcommon_dl::x11::XKB_X11_MIN_MAJOR_XKB_VERSION,
                xkbcommon_dl::x11::XKB_X11_MIN_MINOR_XKB_VERSION,
                xkb_x11_setup_xkb_extension_flags::XKB_X11_SETUP_XKB_EXTENSION_NO_FLAGS,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if ready != 1 {
                return None;
            }
            let device = (xkb_x11.xkb_x11_get_core_keyboard_device_id)(raw);
            if device == -1 {
                return None;
            }
            let context = Context::new()?;
            let keymap = (xkb_x11.xkb_x11_keymap_new_from_device)(
                context.as_ptr(),
                raw,
                device,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            Keymap::from_raw(xkb, keymap)?
        };
        Some(Self {
            connection,
            layouts: keymap.layouts(),
            group: 0,
            checked: None,
        })
    }

    pub(super) fn current(&mut self) -> Option<KeyboardLayout> {
        if self
            .checked
            .is_none_or(|checked| checked.elapsed() >= GROUP_CHECK)
        {
            self.checked = Some(Instant::now());
            let state = self
                .connection
                .xkb_get_state(ID::USE_CORE_KBD.into())
                .ok()
                .and_then(|cookie| cookie.reply().ok());
            if let Some(state) = state {
                self.group = usize::from(u8::from(state.group));
            }
        }
        self.layouts
            .get(self.group)
            .or(self.layouts.first())
            .copied()
    }
}
