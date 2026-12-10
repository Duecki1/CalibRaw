//! The UI thread's keyboard layout on Windows: `GetKeyboardLayout` names it,
//! and `MapVirtualKeyExW` maps each key's scancode to its virtual key and that
//! to the character it types. The layout is read again when its handle
//! changes.

use crate::platform::keyboard_layout::{KeyChar, KeyPosition, KeyboardLayout};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MapVirtualKeyExW, HKL, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK,
};

/// `MAPVK_VK_TO_CHAR` sets this bit for a dead key.
const DEAD_KEY_BIT: u32 = 0x8000_0000;

/// The set-1 scancode of each key, as in winit's `windows/keyboard.rs`.
const fn scancode(position: KeyPosition) -> u32 {
    match position {
        KeyPosition::Backquote => 0x29,
        KeyPosition::Digit1 => 0x02,
        KeyPosition::Digit2 => 0x03,
        KeyPosition::Digit3 => 0x04,
        KeyPosition::Digit4 => 0x05,
        KeyPosition::Digit5 => 0x06,
        KeyPosition::Digit6 => 0x07,
        KeyPosition::Digit7 => 0x08,
        KeyPosition::Digit8 => 0x09,
        KeyPosition::Digit9 => 0x0a,
        KeyPosition::Digit0 => 0x0b,
        KeyPosition::Minus => 0x0c,
        KeyPosition::Equal => 0x0d,
        KeyPosition::BracketLeft => 0x1a,
        KeyPosition::BracketRight => 0x1b,
        KeyPosition::Backslash => 0x2b,
        KeyPosition::Semicolon => 0x27,
        KeyPosition::Quote => 0x28,
        KeyPosition::Comma => 0x33,
        KeyPosition::Period => 0x34,
        KeyPosition::Slash => 0x35,
        KeyPosition::IntlBackslash => 0x56,
    }
}

#[derive(Default)]
pub(super) struct WindowsKeyboardLayout {
    /// The layout last read, with its handle as an address (`HKL` is a
    /// pointer, which would keep this from moving between threads).
    read: Option<(usize, KeyboardLayout)>,
}

impl WindowsKeyboardLayout {
    /// Called on the UI thread, whose layout `GetKeyboardLayout(0)` names.
    pub(super) fn current(&mut self) -> Option<KeyboardLayout> {
        // SAFETY: takes no pointers; 0 names the calling thread.
        let handle = unsafe { GetKeyboardLayout(0) };
        if handle.is_null() {
            return None;
        }
        let address = handle as usize;
        match self.read {
            Some((read, layout)) if read == address => Some(layout),
            _ => {
                let layout = KeyboardLayout::from_fn(|position| char_at(handle, position));
                self.read = Some((address, layout));
                Some(layout)
            }
        }
    }
}

fn char_at(layout: HKL, position: KeyPosition) -> Option<KeyChar> {
    // SAFETY: `MapVirtualKeyExW` takes values only; `layout` is a handle the
    // system just returned, and an unknown one maps to 0.
    let virtual_key = unsafe { MapVirtualKeyExW(scancode(position), MAPVK_VSC_TO_VK, layout) };
    if virtual_key == 0 {
        return None;
    }
    // SAFETY: as above.
    let mapped = unsafe { MapVirtualKeyExW(virtual_key, MAPVK_VK_TO_CHAR, layout) };
    let character = char::from_u32(mapped & 0xffff).filter(|character| *character != '\0')?;
    // The unshifted character, which Windows gives for letters as capitals.
    let mut lower = character.to_lowercase();
    let character = match (lower.next(), lower.next()) {
        (Some(lower), None) => lower,
        _ => character,
    };
    Some(KeyChar {
        character,
        dead: mapped & DEAD_KEY_BIT != 0,
    })
}
