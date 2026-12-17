//! Wakes the UI from a thread that queued something for it: the macOS menu
//! bar and the queue of open requests.

use std::sync::{Mutex, PoisonError};

type Wake = Box<dyn Fn() + Send + Sync>;

static WAKE_UI: Mutex<Option<Wake>> = Mutex::new(None);

/// Sets what [`wake`] calls, or `None` to wake nothing.
pub(super) fn set(wake: Option<Wake>) {
    *WAKE_UI.lock().unwrap_or_else(PoisonError::into_inner) = wake;
}

/// Asks for a frame, if a UI is attached.
pub(super) fn wake() {
    if let Some(wake) = WAKE_UI
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        wake();
    }
}
