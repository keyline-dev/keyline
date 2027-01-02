//! End-to-end tests of core features through MCP: web fonts, text
//! fills and outlines, stacks, styles, icons, shapes, masks and per-size
//! changes, with golden renders.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::golden::check_golden;
use common::{CHECK_SVG, LEOPARD_SVG, Mcp, b64, build_reference_ad, flag_svg, photo_png};
use serde_json::json;

/// Web fonts work like CSS: naming a Google Fonts family downloads it once,
/// and a restarted server finds it in its cache instead of downloading again.
#[tokio::test]
#[ignore = "downloads from Google Fonts; run with --ignored"]
async fn web_fonts_download_once_and_survive_a_restart() {
    let mcp = Mcp::start("webfonts").await;
    let id = mcp
        .ok("scene_create", json!({"width": 400, "height": 200, "sizes": [{"id": "a", "width": 400, "height": 200}]}))
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let layer = json!({"sceneId": id, "layers": [{"type": "text", "text": "SALE", "fontFamily": "Anton", "fontSize": 60}]});
    let first = mcp.ok("layer_add", layer.clone()).await;
    assert!(first.starts_with("fetched font Anton ("), "{first}");
    let again = mcp.ok("layer_add", layer.clone()).await;
    assert!(
        !again.contains("fetched"),
        "second use downloaded again: {again}"
    );

    let data = mcp.shut_down().await;
    let index = std::fs::read_to_string(data.join("fonts/index.json")).unwrap();
    assert!(index.contains("\"family\": \"Anton\""), "{index}");

    let mcp = Mcp::start_in(data).await;
    let after_restart = mcp.ok("layer_add", layer).await;
    assert!(
        !after_restart.contains("fetched"),
        "restart lost the cache: {after_restart}"
    );
    let err = mcp
        .call("layer_add", json!({"sceneId": id, "layers": [{"type": "text", "text": "x", "fontFamily": "Not A Real Font Family"}]}))
        .await
        .unwrap_err();
    assert!(err.contains("isn't on Google Fonts"), "{err}");
    mcp.stop().await;
}

/// A leader in a font that kerns its dots apart (Cormorant Garamond) stays
/// in the gap: it never runs back over the dish name.
#[tokio::test]
#[ignore = "downloads from Google Fonts; run with --ignored"]
async fn web_fonts_leaders_in_a_kerned_font_stay_in_the_gap() {
    let mcp = Mcp::start("webfont-leaders").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"sizes": ["600x200"], "background": "#FFFFFF"}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let line = |y: i32, text: &str| {
        json!({"type": "text", "x": 0, "y": y, "width": 600, "fontSize": 40,
        "fontFamily": "Cormorant Garamond", "color": "#000000", "leader": ".", "text": text})
    };
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [
        line(20, "Charred leeks\t$14"), line(120, "Charred leeks")]}),
    )
    .await;
    let reply = mcp.ok("render", json!({"sceneId": id})).await;
    let (_, path) = common::file_of(reply.lines().next().unwrap()).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let n = info.color_type.samples();
    let at = |x: usize, y: usize| buf[y * info.line_size + x * n];
    // Where the name alone ends, on the lower line.
    let end = (0..600)
        .filter(|&x| (120..190).any(|y| at(x, y) < 128))
        .max()
        .unwrap();
    for x in 0..=end + 2 {
        for dy in 0..70 {
            assert_eq!(
                at(x, 20 + dy),
                at(x, 120 + dy),
                "a dot over the name at x {x}"
            );
        }
    }
    mcp.stop().await;
}

/// Arabic is shaped, straight and on a curve: its letters join and run
/// right to left, from a Google Fonts family (Inter has no Arabic).
#[tokio::test]
#[ignore = "downloads from Google Fonts; run with --ignored"]
async fn web_fonts_arabic_joins_straight_and_curved() {
    let mcp = Mcp::start("webfont-arabic").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"sizes": ["600x400"], "background": "#FFFFFF"}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let line = |y: i32, curve: Option<i32>| {
        json!({"type": "text", "x": 0, "y": y, "width": 600, "fontSize": 56,
        "fontFamily": "Noto Naskh Arabic", "color": "#000000", "textAlign": "center",
        "text": "مرحبا بالعالم", "curve": curve})
    };
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [line(30, None), line(200, Some(150))]}),
    )
    .await;
    let reply = mcp.ok("render", json!({"sceneId": id})).await;
    let (_, path) = common::file_of(reply.lines().next().unwrap()).unwrap();
    check_golden("arabic.png", &std::fs::read(path).unwrap());
    mcp.stop().await;
}

