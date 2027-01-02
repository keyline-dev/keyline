//! End-to-end: what keeps many renders of large photos fast must not show.
//! Files, previews and replies are the same whatever is kept in memory.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{FARMHOUSE_JPG, Mcp, b64, files, flag_svg};
use serde_json::{Value, json};

/// A photo four ways (corrected, looked up, halftoned, keyed), an SVG at two
/// sizes, and a frame of each moving for the animated formats.
async fn busy_scene(mcp: &Mcp) -> String {
    let made = mcp
        .ok(
            "scene_create",
            json!({"width": 400, "height": 300, "duration": 0.4, "fps": 10, "sizes": [
                {"id": "wide", "width": 400, "height": 300},
                {"id": "tall", "width": 200, "height": 420}]}),
        )
        .await;
    let id = made.split(' ').next().unwrap().to_owned();
    let mut cube = String::from("LUT_3D_SIZE 2\n");
    for i in 0..8 {
        cube += &format!("{} {} {}\n", i & 1, (i >> 1) & 1, f64::from(i >> 2) * 0.8);
    }
    let photo = std::fs::read(FARMHOUSE_JPG).unwrap();
    for (asset, bytes) in [
        ("photo", photo),
        ("flag", flag_svg().into_bytes()),
        ("look", cube.into_bytes()),
    ] {
        let args = json!({"sceneId": id, "id": asset, "base64": b64(&bytes)});
        mcp.ok("asset_add", args).await;
    }
    let image = |asset: &str, x: i32, y: i32, filter: Value| {
        json!({"type": "image", "asset": asset, "x": x, "y": y, "width": 190, "height": 140,
               "filter": filter, "constraints": {"horizontal": "scale", "vertical": "scale"}})
    };
    let mut moving = image("photo", 5, 5, json!({"auto": true, "sharpen": 0.4}));
    moving["animate"] = json!({"scale": [1, 1.2], "duration": 0.4});
    let layers = json!([
        moving,
        image("photo", 205, 5, json!({"lut": "look", "colors": {"greens": {"saturate": 1.5}}})),
        image("photo", 5, 155, json!({"halftone": 4, "auto": true, "key": "#7FB2E5"})),
        image("flag", 205, 155, json!({"auto": true})),
        {"type": "image", "asset": "flag", "x": 300, "y": 10, "width": 60, "height": 40},
        {"id": "title", "type": "text", "text": "The farm", "x": 20, "y": 120, "width": 360, "fontSize": 40,
         "color": "#FFFFFF"}
    ]);
    mcp.ok("layer_add", json!({"sceneId": id, "layers": layers}))
        .await;
    id
}

/// A reply without the folder its files are in, and those files' bytes.
fn portable(mcp: &Mcp, reply: &str) -> (String, Vec<Vec<u8>>) {
    let bytes = files(reply)
        .map(|(_, path)| std::fs::read(path).unwrap())
        .collect();
    let work = mcp.workspace().display().to_string();
    (reply.replace(&work, ""), bytes)
}

