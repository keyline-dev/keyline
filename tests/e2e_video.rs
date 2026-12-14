//! End-to-end: video through ffmpeg. Three one-second clips, each a shot
//! with its own animated title, joined by a push and a wipe under a caption
//! bar that stays: checked as stills at moments against goldens, and
//! encoded as MP4 (with the clips' sound, or without) and WebM. Without
//! ffmpeg, video is refused and APNG still works.
//!
//! A scene soundtrack (a WAV) plays under a video, cut to its length.
//! A clip cut short fails the render with where it stopped, rather than
//! freezing on its last good frame.
//!
//! The demo with livelier clips: `cargo test --test e2e_video -- --ignored`.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use common::Mcp;
use common::golden::check_golden;
use serde_json::{Value, json};

/// Whether ffmpeg is here; CI must have it.
fn have_ffmpeg() -> bool {
    let found = Command::new("ffmpeg").arg("-version").output().is_ok();
    assert!(
        found || std::env::var_os("CI").is_none(),
        "CI needs ffmpeg installed"
    );
    if !found {
        eprintln!("skipped: no ffmpeg");
    }
    found
}

/// Makes `name.mkv` in `dir` from an ffmpeg `lavfi` video source, with a
/// tone, losslessly so decoded frames don't depend on encoder versions.
fn clip(dir: &Path, name: &str, source: &str, tone: u32) -> PathBuf {
    let out = dir.join(format!("{name}.mkv"));
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", source])
        .args(["-f", "lavfi", "-i", &format!("sine=f={tone}:d=1")])
        .args([
            "-t", "1", "-c:v", "ffv1", "-pix_fmt", "bgr0", "-c:a", "flac",
        ])
        .arg(&out)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg made {name}");
    out
}

/// The demo scene over MCP, its three clips made from `sources`.
async fn build(mcp: &Mcp, dir: &Path, sources: [&str; 3]) -> String {
    let path = format!(
        "{}/tests/fixtures/video-demo.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let id = mcp
        .ok("scene_create", fixture["create"].clone())
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    for ((name, source), tone) in ["one", "two", "three"]
        .into_iter()
        .zip(sources)
        .zip([440, 550, 660])
    {
        let file = clip(dir, name, source, tone);
        let reply = mcp
            .ok(
                "asset_add",
                json!({"sceneId": id, "id": name, "path": file.to_str().unwrap()}),
            )
            .await;
        assert!(
            reply.starts_with(&format!("{name} 1280×720 1s 30fps sound")),
            "{reply}"
        );
    }
    let mut add = fixture["add"].clone();
    add["sceneId"] = Value::String(id.clone());
    let reply = mcp.ok("layer_add", add).await;
    assert!(reply.lines().next().unwrap().ends_with(" ok"), "{reply}");
    id
}

/// The streams in a video file, by type: `["video", "audio"]`.
fn streams(file: &str) -> Vec<String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            file,
        ])
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "keyline-mcp-e2e-{name}-clips-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn three_clips_play_as_shots_with_titles_and_sound() {
    if !have_ffmpeg() {
        return;
    }
    let dir = scratch("video");
    let mcp = Mcp::start_args("video", &["--folder", dir.to_str().unwrap()]).await;
    let colors = ["#3A86FF", "#FF006E", "#FB5607"].map(|c| format!("color=c={c}:s=1280x720:r=30"));
    let id = build(
        &mcp,
        &dir,
        [&colors[0], &colors[1], &colors[2]].map(String::as_str),
    )
    .await;

    // Clips are listed and measured like images.
    let full = mcp
        .ok("scene_describe", json!({"sceneId": id, "full": true}))
        .await;
    assert!(full.contains("one 1280×720 1s sound"), "{full}");
    assert!(full.contains("video1 video 0,0 1280×720 cover"), "{full}");

    // The first title flying in, the push, the wipe, the last title.
    for t in [0.3_f32, 0.8, 1.5, 2.2] {
        let reply = mcp.ok("render", json!({"sceneId": id, "time": t})).await;
        let path = reply.split_whitespace().nth(1).unwrap();
        check_golden(&format!("video-{t}.png"), &std::fs::read(path).unwrap());
    }

    let reply = mcp
        .ok("render", json!({"sceneId": id, "format": "mp4"}))
        .await;
    let mp4 = reply.split_whitespace().nth(1).unwrap();
    assert!(mp4.ends_with(".mp4"), "{reply}");
    // A video's facts: length and frames; players decide the looping.
    assert!(
        reply.contains(" frames at ") && !reply.contains("loops") && reply.contains(", with sound"),
        "{reply}"
    );
    assert_eq!(
        streams(mp4),
        ["video", "audio"],
        "the clips' sound comes along"
    );

    let reply = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "webm", "muted": true}),
        )
        .await;
    let webm = reply.split_whitespace().nth(1).unwrap();
    assert!(webm.ends_with(".webm"), "{reply}");
    assert_eq!(streams(webm), ["video"], "muted leaves sound out");
    assert!(!reply.contains("with sound"), "{reply}");
    mcp.stop().await;
}

