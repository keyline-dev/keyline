//! What is held in memory, and for how long.

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::store::sha256_hex;

/// A 100×100 image: 40 KB, 53 with its smaller copies.
fn image() -> Result<Image> {
    let mut surface = skia_safe::surfaces::raster_n32_premul((100, 100)).unwrap();
    Ok(surface.image_snapshot())
}

/// A cache of `kb`, with no files.
fn in_memory(kb: u64) -> Photos {
    let mut photos = Photos::new(&Settings::default(), IDLE);
    photos.held = Cache::builder()
        .max_capacity(kb)
        .weigher(|_, held: &Held| held.kb())
        .eviction_policy(EvictionPolicy::lru())
        .build();
    photos
}

fn key(name: &str) -> Key {
    Key::new(&sha256_hex(name.as_bytes()), Made::Decoded).unwrap()
}

/// Whether `photos` has `name` without decoding it.
fn has(photos: &Photos, name: &str) -> bool {
    photos.get(&key(name), || anyhow::bail!("not kept")).is_ok()
}

#[test]
fn a_held_image_is_the_same_object() {
    let photos = in_memory(1000);
    let first = photos.get(&key("a"), image).unwrap();
    let again = photos.get(&key("a"), || panic!("decoded twice")).unwrap();
    assert_eq!(first.unique_id(), again.unique_id());
    // The same file at another raster size is another image.
    let small = Key {
        made: Made::Raster(5, 5),
        ..key("a")
    };
    let sized = photos.get(&small, image).unwrap();
    assert_ne!(first.unique_id(), sized.unique_id());
}

#[test]
fn the_least_recently_used_goes_first() {
    let photos = in_memory(120);
    for name in ["a", "b"] {
        photos.get(&key(name), image).unwrap();
    }
    assert!(has(&photos, "a"));
    photos.get(&key("c"), image).unwrap();
    assert!(has(&photos, "a") && has(&photos, "c") && !has(&photos, "b"));
    assert_eq!(photos.held.weighted_size(), 2 * 53);
}

#[test]
fn an_image_over_the_cap_is_drawn_but_not_held() {
    for kb in [0, 52] {
        let photos = in_memory(kb);
        assert!(photos.get(&key("a"), image).is_ok());
        assert!(!has(&photos, "a"));
        assert_eq!(photos.held.entry_count(), 0);
    }
    let photos = in_memory(53);
    photos.get(&key("a"), image).unwrap();
    assert!(has(&photos, "a"), "one that just fits stays");
}

#[test]
fn a_failure_is_told_and_not_remembered() {
    let photos = in_memory(1000);
    let failed = photos.get(&key("a"), || {
        Err(anyhow!("no such file").context("asset a missing"))
    });
    assert_eq!(
        format!("{:#}", failed.unwrap_err()),
        "asset a missing: no such file"
    );
    assert!(photos.get(&key("a"), image).is_ok());
}

#[test]
fn what_goes_unused_is_let_go_without_another_call() {
    let photos = Photos::new(&Settings::default(), Duration::from_millis(50));
    for _ in 0..2 {
        photos.get(&key("a"), image).unwrap();
        assert_eq!(photos.held.entry_count(), 1);
        let started = std::time::Instant::now();
        while photos.sweeping.load(Ordering::Acquire) {
            assert!(started.elapsed() < Duration::from_secs(20), "still held");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(photos.held.entry_count(), 0);
    }
}

#[test]
fn threads_wanting_one_image_decode_it_once_and_block_no_other() {
    let photos = in_memory(1000);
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
