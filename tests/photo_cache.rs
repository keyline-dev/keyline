//! The photo cache between processes: what a repeat, a restart, a kill and a
//! second process find, and that a mapped photo is never copied. Each run
//! here is a process of its own.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use keyline_mcp::store::sha256_hex;
use serde_json::{Value, json};
use skia_safe::{Color, EncodedImageFormat, Paint, surfaces};

/// A data folder with a `w`×`h` photo in its store, and a scene beside it.
struct Setup {
    dir: tempfile::TempDir,
    asset: Value,
}

impl Setup {
    fn new((w, h): (i32, i32)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut surface = surfaces::raster_n32_premul((w, h)).unwrap();
        surface.canvas().clear(Color::from_rgb(40, 110, 90));
        let mut paint = Paint::default();
        for i in 0..40_u8 {
            paint.set_color(Color::from_rgb(255 - i * 5, i * 6, 90));
            let at = (
                f32::from(i) * w as f32 / 40.0,
                f32::from(i % 9) * h as f32 / 9.0,
            );
            surface.canvas().draw_circle(at, h as f32 / 9.0, &paint);
        }
        let image = surface.image_snapshot();
        let png = image.encode(None, EncodedImageFormat::PNG, None).unwrap();
        let sha = sha256_hex(png.as_bytes());
        std::fs::create_dir_all(dir.path().join("data/assets")).unwrap();
        std::fs::write(dir.path().join("data/assets").join(&sha), png.as_bytes()).unwrap();
        let asset = json!({"sha256": sha, "width": w, "height": h});
        let s = Setup { dir, asset };
        s.scene("s", &json!({"width": 300, "height": 200}));
        s
    }

    /// Writes scene `name`: the photo in a box of `place`, on a 300×200 canvas.
    fn scene(&self, name: &str, place: &Value) -> PathBuf {
        let mut layer = json!({"type": "image", "asset": "p"});
        layer
            .as_object_mut()
            .unwrap()
            .extend(place.as_object().unwrap().clone());
        let scene = json!({
            "width": 300, "height": 200, "sizes": [{"id": "a", "width": 300, "height": 200}],
            "assets": {"p": self.asset}, "layers": [layer]
        });
        let path = self.dir.path().join(format!("{name}.json"));
        std::fs::write(&path, scene.to_string()).unwrap();
        path
    }

    fn photos(&self) -> PathBuf {
        self.dir.path().join("data/photos")
    }

    /// `keyline-mcp render` of the scene, with `args`.
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_keyline-mcp"));
        cmd.arg("render").arg(self.dir.path().join("s.json"));
        cmd.arg("--data").arg(self.dir.path().join("data"));
        cmd.arg("--out").arg(self.dir.path().join("out"));
        cmd.args(["--renderer", "cpu", "--photo-cache-stats"])
            .args(args);
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Renders; the picture and what the cache did.
    fn render(&self, args: &[&str]) -> (Vec<u8>, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = self.command(args).output().unwrap();
        let (out, err) = (
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr),
        );
        assert!(status.success(), "{out}{err}");
        assert!(
            !out.contains("photo cache"),
            "statistics in the reply: {out}"
        );
        let stats = err.lines().rfind(|l| l.starts_with("photo cache:"));
        let png = std::fs::read(self.dir.path().join("out/a-v0.png")).unwrap();
        (
            png,
            stats
                .unwrap_or_else(|| panic!("no statistics: {err}"))
                .to_owned(),
        )
    }

    /// The names in the cache's folder ending in `.pixels`.
    fn files(&self) -> Vec<String> {
        names(&self.photos())
            .into_iter()
            .filter(|n| n.ends_with(".pixels"))
            .collect()
    }
}

fn names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|e| e.file_name().into_string().unwrap())
        .collect()
}

#[test]
fn a_photo_is_decoded_once_whatever_the_process() {
    let s = Setup::new((1200, 800));
    let (first, stats) = s.render(&[]);
    assert!(stats.contains(" 1 decodes"), "{stats}");
    assert_eq!(s.files().len(), 1);
    for args in [
        &[][..],
        &["--photo-cache-policy", "tiny-lfu"],
        &["--photo-cache", "0"],
    ] {
        let (again, stats) = s.render(args);
        assert!(
            stats.contains(" 0 decodes") && stats.contains(" 4 MB on disk"),
            "{stats}"
        );
        assert!(first == again, "{args:?}");
    }
    // Off, or too little room for this one: decoded each time, and the same.
    for args in [["--photo-cache-disk", "0"], ["--photo-cache-disk", "3"]] {
        let (again, stats) = s.render(&args);
        assert!(stats.contains(" 1 decodes"), "{args:?} {stats}");
        assert!(first == again, "{args:?}");
    }
}

#[test]
fn the_folder_can_be_shared_by_stores_but_not_what_isn_t_in_ones_own() {
    let s = Setup::new((1200, 800));
    let shared = s.dir.path().join("shared");
    let folder = ["--photo-cache-dir", shared.to_str().unwrap()];
    s.render(&folder);
    assert!(s.files().is_empty() && names(&shared).len() > 1);
    // The same photo is missing from this store: kept pixels don't help.
    std::fs::remove_dir_all(s.dir.path().join("data/assets")).unwrap();
    let out = s.command(&folder).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("asset p missing from store"), "{err}");
}