#[tokio::test]
async fn memory_files_and_job_limits_change_no_pixel_and_no_reply() {
    let mut all = Vec::new();
    // A folder can't be made inside a file, so that server keeps no pixel
    // files, as on a full disk.
    let here = tempfile::tempdir().unwrap();
    std::fs::write(here.path().join("file"), b"").unwrap();
    let blocked = here.path().join("file").join("photos");
    let blocked = blocked.to_str().unwrap();
    // Keeping everything; again after a restart, with the pixel files there;
    // nothing in memory; no files, and one photo at a time in memory (6.1
    // MB); and drawing one thing at a time.
    let cases: [(&str, &[&str]); 6] = [
        ("first", &[]),
        ("first", &["--max-rows", "9"]),
        ("first", &["--photo-cache", "0"]),
        ("none", &["--photo-cache-dir", blocked]),
        ("one", &["--photo-cache-dir", blocked, "--photo-cache", "7"]),
        ("jobs", &["--jobs", "1"]),
    ];
    for (data, args) in cases {
        let again = data == "first" && !all.is_empty();
        let data = here.path().join(data);
        let warm = data.join("photos").is_dir();
        let mcp = Mcp::start_with(data.clone(), args).await;
        assert_eq!(warm, again);
        let id = busy_scene(&mcp).await;
        let mut got = Vec::new();
        for _ in 0..2 {
            for format in ["png", "jpeg", "webp", "pdf", "apng", "gif"] {
                let reply = mcp
                    .call_raw(
                        "render",
                        json!({"sceneId": id, "format": format, "preview": true}),
                    )
                    .await;
                let sheet = reply.content.iter().find_map(|c| c.as_image()).unwrap();
                got.push((
                    format,
                    sheet.data.clone(),
                    portable(&mcp, &common::text(&reply)),
                ));
            }
        }
        let checks = mcp
            .ok("scene_describe", json!({"sceneId": id, "full": true}))
            .await;
        all.push((args, got, checks.replace(&id, "")));
        mcp.shut_down().await;
        let files = std::fs::read_dir(data.join("photos")).map_or(0, Iterator::count);
        assert_eq!(files > 0, !args.contains(&blocked), "{args:?}");
    }
    let (_, kept, kept_checks) = &all[0];
    for (args, got, checks) in &all[1..] {
        assert_eq!(checks, kept_checks, "{args:?}");
        for (a, b) in kept.iter().zip(got) {
            assert!(a.1 == b.1, "{}'s preview with {args:?}", a.0);
            // Scene ids are random; only the paths hold one.
            let plain = |t: &str| {
                t.split_whitespace()
                    .filter(|w| !w.contains("/renders/") && !w.contains("\\renders\\"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            assert_eq!(plain(&a.2.0), plain(&b.2.0), "{args:?}");
            assert!(!a.2.1.is_empty());
            // A PDF states when it was made.
            if a.0 != "pdf" {
                assert!(a.2.1 == b.2.1, "{}'s files with {args:?}", a.0);
            }
        }
    }
}

#[tokio::test]
async fn a_photo_gone_from_the_store_is_an_error_even_when_kept() {
    let mcp = Mcp::start("volume-gone").await;
    let id = busy_scene(&mcp).await;
    mcp.ok("render", json!({"sceneId": id})).await;
    let assets = mcp.data.join("assets");
    let photo = std::fs::read_dir(&assets)
        .unwrap()
        .map(|e| e.unwrap().path())
        .max_by_key(|p| p.metadata().unwrap().len())
        .unwrap();
    std::fs::remove_file(photo).unwrap();
    for format in ["png", "jpeg", "gif"] {
        let e = mcp
            .call("render", json!({"sceneId": id, "format": format}))
            .await
            .unwrap_err();
        assert!(e.contains("asset photo missing from store"), "{e}");
    }
    let checks = mcp.ok("scene_describe", json!({"sceneId": id})).await;
    assert!(
        checks.contains("asset photo !missing from the store"),
        "{checks}"
    );
    mcp.stop().await;
}

/// A scene whose photo is a token, with the file behind `bad` deleted.
async fn photo_by_token(mcp: &Mcp) -> String {
    let sizes =
        json!([{"id": "a", "width": 120, "height": 80}, {"id": "b", "width": 80, "height": 120}]);
    let made = mcp.ok("scene_create", json!({"sizes": sizes})).await;
    let id = made.split(' ').next().unwrap().to_owned();
    let bad = common::photo_png();
    for (asset, bytes) in [("good", flag_svg().into_bytes()), ("bad", bad.clone())] {
        let args = json!({"sceneId": id, "id": asset, "base64": b64(&bytes)});
        mcp.ok("asset_add", args).await;
    }
    let layers = json!([
        {"type": "image", "asset": "{{photo}}", "width": "fill", "height": "fill"},
        {"type": "text", "text": "{{title}}", "x": 4, "y": 4, "fontSize": 12}
    ]);
    let tokens = json!({"photo": "good", "title": "-"});
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "tokens": tokens, "layers": layers}),
    )
    .await;
    std::fs::remove_file(
        mcp.data
            .join("assets")
            .join(keyline_mcp::store::sha256_hex(&bad)),
    )
    .unwrap();
    id
}

