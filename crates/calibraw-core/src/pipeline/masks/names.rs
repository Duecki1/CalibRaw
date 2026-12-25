//! The names masks and their components are given when they are made.

use super::MaskKind;

/// The text of the names given to new masks, components and copies. A name is
/// saved with the edit and can be changed there, so it is chosen once, in the
/// language the interface has then, which only the interface knows: it passes
/// this to each operation that names something.
#[derive(Clone, Copy, Debug)]
pub struct MaskNames {
    /// A mask group's, with `{number}` for its place in the stack.
    pub mask: &'static str,
    /// A component's, by its kind.
    pub component: fn(MaskKind) -> &'static str,
    /// The first copy's, with `{name}` for the original's.
    pub copy: &'static str,
    /// A later copy's, with `{name}` and `{number}`.
    pub numbered_copy: &'static str,
}

impl MaskNames {
    pub const ENGLISH: Self = Self {
        mask: "Mask {number}",
        component: MaskKind::label,
        copy: "{name} Copy",
        numbered_copy: "{name} Copy {number}",
    };

    pub(super) fn mask(&self, number: usize) -> String {
        numbered(self.mask, number)
    }

    /// The name of a mask now `number`th in the stack that was named `name`:
    /// its new number if it is named by number, in this language or in
    /// English, which every language's masks were named in before. `None`
    /// keeps a name of its own.
    pub(super) fn renumbered(&self, name: &str, number: usize) -> Option<String> {
        [self.mask, Self::ENGLISH.mask]
            .into_iter()
            .find(|template| {
                template
                    .split_once("{number}")
                    .and_then(|(before, _)| name.strip_prefix(before))
                    .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()))
            })
            .map(|template| numbered(template, number))
    }

    /// The name of a copy of `name`, the first that is not `taken`.
    pub(super) fn copy_of(&self, name: &str, taken: impl Fn(&str) -> bool) -> String {
        let first = self.copy.replace("{name}", name);
        if !taken(&first) {
            return first;
        }
        (2..=10_000)
            .map(|number| numbered(self.numbered_copy, number).replace("{name}", name))
            .find(|candidate| !taken(candidate))
            .unwrap_or(first)
    }
}

fn numbered(template: &str, number: usize) -> String {
    template.replace("{number}", &number.to_string())
}