/// Two servers on one data dir (two agent sessions, or a benchmark that
/// renders the agent's scene itself): a font one fetched after the other
/// started is used by both, not silently replaced by Inter.
#[tokio::test]
#[ignore = "downloads from Google Fonts; run with --ignored"]
async fn a_font_fetched_by_another_server_is_used_not_replaced() {
    let early = Mcp::start("shared-fonts").await;
    let late_data = early.data.clone();
    let id = early
        .ok("scene_create", json!({"width": 600, "height": 200, "sizes": [{"id": "a", "width": 600, "height": 200}]}))
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    // `early` started before the font existed; `other` fetches it.
    let other = Mcp::start_in(late_data).await;
    let fetched = other
        .ok("layer_add", json!({"sceneId": id,
            "layers": [
                {"id": "t", "type": "text", "text": "GLIDDEN", "fontFamily": "Montserrat", "fontWeight": 900, "fontSize": 60}]}))
        .await;
    assert!(fetched.starts_with("fetched font Montserrat"), "{fetched}");
    let width = |d: &str| {
        d.lines()
            .find(|l| l.trim_start().starts_with("t text"))
            .and_then(|l| l.split_whitespace().nth(3))
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let theirs = width(
        &other
            .ok("scene_describe", json!({"sceneId": id, "full": true}))
            .await,
    );
    let ours = width(
        &early
            .ok("scene_describe", json!({"sceneId": id, "full": true}))
            .await,
    );
    assert_eq!(ours, theirs, "the early server measured another font");
    early.ok("render", json!({"sceneId": id})).await;
    other.stop().await;
    early.stop().await;
}

/// Text painted with images: a word in a flag, a word in a repeating pattern,
/// outlined and tilted, over a tiled background.
#[tokio::test]
async fn text_can_be_filled_with_images_and_outlined() {
    let mcp = Mcp::start("textfill").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 1080, "height": 1080, "background": "#111111", "sizes": [
                {"id": "square", "width": 1080, "height": 1080},
                {"id": "story", "width": 1080, "height": 1920}
            ]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "flag", "base64": b64(flag_svg().as_bytes())}),
    )
    .await;
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "leopard", "base64": b64(LEOPARD_SVG.as_bytes())}),
    )
    .await;
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id,
            "layers": [
                {"id": "pattern", "type": "image", "asset": "leopard", "fit": "tile", "tileScale": 1.5, "width": 1080, "height": 1080, "opacity": 0.35, "constraints": {"horizontal": "stretch", "vertical": "stretch"}},
                {"id": "usa", "type": "text", "text": "USA", "x": 90, "y": 170, "width": 900, "height": 330, "fontSize": 320, "fontWeight": 900, "textAlign": "center", "rotate": -8, "constraints": {"horizontal": "center", "vertical": "center"}, "fill": {"image": "flag"}, "stroke": {"width": 8, "color": "#FFFFFF", "align": "center"}},
                {"id": "leopard", "type": "text", "text": "LEOPARD", "x": 60, "y": 620, "width": 960, "height": 200, "fontSize": 190, "fontWeight": 900, "textAlign": "center", "rotate": 6, "constraints": {"horizontal": "center", "vertical": "center"}, "fill": {"fit": "tile", "tileScale": 0.8, "image": "leopard"}, "stroke": {"width": 5, "color": "#1A1A1A", "align": "center"}}]}))
        .await;
    assert!(reply.lines().next().unwrap().ends_with(" ok"), "{reply}");

    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    for (size, path) in common::files(&rendered) {
        check_golden(
            &format!("textfill-{size}.png"),
            &std::fs::read(path).unwrap(),
        );
    }
    mcp.stop().await;
}

#[tokio::test]
async fn stacks_lay_out_rows_and_columns_at_every_size() {
    let mcp = Mcp::start("stacks").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 1080, "height": 600, "sizes": [
                {"id": "banner", "width": 1080, "height": 600},
                {"id": "wide", "width": 1600, "height": 600}
            ]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "check", "base64": b64(CHECK_SVG.as_bytes())}),
    )
    .await;
    // Three centered columns, spread evenly across a full-width row: no x or
    // y below the row, and it keeps its spacing when the row stretches.
    let column = |label: &str, name: &str| {
        json!({"type": "frame",
            "flexDirection": "column",
            "gap": 8,
            "alignItems": "center",
            "children": [
                {"type": "image", "asset": "check", "width": 48, "height": 48},
                {"type": "text", "text": label, "fontSize": 20, "fontWeight": 700, "color": "#1B2A5C"},
                {"type": "text", "text": name, "fontSize": 48, "fontWeight": 800, "color": "#D0202E"}]})
    };
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id,
            "layers": [
                {"id": "row", "type": "frame", "y": 180, "width": 1080, "height": 240, "constraints": {"horizontal": "stretch"}, "flexDirection": "row", "alignItems": "center", "justifyContent": "space-evenly", "children": [column("MAYOR", "GLIDDEN"), column("COUNCIL", "CHO"), column("COUNCIL", "JETHANI")]}]}))
        .await;
    assert!(reply.lines().next().unwrap().ends_with(" ok"), "{reply}");

    let d = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    // Asset sizes come first, so images can be placed without guessing.
    assert!(d.starts_with("assets check 40×40\n"), "{d}");
    assert!(d.contains("row frame 0,180 1080×240"), "{d}");
    assert!(d.contains("row frame 0,180 1600×240"), "{d}");

    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    for (size, path) in common::files(&rendered) {
        check_golden(&format!("stacks-{size}.png"), &std::fs::read(path).unwrap());
    }
    mcp.stop().await;
}

