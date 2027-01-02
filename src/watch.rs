//! A render seen from outside: how far it is, and stopping it when nobody
//! waits for it any more (it timed out, the client cancelled it, or another
//! of its files failed).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use anyhow::{Result, bail};

/// One file's share of the progress, in parts.
const FILE: u32 = 1000;

/// One render's progress and stop signal, shared by every thread working on
/// it. Each file has its own, from [`Watch::file`].
#[derive(Debug, Default)]
pub struct Watch {
    shared: Arc<Shared>,
    /// How much of this file is done, of [`FILE`].
    reached: AtomicU32,
}

#[derive(Debug, Default)]
struct Shared {
    stopped: AtomicBool,
    /// The files' `reached`, added up.
    done: AtomicU64,
}

impl Watch {
    /// The same render, for one more of its files.
    #[must_use]
    pub fn file(&self) -> Watch {
        Watch {
            shared: Arc::clone(&self.shared),
            reached: AtomicU32::new(0),
        }
    }

    /// Tells the render to stop: no new file or frame starts, and its
    /// ffmpeg is killed.
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }

    /// Whether [`Watch::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Relaxed)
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

    /// This file is `share` done (0–1). Never goes back: a video encoded
    /// again to fit `maxKB` stays where it was until it's past it.
    pub fn reach(&self, share: f32) {
        let now = (share.clamp(0.0, 1.0) * FILE as f32) as u32;
        let before = self.reached.fetch_max(now, Ordering::Relaxed);
        let more = now.saturating_sub(before);
        self.shared.done.fetch_add(more.into(), Ordering::Relaxed);
    }

    /// Files done so far, a file in the works counted by its share.
    pub fn files_done(&self) -> f64 {
        self.shared.done.load(Ordering::Relaxed) as f64 / f64::from(FILE)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_adds_up_over_files_and_never_goes_back() {
        let render = Watch::default();
        let (a, b) = (render.file(), render.file());
        a.reach(0.5);
        b.reach(1.0);
        assert_eq!(render.files_done(), 1.5);
        a.reach(0.1);
        assert_eq!(render.files_done(), 1.5, "encoded again");
        a.reach(2.0);
        assert_eq!(render.files_done(), 2.0);
    }

    #[test]
    fn stopping_a_render_stops_every_file() {
        let render = Watch::default();
        let file = render.file();
        assert!(file.check().is_ok());
        drop(StopOnDrop(render));
        assert!(file.check().is_err());
    }
}
