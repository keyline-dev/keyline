//! Decoded images, shared by every render, preview, check and animation: a
//! photo used at six sizes, or checked after each of ten edits, decodes
//! once. Its pixels go in a file ([`files`]) that every keyline process on the
//! machine maps into memory, now and after a restart; the system decides how
//! much of it stays there. The images in use are kept here, so Skia can reuse
//! what it made of them, and the least recently used go first, by bytes.

mod files;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::Result;
use skia_safe::{Data, Image};

use files::Files;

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
    /// 512 MB, a dozen 12-megapixel photos, which take 46 MB each decoded;
    /// no folder.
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
    PHOTOS.get_or_init(|| Photos::new(settings()))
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
    /// The bytes it takes from this process's memory: its pixels, unless
    /// they're in a file, where the system can drop them and read them again.
    /// Drawn shrunk, a mapped one still needs its smaller copies, a third.
    fn bytes(&self) -> usize {
        let pixels = self.image.image_info().compute_min_byte_size();
        if self.file.is_some() {
            pixels / 3
        } else {
            pixels
        }
    }
}

/// An image once it's decoded. Whoever decodes it holds the lock, so others
/// wanting it wait for that one instead of decoding their own.
type Slot = Arc<Mutex<Option<Held>>>;

/// A bounded cache of decoded images.
pub(crate) struct Photos {
    cap: usize,
    files: Option<Files>,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    images: HashMap<Key, Entry>,
    /// The sum of the entries' bytes.
    bytes: usize,
    /// Counts lookups, to tell which entry was used last.
    clock: u64,
}

#[derive(Default)]
struct Entry {
    slot: Slot,
    /// What it takes ([`Held::bytes`]); 0 until decoded.
    bytes: usize,
    used: u64,
}

impl Photos {
    fn new(settings: &Settings) -> Self {
        Photos {
            cap: settings.memory_mb.saturating_mul(1 << 20),
            files: settings.dir.clone().map(Files::new),
            kept: Mutex::default(),
        }
    }

    /// The image for `key`, from `decode` unless it's kept in memory or in a
    /// file. An image bigger than the whole cache is returned but not kept in
    /// memory.
    ///
    /// # Errors
    /// `decode`'s; nothing is kept, so the next call tries again.
    pub(crate) fn get(&self, key: &Key, decode: impl FnOnce() -> Result<Image>) -> Result<Image> {
        if self.cap == 0 {
            return Ok(self.load(key, decode)?.image);
        }
        let slot = {
            let mut kept = lock(&self.kept);
            kept.clock += 1;
            let now = kept.clock;
            let entry = kept.images.entry(key.clone()).or_default();
            entry.used = now;
            Arc::clone(&entry.slot)
        };
        // Only this image's lock is held while it decodes.
        let mut held = lock(&slot);
        if let Some(held) = &*held {
            return Ok(held.image.clone());
        }
        let loaded = self.load(key, decode);
        if let Ok(loaded) = &loaded {
            *held = Some(loaded.clone());
        }
        drop(held);
        let bytes = loaded.as_ref().map_or(0, Held::bytes);
        self.settle(key, &slot, bytes);
        Ok(loaded?.image)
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

    /// The mapped file whose memory `key`'s image is drawn from.
    #[cfg(test)]
    pub(crate) fn mapped(&self, key: &Key) -> Option<Data> {
        let slot = Arc::clone(&lock(&self.kept).images.get(key)?.slot);
        let held = lock(&slot);
        held.as_ref()?.file.clone()
    }

    /// Counts a slot that was just filled with `bytes` (0: it failed), and
    /// makes room for it.
    fn settle(&self, key: &Key, slot: &Slot, bytes: usize) {
        let mut kept = lock(&self.kept);
        // Gone already, or another's: then there's nothing to count.
        let Some(entry) = kept.images.get_mut(key) else {
            return;
        };
        if !Arc::ptr_eq(&entry.slot, slot) {
            return;
        }
        if bytes == 0 || bytes > self.cap {
            kept.images.remove(key);
            return;
        }
        entry.bytes = bytes;
        kept.bytes += bytes;
        // ponytail: scans every entry per eviction; an ordered index if
        // caches ever hold many thousands of small SVGs.
        while kept.bytes > self.cap {
            let oldest = kept
                .images
                .iter()
                .filter(|(_, e)| e.bytes > 0)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            let Some(gone) = oldest.and_then(|k| kept.images.remove(&k)) else {
                return;
            };
            kept.bytes -= gone.bytes;
        }
    }
}

/// `m` locked; a panic elsewhere leaves nothing half-written to fear.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