#[tokio::test]
async fn styles_icons_shapes_masks_and_focus_work_end_to_end() {
    let mcp = Mcp::start("kit").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 960, "height": 540, "sizes": [
                {"id": "card", "width": 960, "height": 540},
                {"id": "tall", "width": 960, "height": 800}
            ]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "photo", "base64": b64(&photo_png())}),
    )
    .await;
    // One step: a red circle with a white icon, a title and a note.
    let step = |icon: &str, set: &str, title: &str| {
        json!({"type": "frame",
            "flexDirection": "column",
            "gap": 10,
            "alignItems": "center",
            "children": [
                {"type": "frame", "width": 64, "height": 64, "children": [{"type": "ellipse", "width": 64, "height": 64, "fill": "#D0202E"}, {"type": "icon", "name": icon, "set": set, "color": "#FFFFFF", "x": 18, "y": 18, "width": 28, "height": 28}]},
                {"type": "text", "text": title, "style": "step"},
                {"type": "text", "text": "by Nov. 3", "style": "note"}]})
    };
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id,
            "styles": {"step": {"fontSize": 30, "fontWeight": 800, "color": "#1B2A5C"}, "note": {"fontSize": 18, "color": "#4B5563"}},
            "layers": [
                {"id": "photo", "type": "image", "asset": "photo", "width": 960, "height": 260, "focus": [0.5, 0.2], "constraints": {"horizontal": "stretch", "vertical": "stretch"}, "mask": {"from": [0.5, 0], "to": [0.5, 0.4], "stops": [{"offset": 0, "color": "#00000000"}, {"offset": 1, "color": "#000000"}]}},
                {"id": "rule", "type": "line", "x": 40, "y": 290, "width": 880, "constraints": {"horizontal": "stretch", "vertical": "bottom"}, "stroke": {"width": 2, "color": "#CFD3DA"}},
                {"id": "steps", "type": "frame", "y": 320, "width": 960, "height": 190, "constraints": {"horizontal": "stretch", "vertical": "bottom"}, "flexDirection": "row", "alignItems": "flex-start", "justifyContent": "space-evenly", "children": [step("mail", "lucide", "MAIL IT"), step("location-dot", "solid", "DROP IT"), step("landmark", "lucide", "HAND IT IN")]}]}))
        .await;
    // A short band crops its photo: the agent's choice, nothing to fix.
    assert!(
        reply.starts_with("added photo,rule,steps v2 ok") && !reply.contains(" !"),
        "{reply}"
    );

    // Restyling is one edit to the style, not one per layer.
    let reply = mcp
        .ok(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"style": "step"}, "set": {"color": "#D0202E"}}]}),
        )
        .await;
    assert!(reply.starts_with("changed step v"), "{reply}");
    let err = mcp
        .call(
            "layer_add",
            json!({"sceneId": id, "layers": [{"type": "icon", "name": "envelope"}]}),
        )
        .await
        .unwrap_err();
    assert!(err.contains("no lucide icon envelope"), "{err}");

    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    for (size, path) in common::files(&rendered) {
        check_golden(&format!("kit-{size}.png"), &std::fs::read(path).unwrap());
    }
    mcp.stop().await;
}

#[tokio::test]
async fn at_adapts_one_size_without_touching_the_others() {
    let mcp = Mcp::start("at").await;
    let id = build_reference_ad(&mcp).await;
    let before = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    // The skyscraper's footer is tiny at scale 0.28; make it bigger there only.
    let reply = mcp
        .ok(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"id": "footer"}, "set": {"media": {"sky": {"fontSize": 40}}}}]}),
        )
        .await;
    assert!(reply.starts_with("changed footer v"), "{reply}");
    let after = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    let footer = |d: &str, size: &str| {
        d.split(&format!("{size} "))
            .nth(1)
            .and_then(|s| s.lines().find(|l| l.trim_start().starts_with("footer ")))
            .unwrap()
            .to_owned()
    };
    assert_eq!(footer(&before, "portrait"), footer(&after, "portrait"));
    assert_ne!(footer(&before, "sky"), footer(&after, "sky"));
    assert!(footer(&after, "sky").contains(" 11px"), "{after}");
    let err = mcp
        .call(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"id": "footer"}, "set": {"media": {"tiny": {"fontSize": 9}}}}]}),
        )
        .await
        .unwrap_err();
    assert!(err.contains("no size or aspect class tiny"), "{err}");
    mcp.stop().await;
}

