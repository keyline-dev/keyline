//! Rendering again: what hasn't changed is the same file, and reads the same.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use common::{Mcp, files};
use serde_json::json;

fn paths(reply: &str) -> Vec<PathBuf> {
    files(reply).map(|(_, path)| path.into()).collect()
}

fn written(path: &Path) -> SystemTime {
    path.metadata().unwrap().modified().unwrap()
}

#[tokio::test]
async fn an_unchanged_render_is_the_same_file_and_reads_the_same() {
    let mcp = Mcp::start("rerender").await;
    let made = mcp.ok(
        "scene_create",
        json!({"width": 200, "height": 200, "sizes": [
        {"id": "one", "width": 200, "height": 200}, {"id": "two", "width": 400, "height": 200}]}),
    );
    let id = made.await.split(' ').next().unwrap().to_owned();
    let layers = json!([
        {"id": "box", "type": "rect", "x": 20, "y": 90, "width": 90, "height": 90, "fill": "#C03020"},
        {"id": "words", "type": "text", "text": "Come and see the farm", "x": 10, "y": 10, "width": 180, "fontSize": 20}
    ]);
    mcp.ok("layer_add", json!({"sceneId": id, "layers": layers}))
        .await;
    let render = json!({"sceneId": id, "format": "jpeg"});

    let first = mcp.ok("render", render.clone()).await;
    let [one, two] = paths(&first).try_into().unwrap();
    let (bytes, times) = (std::fs::read(&one).unwrap(), [written(&one), written(&two)]);
    assert_eq!(mcp.ok("render", render.clone()).await, first);
    assert_eq!([written(&one), written(&two)], times, "nothing was written");

    // Edited or removed since: drawn again.
    std::fs::write(&one, b"painted over").unwrap();
    std::fs::remove_file(&two).unwrap();
    assert_eq!(mcp.ok("render", render.clone()).await, first);
    assert!(std::fs::read(&one).unwrap() == bytes && two.exists());

    // An edit for one size: the other's file is the same under its new name,
    // and the reply is what a server that never saw it before says.
    let ops = json!([{"target": {"id": "box"}, "set": {"media": {"two": {"fill": "#2030C0"}}}}]);
    mcp.ok("layer_update", json!({"sceneId": id, "ops": ops}))
        .await;
    let second = mcp.ok("render", render.clone()).await;
    let [new_one, new_two] = paths(&second).try_into().unwrap();
    assert!(new_one != one && std::fs::read(&new_one).unwrap() == bytes);
    assert!(std::fs::read(&new_two).unwrap() != std::fs::read(&two).unwrap());
    let data = mcp.shut_down().await;
    let fresh = Mcp::start_in(data).await;
    assert_eq!(fresh.ok("render", render).await, second);
    assert!(std::fs::read(&new_one).unwrap() == bytes);
    fresh.stop().await;
}
