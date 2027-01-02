//! What a GPU render does outside its turn on the GPU.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{sync::mpsc::channel, time::Duration};

use serde_json::{Value, json};

use super::*;
use crate::store::sha256_hex;

/// An assets folder of the test's own.
fn assets(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("keyline-gpu-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 400×300 photo's PNG, in `hue`.
fn photo(hue: skia_safe::Color) -> Vec<u8> {
    let mut s = surfaces::raster_n32_premul((400, 300)).unwrap();
    s.canvas().clear(hue);
    let mut dark = Paint::default();
    dark.set_color(skia_safe::Color::from_rgb(40, 30, 60));
    s.canvas().draw_circle((150, 150), 90.0, &dark);
    encode_png(&s.image_snapshot()).unwrap()
}

/// Keeps `bytes` in `dir`; its asset, `width`×`height`.
fn keep(dir: &Path, bytes: &[u8], width: u32, height: u32) -> Value {
    let sha = sha256_hex(bytes);
    std::fs::write(dir.join(&sha), bytes).unwrap();
    json!({"sha256": sha, "width": width, "height": height})
}

fn scene(assets: &Value, layers: &Value) -> Scene {
    serde_json::from_value(
        json!({"width": 300, "height": 300, "assets": assets, "layers": layers,
        "sizes": [{"id": "a", "width": 300, "height": 300}]}),
    )
    .unwrap()
}

/// A scene drawn from every kind of file, in every way that decides what is
/// made of it: a size, a mask, a bend, a split text, a filter.
#[test]
fn all_a_gpu_render_needs_is_ready_before_its_turn() {
    if !gpu::available() {
        return;
    }
    let dir = assets("ready");
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="18" fill="#08f"/></svg>"##;
    let cube = b"LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";
    let mut logo = keep(&dir, svg, 40, 40);
    logo["svg"] = json!(true);
    let mut look = keep(&dir, cube, 4, 2);
    look["lut"] = json!(true);
    let files = json!({"photo": keep(&dir, &photo(skia_safe::Color::GREEN), 400, 300),
                       "logo": logo, "look": look});
    let image = |id: &str, asset: &str, more: Value| {
        let mut l = json!({"id": id, "type": "image", "asset": asset, "width": 120, "height": 90});
        l.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        l
    };
    let scene = scene(
        &files,
        &json!([
            image("auto", "photo", json!({"filter": {"auto": true, "lut": "look"}})),
            image("keyed", "photo", json!({"x": 130, "filter": {"auto": true, "key": "#00FF00"}})),
            image("sharp", "photo", json!({"y": 100, "filter": {"sharpen": 0.6}})),
            image("bent", "photo", json!({"y": 200, "bend": [0.2, 0, 0.1, 0], "filter": {"sharpen": 0.3}})),
            image("logo", "logo", json!({"x": 130, "y": 100})),
            image("logo-bent", "logo", json!({"x": 130, "y": 200, "width": 60, "bend": [0.2, 0, 0.1, 0]})),
            {"id": "star", "type": "icon", "name": "star", "width": 40, "height": 40, "x": 250},
            {"id": "shape", "type": "image", "asset": "logo", "width": 70, "height": 70},
            {"id": "masked", "type": "rect", "x": 220, "y": 200, "width": 70, "height": 70,
             "mask": {"layer": "shape"}, "shadow": {"y": 4, "blur": 8, "color": "#000"},
             "fill": {"image": "photo", "filter": {"sharpen": 0.9, "halftone": 6}}},
            {"id": "t", "type": "text", "text": "HI", "x": 220, "y": 100, "fontSize": 50,
             "fontWeight": 900, "fill": {"image": "photo"}}
        ]),
    );
    let size = &scene.sizes[0];
    // Anything missed fails `Ready::making`'s assertion.
    let gpu = render_png_on(&scene, size, &dir, Backend::Gpu).unwrap();
    assert_eq!(raster_size(&gpu), Some((300.0, 300.0)));
    // What was made on the way to nowhere draws the same picture.
    let plain = |ready: &mut ready::Ready| {
        let mut s = surfaces::raster_n32_premul((300, 300)).unwrap();
        draw_scene(s.canvas(), &scene, size, 1.0, &dir, false, ready, false).unwrap();
        encode_png(&s.image_snapshot()).unwrap()
    };
    let mut ready = ready::Ready::prepare(|canvas, ready| {
        draw_scene(canvas, &scene, size, 1.0, &dir, false, ready, false)
    })
    .unwrap();
    assert!(plain(&mut ready) == plain(&mut ready::Ready::default()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The photo is a pipe, so decoding it takes until the test writes to it.
#[cfg(unix)]
#[test]
fn a_slow_decode_holds_up_no_other_gpu_render() {
    if !gpu::available() {
        return;
    }
    let dir = assets("slow");
    let bytes = photo(skia_safe::Color::BLUE);
    let (fast, slow) = (
        keep(&dir, &photo(skia_safe::Color::RED), 400, 300),
        "5".repeat(64),
    );
    let pipe = dir.join(&slow);
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let files = json!({"fast": fast, "slow": {"sha256": slow, "width": 400, "height": 300}});
    let of = |asset: &str| {
        let layer =
            json!([{"id": "p", "type": "image", "asset": asset, "width": 300, "height": 300}]);
        scene(&files, &layer)
    };
    let (slow, fast) = (of("slow"), of("fast"));
    let (done, results) = channel();
    std::thread::scope(|s| {
        let (dir, slow, fast) = (&dir, &slow, &fast);
        let render =
            move |scene: &Scene| render_png_on(scene, &scene.sizes[0], dir, Backend::Gpu).is_ok();
        let waiting = done.clone();
        s.spawn(move || waiting.send(("slow", render(slow))));
        // Opens once the slow render opens it to read.
        let mut photo = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        s.spawn(move || done.send(("fast", render(fast))));
        let first = results.recv_timeout(Duration::from_secs(20));
        // Before any assertion: the slow one must end for the scope to.
        std::io::Write::write_all(&mut photo, &bytes).unwrap();
        drop(photo);
        assert_eq!(first, Ok(("fast", true)));
        assert_eq!(results.recv(), Ok(("slow", true)));
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
