//! End-to-end: an agent grades photos, keys a backdrop out, puts layers in
//! perspective, bends them and combines shapes through MCP. The render
//! matches a golden PNG, mistakes get one-line errors, and a key works on a
//! video clip.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::golden::{check_golden, rgba};
use common::{Mcp, b64, photo_png};
use serde_json::{Value, json};

/// A 2-step look: a little warmer, its blacks lifted.
const LOOK: &str = "TITLE \"warm\"\nLUT_3D_SIZE 2\n0.08 0.06 0.1\n1 0.1 0.08\n0.1 0.95 0.08\n\
1 0.95 0.1\n0.1 0.1 0.85\n1 0.1 0.85\n0.1 0.95 0.85\n1 0.97 0.88\n";

async fn scene(mcp: &Mcp, create: Value) -> String {
    let id = mcp.ok("scene_create", create).await;
    let id = id.split(' ').next().unwrap().to_owned();
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "photo", "base64": b64(&photo_png())}),
    )
    .await;
    id
}

#[tokio::test]
async fn photos_are_graded_and_layers_warped_and_combined() {
    let mcp = Mcp::start("photo").await;
    let id = scene(
        &mcp,
        json!({"width": 900, "height": 700, "sizes": [{"id": "sheet", "width": 900, "height": 700}]}),
    )
    .await;
    let reply = mcp
        .ok(
            "asset_add",
            json!({"sceneId": id, "id": "warm", "base64": b64(LOOK.as_bytes())}),
        )
        .await;
    assert!(reply.starts_with("warm lut v"), "{reply}");

    let filters = [
        json!({"whiteBalance": [0.6, 0.2]}),
        json!({"shadows": 0.8, "highlights": -0.6}),
        // As a photo editor writes them: read as brightness and a curve.
        json!({"exposure": 0.5, "levels": {"black": 30, "white": 230}}),
        json!({"colors": {"blues": {"saturate": 0}, "reds": {"hueRotate": 60}}}),
        json!({"lut": "warm"}),
        json!({"auto": true, "sharpen": 0.6}),
        json!({"key": "#78B4E6"}),
        json!({"halftone": 8, "curve": [[0, 0], [0.5, 0.7], [1, 1]]}),
    ];
    let mut layers: Vec<Value> = filters
        .iter()
        .enumerate()
        .map(|(i, f)| {
            json!({"type": "image", "asset": "photo", "x": 20 + i % 4 * 220, "y": 20 + i / 4 * 140,
                "width": 200, "height": 120, "filter": f})
        })
        .collect();
    layers.extend([
        json!({"id": "screen", "type": "image", "asset": "photo", "x": 20, "y": 320, "width": 260, "height": 160,
            "corners": [[0, 0], [1, 0.15], [0.95, 0.85], [0.05, 1]]}),
        json!({"id": "label", "type": "frame", "x": 320, "y": 320, "width": 260, "height": 160, "fill": "#1B2A5C",
            "borderRadius": 12, "bend": [-0.12, 0, 0.12, 0], "shadow": {"y": 8, "blur": 16, "color": "#00000066"},
            "children": [{"type": "ellipse", "x": 80, "y": 30, "width": 100, "height": 100, "fill": "#FFD700"}]}),
        json!({"id": "badge", "type": "frame", "x": 620, "y": 320, "width": 160, "height": 160, "combine": "subtract",
            "fill": "#D0202E", "stroke": {"width": 4, "color": "#1B2A5C"}, "children": [
                {"type": "rect", "width": 160, "height": 160, "borderRadius": 30},
                {"type": "ellipse", "x": 45, "y": 45, "width": 70, "height": 70},
                {"type": "rect", "x": 130, "y": -20, "width": 60, "height": 60, "rotate": 45}]}),
        json!({"id": "cloud", "type": "frame", "x": 20, "y": 520, "width": 260, "height": 150, "combine": "union",
            "fill": {"image": "photo", "filter": {"temperature": -40}}, "children": [
                {"type": "ellipse", "y": 50, "width": 120, "height": 100},
                {"type": "ellipse", "x": 60, "width": 130, "height": 130},
                {"type": "ellipse", "x": 140, "y": 50, "width": 120, "height": 100}]}),
        json!({"id": "leaf", "type": "frame", "x": 340, "y": 520, "width": 200, "height": 150, "combine": "intersect",
            "children": [
                {"type": "ellipse", "width": 130, "height": 150, "fill": "#2E7D32"},
                {"type": "ellipse", "x": 70, "width": 130, "height": 150}]}),
    ]);
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id, "layers": layers}))
        .await;
    assert!(reply.lines().next().unwrap().ends_with(" ok"), "{reply}");

    // A combined shape is listed once, without its parts.
    let full = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    assert!(full.contains("warm lut"), "{full}");
    let badge = full.lines().position(|l| l.starts_with(" badge frame"));
    let after = full.lines().nth(badge.unwrap() + 1).unwrap();
    assert!(after.starts_with(" cloud frame"), "{full}");

    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let (_, path) = common::files(&rendered).next().unwrap();
    check_golden("photo-sheet.png", &std::fs::read(path).unwrap());
    // Every part has a way into a PDF too.
    let pdf = mcp
        .ok("render", json!({"sceneId": id, "format": "pdf"}))
        .await;
    let (_, path) = common::files(&pdf).next().unwrap();
    assert!(std::fs::read(path).unwrap().starts_with(b"%PDF"));
    mcp.stop().await;
}

