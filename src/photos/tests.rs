//! What is kept in memory, and for how long.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::store::sha256_hex;

/// A 10×10 image: 400 bytes.
fn image() -> Result<Image> {
    let mut surface = skia_safe::surfaces::raster_n32_premul((10, 10)).unwrap();
    Ok(surface.image_snapshot())
}

/// A cache of `cap` bytes, with no files.
fn in_memory(cap: usize) -> Photos {
    let photos = Photos::new(&Settings::default());
    Photos { cap, ..photos }
}

fn key(name: &str) -> Key {
    Key::new(&sha256_hex(name.as_bytes()), Made::Decoded).unwrap()
}

/// Whether `photos` has `name` without decoding it.
fn has(photos: &Photos, name: &str) -> bool {
    photos.get(&key(name), || anyhow::bail!("not kept")).is_ok()
}

#[test]
fn a_kept_image_is_the_same_object() {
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
    let photos = in_memory(1000);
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
        let photos = in_memory(cap);
        assert!(photos.get(&key("a"), image).is_ok());
        assert!(!has(&photos, "a"));
        assert_eq!(lock(&photos.kept).bytes, 0);
        assert!(lock(&photos.kept).images.is_empty());
    }
    let photos = in_memory(400);
    photos.get(&key("a"), image).unwrap();
    assert!(has(&photos, "a"), "one that just fits stays");
}

#[test]
fn a_failure_is_not_remembered() {
    let photos = in_memory(1000);
    assert!(!has(&photos, "a"));
    assert!(photos.get(&key("a"), image).is_ok());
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
