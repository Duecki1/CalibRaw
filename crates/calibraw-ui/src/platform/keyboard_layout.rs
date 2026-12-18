//! What the keyboard layout in use types on the keys whose character differs
//! between layouts: the digit row and the punctuation keys.
//!
//! egui names a key after the character it types when egui has a key of that
//! name, and otherwise after the US key in the same place, so on a German
//! layout Ü arrives as `[`, # as `\` and the dead ^ as `` ` ``. Shortcut labels
//! look the character up here to name the key the user sees. The desktop
//! backends read the layout from the system (`desktop/keyboard_layout/`),
//! Android from the attached keyboard's `KeyCharacterMap` (Java's
//! `HardwareKeyboard`); without one, labels keep egui's names.

use eframe::egui::Key;

/// A key whose character differs between layouts, by its place on the
/// keyboard, named after the US layout as winit's `KeyCode` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyPosition {
    Backquote,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Digit0,
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    /// The key left of Z on ISO keyboards, which egui has no name for.
    IntlBackslash,
}

impl KeyPosition {
    pub(crate) const ALL: [Self; 22] = [
        Self::Backquote,
        Self::Digit1,
        Self::Digit2,
        Self::Digit3,
        Self::Digit4,
        Self::Digit5,
        Self::Digit6,
        Self::Digit7,
        Self::Digit8,
        Self::Digit9,
        Self::Digit0,
        Self::Minus,
        Self::Equal,
        Self::BracketLeft,
        Self::BracketRight,
        Self::Backslash,
        Self::Semicolon,
        Self::Quote,
        Self::Comma,
        Self::Period,
        Self::Slash,
        Self::IntlBackslash,
    ];

    /// The punctuation key egui names after this position, as egui-winit maps
    /// a physical key, and what it types on the US layout; `None` for the
    /// digits and the ISO key.
    const fn punctuation(self) -> Option<(Key, char)> {
        Some(match self {
            Self::Backquote => (Key::Backtick, '`'),
            Self::Minus => (Key::Minus, '-'),
            Self::Equal => (Key::Equals, '='),
            Self::BracketLeft => (Key::OpenBracket, '['),
            Self::BracketRight => (Key::CloseBracket, ']'),
            Self::Backslash => (Key::Backslash, '\\'),
            Self::Semicolon => (Key::Semicolon, ';'),
            Self::Quote => (Key::Quote, '\''),
            Self::Comma => (Key::Comma, ','),
            Self::Period => (Key::Period, '.'),
            Self::Slash => (Key::Slash, '/'),
            _ => return None,
        })
    }
}

/// What a key types without modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyChar {
    pub(crate) character: char,
    /// A dead key types nothing itself and marks the next letter, as ^ and ´
    /// do on a German layout; `character` is its mark.
    pub(crate) dead: bool,
}

impl KeyChar {
    /// Whether egui names the key after this character, as egui-winit names
    /// a key by the character it types where egui has a key of that name.
    fn names_egui_key(self) -> bool {
        let mut buffer = [0; 4];
        !self.dead && Key::from_name(self.character.encode_utf8(&mut buffer)).is_some()
    }
}

/// What every [`KeyPosition`] types on one keyboard layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyboardLayout {
    /// Indexed like [`KeyPosition::ALL`]; `None` where the key types nothing
    /// or the system did not say.
    chars: [Option<KeyChar>; KeyPosition::ALL.len()],
}

impl KeyboardLayout {
    pub(crate) fn from_fn(char_at: impl FnMut(KeyPosition) -> Option<KeyChar>) -> Self {
        Self {
            chars: KeyPosition::ALL.map(char_at),
        }
    }

    /// The character to show for the punctuation key `key`, where this layout
    /// types another one there: on a German layout `Ü` for `[` and `#` for
    /// `\`. `None` for other keys, and for a punctuation key that names a key
    /// the layout types directly, as German `-` does.
    ///
    /// A press of a key whose character has no egui key arrives as the
    /// punctuation key in its place, so its character names that punctuation
    /// key. With `by_position`, for bindings that also match a key where it
    /// sits, the character in its place names it whatever it is.
    pub(crate) fn punctuation_label(&self, key: Key, by_position: bool) -> Option<String> {
        let (index, us_char) =
            KeyPosition::ALL
                .iter()
                .enumerate()
                .find_map(|(index, position)| match position.punctuation() {
                    Some((named, us_char)) if named == key => Some((index, us_char)),
                    _ => None,
                })?;
        let in_place = self.chars[index]?;
        let typed_directly = self
            .chars
            .iter()
            .flatten()
            .any(|typed| !typed.dead && typed.character == us_char);
        if typed_directly || (!by_position && in_place.names_egui_key()) {
            return None;
        }
        // Keys are labelled as keycaps print letters: ü as Ü. A letter whose
        // capital is two letters (ß) keeps its own.
        let mut upper = in_place.character.to_uppercase();
        Some(match (upper.next(), upper.next()) {
            (Some(capital), None) => capital.to_string(),
            _ => in_place.character.to_string(),
        })
    }
}