#[tokio::test]
async fn renders_jpeg_webp_and_pdf_and_fit_a_file_size_cap() {
    let mcp = Mcp::start("formats").await;
    let id = build_reference_ad(&mcp).await;
    let paths = |reply: &str| -> Vec<(String, String)> {
        reply
            .lines()
            .filter(|l| !l.starts_with(' ') && !l.starts_with("fonts: "))
            .map(|l| {
                let mut w = l.splitn(3, ' ');
                let size = w.next().unwrap().to_owned();
                let path = w.next().unwrap().to_owned();
                (size, format!("{path} {}", w.next().unwrap_or("")))
            })
            .collect()
    };
    let file = |p: &str| std::fs::read(p.split(' ').next().unwrap()).unwrap();

    let jpeg = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "jpeg", "sizes": ["portrait"]}),
        )
        .await;
    let (_, p) = &paths(&jpeg)[0];
    assert!(p.contains(".jpg"), "{jpeg}");
    let full = file(p);
    assert!(full.starts_with(&[0xFF, 0xD8]));

    // A cap below the quality-90 size lowers the quality and says so.
    let cap = full.len() / 1024 * 2 / 3;
    let capped = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "jpeg", "maxKB": cap, "sizes": ["portrait"]}),
        )
        .await;
    let (_, p) = &paths(&capped)[0];
    assert!(p.contains(" quality "), "{capped}");
    assert!(file(p).len() <= cap * 1024);

    let webp = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "webp", "sizes": ["portrait"]}),
        )
        .await;
    assert_eq!(&file(&paths(&webp)[0].1)[8..12], b"WEBP");

    let pdf = mcp
        .ok("render", json!({"sceneId": id, "format": "pdf"}))
        .await;
    // The page in points, and the photo's print resolution: 1600 px across
    // a 1080 pt band cropped to cover it, 107 dpi.
    assert!(pdf.contains(" (1080×1350 pt, images ≥ 107 dpi, "), "{pdf}");
    // A cap nothing meets: the photo's quality lowered all the way, said.
    let capped = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "pdf", "maxKB": 1, "sizes": ["portrait"]}),
        )
        .await;
    assert!(capped.contains(" quality 30 !too-big"), "{capped}");
    for (size, p) in paths(&pdf) {
        let bytes = file(&p);
        assert!(bytes.starts_with(b"%PDF"), "{size}");
        // Vector: the text is set in fonts (Type3 outlines for variable
        // fonts), not painted as pixels.
        assert!(bytes.windows(11).any(|w| w == b"/Type /Font"), "{size}");
    }

    let e = mcp
        .call("render", json!({"sceneId": id, "format": "bmp"}))
        .await
        .unwrap_err();
    assert!(e.contains("unknown variant `bmp`"), "{e}");
    // Animated formats need a scene that moves.
    let e = mcp
        .call("render", json!({"sceneId": id, "format": "gif"}))
        .await
        .unwrap_err();
    assert!(e.contains("gif needs an animated scene"), "{e}");
    mcp.stop().await;
}

/// A new 400×300 scene's id.
async fn new_scene(mcp: &Mcp) -> String {
    mcp.ok("scene_create", json!({"sizes": ["400x300"]}))
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned()
}

/// The error `asset_add` gives for a local path.
async fn path_refused(mcp: &Mcp, id: &str, path: &std::path::Path) -> String {
    mcp.call(
        "asset_add",
        json!({"sceneId": id, "path": path.display().to_string()}),
    )
    .await
    .unwrap_err()
}

/// Local paths: read only inside a folder the server was started with,
/// and never through a symlink that leads outside it.
#[tokio::test]
async fn assets_come_from_local_paths_only_where_allowed() {
    let base = std::env::temp_dir().join(format!("keyline-mcp-e2e-paths-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (allowed, outside) = (base.join("allowed"), base.join("outside"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(allowed.join("photo.png"), photo_png()).unwrap();
    std::fs::write(outside.join("photo.png"), photo_png()).unwrap();

    // Without --folder, only ~/keyline.
    let home = Mcp::start("paths-home").await;
    let id = new_scene(&home).await;
    let e = path_refused(&home, &id, &allowed.join("photo.png")).await;
    assert!(e.contains("outside the folders"), "{e}");
    let mine = home.workspace().join("photo.png");
    std::fs::write(&mine, photo_png()).unwrap();
    let reply = home
        .ok(
            "asset_add",
            json!({"sceneId": id, "id": "mine", "path": "~/keyline/photo.png"}),
        )
        .await;
    assert!(reply.starts_with("mine "), "{reply}");
    home.stop().await;

    let dir = allowed.display().to_string();
    let on = Mcp::start_args("paths-on", &["--folder", &dir]).await;
    let id = new_scene(&on).await;
    let reply = on
        .ok(
            "asset_add",
            json!({"sceneId": id, "id": "photo", "path": allowed.join("photo.png").display().to_string()}),
        )
        .await;
    assert!(reply.starts_with("photo "), "{reply}");
    for p in [
        outside.join("photo.png"),
        allowed.join("../outside/photo.png"),
    ] {
        let e = path_refused(&on, &id, &p).await;
        assert!(e.contains("outside the folders"), "{p:?}: {e}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, allowed.join("door")).unwrap();
        let e = path_refused(&on, &id, &allowed.join("door/photo.png")).await;
        assert!(e.contains("outside the folders"), "{e}");
    }
    on.stop().await;
}

#[test]
fn the_command_line_explains_itself() {
    let run = |arg: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
            .arg(arg)
            .output()
            .unwrap()
    };
    let help = run("--help");
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(help.status.success(), "{text}");
    for word in ["--folder", "--data", "--renderer", "--ffmpeg", "--encoder"] {
        assert!(text.contains(word), "{word} missing from --help");
    }
    let bad = run("--bogus");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("see keyline-mcp --help"));
}

#[tokio::test]
async fn the_scene_itself_is_edited_like_a_layer() {
    let mcp = Mcp::start("scene-set").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 400, "height": 400, "sizes": ["400x400"]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let reply = mcp
        .ok(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"scene": true},
                "set": {"background": "#000", "sizes": ["200x100"]}}]}),
        )
        .await;
    assert_eq!(reply, "changed scene v1 ok");
    // The new size renders, on the new background.
    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let (size, path) = common::file_of(rendered.lines().next().unwrap()).unwrap();
    assert_eq!(size, "200x100", "{rendered}");
    let (dims, px) = common::golden::rgba(&std::fs::read(path).unwrap());
    assert_eq!(dims, (200, 100));
    assert_eq!(px[..4], [0, 0, 0, 255]);
    let e = mcp
        .call(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"scene": true}, "set": {"fill": "#FFF"}}]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("the scene takes background, sizes"), "{e}");
    mcp.stop().await;
}

