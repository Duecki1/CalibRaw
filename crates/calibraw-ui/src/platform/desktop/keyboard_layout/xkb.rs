//! Keymaps read with libxkbcommon, which winit loads too (through
//! `xkbcommon-dl`, so a system without it runs without layouts).

use crate::platform::keyboard_layout::{KeyChar, KeyPosition, KeyboardLayout};
use std::ptr::NonNull;
use xkbcommon_dl::{
    xkb_context, xkb_context_flags, xkb_keymap, xkb_keymap_compile_flags, xkb_keymap_format,
    xkb_keysym_t, XkbCommon,
};

/// The Linux (evdev) scancode of each key; xkb keycodes are these plus 8,
/// as in winit's `xkb/keymap.rs`.
const fn evdev_scancode(position: KeyPosition) -> u32 {
    match position {
        KeyPosition::Backquote => 41,
        KeyPosition::Digit1 => 2,
        KeyPosition::Digit2 => 3,
        KeyPosition::Digit3 => 4,
        KeyPosition::Digit4 => 5,
        KeyPosition::Digit5 => 6,
        KeyPosition::Digit6 => 7,
        KeyPosition::Digit7 => 8,
        KeyPosition::Digit8 => 9,
        KeyPosition::Digit9 => 10,
        KeyPosition::Digit0 => 11,
        KeyPosition::Minus => 12,
        KeyPosition::Equal => 13,
        KeyPosition::BracketLeft => 26,
        KeyPosition::BracketRight => 27,
        KeyPosition::Backslash => 43,
        KeyPosition::Semicolon => 39,
        KeyPosition::Quote => 40,
        KeyPosition::Comma => 51,
        KeyPosition::Period => 52,
        KeyPosition::Slash => 53,
        KeyPosition::IntlBackslash => 86,
    }
}

/// The mark a dead keysym puts on the next letter, as the spacing character
/// keycaps print (`xkbcommon-keysyms.h`, `XKB_KEY_dead_*`).
const fn dead_key_mark(keysym: xkb_keysym_t) -> Option<char> {
    Some(match keysym {
        0xfe50 => '`',
        0xfe51 => '´',
        0xfe52 => '^',
        0xfe53 => '~',
        0xfe54 => '¯',
        0xfe55 => '˘',
        0xfe56 => '˙',
        0xfe57 => '¨',
        0xfe58 => '°',
        0xfe59 => '˝',
        0xfe5a => 'ˇ',
        0xfe5b => '¸',
        0xfe5c => '˛',
        _ => return None,
    })
}

/// A libxkbcommon context, released on drop.
pub(super) struct Context {
    xkb: &'static XkbCommon,
    context: NonNull<xkb_context>,
}

impl Context {
    /// `None` when libxkbcommon is not installed or fails.
    pub(super) fn new() -> Option<Self> {
        let xkb = xkbcommon_dl::xkbcommon_option()?;
        // SAFETY: creates a new context, owned by the returned value.
        let context = unsafe { (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS) };
        Some(Self {
            xkb,
            context: NonNull::new(context)?,
        })
    }

    pub(super) fn as_ptr(&self) -> *mut xkb_context {
        self.context.as_ptr()
    }

    /// Compiles the text keymap `text`, without the trailing NUL a Wayland
    /// compositor sends.
    pub(super) fn keymap_from_text(&self, text: &[u8]) -> Option<Keymap> {
        // SAFETY: `text` is valid for its length for the call, which copies
        // what it needs; the context is live.
        let keymap = unsafe {
            (self.xkb.xkb_keymap_new_from_buffer)(
                self.context.as_ptr(),
                text.as_ptr().cast(),
                text.len(),
                xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        // SAFETY: a keymap just created, whose reference the result owns.
        unsafe { Keymap::from_raw(self.xkb, keymap) }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: releases the reference `new` took; keymaps keep their own.
        unsafe { (self.xkb.xkb_context_unref)(self.context.as_ptr()) };
    }
}

/// A compiled keymap, released on drop.
pub(super) struct Keymap {
    xkb: &'static XkbCommon,
    keymap: NonNull<xkb_keymap>,
}

impl Keymap {
    /// Takes ownership of one reference to `keymap`; `None` for null.
    ///
    /// # Safety
    /// `keymap` is null or a live keymap of `xkb` whose reference the caller
    /// hands over.
    pub(super) unsafe fn from_raw(
        xkb: &'static XkbCommon,
        keymap: *mut xkb_keymap,
    ) -> Option<Self> {
        Some(Self {
            xkb,
            keymap: NonNull::new(keymap)?,
        })
    }

    /// One layout per group of the keymap, in group order: what each key
    /// types at its first shift level.
    pub(super) fn layouts(&self) -> Vec<KeyboardLayout> {
        let keymap = self.keymap.as_ptr();
        // SAFETY: the keymap is live for these calls, which only read it.
        let groups = unsafe { (self.xkb.xkb_keymap_num_layouts)(keymap) };
        (0..groups)
            .map(|group| KeyboardLayout::from_fn(|position| self.char_at(position, group)))
            .collect()
    }

    fn char_at(&self, position: KeyPosition, group: u32) -> Option<KeyChar> {
        let keymap = self.keymap.as_ptr();
        let keycode = evdev_scancode(position) + 8;
        // SAFETY: the keymap is live; libxkbcommon returns 0 groups for a
        // keycode it does not have.
        let key_groups = unsafe { (self.xkb.xkb_keymap_num_layouts_for_key)(keymap, keycode) };
        if key_groups == 0 {
            return None;
        }
        // A key with fewer groups than the keymap wraps around, libxkbcommon's
        // default for a group out of range.
        let group = group % key_groups;
        let mut syms: *const xkb_keysym_t = std::ptr::null();
        // SAFETY: `syms` is written with a pointer into the keymap, valid
        // while it lives, to as many keysyms as the call returns.
        let count = unsafe {
            (self.xkb.xkb_keymap_key_get_syms_by_level)(keymap, keycode, group, 0, &mut syms)
        };
        if count < 1 || syms.is_null() {
            return None;
        }
        // SAFETY: `count` is at least 1, so the first keysym is readable.
        let keysym = unsafe { *syms };
        if let Some(mark) = dead_key_mark(keysym) {
            return Some(KeyChar {
                character: mark,
                dead: true,
            });
        }
        // SAFETY: a pure conversion; 0 means the keysym has no character.
        let code = unsafe { (self.xkb.xkb_keysym_to_utf32)(keysym) };
        char::from_u32(code)
            .filter(|character| *character != '\0' && !character.is_control())
            .map(|character| KeyChar {
                character,
                dead: false,
            })
    }
}

impl Drop for Keymap {
    fn drop(&mut self) {
        // SAFETY: releases the reference this value owns.
        unsafe { (self.xkb.xkb_keymap_unref)(self.keymap.as_ptr()) };
    }
}
