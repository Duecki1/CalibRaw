//! Handing an export's work from one thread to the next: the GPU side renders the next band
//! while the rows before it are sharpened and colour-encoded, and those rows are compressed while
//! the next ones are encoded.

use super::*;

/// The sending side of a [`hand_off`] queue.
pub(super) struct Handoff<T> {
    sender: mpsc::SyncSender<T>,
    /// Whether a send found the receiving thread stopped.
    refused: AtomicBool,
    receiver_name: &'static str,
}

impl<T: Send> Handoff<T> {
    /// Queues `item` for the receiving thread, waiting while the queue is full. Fails once that
    /// thread has stopped.
    pub(super) fn send(&self, item: T) -> Result<()> {
        self.sender.send(item).map_err(|_| {
            self.refused.store(true, Ordering::Relaxed);
            anyhow::anyhow!("the export's {} thread stopped", self.receiver_name)
        })
    }
}

/// Runs `produce` on this thread and `consume` on a thread of its own, named `name`. `consume`
/// receives, in order, what `produce` sends through its [`Handoff`]; they end when `produce`
/// returns. At most `depth` items wait between the two besides the one `consume` holds, so
/// with a `depth` of 0 the producer holds the next item until `consume` takes it.
///
/// Returns `consume`'s result, or the failure that stopped the work: `consume`'s when it
/// stopped taking items, since `produce` then fails for that reason, and otherwise
/// `produce`'s.
pub(super) fn hand_off<T: Send, R: Send>(
    name: &'static str,
    depth: usize,
    produce: impl FnOnce(&Handoff<T>) -> Result<()>,
    consume: impl FnOnce(mpsc::IntoIter<T>) -> Result<R> + Send,
) -> Result<R> {
    let (sender, receiver) = mpsc::sync_channel(depth);
    std::thread::scope(|scope| {
        let consumer = std::thread::Builder::new()
            .name(format!("calibraw-export-{name}"))
            .spawn_scoped(scope, move || consume(receiver.into_iter()))
            .with_context(|| format!("start the export's {name} thread"))?;
        let handoff = Handoff {
            sender,
            refused: AtomicBool::new(false),
            receiver_name: name,
        };
        let produced = produce(&handoff);
        // Dropping the sender ends the consumer's items; after a failure it handles only those
        // it was sent.
        let Handoff {
            sender, refused, ..
        } = handoff;
        drop(sender);
        let refused = refused.into_inner();
        let consumed = consumer
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the export's {name} thread panicked")));
        match (produced, consumed) {
            (Err(_), Err(error)) if refused => Err(error),
            (Err(error), _) => Err(error),
            (Ok(()), consumed) => consumed,
        }
    })
}
