//! Which files stay and which go, among several caches on one folder, as
//! several processes have it.

use std::path::Path;

use anyhow::{Result, anyhow};
use skia_safe::{Image, surfaces};

use super::*;
use crate::photos::{IDLE, Key, Made, Photos, Policy};
use crate::store::sha256_hex;

/// A 600×500 image: a file of 1,172 KB. `name`'s own color.
fn image(name: &str) -> Result<Image> {
    let mut surface = surfaces::raster_n32_premul((600, 500)).unwrap();
    let c = name.as_bytes()[0];
    surface
        .canvas()
        .clear(skia_safe::Color::from_rgb(c, 90, 30));
    Ok(surface.image_snapshot())
}

fn key(name: &str) -> Key {
    Key::new(&sha256_hex(name.as_bytes()), Made::Decoded).unwrap()
}

/// A cache on `dir` with `disk_mb` for files, holding nothing in memory.
fn cache(dir: &Path, disk_mb: u64, policy: Policy) -> Photos {
    let settings = Settings {
        memory_mb: 0,
        dir: Some(dir.to_path_buf()),
        disk_mb,
        policy,
        ..Settings::default()
    };
    Photos::new(&settings, IDLE)
}

fn lru(dir: &Path) -> Photos {
    cache(dir, 4, Policy::Lru)
}

fn draw(photos: &Photos, name: &str) -> Image {
    photos.get(&key(name), || image(name)).unwrap()
}

fn draw_all(photos: &Photos, names: &[&str]) {
    for name in names {
        draw(photos, name);
    }
}

/// Whether `photos` finds `name` in a file.
fn has(photos: &Photos, name: &str) -> bool {
    photos.get(&key(name), || Err(anyhow!("none"))).is_ok()
}

/// The path of `name`'s file in `dir`.
fn file(dir: &Path, name: &str) -> Option<PathBuf> {
    let sha = sha256_hex(name.as_bytes());
    let mut paths = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    paths.find(|p| p.file_name().unwrap().to_str().unwrap().starts_with(&sha))
}

/// Makes `name`'s file look last used `ago`.
fn age(dir: &Path, name: &str, ago: Duration) {
    let path = file(dir, name).unwrap();
    let file = OpenOptions::new().append(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - ago).unwrap();
}

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn a_full_folder_loses_the_file_used_longest_ago() {
    let dir = tempfile::tempdir().unwrap();
    let photos = lru(dir.path());
    draw_all(&photos, &["a", "b", "c"]);
    assert!(has(&photos, "a"));
    draw(&photos, "d");
    assert!(file(dir.path(), "b").is_none());
    assert!(["a", "c", "d"].iter().all(|n| has(&photos, n)));
    let stats = photos.stats();
    assert_eq!((stats.evicted_full, stats.decodes), (1, 4));
    assert_eq!(stats.disk_bytes, 3 * 1172 * 1024);
}

#[test]
fn a_restart_remembers_the_files_and_which_was_used_last() {
    let dir = tempfile::tempdir().unwrap();
    draw_all(&lru(dir.path()), &["a", "b", "c"]);
    age(dir.path(), "a", HOUR);
    age(dir.path(), "b", 3 * HOUR);
    age(dir.path(), "c", 2 * HOUR);
    let photos = lru(dir.path());
    assert_eq!(photos.stats().disk_bytes, 3 * 1172 * 1024);
    // Used again, so no longer the oldest, for the next process too.
    assert!(has(&photos, "b"));
    draw(&lru(dir.path()), "d");
    assert!(file(dir.path(), "c").is_none() && file(dir.path(), "b").is_some());
    // Windows may stamp a new file some 15 ms early, before "b" was used.
    age(dir.path(), "b", HOUR);
    // A smaller cap than before is kept to at once.
    let photos = cache(dir.path(), 2, Policy::Lru);
    assert_eq!(photos.stats().evicted_full, 2);
    assert!(file(dir.path(), "d").is_some());
}

#[test]
fn files_unused_for_too_long_go() {
    let dir = tempfile::tempdir().unwrap();
    draw_all(&lru(dir.path()), &["a", "b"]);
    age(dir.path(), "a", 8 * 24 * HOUR);
    age(dir.path(), "b", 6 * 24 * HOUR);
    let stats = lru(dir.path()).stats();
    assert_eq!((stats.evicted_idle, stats.evicted_full), (1, 0));
    assert!(file(dir.path(), "a").is_none() && file(dir.path(), "b").is_some());
}

#[test]
fn caches_on_one_folder_use_each_other_s_files_and_miss_deleted_ones() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (lru(dir.path()), lru(dir.path()));
    draw(&one, "a");
    assert!(has(&two, "a"));
    std::fs::remove_file(file(dir.path(), "a").unwrap()).unwrap();
    assert!(!has(&two, "a") && !has(&one, "a"));
    // Files the other made count against this one's cap.
    draw_all(&one, &["b", "c", "d"]);
    draw(&two, "e");
    let left = ["b", "c", "d", "e"].map(|n| file(dir.path(), n).is_some());
    assert_eq!(left.iter().filter(|there| **there).count(), 3);
    assert!(left[3], "the newest stays");
}

#[test]
fn one_deletes_at_a_time_and_the_rest_waits_for_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let photos = lru(dir.path());
    let other = File::open(dir.path().join("lock"));
    let other = other.unwrap_or_else(|_| File::create(dir.path().join("lock")).unwrap());
    other.lock().unwrap();
    draw_all(&photos, &["a", "b", "c", "d"]);
    assert!(
        file(dir.path(), "a").is_some(),
        "not while another is at it"
    );
    other.unlock().unwrap();
    draw(&photos, "e");
    assert!(file(dir.path(), "a").is_none() && file(dir.path(), "b").is_none());
    assert_eq!(photos.stats().evicted_full, 2);
}

/// Windows may refuse to delete a mapped file; then it goes later.
#[test]
fn a_photo_in_use_outlives_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let photos = lru(dir.path());
    let held = draw(&photos, "a");
    draw_all(&photos, &["b", "c", "d"]);
    assert!(cfg!(windows) || file(dir.path(), "a").is_none());
    let pixels = |i: &Image| i.peek_pixels().unwrap().bytes().unwrap().to_vec();
    assert!(pixels(&held) == pixels(&image("a").unwrap()));
    drop(held);
    draw(&photos, "e");
    assert!(file(dir.path(), "a").is_none());
}

#[test]
fn files_left_unfinished_go_and_those_being_written_stay() {
    let dir = tempfile::tempdir().unwrap();
    let [left, writing] = ["left", "now"].map(|n| dir.path().join(format!("{UNFINISHED}{n}")));
    std::fs::write(&left, b"half").unwrap();
    let writer = File::create(&writing).unwrap();
    writer.lock().unwrap();
    lru(dir.path());
    assert!(!left.exists() && writing.exists());
}

#[test]
fn tiny_lfu_keeps_what_is_used_often_over_what_is_used_once() {
    let dir = tempfile::tempdir().unwrap();
    let photos = cache(dir.path(), 4, Policy::TinyLfu);
    for _ in 0..5 {
        draw_all(&photos, &["a", "b", "c"]);
    }
    draw_all(&photos, &["d", "e", "f", "g"]);
    assert!(
        ["a", "b", "c"]
            .iter()
            .all(|n| file(dir.path(), n).is_some())
    );
}
