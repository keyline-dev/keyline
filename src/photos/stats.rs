//! What the cache did: for benchmarks and `--photo-cache-stats`, never for
//! the agent.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A number that only grows.
#[derive(Default)]
pub(super) struct Count(AtomicU64);

impl Count {
    pub(super) fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    /// Adds a time, in microseconds.
    pub(super) fn add_time(&self, t: Duration) {
        self.add(u64::try_from(t.as_micros()).unwrap_or(u64::MAX));
    }

    fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// The counts behind [`Stats`].
#[derive(Default)]
pub(super) struct Counts {
    pub(super) hits: Count,
    pub(super) misses: Count,
    pub(super) maps: Count,
    pub(super) map_us: Count,
    pub(super) decodes: Count,
    pub(super) decode_us: Count,
    pub(super) full: Count,
    pub(super) idle: Count,
    pub(super) damaged: Count,
}

/// What the photo cache has done since the process started, and what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Images found held in memory.
    pub hits: u64,
    /// Images that weren't: each was mapped from its file or decoded.
    pub misses: u64,
    /// Files mapped, among them those just written.
    pub maps: u64,
    /// The time that took.
    pub map_time: Duration,
    /// Images decoded, rasterized or sharpened.
    pub decodes: u64,
    /// The time that took, without writing their files.
    pub decode_time: Duration,
    /// Files deleted to make room.
    pub evicted_full: u64,
    /// Files deleted for going unused.
    pub evicted_idle: u64,
    /// Files deleted for being damaged.
    pub evicted_damaged: u64,
    /// Bytes of disk the files take.
    pub disk_bytes: u64,
    /// Bytes of memory counted for the images held: their smaller copies,
    /// and the pixels of those without a file.
    pub held_bytes: u64,
    /// Bytes on the GPU, mostly its own copies of the photos it drew.
    pub gpu_bytes: u64,
}

impl Counts {
    /// These counts; what's held is the caller's to fill in.
    pub(super) fn read(&self) -> Stats {
        Stats {
            hits: self.hits.get(),
            misses: self.misses.get(),
            maps: self.maps.get(),
            map_time: Duration::from_micros(self.map_us.get()),
            decodes: self.decodes.get(),
            decode_time: Duration::from_micros(self.decode_us.get()),
            evicted_full: self.full.get(),
            evicted_idle: self.idle.get(),
            evicted_damaged: self.damaged.get(),
            ..Stats::default()
        }
    }
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = |t: Duration| t.as_secs_f64() * 1000.0;
        let mb = |bytes: u64| bytes.div_ceil(1 << 20);
        write!(
            f,
            "photo cache: {} hits, {} misses, {} decodes ({:.0} ms), {} maps ({:.1} ms), \
             evicted {} full {} idle {} damaged, {} MB on disk, {} MB held, {} MB on the GPU",
            self.hits,
            self.misses,
            self.decodes,
            ms(self.decode_time),
            self.maps,
            ms(self.map_time),
            self.evicted_full,
            self.evicted_idle,
            self.evicted_damaged,
            mb(self.disk_bytes),
            mb(self.held_bytes),
            mb(self.gpu_bytes),
        )
    }
}
