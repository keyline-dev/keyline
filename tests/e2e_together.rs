//! End-to-end: several servers on one data folder and workspace, as when two
//! clients are open at once.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Mcp;
use serde_json::{Value, json};

#[tokio::test]
async fn edits_of_one_design_from_two_servers_are_all_kept() {
    let one = Mcp::start("together-edits").await;
    let two = Mcp::start_in(one.data.clone()).await;
    let size = json!([{"id": "a", "width": 300, "height": 300}]);
    let made = one.ok("scene_create", json!({"name": "ad", "sizes": size}));
    assert!(made.await.starts_with("ad v0"));
    let edit = |by: &str, i: usize| {
        let rect = json!({"id": format!("{by}{i}"), "type": "rect", "width": 9, "height": 9});
        json!({"sceneId": "ad", "layers": [rect]})
    };
    for i in 0..12 {
        tokio::join!(
            one.ok("layer_add", edit("one", i)),
            two.ok("layer_add", edit("two", i)),
            one.ok("layer_add", edit("three", i)),
        );
    }
    let path = one.workspace().join("ad/ad.keyline.json");
    let scene: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(scene["layers"].as_array().unwrap().len(), 36);
    assert_eq!(scene["version"], 36);
    two.shut_down().await;
    one.stop().await;
}

#[tokio::test]
async fn one_name_created_by_two_servers_at_once_is_one_design() {
    let one = Mcp::start("together-names").await;
    let two = Mcp::start_in(one.data.clone()).await;
    for i in 0..8 {
        let args =
            json!({"name": format!("ad{i}"), "sizes": [{"id": "a", "width": 300, "height": 300}]});
        let both = tokio::join!(
            one.call("scene_create", args.clone()),
            two.call("scene_create", args)
        );
        let taken = both.0.err().into_iter().chain(both.1.err());
        let taken: Vec<String> = taken.collect();
        assert_eq!(taken.len(), 1, "{taken:?}");
        assert!(taken[0].contains(&format!("a design named ad{i} exists")));
    }
    two.shut_down().await;
    one.stop().await;
}
