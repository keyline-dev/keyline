//! Decoded images, shared by every render, preview, check and animation of
//! the process: a photo used at six sizes, or checked after each of ten
//! edits, decodes once. The least recently used go first, by bytes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::Result;
use skia_safe::Image;

/// What `--photo-cache` is without the flag, in MB: a dozen 12-megapixel
/// photos, which take 46 MB each decoded.
pub const DEFAULT_MB: usize = 512;

static CAP: OnceLock<usize> = OnceLock::new();

/// Every render's cache. Lives as long as the process.
pub(super) static PHOTOS: LazyLock<Photos> = LazyLock::new(|| Photos::new(photo_cache_bytes()));

/// Sets how many MB of decoded images to keep (0: none), once, at startup;
/// calls after the first render are ignored.
pub fn keep_photos(mb: usize) {
    let _ = CAP.set(mb.saturating_mul(1 << 20));
}

/// How many bytes of decoded images are kept.
pub(crate) fn photo_cache_bytes() -> usize {
    *CAP.get_or_init(|| DEFAULT_MB << 20)
}

/// What a kept image is: a file, named by its content's hash, and what was
/// made of it.
pub(super) type Key = (PathBuf, Made);

/// What an image was made of its file.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Made {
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

/// An image once it's decoded. Whoever decodes it holds the lock, so others
/// wanting it wait for that one instead of decoding their own.
type Slot = Arc<Mutex<Option<Image>>>;

/// A bounded cache of decoded images.
pub(super) struct Photos {
    cap: usize,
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
    /// Its pixels' size; 0 until decoded.
    bytes: usize,
    used: u64,
}

impl Photos {
    fn new(cap: usize) -> Self {
        Photos {
            cap,
            kept: Mutex::default(),
        }
    }

    /// The image for `key`, from `decode` unless it's kept. An image bigger
    /// than the whole cache is returned but not kept.
    ///
    /// # Errors
    /// `decode`'s; nothing is kept, so the next call tries again.
    pub(super) fn get(&self, key: &Key, decode: impl FnOnce() -> Result<Image>) -> Result<Image> {
        if self.cap == 0 {
            return decode();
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
        let mut image = lock(&slot);
        if let Some(image) = &*image {
            return Ok(image.clone());
        }
        let decoded = decode();
        if let Ok(decoded) = &decoded {
            *image = Some(decoded.clone());
        }
        drop(image);
        let bytes = decoded
            .as_ref()
            .map_or(0, |i| i.image_info().compute_min_byte_size());
        self.settle(key, &slot, bytes);
        decoded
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
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A 10×10 image: 400 bytes.
    fn image() -> Result<Image> {
        let mut surface = skia_safe::surfaces::raster_n32_premul((10, 10)).unwrap();
        Ok(surface.image_snapshot())
    }

    fn key(name: &str) -> Key {
        (name.into(), Made::Decoded)
    }

    /// Whether `photos` has `name` without decoding it.
    fn has(photos: &Photos, name: &str) -> bool {
        photos.get(&key(name), || anyhow::bail!("not kept")).is_ok()
    }

    #[test]
    fn a_kept_image_is_the_same_object() {
        let photos = Photos::new(1000);
        let first = photos.get(&key("a"), image).unwrap();
        let again = photos.get(&key("a"), || panic!("decoded twice")).unwrap();
        assert_eq!(first.unique_id(), again.unique_id());
        // The same file at another raster size is another image.
        let sized = photos
            .get(&("a".into(), Made::Raster(5, 5)), image)
            .unwrap();
        assert_ne!(first.unique_id(), sized.unique_id());
    }

    #[test]
    fn the_least_recently_used_goes_first() {
        let photos = Photos::new(1000);
        for name in ["a", "b"] {
            photos.get(&key(name), image).unwrap();
        }
        assert!(has(&photos, "a"));
        photos.get(&key("c"), image).unwrap();
        assert!(has(&photos, "a") && has(&photos, "c") && !has(&photos, "b"));
        assert_eq!(lock(&photos.kept).bytes, 800);
    }

    #[test]
    fn an_image_over_the_cap_is_drawn_but_not_kept() {
        for cap in [0, 399] {
            let photos = Photos::new(cap);
            assert!(photos.get(&key("a"), image).is_ok());
            assert!(!has(&photos, "a"));
            assert_eq!(lock(&photos.kept).bytes, 0);
            assert!(lock(&photos.kept).images.is_empty());
        }
        let photos = Photos::new(400);
        photos.get(&key("a"), image).unwrap();
        assert!(has(&photos, "a"), "one that just fits stays");
    }

    #[test]
    fn a_failure_is_not_remembered() {
        let photos = Photos::new(1000);
        assert!(!has(&photos, "a"));
        assert!(photos.get(&key("a"), image).is_ok());
    }

    #[test]
    fn threads_wanting_one_image_decode_it_once_and_block_no_other() {
        let photos = Photos::new(1000);
        let decoded = AtomicUsize::new(0);
        let (inside, go) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
        std::thread::scope(|s| {
            s.spawn(|| {
                photos.get(&key("a"), || {
                    decoded.fetch_add(1, Ordering::Relaxed);
                    inside.wait();
                    go.wait();
                    image()
                })
            });
            // "a" is being decoded: "b" still goes through.
            inside.wait();
            photos.get(&key("b"), image).unwrap();
            for _ in 0..4 {
                s.spawn(|| {
                    photos.get(&key("a"), || {
                        decoded.fetch_add(1, Ordering::Relaxed);
                        image()
                    })
                });
            }
            go.wait();
        });
        assert_eq!(decoded.load(Ordering::Relaxed), 1);
    }
}