/// Two one-second shots, each a clip: blue, then black turning white
/// halfway, with a white title over the second.
async fn two_shots(name: &str) -> (Mcp, String, String) {
    let dir = scratch(name);
    let mcp = Mcp::start_args(name, &["--folder", dir.to_str().unwrap()]).await;
    let reply = mcp
        .ok("scene_create", json!({"sizes": ["320x180"], "fps": 10}))
        .await;
    let id = reply.split(' ').next().unwrap().to_owned();
    let turns = "color=c=black:s=320x180:r=10,drawbox=c=white:t=fill:replace=1:enable='gte(t,0.5)'";
    for (asset, source) in [("blue", "color=c=#3A86FF:s=320x180:r=10"), ("turns", turns)] {
        let file = clip(&dir, asset, source, 440);
        mcp.ok(
            "asset_add",
            json!({"sceneId": id, "id": asset, "path": file.to_str().unwrap()}),
        )
        .await;
    }
    let shot = |asset: &str, over: Value| {
        json!({"type": "shot", "duration": 1, "children": [
            {"type": "video", "asset": asset, "width": "fill", "height": "fill"}, over]})
    };
    let title = json!({"id": "title", "type": "text", "text": "Hello", "x": 10, "y": 10,
        "fontSize": 30, "color": "#FFFFFF"});
    let dot = json!({"type": "rect", "width": 4, "height": 4, "fill": "#FFFFFF"});
    let added = mcp
        .ok(
            "layer_add",
            json!({"sceneId": id, "layers": [shot("blue", dot), shot("turns", title)]}),
        )
        .await;
    (mcp, id, added)
}

#[tokio::test]
async fn text_over_a_later_shots_clip_is_judged_as_the_shot_starts() {
    if !have_ffmpeg() {
        return;
    }
    // White on black as its shot starts; the clip's own last moment, which
    // isn't on screen then, is white.
    let (mcp, _, added) = two_shots("shot-contrast").await;
    assert!(!added.contains("warn contrast"), "{added}");
    mcp.stop().await;
}

#[tokio::test]
async fn a_video_preview_shows_each_shot() {
    if !have_ffmpeg() {
        return;
    }
    let (mcp, id, _) = two_shots("shot-preview").await;
    let result = mcp
        .call_raw(
            "render",
            json!({"sceneId": id, "format": "mp4", "preview": true}),
        )
        .await;
    let sheet = result.content.iter().find_map(|c| c.as_image()).unwrap();
    let sheet = base64::engine::general_purpose::STANDARD
        .decode(&sheet.data)
        .unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(sheet))
        .read_info()
        .unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    // The middle of the first cell, and of the last.
    let px = |x: usize| {
        let at = info.height as usize / 2 * info.line_size + x * info.color_type.samples();
        [buf[at], buf[at + 1], buf[at + 2]]
    };
    let (first, last) = (px(100), px(info.width as usize - 100));
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12);
    assert!(near(first, [0x3A, 0x86, 0xFF]), "the blue shot: {first:?}");
    assert!(near(last, [255; 3]), "the second shot, its end: {last:?}");
    mcp.stop().await;
}

