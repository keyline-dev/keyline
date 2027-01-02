//! Decoded images, shared by every render, preview, check and animation: a
//! photo used at six sizes, or checked after each of ten edits, decodes
//! once. Its pixels go in a file ([`files`]) that every keyline process on the
//! machine maps into memory, now and after a restart; the system decides how
//! much of it stays there. The images in use are held here, since what Skia
//! makes of one, its smaller copies and its copy on the GPU, lasts as long as
//! that image does. The least recently used go first, by bytes.

mod files;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Error, Result, anyhow};
use moka::policy::EvictionPolicy;
use moka::sync::Cache;
use skia_safe::{Data, Image, graphics};

use files::Files;

/// How long an image may go undrawn before its memory is freed. Mapping its
/// file again takes under a millisecond, its smaller copies about ten.
const IDLE: Duration = Duration::from_secs(600);

/// Where decoded images are kept, and how many.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `--photo-cache`: MB of memory for them; 0 keeps none.
    pub memory_mb: usize,
    /// `--photo-cache-dir`: the folder of their pixel files. `None`: they
    /// stay in this process's memory.
    pub dir: Option<PathBuf>,
}

impl Default for Settings {
    /// 512 MB, which holds some thirty 12-megapixel photos with pixel files,
    /// eight without; no folder.
    fn default() -> Self {
        Settings {
            memory_mb: 512,
            dir: None,
        }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
static PHOTOS: OnceLock<Photos> = OnceLock::new();

/// Sets where decoded images are kept, once, at startup; calls after the
/// first render are ignored.
pub fn configure(settings: Settings) {
    let _ = SETTINGS.set(settings);
}

fn settings() -> &'static Settings {
    SETTINGS.get_or_init(|| Settings {
        // Unit tests draw from files too, in a folder of their own.
        dir: cfg!(test).then(|| {
            let name = format!("keyline-unit-photos-{}", std::process::id());
            std::env::temp_dir().join(name)
        }),
        ..Settings::default()
    })
}

/// Every render's cache. Lives as long as the process.
pub(crate) fn shared() -> &'static Photos {
    PHOTOS.get_or_init(|| {
        // Skia keeps every image's smaller copies in one cache, of 32 MB: one
        // 24-megapixel photo's. With two photos it made them at each draw.
        let room = graphics::resource_cache_total_bytes_limit().max(memory_bytes());
        graphics::set_resource_cache_total_bytes_limit(room);
        Photos::new(settings(), IDLE)
    })
}

/// How many bytes of decoded images are kept.
pub(crate) fn memory_bytes() -> usize {
    settings().memory_mb.saturating_mul(1 << 20)
}

/// What a kept image is: a file's content, and what was made of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    /// Lowercase hex, 64 digits: it names a file.
    sha256: String,
    made: Made,
}

impl Key {
    /// `None` when `sha256` isn't a hash, as in a scene written by hand:
    /// then it can't stand for the content, and nothing is kept.
    pub(crate) fn new(sha256: &str, made: Made) -> Option<Self> {
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        (sha256.len() == 64 && sha256.bytes().all(hex)).then(|| Key {
            sha256: sha256.to_owned(),
            made,
        })
    }
}

/// What an image was made of its file.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Made {
    /// A photo's pixels, or a look's strip.
    Decoded,
    /// An SVG at this pixel size.
    Raster(u32, u32),
    /// The image `from` px big, shrunk to the `width` it's drawn at and
    /// sharpened `by`; both as a float's bits.
    Sharpened {
        from: (i32, i32),
        width: u32,
        by: u32,
    },
}

/// An image ready to draw.
#[derive(Clone)]
struct Held {
    image: Image,
    /// The mapped file its pixels are in; `None`: they're in memory.
    file: Option<Data>,
}

impl Held {
    /// The KB it takes from this process's memory: the smaller copies Skia
    /// draws it from when it's shrunk, a third of its pixels, and the pixels,
    /// unless they're in a file, where the system can drop them and read them
    /// again.
    fn kb(&self) -> u32 {
        let pixels = self.image.image_info().compute_min_byte_size();
        let all = pixels / 3 + if self.file.is_some() { 0 } else { pixels };
        u32::try_from(all.div_ceil(1024)).unwrap_or(u32::MAX)
    }
}

/// A bounded cache of decoded images.
pub(crate) struct Photos {
    files: Option<Files>,
    held: Cache<Key, Held>,
    idle: Duration,
    /// Whether a thread is waiting to free what goes unused.
    sweeping: Arc<AtomicBool>,
}

impl Photos {
    fn new(settings: &Settings, idle: Duration) -> Self {
        Photos {
            files: settings.dir.clone().map(Files::new),
            held: Cache::builder()
                .max_capacity(settings.memory_mb.saturating_mul(1024) as u64)
                .weigher(|_, held: &Held| held.kb())
                .time_to_idle(idle)
                .eviction_policy(EvictionPolicy::lru())
                .build(),
            idle,
            sweeping: Arc::default(),
        }
    }

    /// The image for `key`, from `decode` unless it's held or has a file.
    /// Threads wanting the same one wait for a single decode, and others don't.
    /// An image bigger than the whole cache is returned but not held.
    ///
    /// # Errors
    /// `decode`'s; nothing is kept, so the next call tries again.
    pub(crate) fn get(&self, key: &Key, decode: impl FnOnce() -> Result<Image>) -> Result<Image> {
        let mut loaded = false;
        let held = self.held.try_get_with_by_ref(key, || {
            loaded = true;
            self.load(key, decode)
        });
        if loaded {
            // Makes room now, not at some later call.
            self.held.run_pending_tasks();
            self.sweep();
        }
        // Whoever waited for a decode that failed shares its error.
        held.map(|held| held.image)
            .map_err(|e: Arc<Error>| Arc::try_unwrap(e).unwrap_or_else(|e| anyhow!("{e:#}")))
    }

    /// The image from its file, else from `decode`, which fills the file for
    /// next time.
    fn load(&self, key: &Key, decode: impl FnOnce() -> Result<Image>) -> Result<Held> {
        if let Some(mapped) = self.files.as_ref().and_then(|f| f.open(key)) {
            return Ok(mapped);
        }
        let image = decode()?;
        let mapped = self.files.as_ref().and_then(|f| f.put(key, &image));
        Ok(mapped.unwrap_or(Held { image, file: None }))
    }

    /// Frees what goes unused, on a thread of its own that ends when nothing
    /// is held: the cache itself only does so when it's used.
    fn sweep(&self) {
        if self.sweeping.swap(true, Ordering::AcqRel) {
            return;
        }
        let (held, sweeping, idle) = (self.held.clone(), Arc::clone(&self.sweeping), self.idle);
        let sweep = move || {
            loop {
                while held.entry_count() > 0 {
                    std::thread::sleep(idle);
                    held.run_pending_tasks();
                }
                // Skia frees a gone image's smaller copies at its next draw,
                // which may not come.
                graphics::purge_resource_cache();
                sweeping.store(false, Ordering::Release);
                // One held since the count was read is this thread's too.
                if held.entry_count() == 0 || sweeping.swap(true, Ordering::AcqRel) {
                    return;
                }
            }
        };
        let thread = std::thread::Builder::new().name("photos-idle".into());
        if thread.spawn(sweep).is_err() {
            self.sweeping.store(false, Ordering::Release);
        }
    }

    /// The mapped file whose memory `key`'s image is drawn from.
    #[cfg(test)]
    pub(crate) fn mapped(&self, key: &Key) -> Option<Data> {
        self.held.get(key)?.file
    }
}

#[cfg(test)]
mod tests;