#[tokio::test]
async fn an_inline_svg_comes_as_a_data_url() {
    let mcp = Mcp::start("data-url").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 100, "height": 100, "sizes": ["100x100"]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    // As agents write it: unencoded text, `#` as %23.
    let svg = "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='24' \
height='24'><rect width='24' height='24' fill='%23D0202E'/></svg>";
    let reply = mcp
        .ok("asset_add", json!({"sceneId": id, "id": "dot", "url": svg}))
        .await;
    assert!(reply.starts_with("dot 24×24"), "{reply}");
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [{"type": "image", "asset": "dot", "width": 100, "height": 100}]}),
    )
    .await;
    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let path = common::file_of(rendered.lines().next().unwrap()).unwrap().1;
    let (_, px) = common::golden::rgba(&std::fs::read(path).unwrap());
    assert_eq!(px[..4], [0xD0, 0x20, 0x2E, 255]);
    mcp.stop().await;
}

#[tokio::test]
async fn an_svg_cant_show_a_file_outside_the_folders() {
    let mcp = Mcp::start("svg-link").await;
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret.svg");
    std::fs::write(
        &secret,
        "<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24'>\
<rect width='24' height='24' fill='red'/></svg>",
    )
    .unwrap();
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 100, "height": 100, "background": "#FFFFFF", "sizes": ["100x100"]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let svg = format!(
        "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='24' \
height='24'><image href='{}' width='24' height='24'/></svg>",
        secret.to_str().unwrap().replace('\\', "/")
    );
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "link", "url": svg}),
    )
    .await;
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [{"type": "image", "asset": "link", "width": 100, "height": 100}]}),
    )
    .await;
    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let path = common::file_of(rendered.lines().next().unwrap()).unwrap().1;
    let (_, px) = common::golden::rgba(&std::fs::read(path).unwrap());
    assert_eq!(px[50 * 400 + 200..][..4], [255, 255, 255, 255]);
    mcp.stop().await;
}