/// Seconds of the audio stream in a file.
fn audio_seconds(file: &str) -> f32 {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=duration",
        ])
        .args(["-of", "csv=p=0", file])
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_soundtrack_plays_under_the_video_cut_to_its_length() {
    if !have_ffmpeg() {
        return;
    }
    let dir = scratch("soundtrack");
    // Five seconds of tone: longer than the two-second video.
    let song = dir.join("song.wav");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=330:d=5"])
        .arg(&song)
        .status()
        .unwrap()
        .success();
    assert!(made, "ffmpeg made the song");
    let mcp = Mcp::start_args("soundtrack", &["--folder", dir.to_str().unwrap()]).await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"sizes": ["320x180"], "duration": 2, "fps": 10}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let reply = mcp
        .ok(
            "asset_add",
            json!({"sceneId": id, "id": "song", "path": song.to_str().unwrap()}),
        )
        .await;
    assert!(reply.starts_with("song sound 5s v"), "{reply}");
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [{"type": "rect", "width": 100, "height": 100, "fill": "#3A86FF"}]}))
        .await;
    let reply = mcp
        .ok(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"scene": true},
            "set": {"audio": {"asset": "song", "volume": 0.8, "trimStart": 1, "fadeOut": 0.5}}}]}),
        )
        .await;
    assert!(reply.contains(" ok"), "{reply}");

    let reply = mcp
        .ok("render", json!({"sceneId": id, "format": "mp4"}))
        .await;
    assert!(
        reply.contains("2s, 20 frames at 10 fps, with sound"),
        "{reply}"
    );
    let mp4 = reply.split_whitespace().nth(1).unwrap();
    assert_eq!(streams(mp4), ["video", "audio"]);
    let secs = audio_seconds(mp4);
    assert!((secs - 2.0).abs() < 0.1, "cut to the video: {secs}s");

    let reply = mcp
        .ok(
            "render",
            json!({"sceneId": id, "format": "webm", "muted": true}),
        )
        .await;
    assert_eq!(streams(reply.split_whitespace().nth(1).unwrap()), ["video"]);
    assert!(!reply.contains("with sound"), "{reply}");
    // A picture isn't a soundtrack.
    let e = mcp
        .call(
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"scene": true}, "set": {"audio": "nope"}}]}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("audio: nope isn't a sound"), "{e}");
    mcp.stop().await;
}

/// The mean level of a file's sound over `secs` from `start`, dB; silence
/// is about -91.
fn level(file: &str, start: f32, secs: f32) -> f32 {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-i", file, "-vn", "-af"])
        .arg(format!(
            "atrim={start}:{},asetpts=N/SR/TB,volumedetect",
            start + secs
        ))
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    let level = log.split("mean_volume: ").nth(1);
    level
        .and_then(|l| l.split(' ').next()?.parse().ok())
        .unwrap_or_else(|| panic!("no level in {log}"))
}

/// A scene with one clip, `one`: a second of blue with a tone.
async fn one_clip(name: &str, create: Value) -> (Mcp, String) {
    let dir = scratch(name);
    let mcp = Mcp::start_args(name, &["--folder", dir.to_str().unwrap()]).await;
    let reply = mcp.ok("scene_create", create).await;
    let id = reply.split(' ').next().unwrap().to_owned();
    let file = clip(&dir, "one", "color=c=#3A86FF:s=320x180:r=10", 440);
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "one", "path": file.to_str().unwrap()}),
    )
    .await;
    (mcp, id)
}

