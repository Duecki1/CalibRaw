//! Scratch memory the parallel jobs of a pass hand on to each other.

use std::sync::{Mutex, PoisonError};

/// Scratch values for the jobs of a parallel pass, never more than run at the
/// same time. Rayon's `*_init` adapters make one whenever work is split
/// between threads instead, which can be once per job, and memory a pass
/// touches for the first time is mapped page by page. On a phone that costs
/// more than many of the passes themselves.
pub(crate) struct ScratchPool<T> {
    idle: Mutex<Vec<T>>,
}

impl<T> ScratchPool<T> {
    pub(crate) const fn new() -> Self {
        Self {
            idle: Mutex::new(Vec::new()),
        }
    }

    /// Runs `job` with an idle value, or with a `new` one when all are in
    /// use. The value holds whatever the job before left in it.
    pub(crate) fn with<R>(&self, new: impl FnOnce() -> T, job: impl FnOnce(&mut T) -> R) -> R {
        // A job runs without the lock, so a panicking one cannot leave the list half changed.
        let idle = || self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = idle().pop();
        let mut scratch = kept.unwrap_or_else(new);
        let result = job(&mut scratch);
        idle().push(scratch);
        result
    }
}
