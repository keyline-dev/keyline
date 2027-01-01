//! End-to-end: a video's sounds. Music, a voiceover and an effect, each a
//! tone of its own pitch so it can be measured through the mix: when it
//! starts and stops, its fades, its level over time, and its drop under the
//! voice. The same for a clip's own sound.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::Mcp;
use serde_json::{Value, json};

/// Whether ffmpeg is here; CI must have it.
fn have_ffmpeg() -> bool {
    let found = Command::new("ffmpeg").arg("-version").output().is_ok();
    assert!(
        found || std::env::var_os("CI").is_none(),
        "CI needs ffmpeg installed"
    );
    found
}

fn ffmpeg(args: &[&str], out: &Path) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(out)
        .status()
        .unwrap();
    assert!(made.success(), "ffmpeg made {}", out.display());
}

/// A server over a folder holding three tones (`song` 300 Hz for 9 s,
/// `voice` 1200 Hz and `hit` 4800 Hz for 2 s) and a 4 s clip with a 1200 Hz
/// tone.
async fn studio(name: &str) -> (Mcp, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "keyline-mcp-e2e-{name}-tones-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, pitch, secs) in [("song", 300, 9), ("voice", 1200, 2), ("hit", 4800, 2)] {
        let tone = format!("sine=f={pitch}:d={secs}");
        ffmpeg(
            &["-f", "lavfi", "-i", &tone],
            &dir.join(name).with_extension("wav"),
        );
    }
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=#3A86FF:s=160x90:r=10:d=4",
            "-f",
            "lavfi",
            "-i",
            "sine=f=1200:d=4",
            "-c:v",
            "ffv1",
            "-c:a",
            "flac",
        ],
        &dir.join("clip.mkv"),
    );
    let mcp = Mcp::start_args(name, &["--folder", dir.to_str().unwrap()]).await;
    (mcp, dir)
}

/// The mean level of the sound around `pitch` over `secs` from `start`, dB.
fn level(file: &str, pitch: u32, start: f32, secs: f32) -> f32 {
    let band = format!("bandpass=f={pitch}:width_type=q:w=4");
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-i", file, "-vn", "-af"])
        .arg(format!(
            "{band},{band},atrim={start}:{},asetpts=N/SR/TB,volumedetect",
            start + secs
        ))
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    log.split("mean_volume: ")
        .nth(1)
        .and_then(|l| l.split(' ').next()?.parse().ok())
        .unwrap_or_else(|| panic!("no level in {log}"))
}

/// Checks a tone's level against its level at `full`, in dB.
#[track_caller]
fn down(file: &str, pitch: u32, full: f32, (start, secs): (f32, f32), by: f32) {
    let drop = full - level(file, pitch, start, secs);
    assert!(
        (drop - by).abs() < 1.5,
        "{file}: {pitch} Hz at {start}–{} s is {drop:.1} dB down, not {by}",
        start + secs
    );
}

/// Checks a tone can't be heard: it's 30 dB or more below `full`.
#[track_caller]
fn silent(file: &str, pitch: u32, full: f32, (start, secs): (f32, f32)) {
    let drop = full - level(file, pitch, start, secs);
    assert!(
        drop > 30.0,
        "{file}: {pitch} Hz at {start} s is only {drop:.1} dB down"
    );
}

/// The reply's first line and the file it names.
async fn render(mcp: &Mcp, id: &str, format: &str) -> (String, String) {
    let reply = mcp
        .ok("render", json!({"sceneId": id, "format": format}))
        .await;
    let file = reply.split_whitespace().nth(1).unwrap().to_owned();
    (reply.lines().next().unwrap().to_owned(), file)
}

async fn set_audio(mcp: &Mcp, id: &str, audio: Value) -> Result<String, String> {
    mcp.call(
        "layer_update",
        json!({"sceneId": id, "ops": [{"target": {"scene": true}, "set": {"audio": audio}}]}),
    )
    .await
}

