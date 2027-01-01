//! End-to-end: clips with a transparent background (ProRes 4444, and VP9 and
//! VP8 WebM) show what's under them, at every moment and size, with clean
//! edges where they're scaled down.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::Command;

use common::Mcp;
use common::golden::rgba;
use serde_json::json;

/// Whether ffmpeg is here; CI must have it.
fn have_ffmpeg() -> bool {
    let found = Command::new("ffmpeg").arg("-version").output().is_ok();
    assert!(
        found || std::env::var_os("CI").is_none(),
        "CI needs ffmpeg installed"
    );
    found
}

/// A 2 s clip, 640×360: a white disc on nothing (black where it's clear),
/// on the left for a second, then on the right; along its bottom, a green
/// band half as opaque.
fn clip(out: &Path, codec: &[&str]) {
    let disc = "lte(hypot(X-if(lt(T,1),160,480),Y-150),100)";
    let paint = format!(
        "color=c=black:s=640x360:r=10:d=2,format=rgba,geq=\
         r='255*{disc}':g='255*max({disc},gte(Y,300))':b='255*{disc}':a='max(255*{disc},128*gte(Y,300))'"
    );
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", &paint])
        .args(codec)
        .arg(out)
        .status()
        .unwrap();
    assert!(made.success(), "ffmpeg made {}", out.display());
}

#[tokio::test]
async fn a_transparent_clip_shows_what_is_under_it() {
    if !have_ffmpeg() {
        return;
    }
    let mcp = Mcp::start("transparent").await;
    let sizes = json!(["320x180", "80x46"]);
    let prores = [
        "-c:v",
        "prores_ks",
        "-profile:v",
        "4444",
        "-pix_fmt",
        "yuva444p10le",
    ];
    let vp9 = [
        "-c:v",
        "libvpx-vp9",
        "-pix_fmt",
        "yuva420p",
        "-lossless",
        "1",
    ];
    let vp8 = [
        "-c:v",
        "libvpx",
        "-pix_fmt",
        "yuva420p",
        "-auto-alt-ref",
        "0",
        "-b:v",
        "8M",
    ];
    for (name, codec) in [
        ("prores.mov", &prores[..]),
        ("vp9.webm", &vp9),
        ("vp8.webm", &vp8),
    ] {
        let reply = mcp
            .ok(
                "scene_create",
                json!({"sizes": sizes, "duration": 2, "fps": 10, "background": "#0000FF"}),
            )
            .await;
        let id = reply.split(' ').next().unwrap();
        let file = mcp.workspace().join(name);
        clip(&file, codec);
        mcp.ok(
            "asset_add",
            json!({"sceneId": id, "id": "c", "path": file.to_str().unwrap()}),
        )
        .await;
        // Trimmed by half a second, so the disc moves at 0.5 s.
        mcp.ok(
            "layer_add",
            json!({"sceneId": id, "layers": [
            {"type": "video", "asset": "c", "trimStart": 0.5, "width": "fill", "height": "fill"}]}),
        )
        .await;
        for (time, disc, clear) in [(0.2, 0.25, 0.75), (1.0, 0.75, 0.25)] {
            let reply = mcp.ok("render", json!({"sceneId": id, "time": time})).await;
            for (_, path) in common::files(&reply) {
                let ((w, h), px) = rgba(&std::fs::read(path).unwrap());
                let (w, h) = (usize::try_from(w).unwrap(), usize::try_from(h).unwrap());
                let px = px.as_chunks::<4>().0;
                let at = |x: f32, y: f32| {
                    let (x, y) = ((x * w as f32) as usize, (y * h as f32) as usize);
                    px[y * w + x]
                };
                let near = |got: [u8; 4], want: [u8; 3]| {
                    assert!(
                        got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 6),
                        "{name} at {time} s, {w}×{h}: {got:?}, not {want:?}"
                    );
                };
                near(at(disc, 0.42), [255, 255, 255]);
                near(at(clear, 0.42), [0, 0, 255]);
                near(at(0.5, 0.95), [0, 128, 127]);
                // White over blue is all blue underneath: less is the black
                // where the clip is clear, showing at the disc's edge.
                let least = px[..w * (h * 3 / 4)].iter().map(|p| p[2]).min().unwrap();
                assert!(
                    least >= 245,
                    "{name} at {time} s, {w}×{h}: a dark edge, blue {least}"
                );
            }
        }
    }
    mcp.stop().await;
}
