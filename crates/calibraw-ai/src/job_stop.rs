//! Stopping the AI job on this thread while it waits for something that does
//! not look at the job's cancellation flag itself: ONNX Runtime loading or
//! running a model, which takes seconds to minutes, and another job's model
//! session.
//!
//! `spawn_job` sets the job's flag for its thread (`JobStop::begin`), so the
//! placement and slot code below a model's feature code needs no flag passed
//! to it. Outside a job nothing stops.

use anyhow::Result;
use std::cell::RefCell;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError},
    Arc, Mutex, MutexGuard, TryLockError,
};
use std::time::Duration;

/// How often a wait looks at the flag, which the UI only sets.
const POLL: Duration = Duration::from_millis(20);

struct Job {
    cancellation: Arc<AtomicBool>,
    /// The error the cancelled job ends with (`JobKind::cancelled`).
    cancelled: &'static str,
}

thread_local! {
    /// `None` outside a job.
    static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
}

/// Sets the flag of the job on this thread while it lives.
pub(crate) struct JobStop(());

impl JobStop {
    pub(crate) fn begin(cancellation: Arc<AtomicBool>, cancelled: &'static str) -> Self {
        JOB.set(Some(Job {
            cancellation,
            cancelled,
        }));
        Self(())
    }
}

impl Drop for JobStop {
    fn drop(&mut self) {
        JOB.set(None);
    }
}

/// Fails with the job's cancellation error once the job on this thread is
/// cancelled.
pub(crate) fn ensure_running() -> Result<()> {
    JOB.with_borrow(|job| match job {
        Some(job) if job.cancellation.load(Ordering::Acquire) => {
            Err(anyhow::anyhow!("{}", job.cancelled))
        }
        _ => Ok(()),
    })
}

/// Locks `mutex`, which another job may hold for minutes, giving up once the
/// job on this thread is cancelled. A poisoned lock is taken as it is.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    loop {
        ensure_running()?;
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(POLL),
        }
    }
}

/// Runs `work` and calls `stop` from another thread once the job on this
/// thread is cancelled, again every `POLL` until `work` returns: `work` may
/// not have started what `stop` ends when it is first called. What `work`
/// returns after that is its own; ask `ensure_running` whether the job goes on.
pub(crate) fn stoppable<T>(stop: impl Fn() + Send, work: impl FnOnce() -> T) -> T {
    let Some(cancellation) =
        JOB.with_borrow(|job| job.as_ref().map(|job| Arc::clone(&job.cancellation)))
    else {
        return work();
    };
    std::thread::scope(|scope| {
        // Dropped when `work` returns or panics, which ends the watcher at once.
        let (_working, returned) = mpsc::channel::<()>();
        let watcher = std::thread::Builder::new()
            .name("calibraw-ai-stop".to_owned())
            .spawn_scoped(scope, move || {
                while returned.recv_timeout(POLL) == Err(RecvTimeoutError::Timeout) {
                    if cancellation.load(Ordering::Acquire) {
                        stop();
                    }
                }
            });
        if let Err(error) = watcher {
            log::warn!("an AI step cannot be cancelled while it runs: {error}");
        }
        work()
    })
}