#[tokio::test]
async fn bad_adjustments_and_warps_get_one_line_errors() {
    let mcp = Mcp::start("photo-errors").await;
    let id = scene(&mcp, json!({"sizes": ["600x600"]})).await;
    let photo = |k: &str, v: Value| {
        let mut l = json!({"type": "image", "asset": "photo", "width": 100, "height": 100});
        l[k] = v;
        l
    };
    let text = json!({"type": "text", "text": "hi"});
    for (layer, says) in [
        (
            photo("filter", json!({"whiteBalance": [5, 0]})),
            "whiteBalance is [warm, magenta], each -1 to 1",
        ),
        (photo("filter", json!({"key": "#FFFFFF"})), "can't be keyed"),
        (
            photo("filter", json!({"lut": "photo"})),
            "photo isn't a look; add a .cube file",
        ),
        (
            photo("filter", json!({"curve": [[1, 0], [0, 1]]})),
            "each in above the last",
        ),
        (
            photo("filter", json!({"colors": {"oranges": {}}})),
            "unknown field `oranges`, expected one of `reds`",
        ),
        (
            photo("corners", json!([[0, 0], [1, 1], [1, 0], [0, 1]])),
            "with no side crossing another",
        ),
        (photo("bend", json!([0.9, 0, 0, 0])), "between -0.5 and 0.5"),
        (
            json!({"type": "frame", "combine": "union", "fill": "#000", "children": [
                {"type": "rect", "width": 9, "height": 9}, text]}),
            "combine joins shapes",
        ),
        (
            json!({"type": "frame", "combine": "union", "fill": "#000", "children": []}),
            "combine needs 2 or more shapes",
        ),
    ] {
        let e = mcp
            .call("layer_add", json!({"sceneId": id, "layers": [layer]}))
            .await
            .unwrap_err();
        assert!(e.lines().count() == 1 && e.contains(says), "{says}: {e}");
    }
    let bad = b64(b"LUT_3D_SIZE 2\n0 0 0\n");
    let e = mcp
        .call("asset_add", json!({"sceneId": id, "base64": bad}))
        .await
        .unwrap_err();
    assert!(e.contains("cut short: 1 of 8 colors"), "{e}");
    mcp.stop().await;
}

#[tokio::test]
async fn auto_on_a_keyed_photo_ignores_the_green_screen() {
    let mcp = Mcp::start("photo-key-auto").await;
    let id = scene(&mcp, json!({"sizes": ["200x200"]})).await;
    // A gray square on a green screen.
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='200' height='200'>\
        <rect width='200' height='200' fill='#3CA046'/>\
        <rect x='60' y='60' width='80' height='80' fill='#808080'/></svg>";
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "actor", "base64": b64(svg.as_bytes())}),
    )
    .await;
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [{"type": "image", "asset": "actor", "width": 200, "height": 200,
            "filter": {"key": "#3CA046", "auto": true}}]}),
    )
    .await;
    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let (_, path) = common::files(&rendered).next().unwrap();
    let ((w, _), px) = rgba(&std::fs::read(path).unwrap());
    let i = (100 * usize::try_from(w).unwrap() + 100) * 4;
    let (r, g, b) = (px[i], px[i + 1], px[i + 2]);
    assert!(
        r.abs_diff(g) < 4 && b.abs_diff(g) < 4,
        "gray stays gray: {r} {g} {b}"
    );
    mcp.stop().await;
}

#[tokio::test]
async fn a_green_screen_clip_shows_what_is_behind_it() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        assert!(std::env::var_os("CI").is_none(), "CI needs ffmpeg");
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let mcp = Mcp::start("photo-key").await;
    let file = mcp.workspace().join("actor.mkv");
    // A red square on a green screen.
    let source = "color=c=0x28A03C:s=200x200:d=1,drawbox=x=70:y=70:w=60:h=60:color=0xC83232:t=fill";
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", source])
        .args(["-t", "1", "-c:v", "ffv1", "-pix_fmt", "bgr0"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let id = scene(
        &mcp,
        json!({"width": 200, "height": 200, "duration": 1, "background": "#0000FF",
            "sizes": [{"id": "s", "width": 200, "height": 200}]}),
    )
    .await;
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "actor", "path": file.to_str().unwrap()}),
    )
    .await;
    let clip = |filter: Value| json!({"id": "clip", "type": "video", "asset": "actor", "width": 200, "height": 200, "filter": filter});
    let e = mcp
        .call(
            "layer_add",
            json!({"sceneId": id, "layers": [clip(json!({"auto": true}))]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("auto reads one photo"), "{e}");
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [clip(json!({"chromaKey": "#00FF00"}))]}),
    )
    .await;
    let still = mcp.ok("render", json!({"sceneId": id, "time": 0.5})).await;
    let (_, path) = common::files(&still).next().unwrap();
    let ((w, _), px) = rgba(&std::fs::read(path).unwrap());
    let at = |x: usize, y: usize| {
        let i = (y * usize::try_from(w).unwrap() + x) * 4;
        [px[i], px[i + 1], px[i + 2]]
    };
    assert_eq!(at(20, 20), [0, 0, 255], "the screen is gone");
    let [r, g, b] = at(100, 100);
    assert!(r > 180 && g < 70 && b < 70, "the actor stays: {r} {g} {b}");
    mcp.stop().await;
}