#[test]
fn render_draws_a_scene_file_and_fails_on_a_defect() {
    let dir = std::env::temp_dir().join(format!("keyline-mcp-e2e-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("ad.json");
    std::fs::write(
        &scene,
        json!({"width": 400, "height": 200, "sizes": ["400x200", {"id": "small", "width": 200, "height": 100}],
            "tokens": {"headline": "Sale"},
            "layers": [{"id": "h", "type": "text", "text": "{{headline}}", "place": "center", "fontSize": 40}]})
        .to_string(),
    )
    .unwrap();
    let rows = dir.join("rows.json");
    std::fs::write(
        &rows,
        r#"[{"headline": "Hi"}, {"headline": "A headline far too long for any of these sizes"}]"#,
    )
    .unwrap();
    let run = |extra: &[&str]| {
        let out = dir.join("out");
        let _ = std::fs::remove_dir_all(&out);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
            .arg("render")
            .arg(&scene)
            .args(["--renderer", "cpu", "--data"])
            .arg(dir.join("data"))
            .arg("--out")
            .arg(&out)
            .args(extra)
            .output()
            .unwrap();
        let mut files: Vec<String> = std::fs::read_dir(&out)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            files,
        )
    };
    // Fits: every size, exit 0.
    let (code, text, files) = run(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(files, ["400x200-v0.png", "small-v0.png"]);
    // The facts an edit's reply carries.
    assert!(text.contains("smallest text: 400x200 "), "{text}");
    // One row per variant; the long one is a defect, so a script fails.
    let (code, text, files) = run(&["--rows", rows.to_str().unwrap(), "--size", "400x200"]);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(files, ["400x200-v0.r1.png", "400x200-v0.r2.png"]);
    assert!(
        text.contains("r2 400x200 h text") && text.contains("!clipped"),
        "{text}"
    );
    // Only the sizes drawn, every line of a row tagged with it, and the
    // facts for the drawn size only.
    assert!(
        !text.lines().any(|l| l.starts_with("small ")
            || l.contains("r1 small ")
            || l.contains("r2 small ")
            || l.contains(", small ")
            || l.starts_with("400x200 h ")),
        "only the sizes drawn: {text}"
    );
    assert!(
        text.contains("r2 smallest text: 400x200 40px (h)\n"),
        "{text}"
    );
    // --check: the same checks, nothing drawn.
    let (check_code, checked, files) = run(&[
        "--rows",
        rows.to_str().unwrap(),
        "--size",
        "400x200",
        "--check",
    ]);
    assert_eq!(check_code, Some(1), "{checked}");
    assert!(files.is_empty(), "{files:?}");
    // A render also lists its layout, the agent's eyes (a line per layer,
    // indented); --check draws nothing, so it has the checks alone.
    assert!(text.contains("\n h text 180,76 40×48 40px\n"), "{text}");
    let checks: Vec<&str> = text
        .lines()
        .filter(|l| !l.contains(".png (") && !l.starts_with("fonts:") && !l.starts_with(' '))
        .collect();
    assert_eq!(checked.lines().collect::<Vec<_>>(), checks, "{checked}");
    // Render flags without render are a mistake.
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
        .args(["--out", "x"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&o.stderr).contains("go with render"));
}

#[test]
fn the_render_command_takes_a_time_a_quality_and_a_size_cap() {
    let dir = std::env::temp_dir().join(format!("keyline-mcp-e2e-cliflags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("ad.json");
    std::fs::write(
        &scene,
        json!({"width": 200, "height": 100, "sizes": ["200x100"], "duration": 2,
            "layers": [{"type": "rect", "width": "fill", "height": "fill", "fill": "linear-gradient(90deg, #D0202E, #1B2A5C, #F5C518, #0A7D4B)",
                "enter": {"effect": "fade", "duration": 1}},
                {"type": "text", "text": "Quality", "fontSize": 28, "place": "center"}]})
        .to_string(),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = dir.join("out");
        let _ = std::fs::remove_dir_all(&out);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
            .arg("render")
            .arg(&scene)
            .args(["--renderer", "cpu", "--data"])
            .arg(dir.join("data"))
            .arg("--out")
            .arg(&out)
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{}{}",
            String::from_utf8_lossy(&o.stderr),
            String::from_utf8_lossy(&o.stdout)
        );
        let mut files: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        (String::from_utf8_lossy(&o.stdout).into_owned(), files)
    };
    let (text, files) = run(&["--time", "0.5"]);
    assert!(
        files.iter().all(|f| f.contains("at0.5s")),
        "{files:?} {text}"
    );
    let size = |args: &[&str]| {
        let (_, files) = run(args);
        std::fs::metadata(dir.join("out").join(&files[0]))
            .unwrap()
            .len()
    };
    let (low, high) = (
        size(&["--format", "jpeg", "--quality", "5"]),
        size(&["--format", "jpeg", "--quality", "95"]),
    );
    assert!(low < high, "quality 5: {low} bytes, 95: {high}");
    let (text, _) = run(&["--format", "jpeg", "--max-kb=1"]);
    assert!(
        text.contains(" quality ") || text.contains("!too-big"),
        "{text}"
    );
    // The preview sheet of an animated scene: six moments.
    let (text, files) = run(&["--preview", "--format", "gif"]);
    assert!(files.contains(&"ad-preview.png".to_owned()), "{files:?}");
    assert!(text.contains("preview at "), "{text}");
}

#[tokio::test]
async fn edits_say_what_the_checks_see_in_masks_tags_leaders_and_shadows() {
    let mcp = Mcp::start("checks-more").await;
    let id = mcp
        .ok("scene_create", json!({"sizes": ["400x300"]}))
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id,
            "styles": {"accent": {"color": "#D0202E", "letterSpacing": 2}},
            "layers": [
                {"id": "fade", "type": "rect", "width": 400, "height": 60, "fill": "#1B2A5C",
                 "mask": "linear-gradient(180deg, #000 0%, rgba(0,0,0,0) 100%)"},
                {"id": "t", "type": "text", "y": 70, "text": "Big <accent>news</accent>", "fontSize": 20},
                {"id": "menu", "type": "text", "y": 110, "width": 200, "fontSize": 16, "leader": ".",
                 "text": "Charred leeks with brown butter\t$14"},
                {"id": "copy", "type": "frame", "y": 200, "flexDirection": "column", "children": [
                    {"id": "cta", "type": "rect", "width": 120, "height": 40, "fill": "#D0202E",
                     "shadow": {"y": 8, "blur": 16, "color": "#00000055"}}]}]}))
        .await;
    for want in [
        "hint: <accent> drops letterSpacing",
        r#"!leader "Charred leeks with b…" meets "$14""#,
        "warn shadow clipped by copy",
    ] {
        assert!(reply.contains(want), "{want}: {reply}");
    }
    let e = mcp
        .call(
            "layer_update",
            json!({"sceneId": id, "ops": [
            {"target": {"id": "t"}, "set": {"media": {"400x300": {"style": "accent"}}}}]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("can't change style"), "{e}");
    let e = mcp
        .call(
            "layer_add",
            json!({"sceneId": id, "layers": [
            {"type": "rect", "width": 10, "height": 10, "mask": {"shapes": "x"}}]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains(r#"{"angle":180,"stops":["#), "{e}");
    mcp.stop().await;
}

#[tokio::test]
async fn a_shape_that_paints_nothing_is_flagged() {
    let mcp = Mcp::start("invisible").await;
    let id = mcp
        .ok("scene_create", json!({"sizes": ["400x300"]}))
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    // A divider as an agent sent it: hairlines at alpha 0 around a diamond.
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id, "layers": [
            {"id": "divider", "type": "frame", "width": 300, "height": 6, "flexDirection": "row",
             "alignItems": "center", "gap": 14, "children": [
                {"id": "left", "type": "rect", "height": 2, "flexGrow": 1, "fill": "rgba(216,161,91,0)"},
                {"id": "dot", "type": "rect", "width": 6, "height": 6, "rotate": 45, "fill": "#D8A15B"},
                {"id": "right", "type": "rect", "height": 2, "flexGrow": 1, "fill": "rgba(216,161,91,0)"}]}]}))
        .await;
    for side in ["left", "right"] {
        assert!(
            reply
                .lines()
                .any(|l| l.starts_with(&format!("400x300 {side} rect"))
                    && l.ends_with(" warn invisible (no visible fill or stroke)")),
            "{reply}"
        );
    }
    assert!(!reply.contains("dot warn"), "{reply}");
    mcp.stop().await;
}

#[test]
fn without_data_the_home_folder_holds_it_on_every_os() {
    // Windows has no HOME; its home folder is USERPROFILE.
    let home = std::env::temp_dir().join(format!("keyline-mcp-e2e-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let scene = home.join("ad.json");
    std::fs::write(
        &scene,
        json!({"width": 100, "height": 100, "sizes": ["100x100"], "layers": [{"type": "rect", "fill": "#000"}]})
            .to_string(),
    )
    .unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
        .arg("render")
        .arg(&scene)
        .args(["--renderer", "cpu", "--out"])
        .arg(home.join("out"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(home.join(".keyline-mcp").join("scenes").is_dir());
}

#[test]
#[ignore = "needs the network (Google Fonts)"]
fn web_fonts_a_scene_file_names_are_fetched_before_it_is_checked() {
    let dir = std::env::temp_dir().join(format!("keyline-mcp-e2e-tplfont-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("ad.json");
    std::fs::write(
        &scene,
        json!({"width": 200, "height": 100, "sizes": ["200x100"],
            "layers": [{"type": "text", "text": "Hi", "fontFamily": "Poppins", "fontSize": 30}]})
        .to_string(),
    )
    .unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
        .arg("render")
        .arg(&scene)
        .args(["--renderer", "cpu", "--data"])
        .arg(dir.join("data"))
        .arg("--out")
        .arg(dir.join("out"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(dir.join("out").join("200x100-v0.png").is_file());
    // Nothing is left behind in the data folder.
    for sub in ["scenes", "renders"] {
        let left = std::fs::read_dir(dir.join("data").join(sub))
            .unwrap()
            .count();
        assert_eq!(left, 0, "{sub}");
    }
}

#[tokio::test]
async fn css_written_where_the_scene_has_its_own_form_is_accepted() {
    let mcp = Mcp::start("css-slips").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 600, "height": 400, "sizes": [{"id": "s", "width": 600, "height": 400}]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    // Every slip here was a whole batch refused in the versus-browser runs.
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id, "layers": [
            {"id": "page", "type": "stack", "width": "fill", "height": "fill", "padding": "48px 40px",
             "fill": {"gradient": {"type": "radial", "stops": [{"position": 0, "color": "#2A1F6B"}, {"position": 1, "color": "#0F1226"}]}},
             "children": [
                {"id": "rule", "type": "rectangle", "width": 80, "height": 4, "fill": "#7C5CFF"},
                {"id": "title", "type": "text", "text": "Shipping at the speed of trust", "fontSize": "48px", "color": "#fff"},
                {"id": "cta", "type": "frame", "flexDirection": "row", "paddingTop": 14, "paddingBottom": 14, "paddingLeft": 28, "paddingRight": 28,
                 "borderRadius": "999px", "fill": "#7C5CFF", "shadow": "0 12px 32px rgba(124,92,255,0.35)", "border": "2px solid #ffffff33",
                 "children": [{"id": "ctaText", "type": "text", "text": "Get tickets", "fontSize": 24, "color": "#fff"}]}]},
            {"id": "footer", "type": "frame", "width": "fill", "y": 320, "padding": 24,
             "children": [{"id": "paid", "type": "text", "text": "Paid for by Willowmere Forward", "color": "#fff"}]}]}))
        .await;
    assert!(reply.starts_with("added page,footer"), "{reply}");
    assert!(!reply.contains(" !"), "{reply}");
    mcp.stop().await;
}

#[tokio::test]
async fn an_update_replaces_children_and_moves_layers() {
    let mcp = Mcp::start("tree-edits").await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"width": 400, "height": 300, "sizes": [{"id": "s", "width": 400, "height": 300}]}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [
        {"id": "bg", "type": "frame", "width": "fill", "height": "fill", "fill": "#0F1226", "children": []},
        {"id": "glow", "type": "ellipse", "x": 250, "y": -50, "width": 200, "height": 200, "fill": "#7C5CFF55"},
        {"id": "col", "type": "frame", "layout": "vertical", "x": 20, "y": 20, "gap": 8, "children": [
            {"id": "old", "type": "text", "text": "Old", "color": "#fff"}]}]}))
        .await;
    // What benchmark agents tried, refused before: new children, and a move.
    let reply = mcp
        .ok("layer_update", json!({"sceneId": id, "ops": [
            {"target": {"id": "col"}, "set": {"children": [
                {"id": "title", "type": "text", "text": "New title", "fontSize": 32, "color": "#fff"},
                {"id": "sub", "type": "text", "text": "and a line", "color": "#fff"}]}},
            {"target": {"id": "glow"}, "set": {"parent": "bg", "opacity": 0.6}}]}))
        .await;
    assert!(reply.starts_with("changed col,glow"), "{reply}");
    let full = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    assert!(full.contains("  title text"), "{full}");
    assert!(!full.contains("old text"), "{full}");
    assert!(full.contains("  glow ellipse"), "inside bg now: {full}");
    // A divider first in the column, as CSS `order` would put it.
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [
        {"id": "rule", "type": "rect", "parent": "col", "order": 0, "width": "fill", "height": 2, "fill": "#7C5CFF"}]}))
        .await;
    let full = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    let col: Vec<&str> = full
        .lines()
        .skip_while(|l| !l.contains(" col frame"))
        .skip(1)
        .take(2)
        .collect();
    assert!(
        col[0].contains("rule rect") && col[1].contains("title text"),
        "{full}"
    );
    mcp.stop().await;
}

#[tokio::test]
async fn a_named_design_keeps_its_scene_and_renders_in_its_folder() {
    let mcp = Mcp::start("design-folder").await;
    let created = mcp
        .ok(
            "scene_create",
            json!({"name": "sale", "sizes": ["200x100"]}),
        )
        .await;
    // `~\keyline\sale` on Windows.
    let folder = std::path::Path::new("~").join("keyline").join("sale");
    assert!(
        created.starts_with(&format!("sale v0 in {}", folder.display())),
        "{created}"
    );
    let e = mcp
        .call(
            "scene_create",
            json!({"name": "sale", "sizes": ["200x100"]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("a design named sale exists"), "{e}");
    let rendered = mcp.ok("render", json!({"sceneId": "sale"})).await;
    let (_, file) = common::files(&rendered).next().unwrap();
    let design = std::fs::canonicalize(mcp.workspace().join("sale")).unwrap();
    assert_eq!(
        std::path::Path::new(file),
        design.join("renders/200x100-v0.png")
    );
    assert!(design.join("sale.keyline.json").is_file());

    // Another session continues it by name; a wrong one lists the designs.
    let data = mcp.shut_down().await;
    let mcp = Mcp::start_in(data).await;
    mcp.ok("scene_describe", json!({"sceneId": "sale"})).await;
    let e = mcp
        .call("scene_describe", json!({"sceneId": "sael"}))
        .await
        .unwrap_err();
    assert_eq!(e, "no scene sael; designs: sale");
    mcp.stop().await;
}

#[test]
fn render_pages_writes_one_pdf_with_a_page_per_size() {
    let dir = std::env::temp_dir().join(format!("keyline-mcp-e2e-pages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy("tests/golden/macos/arabic.png", dir.join("sign.png")).unwrap();
    let scene = dir.join("form.json");
    let page = |id: &str| json!({"id": id, "width": 816, "height": 1056});
    std::fs::write(
        &scene,
        json!({"width": 816, "height": 1056, "sizes": [page("p1"), page("p2"), page("p3")],
            "assets": {"sign": "sign.png"},
            "layers": [
                {"id": "t", "type": "text", "text": "Consent form", "place": "center", "fontSize": 40},
                {"id": "s", "type": "image", "asset": "sign", "width": 200, "height": 80,
                    "media": {"p1": {"hidden": true}, "p2": {"hidden": true}}}]})
        .to_string(),
    )
    .unwrap();
    let out = dir.join("out");
    let run = |extra: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
            .arg("render")
            .arg(&scene)
            .arg("--data")
            .arg(dir.join("data"))
            .arg("--out")
            .arg(&out)
            .args(extra)
            .output()
            .unwrap()
    };
    let o = run(&["--format", "pdf", "--pages"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{o:?}");
    assert!(text.contains("pages-v0.pdf (3 pages, "), "{text}");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    let read =
        |name: &str| String::from_utf8_lossy(&std::fs::read(out.join(name)).unwrap()).into_owned();
    let pdf = read("pages-v0.pdf");
    assert!(pdf.contains("/Count 3"), "three pages");
    assert_eq!(pdf.matches("/Subtype /Image").count(), 1, "the signature");
    // Three pages of the same text embed the fonts one page does.
    let o = run(&["--format", "pdf", "--size", "p1"]);
    assert!(o.status.success(), "{o:?}");
    let fonts = pdf.matches("/FontDescriptor").count();
    assert!(fonts > 0);
    assert_eq!(read("p1-v0.pdf").matches("/FontDescriptor").count(), fonts);
    let o = run(&["--pages"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--format pdf"),
        "{o:?}"
    );
}
