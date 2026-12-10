//! The keyboard layout on macOS: the Text Input Sources service names the
//! current one, and `UCKeyTranslate` tells what each key types on it. The
//! layout is read again at most every [`LAYOUT_CHECK`]. Text Input Sources
//! must be called on the main thread, where eframe runs the UI.

use crate::platform::keyboard_layout::{KeyChar, KeyPosition, KeyboardLayout};
use std::ffi::c_void;
use std::time::{Duration, Instant};

/// How often the layout is read again. A switch shows in labels within this
/// time.
const LAYOUT_CHECK: Duration = Duration::from_secs(1);

/// `kUCKeyActionDown`: what a press types, nothing for a dead key.
const KEY_ACTION_DOWN: u16 = 0;
/// `kUCKeyActionDisplay`: what the key shows, as winit reads a key's
/// character without modifiers.
const KEY_ACTION_DISPLAY: u16 = 3;
/// `kUCKeyTranslateNoDeadKeysMask`: a dead key gives its mark.
const NO_DEAD_KEYS: u32 = 1;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// A `TISInputSourceRef` the caller releases.
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    /// A `CFDataRef` the source owns.
    fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *mut c_void;
    /// A `CFStringRef`.
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        key_translate_options: u32,
        dead_key_state: *mut u32,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(object: *const c_void);
}

/// The virtual keycode of each key, as in winit's `macos/event.rs`.
const fn keycode(position: KeyPosition) -> u16 {
    match position {
        KeyPosition::Backquote => 0x32,
        KeyPosition::Digit1 => 0x12,
        KeyPosition::Digit2 => 0x13,
        KeyPosition::Digit3 => 0x14,
        KeyPosition::Digit4 => 0x15,
        KeyPosition::Digit5 => 0x17,
        KeyPosition::Digit6 => 0x16,
        KeyPosition::Digit7 => 0x1a,
        KeyPosition::Digit8 => 0x1c,
        KeyPosition::Digit9 => 0x19,
        KeyPosition::Digit0 => 0x1d,
        KeyPosition::Minus => 0x1b,
        KeyPosition::Equal => 0x18,
        KeyPosition::BracketLeft => 0x21,
        KeyPosition::BracketRight => 0x1e,
        KeyPosition::Backslash => 0x2a,
        KeyPosition::Semicolon => 0x29,
        KeyPosition::Quote => 0x27,
        KeyPosition::Comma => 0x2b,
        KeyPosition::Period => 0x2f,
        KeyPosition::Slash => 0x2c,
        KeyPosition::IntlBackslash => 0x0a,
    }
}

#[derive(Default)]
pub(super) struct MacKeyboardLayout {
    read: Option<(Instant, Option<KeyboardLayout>)>,
}

impl MacKeyboardLayout {
    pub(super) fn current(&mut self) -> Option<KeyboardLayout> {
        match self.read {
            Some((at, layout)) if at.elapsed() < LAYOUT_CHECK => layout,
            _ => {
                let layout = read_layout();
                self.read = Some((Instant::now(), layout));
                layout
            }
        }
    }
}

/// The current layout; `None` for one without Unicode key data.
fn read_layout() -> Option<KeyboardLayout> {
    // SAFETY: returns a retained source or null; it is released below.
    let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    if source.is_null() {
        return None;
    }
    // SAFETY: `source` is live until released below; the data it returns is
    // owned by the source and read only while the source lives.
    let layout = unsafe {
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let bytes = if data.is_null() {
            std::ptr::null()
        } else {
            CFDataGetBytePtr(data)
        };
        (!bytes.is_null()).then(|| {
            let keyboard_type = u32::from(LMGetKbdType());
            KeyboardLayout::from_fn(|position| char_at(bytes.cast(), keyboard_type, position))
        })
    };
    // SAFETY: releases the reference the copy took.
    unsafe { CFRelease(source) };
    layout
}

/// # Safety
/// `layout` points to live `UCKeyboardLayout` data.
unsafe fn char_at(
    layout: *const c_void,
    keyboard_type: u32,
    position: KeyPosition,
) -> Option<KeyChar> {
    let translate = |action: u16, options: u32, dead_key_state: &mut u32| {
        let mut text = [0u16; 4];
        let mut length = 0usize;
        // SAFETY: the caller keeps `layout` live; the buffers outlive the
        // call, which writes at most `text.len()` units and their count.
        let status = unsafe {
            UCKeyTranslate(
                layout,
                keycode(position),
                action,
                0,
                keyboard_type,
                options,
                dead_key_state,
                text.len(),
                &mut length,
                text.as_mut_ptr(),
            )
        };
        (status == 0).then(|| String::from_utf16_lossy(&text[..length.min(text.len())]))
    };
    // A dead key types nothing and leaves a state for the next key.
    let mut dead_key_state = 0;
    let dead = translate(KEY_ACTION_DOWN, 0, &mut dead_key_state)
        .is_some_and(|text| text.is_empty() && dead_key_state != 0);
    let mut chars = translate(KEY_ACTION_DISPLAY, NO_DEAD_KEYS, &mut 0)?
        .chars()
        .collect::<Vec<_>>();
    let character = chars
        .pop()
        .filter(|character| chars.is_empty() && !character.is_control())?;
    Some(KeyChar { character, dead })
}
