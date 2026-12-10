//! The keyboard layout in use, read from the system, for shortcut labels
//! ([`crate::platform::KeyboardLayout`]).

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod xkb;

use crate::platform::keyboard_layout::KeyboardLayout;

/// Where the layout comes from on this system.
pub(super) struct KeyboardLayoutSource(Source);

enum Source {
    #[cfg(target_os = "linux")]
    Wayland(wayland::WaylandKeymap),
    #[cfg(target_os = "linux")]
    X11(x11::X11Keymap),
    #[cfg(target_os = "windows")]
    Windows(windows::WindowsKeyboardLayout),
    #[cfg(target_os = "macos")]
    Mac(macos::MacKeyboardLayout),
}

impl KeyboardLayoutSource {
    /// `None` where the system does not say, as on Linux without
    /// libxkbcommon.
    pub(super) fn start(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        #[cfg(target_os = "linux")]
        let source = wayland::WaylandKeymap::start(cc)
            .map(Source::Wayland)
            .or_else(|| x11::X11Keymap::start().map(Source::X11));
        #[cfg(not(target_os = "linux"))]
        let _ = cc;
        #[cfg(target_os = "windows")]
        let source = Some(Source::Windows(windows::WindowsKeyboardLayout::default()));
        #[cfg(target_os = "macos")]
        let source = Some(Source::Mac(macos::MacKeyboardLayout::default()));
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let source: Option<Source> = None;
        source.map(Self)
    }

    /// The layout in use now. Called on the UI thread once a frame.
    pub(super) fn current(&mut self) -> Option<KeyboardLayout> {
        match &mut self.0 {
            #[cfg(target_os = "linux")]
            Source::Wayland(keymap) => keymap.current(),
            #[cfg(target_os = "linux")]
            Source::X11(keymap) => keymap.current(),
            #[cfg(target_os = "windows")]
            Source::Windows(layout) => layout.current(),
            #[cfg(target_os = "macos")]
            Source::Mac(layout) => layout.current(),
            // No variant exists on other desktops, where `start` gives none.
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            _ => None,
        }
    }
}
