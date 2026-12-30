//! Workers that run the jobs the interface wants most, in its order.
//!
//! A thumbnail pool works through a folder. Here the interface says each frame
//! what it wants now, and what it wanted before and no longer does is not
//! started: scrolling or stepping past photos leaves nothing behind to wait
//! for.

use crate::i18n::tr;
use eframe::egui;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// Runs jobs of type `J` on its own threads, which end when it is dropped.
pub(super) struct WantedWorkers<J, R> {
    shared: Arc<Shared<J>>,
    results: mpsc::Receiver<(J, Result<R, String>)>,
}

struct Shared<J> {
    queue: Mutex<Queue<J>>,
    changed: Condvar,
}

struct Queue<J> {
    /// The most wanted first.
    wanted: VecDeque<J>,
    /// Jobs a worker took whose result the interface has not received.
    taken: Vec<J>,
    closed: bool,
}

impl<J> Shared<J> {
    /// The queue. It is locked only to look at it or change it, never while a
    /// job runs, so the interface does not wait for one.
    fn queue(&self) -> MutexGuard<'_, Queue<J>> {
        // Every change leaves the queue consistent, so a poisoned lock is usable.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<J, R> WantedWorkers<J, R>
where
    J: Clone + PartialEq + Send + 'static,
    R: Send + 'static,
{
    /// Starts `count` threads named `name`, which `run` a job at a time.
    pub(super) fn start(
        name: &str,
        count: usize,
        repaint: &egui::Context,
        run: impl Fn(&J) -> Result<R, String> + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                wanted: VecDeque::new(),
                taken: Vec::new(),
                closed: false,
            }),
            changed: Condvar::new(),
        });
        let run = Arc::new(run);
        // A result waits in its worker until the interface has received the
        // ones before it, which bounds how many are held.
        let (sender, results) = mpsc::sync_channel(count.max(1));
        for index in 0..count.max(1) {
            let shared = Arc::clone(&shared);
            let run = Arc::clone(&run);
            let sender = sender.clone();
            let repaint = repaint.clone();
            let spawn = std::thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || {
                    while let Some(job) = take_next(&shared) {
                        // One photo a decoder panics on must not end the
                        // worker the others wait for. The job's own state is
                        // dropped with it.
                        let result =
                            catch_unwind(AssertUnwindSafe(|| run(&job))).unwrap_or_else(|_| {
                                Err(tr("the focus check stopped unexpectedly").to_owned())
                            });
                        if sender.send((job, result)).is_err() {
                            break;
                        }
                        repaint.request_repaint();
                    }
                });
            if let Err(error) = spawn {
                log::warn!("could not start focus worker {index}: {error}");
            }
        }
        Self { shared, results }
    }

    /// Replaces what is wanted, the most wanted first. Jobs already taken go
    /// on and are not started again.
    pub(super) fn want(&self, jobs: Vec<J>) {
        let mut queue = self.shared.queue();
        let wanted: VecDeque<J> = jobs
            .into_iter()
            .filter(|job| !queue.taken.contains(job))
            .collect();
        if queue.wanted == wanted {
            return;
        }
        queue.wanted = wanted;
        drop(queue);
        self.shared.changed.notify_all();
    }

    /// The next finished job and its result.
    pub(super) fn receive(&self) -> Option<(J, Result<R, String>)> {
        let (job, result) = self.results.try_recv().ok()?;
        self.shared.queue().taken.retain(|taken| *taken != job);
        Some((job, result))
    }

    /// Whether a job waits, runs or has a result to receive.
    pub(super) fn busy(&self) -> bool {
        let queue = self.shared.queue();
        !queue.wanted.is_empty() || !queue.taken.is_empty()
    }
}

/// Waits for the most wanted job; `None` once the pool was dropped.
fn take_next<J: Clone>(shared: &Shared<J>) -> Option<J> {
    let mut queue = shared.queue();
    loop {
        if queue.closed {
            return None;
        }
        if let Some(job) = queue.wanted.pop_front() {
            queue.taken.push(job.clone());
            return Some(job);
        }
        queue = shared
            .changed
            .wait(queue)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl<J, R> Drop for WantedWorkers<J, R> {
    fn drop(&mut self) {
        self.shared.queue().closed = true;
        self.shared.changed.notify_all();
    }
}