#[tokio::test]
async fn rows_reply_in_order_however_many_draw_at_once() {
    let mcp = Mcp::start("volume-rows").await;
    let id = photo_by_token(&mcp).await;
    let rows: Vec<Value> = (1..=40)
        .map(|i| json!({"title": format!("Row {i}")}))
        .collect();
    let reply = mcp.ok("render", json!({"sceneId": id, "rows": rows})).await;
    let heads: Vec<&str> = reply
        .lines()
        .filter(|l| l.contains("/renders/") || l.contains("\\renders\\"))
        .collect();
    assert_eq!(heads.len(), 80);
    for (n, line) in heads.iter().enumerate() {
        let (row, size) = (n / 2 + 1, ["a", "b"][n % 2]);
        assert!(line.starts_with(&format!("r{row} {size} ")), "{line}");
        assert!(line.contains(&format!("{size}-v3.r{row}.png (")), "{line}");
    }
    // Each row's file is the one it would be alone.
    let alone = mcp
        .ok(
            "render",
            json!({"sceneId": id, "rows": [{"title": "Row 23"}], "sizes": ["b"]}),
        )
        .await;
    let bytes = |line: &str| {
        let rest = line.splitn(3, ' ').nth(2).unwrap();
        std::fs::read(rest.rsplit_once(" (").unwrap().0).unwrap()
    };
    assert!(bytes(alone.lines().next().unwrap()) == bytes(heads[45]));
    mcp.stop().await;
}

#[tokio::test]
async fn a_row_that_fails_keeps_the_rows_before_it() {
    let mcp = Mcp::start("volume-failed-row").await;
    let id = photo_by_token(&mcp).await;
    let rows: Vec<Value> = (1..=12)
        .map(|i| json!({"photo": if i == 4 || i == 9 { "bad" } else { "good" }, "title": format!("{i}")}))
        .collect();
    let e = mcp
        .call("render", json!({"sceneId": id, "rows": rows}))
        .await
        .unwrap_err();
    assert!(e.starts_with("asset bad missing from store"), "{e}");
    let renders = mcp.workspace().join(&id).join("renders");
    let mut written: Vec<String> = std::fs::read_dir(renders)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    written.sort();
    let want: Vec<String> = ["a", "b"]
        .iter()
        .flat_map(|s| (1..=3).map(move |r| format!("{s}-v3.r{r}.png")))
        .collect();
    assert_eq!(written, want);
    mcp.stop().await;
}

#[tokio::test]
async fn edits_of_one_scene_at_once_all_land() {
    let mcp = Mcp::start("volume-edits").await;
    let sizes = json!(["400x4000"]);
    let made = mcp.ok("scene_create", json!({"sizes": sizes})).await;
    let id = made.split(' ').next().unwrap().to_owned();
    let add = |i: usize| {
        let layer =
            json!({"id": format!("t{i}"), "type": "text", "text": "Hi", "x": 10, "y": i * 60});
        mcp.ok("layer_add", json!({"sceneId": id, "layers": [layer]}))
    };
    let replies: [String; 8] = tokio::join!(
        add(0),
        add(1),
        add(2),
        add(3),
        add(4),
        add(5),
        add(6),
        add(7)
    )
    .into();
    let mut versions: Vec<&str> = replies
        .iter()
        .map(|r| r.split(' ').nth(2).unwrap())
        .collect();
    versions.sort_unstable();
    assert_eq!(versions, ["v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8"]);
    let all = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    assert!((0..8).all(|i| all.contains(&format!("t{i} text"))), "{all}");
    mcp.stop().await;
}
