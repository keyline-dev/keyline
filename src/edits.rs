//! One edit of a design at a time, in this process and across others: an
//! edit loads the scene, changes it and saves it, and of two doing that at
//! once, one would be lost. Reading a design needs no turn, since saves are
//! atomic.

use std::fs::File;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::store::{lock_file, sha256_hex};

/// Designs share this many locks, by name, so their files never pile up. Two
/// that share one wait for each other's edits, a millisecond or so each.
const LOCKS: usize = 64;

/// The locks of one data directory.
pub(crate) struct Edits {
    dir: PathBuf,
    here: [Mutex<()>; LOCKS],
}

/// Held for the length of one edit.
pub(crate) struct Turn<'a> {
    // Dropped first: the next one here may then lock the file at once.
    _file: Option<File>,
    _here: MutexGuard<'a, ()>,
}

impl Edits {
    /// Locks kept as files in `dir`.
    pub(crate) fn new(dir: PathBuf) -> Self {
        Edits {
            dir,
            here: [const { Mutex::new(()) }; LOCKS],
        }
    }

    /// Waits until no one else is editing design `id`. On a disk without
    /// locks, only this process's edits wait.
    pub(crate) fn turn(&self, id: &str) -> Turn<'_> {
        let lock = usize::from_str_radix(&sha256_hex(id.as_bytes())[..4], 16).unwrap_or(0) % LOCKS;
        let here = self.here[lock]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let file = self.file(lock).filter(|f| f.lock().is_ok());
        Turn {
            _file: file,
            _here: here,
        }
    }

    fn file(&self, lock: usize) -> Option<File> {
        std::fs::create_dir_all(&self.dir).ok()?;
        lock_file(&self.dir.join(format!("{lock:02}"))).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    /// Whether `second` waits for its turn at `id` while `first` has one at
    /// "ad". One that isn't held up gets a busy machine's time to start.
    fn waits(first: &Edits, second: &Edits, id: &str) -> bool {
        let patience = Duration::from_millis(if id == "ad" { 300 } else { 20_000 });
        let turn = first.turn("ad");
        let (done, got) = channel();
        std::thread::scope(|s| {
            s.spawn(move || {
                let _turn = second.turn(id);
                done.send(()).unwrap();
            });
            let waited = got.recv_timeout(patience).is_err();
            drop(turn);
            if waited {
                got.recv_timeout(Duration::from_secs(20))
                    .expect("its turn comes");
            }
            waited
        })
    }

    #[test]
    fn one_design_is_edited_by_one_at_a_time_and_others_go_on() {
        let dir = tempfile::tempdir().unwrap();
        // Two on one folder, as two processes are.
        let (here, there) = [(); 2]
            .map(|()| Edits::new(dir.path().join("locks")))
            .into();
        assert!(waits(&here, &here, "ad") && waits(&here, &there, "ad"));
        assert!(!waits(&here, &here, "other") && !waits(&here, &there, "other"));
    }

    #[test]
    fn without_a_folder_for_locks_this_process_still_takes_turns() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("locks"), b"").unwrap();
        let edits = Edits::new(dir.path().join("locks"));
        assert!(waits(&edits, &edits, "ad") && !waits(&edits, &edits, "other"));
    }
}
