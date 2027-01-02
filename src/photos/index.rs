//! Which pixel files there are, and which go when they take too much disk.
//!
//! Any process may add a file or read one; one at a time deletes them. What
//! each knows is its own, so the one deleting looks at the folder first. A
//! file's modification time says when any process last used it.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use moka::notification::RemovalCause;
use moka::sync::Cache;

use super::files::{FINISHED, UNFINISHED};
use super::{Counts, Settings};

/// How old a file's time may get before another use renews it.
const RENEW: Duration = Duration::from_secs(600);

/// The pixel files of one folder.
pub(super) struct Index {
    dir: PathBuf,
    cap_kb: u64,
    idle: Duration,
    known: Cache<String, Known>,
    /// Files evicted and not deleted yet: another process was deleting, or
    /// has the file mapped, which Windows refuses to delete.
    out: Arc<Mutex<Vec<String>>>,
    counts: Arc<Counts>,
}

#[derive(Clone)]
struct Known {
    kb: u32,
    used: SystemTime,
    /// Its file's time, which may lag behind by [`RENEW`].
    noted: SystemTime,
}

fn kb(bytes: u64) -> u32 {
    u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX)
}

impl Index {
    /// The files in `dir`, those too many or too old deleted.
    pub(super) fn new(dir: PathBuf, settings: &Settings, counts: Arc<Counts>) -> Self {
        let out = Arc::<Mutex<Vec<String>>>::default();
        let evicted = Arc::clone(&out);
        let cap_kb = settings.disk_mb.saturating_mul(1024);
        let index = Index {
            known: Cache::builder()
                .max_capacity(cap_kb)
                .weigher(|_, known: &Known| known.kb)
                .eviction_policy(settings.policy.into())
                .eviction_listener(move |name: Arc<String>, _, cause| {
                    if cause == RemovalCause::Size {
                        lock(&evicted).push(name.to_string());
                    }
                })
                .build(),
            dir,
            cap_kb,
            idle: settings.idle,
            out,
            counts,
        };
        index.tidy();
        index
    }

    /// Whether a file of `bytes` could stay.
    pub(super) fn fits(&self, bytes: usize) -> bool {
        u64::from(kb(bytes as u64)) <= self.cap_kb
    }

    /// Notes that `name` is being used; `bytes` is its size.
    pub(super) fn used(&self, name: &str, bytes: usize) {
        let now = SystemTime::now();
        // Looking it up is what counts it as used often.
        let noted = self.known.get(name).map(|known| known.noted);
        let fresh = |noted: &SystemTime| now.duration_since(*noted).is_ok_and(|age| age < RENEW);
        if let Some(noted) = noted.filter(fresh) {
            return self.know(name, bytes as u64, now, noted);
        }
        // Only its time: what's in it never changes.
        let file = OpenOptions::new().append(true).open(self.dir.join(name));
        if file.and_then(|f| f.set_modified(now)).is_ok() {
            self.know(name, bytes as u64, now, now);
        }
    }

    /// Notes the new file `name`, and makes room for it.
    pub(super) fn added(&self, name: &str, bytes: usize) {
        lock(&self.out).retain(|n| n != name);
        let now = SystemTime::now();
        self.know(name, bytes as u64, now, now);
        self.tidy();
    }

    /// Notes that `name` was deleted.
    pub(super) fn forget(&self, name: &str) {
        self.known.invalidate(name);
    }

    /// The disk space the files take, as far as this process knows.
    pub(super) fn bytes(&self) -> u64 {
        self.known.weighted_size() * 1024
    }

    fn know(&self, name: &str, bytes: u64, used: SystemTime, noted: SystemTime) {
        let kb = kb(bytes);
        let known = Known { kb, used, noted };
        self.known.insert(name.to_owned(), known);
    }

    /// Looks at the folder again and deletes what's unfinished, unused for too
    /// long, or too much, unless another process is at it.
    fn tidy(&self) {
        let turn = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("lock"));
        // Without locks on this disk, two may delete at once: a file is then
        // already gone for one of them.
        if let Ok(Err(TryLockError::WouldBlock)) = turn.as_ref().map(File::try_lock) {
            return;
        }
        // By listing, not looking up, which would count as a use of each; and
        // before the folder, so a file added meanwhile isn't taken for gone.
        let known: HashMap<_, _> = self.known.iter().collect();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let now = SystemTime::now();
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(UNFINISHED) {
                // Its writer holds its lock for as long as it lives.
                let orphan = File::open(entry.path()).is_ok_and(|f| f.try_lock().is_ok());
                if orphan {
                    let _ = std::fs::remove_file(entry.path());
                }
            } else if name.ends_with(FINISHED)
                && let Ok(about) = entry.metadata()
                && let Ok(used) = about.modified()
            {
                found.push((used, name, about.len()));
            }
        }
        let mut files = Vec::new();
        for (noted, name, bytes) in found {
            if now.duration_since(noted).is_ok_and(|age| age > self.idle) {
                if self.delete(&name) {
                    self.counts.idle.add(1);
                }
            } else if !lock(&self.out).contains(&name) {
                let used = known.get(&name).map_or(noted, |k| k.used.max(noted));
                files.push((used, noted, name, bytes));
            }
        }
        // With files new here, or used since by another process, all are
        // ranked again: the last used is the last to go.
        let news = |(_, noted, name, _): &(_, SystemTime, String, _)| {
            known.get(name).is_none_or(|k| k.noted < *noted)
        };
        if files.iter().any(news) {
            files.sort();
            for (used, noted, name, bytes) in &files {
                self.know(name, *bytes, *used, *noted);
            }
        }
        let names: HashSet<_> = files.iter().map(|(_, _, name, _)| name).collect();
        for name in known.keys().filter(|n| !names.contains(&***n)) {
            self.forget(name);
        }
        self.known.run_pending_tasks();
        let out = std::mem::take(&mut *lock(&self.out));
        for name in out {
            if self.delete(&name) {
                self.counts.full.add(1);
            } else {
                lock(&self.out).push(name);
            }
        }
    }

    /// Deletes file `name`; whether it's gone.
    fn delete(&self, name: &str) -> bool {
        self.forget(name);
        match std::fs::remove_file(self.dir.join(name)) {
            Ok(()) => true,
            Err(e) => e.kind() == ErrorKind::NotFound,
        }
    }
}

/// `m` locked; a panic elsewhere leaves nothing half-written to fear.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
