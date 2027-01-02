//! The bridge between Develop's navigation and the sidecar's two stacks.
//! Build labels and compare large mask and retouch states on the open worker.

use super::{
    EditHistory, EditSnapshot, EditStep, LensCorrectionState, LensEditState, LensSource, LoadedRaw,
};
use crate::sidecar::{EditState, History, LoadedSidecar};
use std::collections::VecDeque;
use std::sync::Arc;

pub(in crate::app) struct RestoredHistory {
    undo: VecDeque<EditSnapshot>,
    current: EditSnapshot,
    redo: VecDeque<EditSnapshot>,
}

impl RestoredHistory {
    pub(in crate::app) fn read(
        loaded: &LoadedSidecar,
        cancelled: impl Fn() -> bool,
    ) -> (Option<Box<Self>>, bool) {
        let (steps, incomplete) = loaded
            .history
            .restore(&loaded.edits, loaded.stored, cancelled);
        if steps.undo.is_empty() && steps.redo.is_empty() {
            return (None, incomplete);
        }
        let current = EditSnapshot::from_saved(loaded.edits.clone());
        let undo = Self::stack(steps.undo, &current);
        let redo = Self::stack(steps.redo, &current);
        (
            Some(Box::new(Self {
                undo,
                current,
                redo,
            })),
            incomplete,
        )
    }

    /// Library edits may predate the first decode. Use the same photo and
    /// lens match as the active edit before comparing consecutive steps.
    pub(in crate::app) fn settle(&mut self, raw: &LoadedRaw, lens: &LensCorrectionState) {
        let mut previous = None;
        for state in self
            .undo
            .iter_mut()
            .chain(std::iter::once(&mut self.current))
            .chain(self.redo.iter_mut().rev())
        {
            raw.settle_detail(&mut state.exposure);
            state.exposure.white_balance = raw.resolve_white_balance(state.exposure.white_balance);
            if state.lens.source == LensSource::Automatic {
                state.lens = LensEditState::from_saved(lens.settled(state.lens.to_saved()));
            }
            if let Some(before) = previous {
                state.step = EditStep::between(before, state, Some(raw));
            }
            previous = Some(&*state);
        }
    }

    fn stack(states: Vec<EditState>, current: &EditSnapshot) -> VecDeque<EditSnapshot> {
        let mut stack = VecDeque::with_capacity(states.len());
        for state in states {
            let mut snapshot = EditSnapshot::from_saved(state);
            let nearer = stack.front().unwrap_or(current);
            if !Arc::ptr_eq(&snapshot.masks, &nearer.masks) && snapshot.masks == nearer.masks {
                snapshot.masks = Arc::clone(&nearer.masks);
            }
            if !Arc::ptr_eq(&snapshot.remove, &nearer.remove) && snapshot.remove == nearer.remove {
                snapshot.remove = Arc::clone(&nearer.remove);
            }
            stack.push_front(snapshot);
        }
        stack
    }
}

impl EditHistory {
    pub(in crate::app) fn for_save(&self, current: &EditState) -> History {
        let capture = |stack: &VecDeque<EditSnapshot>| {
            stack
                .iter()
                .rev()
                .map(|state| {
                    state.to_saved(current.camera_profile.clone(), current.ai_masks_need_update)
                })
                .collect()
        };
        History {
            undo: capture(&self.undo),
            redo: capture(&self.redo),
        }
    }

    /// Install after reset: the live state already has the resolved lens,
    /// camera look and range sources prepared while opening this photo.
    pub(in crate::app) fn install_saved(&mut self, restored: Box<RestoredHistory>) {
        let RestoredHistory {
            mut undo,
            current,
            mut redo,
        } = *restored;
        for state in undo.iter_mut().chain(&mut redo) {
            if Arc::ptr_eq(&state.masks, &current.masks) {
                state.masks = Arc::clone(&self.current.masks);
            }
            if Arc::ptr_eq(&state.remove, &current.remove) {
                state.remove = Arc::clone(&self.current.remove);
            }
            state.id = super::EditStepId(self.next_id);
            self.next_id = self.next_id.wrapping_add(1);
        }
        self.current.step = current.step;
        self.undo = undo;
        self.redo = redo;
    }
}