#[tokio::test]
async fn a_clip_after_a_silent_shot_is_heard_from_its_shot_on() {
    if !have_ffmpeg() {
        return;
    }
    let (mcp, id) = one_clip("late-sound", json!({"sizes": ["320x180"], "fps": 10})).await;
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [
        {"type": "shot", "duration": 1, "children": [{"type": "rect", "width": 100, "height": 100}]},
        {"type": "shot", "duration": 1, "children": [{"type": "video", "asset": "one", "width": "fill", "height": "fill"}]}]}))
        .await;
    for format in ["mp4", "webm"] {
        let reply = mcp
            .ok("render", json!({"sceneId": id, "format": format}))
            .await;
        assert!(reply.contains("with sound"), "{reply}");
        let file = reply.split_whitespace().nth(1).unwrap();
        let (before, during) = (level(file, 0.0, 0.9), level(file, 1.1, 0.8));
        assert!(before < -60.0, "{format}: silent first shot: {before} dB");
        assert!(during > -30.0, "{format}: the clip is heard: {during} dB");
    }
    mcp.stop().await;
}

#[tokio::test]
async fn a_soundtrack_trimmed_past_its_end_is_silent_under_the_clips() {
    if !have_ffmpeg() {
        return;
    }
    let create = json!({"sizes": ["320x180"], "duration": 1, "fps": 10});
    let (mcp, id) = one_clip("past-end", create).await;
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [
        {"type": "video", "asset": "one", "width": "fill", "height": "fill"}]}),
    )
    .await;
    mcp.ok("layer_update", json!({"sceneId": id, "ops": [{"target": {"scene": true}, "set": {"audio": {"asset": "one", "trimStart": 30}}}]}))
        .await;
    for format in ["mp4", "webm"] {
        let reply = mcp
            .ok("render", json!({"sceneId": id, "format": format}))
            .await;
        let heard = level(reply.split_whitespace().nth(1).unwrap(), 0.1, 0.8);
        assert!(heard > -30.0, "{format}: the clip is heard: {heard} dB");
    }
    mcp.stop().await;
}

#[tokio::test]
async fn a_size_is_heard_as_it_is_drawn() {
    if !have_ffmpeg() {
        return;
    }
    let sizes =
        json!([{"id": "a", "width": 320, "height": 180}, {"id": "b", "width": 180, "height": 320}]);
    let (mcp, id) = one_clip(
        "size-sound",
        json!({"sizes": sizes, "duration": 1, "fps": 10}),
    )
    .await;
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [
        {"type": "video", "asset": "one", "width": "fill", "height": "fill", "media": {"b": {"hidden": true}}}]}))
        .await;
    let reply = mcp
        .ok("render", json!({"sceneId": id, "format": "mp4"}))
        .await;
    let line = |size: &str| reply.lines().find(|l| l.starts_with(size)).unwrap();
    assert!(line("a ").contains("with sound"), "{reply}");
    assert!(!line("b ").contains("with sound"), "{reply}");
    assert_eq!(
        streams(line("b ").split_whitespace().nth(1).unwrap()),
        ["video"]
    );
    mcp.stop().await;
}