#[tokio::test]
async fn music_voiceover_and_effects_each_play_in_their_time() {
    if !have_ffmpeg() {
        return;
    }
    let (mcp, dir) = studio("tracks").await;
    // A template carries its tracks, as a scene does.
    let template = json!({"sizes": ["160x90"], "duration": 8, "fps": 5,
        "assets": {"song": "song.wav", "voice": "voice.wav", "hit": "hit.wav"},
        "layers": [{"type": "rect", "width": 50, "height": 50, "fill": "#f00"}],
        "audio": [
            {"asset": "song", "volume": [[6, 1], [7, 0.1]]},
            {"asset": "voice", "delay": 2, "speech": true},
            {"asset": "hit", "delay": 5, "trimStart": 0.5, "trimEnd": 1.5, "fadeOut": 0.5, "duck": false}]});
    let path = dir.join("ad.json");
    std::fs::write(&path, template.to_string()).unwrap();
    let reply = mcp
        .ok("scene_create", json!({"path": path.to_str().unwrap()}))
        .await;
    let id = reply.split(' ').next().unwrap().to_owned();
    for format in ["mp4", "webm"] {
        let (line, file) = render(&mcp, &id, format).await;
        assert!(line.contains("with sound, song at 20% 2–4s"), "{line}");
        // The song: full, 14 dB down under the voice, back, then to a tenth.
        let song = level(&file, 300, 0.3, 1.2);
        assert!(song > -30.0, "{song}");
        down(&file, 300, song, (2.2, 1.6), 14.0);
        down(&file, 300, song, (4.8, 1.0), 0.0);
        down(&file, 300, song, (7.2, 0.6), 20.0);
        // The voice, from 2 s for its 2 s.
        let voice = level(&file, 1200, 2.2, 1.6);
        silent(&file, 1200, voice, (0.2, 1.6));
        silent(&file, 1200, voice, (4.2, 3.0));
        // The effect: one second of it, the second half fading.
        let hit = level(&file, 4800, 5.05, 0.4);
        silent(&file, 4800, hit, (4.0, 0.9));
        down(&file, 4800, hit, (5.7, 0.1), 6.0);
        silent(&file, 4800, hit, (6.1, 1.0));
    }
    // One track of several can't be changed on its own; the list replaces it.
    let e = set_audio(&mcp, &id, json!({"volume": 0.5}))
        .await
        .unwrap_err();
    assert!(e.contains("give the whole list again"), "{e}");
    set_audio(&mcp, &id, json!(["song", {"asset": "hit", "start": 9}]))
        .await
        .unwrap();
    let (line, _) = render(&mcp, &id, "mp4").await;
    assert!(line.contains("with sound, hit isn't heard"), "{line}");
    let e = set_audio(
        &mcp,
        &id,
        json!(["song", {"asset": "hit", "volume": [[2, 1], [1, 0]]}]),
    )
    .await
    .unwrap_err();
    assert!(e.contains("audio hit: volume is 0 or more"), "{e}");
    mcp.stop().await;
}

#[tokio::test]
async fn a_clips_sound_fades_and_changes_level_in_its_shots_time() {
    if !have_ffmpeg() {
        return;
    }
    let (mcp, dir) = studio("clip-sound").await;
    let reply = mcp
        .ok("scene_create", json!({"sizes": ["160x90"], "fps": 5}))
        .await;
    let id = reply.split(' ').next().unwrap().to_owned();
    let path = dir.join("clip.mkv");
    mcp.ok(
        "asset_add",
        json!({"sceneId": id, "id": "clip", "path": path.to_str().unwrap()}),
    )
    .await;
    let clip = |fields: Value| {
        let mut clip = json!({"type": "video", "asset": "clip", "width": "fill", "height": "fill"});
        clip.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        json!({"type": "shot", "duration": 4, "children": [clip]})
    };
    // At half speed the 2 s left of it play for 4, as its shot does.
    mcp.ok(
        "layer_add",
        json!({"sceneId": id, "layers": [
        clip(json!({"volume": [[1, 1], [2, 0.1]]})),
        clip(json!({"trimStart": 2, "playbackRate": 0.5, "fadeIn": 1, "fadeOut": 1}))]}),
    )
    .await;
    for format in ["mp4", "webm"] {
        let (_, file) = render(&mcp, &id, format).await;
        let full = level(&file, 1200, 0.2, 0.7);
        down(&file, 1200, full, (2.2, 1.6), 20.0);
        // The second shot: halfway up, full, halfway down.
        down(&file, 1200, full, (4.45, 0.1), 6.0);
        down(&file, 1200, full, (5.2, 1.6), 0.0);
        down(&file, 1200, full, (7.45, 0.1), 6.0);
    }
    mcp.stop().await;
}
