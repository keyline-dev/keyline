//! End-to-end: a call that asks for too much is refused in one line before
//! anything is drawn, and one that runs too long stops with its ffmpeg and
//! leaves no partial file.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use common::Mcp;
use serde_json::{Value, json};

async fn scene(mcp: &Mcp, args: Value) -> String {
    let made = mcp.ok("scene_create", args).await;
    made.split(' ').next().unwrap().to_owned()
}

/// What's in the design's renders folder.
fn renders(mcp: &Mcp, id: &str) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(mcp.workspace().join(id).join("renders")) else {
        return Vec::new();
    };
    dir.map(|e| e.unwrap().path()).collect()
}

/// A minute of video with something to draw in every frame.
async fn long_video(mcp: &Mcp) -> String {
    let size = json!(["1080x1920"]);
    let id = scene(mcp, json!({"sizes": size, "duration": 60, "fps": 60})).await;
    let layer = json!({"type": "rect", "width": 900, "height": 900, "fill": {"noise": 0.5}, "blur": 20,
                       "animate": {"rotate": [0, 360], "duration": 60}});
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [layer]}))
        .await;
    id
}

/// Waits until the server has no child process; panics after 10 s.
fn no_children(mcp: &Mcp) {
    if cfg!(windows) {
        return;
    }
    let pid = mcp.pid.unwrap().to_string();
    let start = Instant::now();
    let children = || {
        let out = Command::new("pgrep").args(["-P", &pid]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    while !children().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "still running");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test]
async fn too_big_a_canvas_is_refused_wherever_it_comes_from() {
    let mcp = Mcp::start("limits-canvas").await;
    let huge = json!({"sizes": [{"id": "huge", "width": 200_000, "height": 200_000}]});
    let fix = "size huge: 200000×200000 is over the limit of 150 megapixels; make it smaller, or start keyline with a higher --max-megapixels";
    assert_eq!(
        mcp.call("scene_create", huge.clone()).await.unwrap_err(),
        fix
    );
    let id = scene(&mcp, json!({"sizes": ["100x100", "a4-portrait"]})).await;
    let ops = json!([{"target": {"scene": true}, "set": huge}]);
    let e = mcp
        .call("layer_update", json!({"sceneId": id, "ops": ops}))
        .await
        .unwrap_err();
    assert!(e.contains(fix), "{e}");
    mcp.ok("render", json!({"sceneId": id})).await;
    // A scene made under a higher limit.
    let data = mcp.shut_down().await;
    let mcp = Mcp::start_with(data, &["--max-megapixels", "1"]).await;
    for (tool, args) in [
        ("render", json!({"sceneId": id})),
        ("scene_describe", json!({"sceneId": id})),
    ] {
        let e = mcp.call(tool, args).await.unwrap_err();
        assert!(e.contains("over the limit of 1 megapixels"), "{e}");
    }
    mcp.ok("render", json!({"sceneId": id, "sizes": ["100x100"]}))
        .await;
    mcp.stop().await;
}

#[tokio::test]
async fn too_many_rows_are_refused_before_any_is_drawn() {
    let mcp = Mcp::start_args("limits-rows", &["--max-rows", "3"]).await;
    let id = scene(&mcp, json!({"sizes": ["50x50"]})).await;
    let text = json!([{"type": "text", "text": "{{t}}", "fontSize": 10}]);
    let add = json!({"sceneId": id, "tokens": {"t": "-"}, "layers": text});
    mcp.ok("layer_add", add).await;
    let rows = |n: i32| {
        (0..n)
            .map(|i| json!({"t": i.to_string()}))
            .collect::<Vec<_>>()
    };
    let e = mcp
        .call("render", json!({"sceneId": id, "rows": rows(4)}))
        .await
        .unwrap_err();
    assert!(
        e.starts_with("4 rows is over the limit of 3; split them"),
        "{e}"
    );
    assert!(renders(&mcp, &id).is_empty());
    mcp.ok("render", json!({"sceneId": id, "rows": rows(3)}))
        .await;
    mcp.stop().await;
}

#[tokio::test]
async fn a_render_that_takes_too_long_stops_and_leaves_nothing() {
    if !common::have_ffmpeg() {
        return;
    }
    let mcp = Mcp::start_args("limits-time", &["--timeout", "1", "--encoder", "software"]).await;
    let id = long_video(&mcp).await;
    for format in ["mp4", "gif"] {
        let start = Instant::now();
        let e = mcp
            .call("render", json!({"sceneId": id, "format": format}))
            .await
            .unwrap_err();
        assert!(
            e.starts_with("stopped after 1 s, the limit for one render") && e.contains("--timeout"),
            "{e}"
        );
        assert!(start.elapsed() < Duration::from_secs(8));
        no_children(&mcp);
        assert!(renders(&mcp, &id).is_empty());
    }
    // The server goes on.
    mcp.ok("scene_describe", json!({"sceneId": id})).await;
    mcp.stop().await;
}