#[tokio::test]
async fn the_music_drops_while_a_clip_talks_and_comes_back() {
    if !have_ffmpeg() {
        return;
    }
    // The clip's own tone is turned off, so only the music is measured; its
    // `speech` is in the file's time, a second before the video's.
    let (mcp, id) = one_clip("duck", json!({"sizes": ["320x180"], "fps": 10})).await;
    let song = scratch("duck").join("song.wav");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=330:d=9"])
        .arg(&song)
        .status()
        .unwrap();
    assert!(made.success(), "ffmpeg made the song");
    let path = song.to_str().unwrap();
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "song", "path": path}),
    )
    .await;
    mcp.ok("layer_add", json!({"sceneId": id, "layers": [
        {"type": "shot", "duration": 2, "children": [{"type": "rect", "width": 100, "height": 100}]},
        {"type": "shot", "duration": 4, "children": [{"id": "dana", "type": "video", "asset": "one", "loop": true,
            "volume": 0, "speech": [0, 1], "width": "fill", "height": "fill"}]},
        {"type": "shot", "duration": 2, "children": [{"type": "rect", "width": 100, "height": 100}]}]}))
        .await;
    let set = |audio: Value| json!({"sceneId": id, "ops": [{"target": {"scene": true}, "set": {"audio": audio}}]});
    mcp.ok("layer_update", set(json!("song"))).await;
    for (format, duck, drop) in [("mp4", 0.2, 14.0), ("webm", 0.5, 6.0)] {
        // Changes the soundtrack there is, without naming it again.
        mcp.ok("layer_update", set(json!({"duck": duck}))).await;
        let reply = mcp
            .ok("render", json!({"sceneId": id, "format": format}))
            .await;
        let says = format!("with sound, music at {}% 2–6s", duck * 100.0);
        assert!(reply.contains(&says), "{reply}");
        let file = reply.split_whitespace().nth(1).unwrap();
        let (before, under, after) = (
            level(file, 0.2, 1.4),
            level(file, 2.1, 3.8),
            level(file, 6.7, 1.2),
        );
        assert!(
            (before - under - drop).abs() < 1.0,
            "{format}: {before} then {under} dB"
        );
        assert!(
            (before - after).abs() < 1.0,
            "{format}: back from {before} to {after} dB"
        );
    }
    mcp.stop().await;
}

/// The size of the file a render reply's first line names, and the line.
async fn render_mp4(mcp: &Mcp, id: &str, extra: Value) -> (u64, String) {
    let mut args = json!({"sceneId": id, "format": "mp4"});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    let reply = mcp.ok("render", args).await;
    let line = reply.lines().next().unwrap().to_owned();
    let (_, path) = common::file_of(&line).unwrap();
    (std::fs::metadata(path).unwrap().len(), line)
}

#[tokio::test]
async fn quality_and_max_kb_hold_for_video_on_every_encoder() {
    if !have_ffmpeg() {
        return;
    }
    for encoder in ["auto", "software"] {
        let mcp = Mcp::start_args(&format!("video-rate-{encoder}"), &["--encoder", encoder]).await;
        let id = mcp
            .ok(
                "scene_create",
                json!({"sizes": ["640x360"], "duration": 2, "fps": 24}),
            )
            .await
            .split(' ')
            .next()
            .unwrap()
            .to_owned();
        mcp.ok("layer_add", json!({"sceneId": id, "layers": [
            {"type": "rect", "width": "fill", "height": "fill",
             "fill": [{"type": "linear", "angle": 30, "stops": ["#D0202E", "#1B2A5C", "#F5C518"]}, {"noise": 0.4}],
             "animate": {"scale": [1, 1.3], "rotate": [0, 8], "duration": 2}},
            {"type": "text", "text": "Quality", "fontSize": 90, "color": "#FFFFFF", "place": "center",
             "animate": {"translate": {"from": [-200, 0]}, "duration": 2}}]}))
            .await;
        let (default, line) = render_mp4(&mcp, &id, json!({})).await;
        assert!(
            line.contains(" quality 90"),
            "{encoder}: says the quality: {line}"
        );
        let (low, line) = render_mp4(&mcp, &id, json!({"quality": 20})).await;
        assert!(line.contains(" quality 20"), "{encoder}: {line}");
        assert!(
            low < default,
            "{encoder}: quality 20 {low} bytes vs 90 {default}"
        );
        let budget = default / 1024 / 3;
        let (capped, line) = render_mp4(&mcp, &id, json!({"maxKB": budget})).await;
        // libx264 lowers its quality; a hardware encoder takes a bitrate.
        let how = if encoder == "software" {
            " quality "
        } else {
            " "
        };
        assert!(
            line.contains(how) && (line.contains(" quality ") || line.contains(" bitrate ")),
            "{encoder}: says how: {line}"
        );
        // Under the budget, and not far under it.
        assert!(
            capped <= budget * 1024 && capped * 10 >= budget * 1024 * 6,
            "{encoder}: {capped} bytes for a {budget} KB budget: {line}"
        );
        // A budget nothing meets: the smallest file tried, said to be too big.
        let (tiny, line) = render_mp4(&mcp, &id, json!({"maxKB": 1})).await;
        assert!(line.contains("!too-big"), "{encoder}: {line}");
        assert!(tiny < capped, "{encoder}: {tiny} vs {capped}");
        mcp.stop().await;
    }
}