#[test]
fn a_process_killed_while_writing_leaves_nothing_broken() {
    let s = Setup::new((5000, 3200));
    for _ in 0..3 {
        let mut child = s
            .command(&[])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // As soon as the file is begun, which is long before it's done.
        while names(&s.photos())
            .iter()
            .all(|n| !n.starts_with(".unfinished"))
            && child.try_wait().unwrap().is_none()
        {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let (after, stats) = s.render(&[]);
    assert!(stats.contains(" 0 damaged"), "{stats}");
    let left = names(&s.photos());
    assert!(
        left.iter().all(|n| !n.starts_with(".unfinished")),
        "{left:?}"
    );
    assert!(after == s.render(&["--photo-cache-disk", "0"]).0);
    assert!(s.render(&[]).1.contains(" 0 decodes"));
}

/// Linux says which of a process's memory is its own and which is files'.
#[cfg(target_os = "linux")]
mod memory {
    use std::io::{BufRead as _, BufReader, Write as _};

    use keyline_mcp::{photos, render, scene::Scene};

    use super::*;

    const PHOTO: (i32, i32) = (6000, 4000);
    /// Its pixels, and the smaller copies it's shrunk from, in MB.
    const PIXELS: i64 = (6000 * 4000 * 4) >> 20;
    const SMALLER: i64 = PIXELS / 3;

    /// The MB of `field` in `/proc/self/<file>`.
    fn mb(file: &str, field: &str) -> i64 {
        let text = std::fs::read_to_string(format!("/proc/self/{file}")).unwrap();
        let line = text.lines().find(|l| l.starts_with(field)).unwrap();
        let kb: i64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
        kb >> 10
    }

    /// Runs test `name` of this file in a process of its own, on `s`.
    fn child(s: &Setup, name: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", name, "--ignored", "--nocapture"]);
        cmd.env("PHOTO_CACHE_TEST", s.dir.path());
        cmd
    }

    /// In such a process: draws scene `name` of its setup.
    fn draw(name: &str) {
        let dir = PathBuf::from(std::env::var_os("PHOTO_CACHE_TEST").unwrap());
        photos::configure(photos::Settings {
            dir: Some(dir.join("data/photos")),
            ..photos::Settings::default()
        });
        let json = std::fs::read(dir.join(format!("{name}.json"))).unwrap();
        let scene: Scene = serde_json::from_slice(&json).unwrap();
        let assets = dir.join("data/assets");
        render::render_image(&scene, &scene.sizes[0], 1.0, &assets, false).unwrap();
    }

    #[test]
    fn a_hit_takes_no_memory_of_its_own_but_for_the_smaller_copies() {
        let s = Setup::new(PHOTO);
        s.render(&[]);
        s.scene("unscaled", &json!({"width": 6000, "height": 4000}));
        s.scene(
            "none",
            &json!({"width": 6000, "height": 4000, "hidden": true}),
        );
        let out = child(&s, "memory::drawing_one_photo").output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    #[test]
    #[ignore = "run by a_hit_takes_no_memory_of_its_own_but_for_the_smaller_copies"]
    fn drawing_one_photo() {
        draw("none");
        let own = || mb("status", "RssAnon:");
        let (before, files) = (own(), mb("status", "RssFile:"));
        draw("unscaled");
        let unscaled = own();
        assert!(
            unscaled - before <= 3,
            "unscaled: {before} to {unscaled} MB"
        );
        draw("s");
        let scaled = own();
        let grew = scaled - unscaled;
        assert!(
            (SMALLER - 4..SMALLER + 6).contains(&grew),
            "scaled: {grew} MB"
        );
        draw("s");
        assert!(own() - scaled <= 2, "again: {scaled} to {} MB", own());
        let mapped = mb("status", "RssFile:") - files;
        assert!(
            mapped > PIXELS * 9 / 10,
            "{mapped} MB of the file is in use"
        );
        let stats = photos::stats();
        assert_eq!((stats.decodes, stats.maps), (0, 1), "{stats}");
    }

    #[test]
    fn two_processes_share_one_copy() {
        let s = Setup::new(PHOTO);
        s.render(&[]);
        let start = || {
            let mut cmd = child(&s, "memory::holding_one_photo");
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut both = [start(), start()];
        let mut lines = both
            .each_mut()
            .map(|c| BufReader::new(c.stdout.take().unwrap()).lines());
        let mut next = |i: usize, what: &str| {
            let mut found = lines[i].by_ref().map(Result::unwrap);
            found.find(|l| l.contains(what)).unwrap()
        };
        // Each measures only once both have drawn.
        (0..2).for_each(|i| drop(next(i, "drawn")));
        for child in &mut both {
            child.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
        }
        let shares = [next(0, "share"), next(1, "share")];
        for child in &mut both {
            child.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
            assert!(child.wait().unwrap().success(), "{shares:?}");
        }
    }

    #[test]
    #[ignore = "run by two_processes_share_one_copy"]
    fn holding_one_photo() {
        draw("s");
        println!("drawn");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        let (share, all) = (mb("smaps_rollup", "Pss_File:"), mb("status", "RssFile:"));
        println!("share {share} of {all} MB");
        std::io::stdin().read_line(&mut line).unwrap();
        assert!(all > PIXELS * 9 / 10, "{all} MB mapped");
        assert!(share * 100 / all <= 60, "{share} of {all} MB");
    }
}
