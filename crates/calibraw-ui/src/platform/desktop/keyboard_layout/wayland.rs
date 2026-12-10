//! The compositor's keymap on Wayland. A keyboard of our own on the window's
//! connection receives the keymap the compositor sends winit, and the layout
//! group in use with every modifier change, as long as the window has the
//! keyboard focus.
//!
//! Its events land in an event queue of its own whenever winit reads the
//! socket; `current` dispatches them once a frame, without reading itself,
//! so the group is the one in use by the next frame a key press causes.

use super::xkb::Context;
use crate::platform::keyboard_layout::KeyboardLayout;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::os::unix::fs::FileExt;
use wayland_backend::client::Backend;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_keyboard::{self, KeymapFormat, WlKeyboard};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

/// The largest keymap read, in bytes; compositors send tens of kilobytes.
const MAX_KEYMAP_BYTES: u32 = 4 << 20;

pub(super) struct WaylandKeymap {
    queue: EventQueue<KeymapState>,
    state: KeymapState,
}

impl WaylandKeymap {
    /// Binds a keyboard and reads the keymap it is sent; `None` off Wayland,
    /// without a keyboard, or without libxkbcommon.
    pub(super) fn start(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawDisplayHandle::Wayland(handle) = cc.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: as for the touchpad pinch: the pointer is the live
        // `wl_display` of winit's connection, which outlives this value,
        // dropped with the app or by `detach_ui` first. A foreign backend
        // never closes the display.
        let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, mut queue) = match registry_queue_init::<KeymapState>(&connection) {
            Ok(init) => init,
            Err(error) => {
                log::warn!("Keyboard layout unavailable: {error}");
                return None;
            }
        };
        let seat = globals
            .bind::<WlSeat, _, _>(&queue.handle(), 1..=5, ())
            .ok()?;
        let mut state = KeymapState {
            seat,
            keyboard: None,
            layouts: Vec::new(),
            group: 0,
        };
        // The first delivers the seat's capabilities, which create the
        // keyboard; the second the keymap the compositor sends it.
        for _ in 0..2 {
            if let Err(error) = queue.roundtrip(&mut state) {
                log::warn!("Keyboard layout unavailable: {error}");
                return None;
            }
        }
        Some(Self { queue, state })
    }

    /// The layout in use, after the events received since the last call.
    pub(super) fn current(&mut self) -> Option<KeyboardLayout> {
        if let Err(error) = self.queue.dispatch_pending(&mut self.state) {
            log::warn!("Keyboard layout stopped following the system: {error}");
        }
        let layouts = &self.state.layouts;
        let group = usize::try_from(self.state.group).ok()?;
        layouts.get(group).or(layouts.first()).copied()
    }
}

impl Drop for WaylandKeymap {
    fn drop(&mut self) {
        self.state.release_keyboard();
        if self.state.seat.version() >= 5 {
            self.state.seat.release();
        }
        let _ = self.queue.flush();
    }
}

struct KeymapState {
    seat: WlSeat,
    /// A keyboard of our own, while the seat has one.
    keyboard: Option<WlKeyboard>,
    /// One per group of the last keymap; empty until one is read.
    layouts: Vec<KeyboardLayout>,
    /// The group in use, from the last modifier change.
    group: u32,
}

impl KeymapState {
    fn release_keyboard(&mut self) {
        if let Some(keyboard) = self.keyboard.take() {
            if keyboard.version() >= 3 {
                keyboard.release();
            }
        }
    }
}

/// The layouts of the keymap a compositor sent, `size` bytes with a trailing
/// NUL. The descriptor is read at its start, without moving a file offset it
/// may share with other clients.
fn read_keymap(fd: std::os::fd::OwnedFd, size: u32) -> Option<Vec<KeyboardLayout>> {
    if size == 0 || size > MAX_KEYMAP_BYTES {
        return None;
    }
    let file = std::fs::File::from(fd);
    let mut text = vec![0; usize::try_from(size).ok()?];
    if let Err(error) = file.read_exact_at(&mut text, 0) {
        log::warn!("Could not read the keyboard layout: {error}");
        return None;
    }
    let end = text
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(text.len());
    let context = Context::new()?;
    Some(context.keymap_from_text(&text[..end])?.layouts())
}

impl Dispatch<WlRegistry, GlobalListContents> for KeymapState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Globals added later (a second seat) are not followed.
    }
}

impl Dispatch<WlSeat, ()> for KeymapState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        else {
            return;
        };
        let has_keyboard = capabilities.contains(wl_seat::Capability::Keyboard);
        if has_keyboard && state.keyboard.is_none() {
            state.keyboard = Some(seat.get_keyboard(handle, ()));
        } else if !has_keyboard {
            state.release_keyboard();
        }
    }
}

impl Dispatch<WlKeyboard, ()> for KeymapState {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // winit's own keyboard handles the keys and the focus.
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                state.layouts = read_keymap(fd, size).unwrap_or_default();
                state.group = 0;
            }
            wl_keyboard::Event::Modifiers { group, .. } => state.group = group,
            _ => {}
        }
    }
}