#[tokio::test]
async fn status_gives_the_version_and_the_ffmpeg_found() {
    let keyline = concat!("keyline ", env!("CARGO_PKG_VERSION"), ", ");
    let mcp = Mcp::start_args("status-none", &["--ffmpeg", "/no/such/ffmpeg"]).await;
    let reply = mcp.ok("status", json!({})).await;
    let how = keyline_mcp::video::INSTALL;
    assert!(
        reply.starts_with(&format!("{keyline}no working ffmpeg: ")) && reply.contains(how),
        "{reply}"
    );
    mcp.stop().await;
    if !have_ffmpeg() {
        return;
    }
    let mcp = Mcp::start("status").await;
    let reply = mcp.ok("status", json!({})).await;
    let found = reply.strip_prefix(&format!("{keyline}ffmpeg ")).unwrap();
    assert!(found.contains(" (") && found.ends_with(')'), "{reply}");
    mcp.stop().await;
}

/// Installed, but it can't start: a library it needs is gone, say.
#[cfg(unix)]
#[tokio::test]
async fn status_says_when_the_ffmpeg_found_is_broken() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch("status-broken");
    for name in ["ffmpeg", "ffprobe"] {
        let file = dir.join(name);
        std::fs::write(
            &file,
            "#!/bin/sh\necho 'Library not loaded: x265' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ffmpeg = dir.join("ffmpeg");
    let mcp = Mcp::start_args("status-broken-mcp", &["--ffmpeg", ffmpeg.to_str().unwrap()]).await;
    let reply = mcp.ok("status", json!({})).await;
    assert!(
        reply.contains("no working ffmpeg: ")
            && reply.contains("doesn't run (Library not loaded: x265); reinstall it ("),
        "{reply}"
    );
    mcp.stop().await;
}

#[tokio::test]
async fn without_ffmpeg_video_is_refused_and_apng_still_works() {
    let mcp = Mcp::start_args("no-ffmpeg", &["--ffmpeg", "/no/such/ffmpeg"]).await;
    let created = mcp
        .ok(
            "scene_create",
            json!({"sizes": ["100x50"], "duration": 0.2, "fps": 10}),
        )
        .await;
    assert!(
        created.contains("\nvideo off: no ffmpeg; install it (")
            && created.contains(keyline_mcp::video::INSTALL),
        "said up front, with how to install it: {created}"
    );
    let id = created.split(' ').next().unwrap().to_owned();
    mcp.ok(
        "layer_add",
        json!({"sceneId": id,
            "layers": [{"type": "rect", "width": 20, "height": 20, "animate": {"rotate": [0, 90]}}]}),
    )
    .await;
    let e = mcp
        .call("render", json!({"sceneId": id, "format": "mp4"}))
        .await
        .unwrap_err();
    assert!(e.contains("video needs ffmpeg"), "{e}");
    let reply = mcp
        .ok("render", json!({"sceneId": id, "format": "apng"}))
        .await;
    assert!(reply.contains(".anim.png"), "{reply}");
    mcp.stop().await;
}

#[tokio::test]
async fn video_off_goes_unsaid_when_motion_is_off() {
    let args = ["--no-motion", "--ffmpeg", "/no/such/ffmpeg"];
    let mcp = Mcp::start_args("no-ffmpeg-no-motion", &args).await;
    let created = mcp.ok("scene_create", json!({"sizes": ["100x50"]})).await;
    assert!(!created.contains("video"), "{created}");
    mcp.stop().await;
}

#[tokio::test]
async fn local_paths_name_their_folders() {
    let asset_add = |tools: Vec<rmcp::model::Tool>| {
        let t = tools.into_iter().find(|t| t.name == "asset_add").unwrap();
        (
            t.description.unwrap_or_default().to_string(),
            Value::Object((*t.input_schema).clone()),
        )
    };
    // By default, ~/keyline, written the short way.
    let mcp = Mcp::start("paths-home").await;
    let (doc, schema) = asset_add(mcp.tools().await);
    assert!(doc.contains("from url, path or base64"), "{doc}");
    // `~\keyline` on Windows.
    let home = std::path::Path::new("~").join("keyline");
    assert_eq!(
        schema["properties"]["path"]["description"],
        format!("Or a local file in {}", home.display())
    );
    mcp.stop().await;

    let dir = std::fs::canonicalize(scratch("paths-on")).unwrap();
    let mcp = Mcp::start_args("paths-on", &["--folder", dir.to_str().unwrap()]).await;
    let (_, schema) = asset_add(mcp.tools().await);
    let path = schema["properties"]["path"]["description"]
        .as_str()
        .unwrap();
    assert_eq!(path, format!("Or a local file in {}", dir.display()));
    let b64 = schema["properties"]["base64"]["description"]
        .as_str()
        .unwrap();
    assert!(b64.ends_with("a photo goes by url or path."), "{b64}");
    mcp.stop().await;
}

#[tokio::test]
async fn a_clip_cut_short_fails_the_render_instead_of_freezing() {
    if !have_ffmpeg() {
        return;
    }
    let dir = scratch("cut");
    let file = dir.join("cut.mkv");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25",
        ])
        .args(["-t", "4", "-c:v", "ffv1", "-pix_fmt", "bgr0"])
        .arg(&file)
        .status()
        .unwrap()
        .success();
    assert!(made, "ffmpeg made the clip");
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();

    let dir = std::fs::canonicalize(&dir).unwrap();
    let file = dir.join("cut.mkv");
    let mcp = Mcp::start_args("cut-clip", &["--folder", dir.to_str().unwrap()]).await;
    let id = mcp
        .ok(
            "scene_create",
            json!({"sizes": [{"id": "s", "width": 160, "height": 120}], "duration": 4, "fps": 25}),
        )
        .await
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    // ffprobe reads the header, which still says four seconds.
    let reply = mcp
        .ok(
            "asset_add",
            json!({"sceneId": id, "id": "clip", "path": file.to_str().unwrap()}),
        )
        .await;
    assert!(reply.starts_with("clip 160×120 4s 25fps"), "{reply}");
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [{"type": "video", "id": "intro", "asset": "clip", "width": 160, "height": 120}]}),
    )
    .await;
    let e = mcp
        .call("render", json!({"sceneId": id, "time": 3}))
        .await
        .unwrap_err();
    assert!(
        e.starts_with("video layer intro: its clip stopped decoding at 2.0s ("),
        "{e}"
    );
    mcp.stop().await;
}

/// The demo, with livelier clips: writes `keyline-video-demo.mp4` and
/// `.gif` to the temp directory.
#[tokio::test]
#[ignore = "writes the demo; run on demand"]
async fn video_demo() {
    assert!(have_ffmpeg(), "the demo needs ffmpeg");
    let dir = scratch("video-demo");
    let mcp = Mcp::start_args("video-demo", &["--folder", dir.to_str().unwrap()]).await;
    let id = build(
        &mcp,
        &dir,
        [
            "mandelbrot=s=1280x720:r=30",
            "life=s=320x180:r=30:seed=7:mold=10:life_color=#FF006E:death_color=#3A0CA3,scale=1280:720:flags=neighbor",
            "gradients=s=1280x720:r=30:seed=3:speed=0.05",
        ],
    )
    .await;
    for format in ["mp4", "gif"] {
        let reply = mcp
            .ok("render", json!({"sceneId": id, "format": format}))
            .await;
        let path = reply.split_whitespace().nth(1).unwrap();
        let out = std::env::temp_dir().join(format!("keyline-video-demo.{format}"));
        std::fs::copy(path, &out).unwrap();
        println!("{}", out.display());
    }
    mcp.stop().await;
}
