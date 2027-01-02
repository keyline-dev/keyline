//! How much is drawn at once in the whole process (`--jobs`): files, a
//! video's frames and previews all take a turn from one pool, so several
//! renders together use no more cores than one.

use std::sync::{Condvar, LazyLock, Mutex, OnceLock, PoisonError};

static JOBS: OnceLock<usize> = OnceLock::new();

/// Turns to draw: one still, frame or preview each.
static DRAWING: LazyLock<Turns> = LazyLock::new(|| Turns::new(jobs()));

/// Turns for moving files, held while their frames take their own from
/// [`DRAWING`]: a frame never waits for a turn its own file holds.
static MOVING: LazyLock<Turns> = LazyLock::new(|| Turns::new(jobs()));

/// Sets how many things are drawn at once (at least 1), once, at startup.
pub fn limit_jobs(n: usize) {
    let _ = JOBS.set(n.max(1));
}

/// How many things are drawn at once: `--jobs`, else one per core.
pub fn jobs() -> usize {
    *JOBS.get_or_init(|| std::thread::available_parallelism().map_or(4, std::num::NonZero::get))
}

/// Waits for a turn to draw, which lasts until the value drops. Blocks the
/// thread, so never call it on an async one.
pub(crate) fn drawing() -> Turn {
    DRAWING.take()
}

/// Waits for a turn to make a moving file, as [`drawing`].
pub(crate) fn moving() -> Turn {
    MOVING.take()
}

struct Turns {
    left: Mutex<usize>,
    freed: Condvar,
}

/// A turn taken; dropping it lets the next one go.
pub(crate) struct Turn(&'static Turns);

impl Turns {
    fn new(n: usize) -> Self {
        Turns {
            left: Mutex::new(n),
            freed: Condvar::new(),
        }
    }

    fn take(&'static self) -> Turn {
        let left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        let mut left = self
            .freed
            .wait_while(left, |left| *left == 0)
            .unwrap_or_else(PoisonError::into_inner);
        *left -= 1;
        Turn(self)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *self.0.left.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.0.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn no_more_than_the_limit_go_at_once_and_all_go() {
        static TWO: LazyLock<Turns> = LazyLock::new(|| Turns::new(2));
        let (now, most, done) = (
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        );
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let _turn = TWO.take();
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                    done.fetch_add(1, Ordering::SeqCst);
                });
            }
        });
        assert_eq!(done.into_inner(), 8);
        assert!(most.into_inner() <= 2);
    }

    #[test]
    fn a_panic_gives_its_turn_back() {
        static ONE: LazyLock<Turns> = LazyLock::new(|| Turns::new(1));
        let panicked = std::thread::spawn(|| {
            let _turn = ONE.take();
            panic!("while drawing");
        });
        assert!(panicked.join().is_err());
        drop(ONE.take());
    }
}
