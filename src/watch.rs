//! Stopping a render that nobody waits for any more: it timed out, the
//! client cancelled it, or another of its files failed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};

/// One render's stop signal, shared by every thread working on it.
#[derive(Debug, Clone, Default)]
pub struct Watch {
    stopped: Arc<AtomicBool>,
}

impl Watch {
    /// Tells the render to stop: no new file or frame starts, and its
    /// ffmpeg is killed.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// Whether [`Watch::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Called before each file and frame.
    ///
    /// # Errors
    /// Once it's stopped.
    pub fn check(&self) -> Result<()> {
        if self.is_stopped() {
            bail!("stopped");
        }
        Ok(())
    }
}

/// Stops its render when dropped: when the render returns, or is dropped
/// itself, whatever is still drawing for it has no use.
pub(crate) struct StopOnDrop(pub(crate) Watch);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}
