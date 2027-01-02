//! The events waiting to leave. A tool call only ever adds to it.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use keyline_mcp::telemetry::Event;
use tokio::sync::Notify;
use tokio::time::{Instant, timeout_at};

use super::otlp::Stamped;

/// The most events that wait; the oldest go first.
const ROOM: usize = 1000;
/// The most events in one batch.
pub(super) const BATCH: usize = 50;

#[derive(Default)]
pub(super) struct Queue {
    waiting: Mutex<Waiting>,
    changed: Notify,
}

#[derive(Default)]
struct Waiting {
    events: VecDeque<Stamped>,
    closed: bool,
}

impl Queue {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `event`, in place of the oldest when there's no room.
    pub(super) fn push(&self, event: Event) {
        let mut w = self.waiting();
        if w.events.len() == ROOM {
            w.events.pop_front();
        }
        w.events.push_back((SystemTime::now(), event));
        drop(w);
        self.changed.notify_one();
    }

    /// Nothing more comes: what's left goes out at once.
    pub(super) fn close(&self) {
        self.waiting().closed = true;
        self.changed.notify_one();
    }

    /// The next batch: full, or what came within `linger` of its first
    /// event. `None` once the queue is closed and empty.
    pub(super) async fn batch(&self, linger: Duration) -> Option<Vec<Stamped>> {
        let mut due = None;
        loop {
            {
                let mut w = self.waiting();
                let n = w.events.len().min(BATCH);
                let late = due.is_some_and(|d| Instant::now() >= d);
                if n > 0 && (n == BATCH || late || w.closed) {
                    return Some(w.events.drain(..n).collect());
                }
                if w.closed {
                    return None;
                }
                if n > 0 {
                    due.get_or_insert_with(|| Instant::now() + linger);
                }
            }
            let changed = self.changed.notified();
            match due {
                // Late or changed, the queue is looked at again.
                Some(due) => drop(timeout_at(due, changed).await),
                None => changed.await,
            }
        }
    }
}
