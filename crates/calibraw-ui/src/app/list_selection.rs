//! Which items of an ordered list are selected, for lists that select
//! several items the way a desktop file list does: a click selects one item,
//! Ctrl (Command on macOS) adds or removes one, Shift selects the run from
//! the last item clicked, and Select All every item the list shows.
//!
//! Items are keys (`K`), such as indices into the edit's list; the list a
//! gesture applies to passes its keys in display order. A key the list no
//! longer shows stays selected until the owner drops it (`retain`, `clear`).

use eframe::egui;
use std::collections::BTreeSet;

/// What a click on an item does to the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectGesture {
    /// Selects only the item; a click on the only selected item clears the
    /// selection.
    Only,
    /// Adds the item, or removes it if it is selected.
    Toggle,
    /// Selects the items from the anchor through this one, in list order.
    Range,
}

impl SelectGesture {
    /// The gesture of a click in a list with `modifiers` held. Without keys
    /// to hold (`touch`), a tap adds or removes the item.
    pub(crate) fn of_list_click(modifiers: egui::Modifiers, touch: bool) -> Self {
        if modifiers.shift {
            Self::Range
        } else if modifiers.command || modifiers.ctrl || touch {
            Self::Toggle
        } else {
            Self::Only
        }
    }

    /// The gesture of a click on an item placed by position rather than in a
    /// list, such as a stroke on the photo, where a run between two items
    /// means nothing: Shift adds or removes the item, as Ctrl does.
    pub(crate) fn of_canvas_click(modifiers: egui::Modifiers, touch: bool) -> Self {
        match Self::of_list_click(modifiers, touch) {
            Self::Range => Self::Toggle,
            gesture => gesture,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ListSelection<K> {
    selected: BTreeSet<K>,
    /// Where Shift runs start: the item clicked last without Shift.
    anchor: Option<K>,
}

impl<K> Default for ListSelection<K> {
    fn default() -> Self {
        Self {
            selected: BTreeSet::new(),
            anchor: None,
        }
    }
}

impl<K: Copy + Ord> ListSelection<K> {
    pub(crate) fn contains(&self, item: K) -> bool {
        self.selected.contains(&item)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// The selected items in key order.
    pub(crate) fn items(&self) -> impl DoubleEndedIterator<Item = K> + '_ {
        self.selected.iter().copied()
    }

    pub(crate) fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    /// Applies a click on `item` of the list whose keys, in display order,
    /// are `order`. A Shift run from an anchor the list no longer shows
    /// starts at `item`.
    pub(crate) fn click(&mut self, item: K, gesture: SelectGesture, order: &[K]) {
        match gesture {
            SelectGesture::Only => {
                let only = self.selected.len() == 1 && self.selected.contains(&item);
                self.selected.clear();
                if !only {
                    self.selected.insert(item);
                }
                self.anchor = Some(item);
            }
            SelectGesture::Toggle => {
                if !self.selected.remove(&item) {
                    self.selected.insert(item);
                }
                self.anchor = Some(item);
            }
            SelectGesture::Range => {
                let position = |key: K| order.iter().position(|candidate| *candidate == key);
                let Some(end) = position(item) else {
                    return;
                };
                let start = self.anchor.and_then(position).unwrap_or(end);
                self.selected = order[start.min(end)..=start.max(end)]
                    .iter()
                    .copied()
                    .collect();
                self.anchor = Some(order[start]);
            }
        }
    }

    /// Selects every item of `order`.
    pub(crate) fn select_all(&mut self, order: &[K]) {
        self.selected = order.iter().copied().collect();
        self.anchor = order.first().copied();
    }
}
