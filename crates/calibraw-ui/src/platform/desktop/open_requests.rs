//! What the system asked CalibRaw to open, waiting for the UI: the paths on
//! the command line, those a later launch handed to this window
//! (`single_instance`), and those macOS sends to the app delegate. One
//! request waits at a time, and a newer one replaces it.

use crate::platform::OpenRequest;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

struct Queue {
    pending: Option<OpenRequest>,
    /// Set once the UI has gone: a request then would never be opened.
    closed: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    pending: None,
    closed: false,
});

/// The program's arguments, read once at start.
pub(super) struct Args {
    /// Files and folders to open, as given.
    pub(super) paths: Vec<PathBuf>,
    /// `--new-window`: run a window of its own even while another runs.
    pub(super) new_window: bool,
}

/// Reads the arguments after the program name: `--new-window`, then paths.
/// Everything after `--` is a path. macOS adds `-psn_<serial>` to programs
/// the Finder starts; it and other options are logged and ignored.
pub(super) fn paths_from_args(args: &[OsString]) -> Args {
    let mut parsed = Args {
        paths: Vec::new(),
        new_window: false,
    };
    let mut options_end = false;
    for arg in args.iter().skip(1) {
        if options_end {
            parsed.paths.push(PathBuf::from(arg));
        } else if arg == "--" {
            options_end = true;
        } else if arg == "--new-window" {
            parsed.new_window = true;
        } else if arg.as_encoded_bytes().starts_with(b"-") {
            log::info!("Ignoring the unknown argument {arg:?}");
        } else {
            parsed.paths.push(PathBuf::from(arg));
        }
    }
    parsed
}

/// Queues `paths` for the UI and wakes it: the first one, as a photo or a
/// folder, since CalibRaw opens one photo at a time; no paths only bring the
/// window forward. Relative paths resolve against this process's working
/// directory. `false` once the UI has gone, so the sender can open the
/// paths itself.
pub(super) fn push_paths(paths: &[PathBuf]) -> bool {
    let request = match paths.split_first() {
        None => OpenRequest::Activate,
        Some((first, rest)) => {
            if !rest.is_empty() {
                log::info!(
                    "Opening {first:?}; CalibRaw opens one photo at a time, so {} more are ignored",
                    rest.len()
                );
            }
            match std::path::absolute(first) {
                Ok(path) => classify(path),
                Err(error) => {
                    log::warn!("Cannot open {first:?}: {error}");
                    OpenRequest::Activate
                }
            }
        }
    };
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    if queue.closed {
        return false;
    }
    match (&queue.pending, &request) {
        (Some(_), OpenRequest::Activate) => {}
        (Some(replaced), _) => {
            log::info!("{request:?} replaces {replaced:?}, which was not opened yet");
            queue.pending = Some(request);
        }
        (None, _) => queue.pending = Some(request),
    }
    drop(queue);
    super::ui_wake::wake();
    true
}

/// A directory opens in Library; a file in Develop, unless edits cannot be
/// saved beside it.
fn classify(path: PathBuf) -> OpenRequest {
    if path.is_dir() {
        OpenRequest::Folder(path)
    } else if super::portal::is_document_portal_path(&path) {
        OpenRequest::PhotoNeedsFolder(path)
    } else {
        OpenRequest::Photo(path)
    }
}

pub(super) fn has_pending() -> bool {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pending
        .is_some()
}

pub(super) fn take() -> Option<OpenRequest> {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pending
        .take()
}

/// Refuses requests from now on; the UI is going away.
pub(super) fn close() {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
}
