//! How long work with large photos takes, and how much memory the server
//! peaks at. Opt-in, on a release build:
//!
//! ```text
//! cargo test --release --test perf -- --ignored --nocapture [one test's name]
//! ```
//!
//! Each line is one measurement on a fresh server over stdio, with its
//! default settings. `KEYLINE_BIN=<path>` measures another build, and
//! `KEYLINE_ARGS="--renderer cpu"` adds server flags. Nothing is asserted:
//! compare the numbers of two builds from one machine, with nothing else
//! running on it.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../common/mod.rs"]
mod common;
mod photos;
mod stages;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::{FARMHOUSE_JPG, Mcp};
use serde_json::{Value, json};
use skia_safe::{
    BlendMode, Data, EncodedImageFormat, FilterMode, Image, MipmapMode, Paint, Rect,
    SamplingOptions, shaders, surfaces,
};

/// One measurement at a time: two would share the cores.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const MP12: (i32, i32) = (4000, 3000);
const MP24: (i32, i32) = (6000, 4000);

/// A camera-sized JPEG: the farmhouse photo scaled up, with grain so it
/// compresses (and decodes) like a real one. `seed` makes them differ.
fn photo((w, h): (i32, i32), seed: f32) -> Vec<u8> {
    let small = Image::from_encoded(Data::new_copy(&std::fs::read(FARMHOUSE_JPG).unwrap()));
    let mut surface = surfaces::raster_n32_premul((w, h)).unwrap();
    let all = Rect::from_wh(w as f32, h as f32);
    surface.canvas().draw_image_rect_with_sampling_options(
        small.unwrap(),
        None,
        all,
        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
        &Paint::default(),
    );
    let mut grain = Paint::default();
    grain.set_shader(shaders::fractal_noise((0.4, 0.4), 2, seed, None));
    grain.set_blend_mode(BlendMode::SoftLight);
    surface.canvas().draw_rect(all, &grain);
    let image = surface.image_snapshot();
    let jpeg = image.encode(None, EncodedImageFormat::JPEG, 92).unwrap();
    jpeg.as_bytes().to_vec()
}

/// A warm 33-step color look.
fn cube() -> String {
    let mut out = String::from("LUT_3D_SIZE 33\n");
    for i in 0..33 * 33 * 33 {
        let at = |n: i32| f64::from(n % 33) / 32.0;
        let (r, g, b) = (at(i), at(i / 33), at(i / (33 * 33)));
        out += &format!("{} {g} {}\n", r.powf(0.9), b.powf(1.1));
    }
    out
}

fn six_sizes() -> Value {
    json!([
        {"id": "portrait", "width": 1080, "height": 1350},
        {"id": "square", "width": 1080, "height": 1080},
        {"id": "story", "width": 1080, "height": 1920},
        {"id": "wide", "width": 1920, "height": 1080},
        {"id": "link", "width": 1200, "height": 628},
        {"id": "print", "width": 2400, "height": 3000}
    ])
}

/// The flags of every server measured.
fn server_args() -> Vec<String> {
    let extra = std::env::var("KEYLINE_ARGS").unwrap_or_default();
    let extra = extra.split_whitespace().map(str::to_owned);
    ["--renderer", "gpu"]
        .map(str::to_owned)
        .into_iter()
        .chain(extra)
        .collect()
}

/// A running server, and the most memory it has held.
struct Bench {
    mcp: Mcp,
    peak_kb: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
}

impl Bench {
    async fn start(name: &str) -> Bench {
        let args = server_args();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mcp = Mcp::start_args(&format!("perf-{name}"), &args).await;
        let pid = mcp.pid.unwrap().to_string();
        let (peak_kb, done) = (
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (peak, stop) = (Arc::clone(&peak_kb), Arc::clone(&done));
        // `ps` works on macOS and Linux; elsewhere the peak reads 0.
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let now = Command::new("ps")
                    .args(["-o", "rss=", "-p", &pid])
                    .stderr(Stdio::null())
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok());
                peak.fetch_max(now.unwrap_or(0), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Bench { mcp, peak_kb, done }
    }

    /// Adds `bytes` as asset `id`, by path from the workspace.
    async fn asset(&self, scene: &str, id: &str, bytes: &[u8]) {
        let path = self.mcp.workspace().join(format!("{id}.bin"));
        std::fs::write(&path, bytes).unwrap();
        self.asset_at(scene, id, &path).await;
    }

    async fn asset_at(&self, scene: &str, id: &str, path: &Path) {
        let args = json!({"sceneId": scene, "id": id, "path": path});
        self.mcp.ok("asset_add", args).await;
    }

    /// A scene of `sizes` showing three photos (12, 24 and 12 megapixels)
    /// and a headline from a token.
    async fn three_photos(&self, sizes: Value) -> String {
        let made = self.mcp.ok(
            "scene_create",
            json!({"width": 1080, "height": 1350, "sizes": sizes}),
        );
        let id = made.await.split(' ').next().unwrap().to_owned();
        for (i, px) in [MP12, MP24, MP12].into_iter().enumerate() {
            self.asset(&id, &format!("p{i}"), &photo(px, i as f32))
                .await;
        }
        let both = json!({"horizontal": "stretch", "vertical": "stretch"});
        let half = json!({"horizontal": "scale", "vertical": "scale"});
        let layers = json!([
            {"id": "hero", "type": "image", "asset": "p1", "width": 1080, "height": 1350, "constraints": both},
            {"id": "left", "type": "image", "asset": "p0", "x": 60, "y": 760, "width": 460, "height": 400,
             "borderRadius": 24, "constraints": half},
            {"id": "right", "type": "image", "asset": "p2", "x": 560, "y": 760, "width": 460, "height": 400,
             "borderRadius": 24, "constraints": half},
            {"id": "title", "type": "text", "text": "{{title}}", "x": 60, "y": 80, "width": 960, "height": 200,
             "fontSize": 96, "fontWeight": 800, "color": "#FFFFFF", "constraints": {"horizontal": "stretch", "vertical": "top"}}
        ]);
        let args =
            json!({"sceneId": id, "tokens": {"title": "Come and see the farm"}, "layers": layers});
        self.mcp.ok("layer_add", args).await;
        id
    }

    async fn timed(&self, tool: &str, args: Value) -> Duration {
        let start = Instant::now();
        self.mcp.ok(tool, args).await;
        start.elapsed()
    }

    fn report(&self, what: &str, took: Duration) {
        let peak = self.peak_kb.load(Ordering::Relaxed) / 1024;
        let [_, own, _] = photos::memory(self.mcp.pid.unwrap());
        println!(
            "{what:<46} {:>8.2} s   peak {peak:>6} MiB, its own {own:>6} MiB",
            took.as_secs_f64()
        );
    }

    async fn stop(self) {
        self.done.store(true, Ordering::Relaxed);
        self.mcp.stop().await;
    }
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn a_ten_edits() {
    let _alone = ALONE.lock().await;
    let b = Bench::start("edits").await;
    let id = b.three_photos(six_sizes()).await;
    let mut took = Duration::ZERO;
    for i in 0..10 {
        let ops = json!([{"target": {"id": "title"}, "set": {"y": 80 + i}}]);
        took += b
            .timed("layer_update", json!({"sceneId": id, "ops": ops}))
            .await;
    }
    b.report("a  10 edits, 3 photos, 6 sizes", took);
    b.stop().await;
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn b_six_sizes_twice() {
    let _alone = ALONE.lock().await;
    for format in ["png", "jpeg"] {
        let b = Bench::start("sizes").await;
        let id = b.three_photos(six_sizes()).await;
        for nth in ["1st", "2nd"] {
            let took = b
                .timed("render", json!({"sceneId": id, "format": format}))
                .await;
            b.report(&format!("b  {format}, 6 sizes, {nth}"), took);
        }
        b.stop().await;
    }
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn c_hundred_rows() {
    let _alone = ALONE.lock().await;
    for format in ["png", "jpeg"] {
        let b = Bench::start("rows").await;
        let sizes = six_sizes().as_array().unwrap()[..3].to_vec();
        let id = b.three_photos(json!(sizes)).await;
        let rows: Vec<Value> = (1..=100)
            .map(|i| json!({"title": format!("Farm number {i}")}))
            .collect();
        let took = b
            .timed(
                "render",
                json!({"sceneId": id, "format": format, "rows": rows}),
            )
            .await;
        b.report(&format!("c  {format}, 100 rows at 3 sizes"), took);
        b.stop().await;
    }
}

/// A 10 s 1080p clip with a little movement.
fn clip(dir: &Path) -> PathBuf {
    let path = dir.join("clip.mp4");
    let made = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=s=1920x1080:r=30:d=10")
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status();
    assert!(made.unwrap().success(), "ffmpeg made the clip");
    path
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn d_ten_second_video() {
    let _alone = ALONE.lock().await;
    let b = Bench::start("video").await;
    let size = json!([{"id": "story", "width": 1080, "height": 1920}]);
    let made = b
        .mcp
        .ok(
            "scene_create",
            json!({"sizes": size, "duration": 10, "fps": 30}),
        )
        .await;
    let id = made.split(' ').next().unwrap().to_owned();
    b.asset_at(&id, "clip", &clip(&b.mcp.workspace())).await;
    b.asset(&id, "photo", &photo(MP12, 0.0)).await;
    b.asset(&id, "look", cube().as_bytes()).await;
    let look =
        json!({"colors": {"blues": {"saturate": 1.4}, "greens": {"hueRotate": 12}}, "lut": "look"});
    let mut auto = look.clone();
    auto["auto"] = json!(true);
    let layers = json!([
        {"id": "clip", "type": "video", "asset": "clip", "width": 1080, "height": 960, "filter": look},
        {"id": "photo", "type": "image", "asset": "photo", "y": 960, "width": 1080, "height": 960, "filter": auto,
         "animate": {"scale": [1, 1.1], "duration": 10}},
        {"id": "title", "type": "text", "text": "Spring on the farm", "x": 60, "y": 60, "width": 960, "fontSize": 90,
         "color": "#FFFFFF"}
    ]);
    b.mcp
        .ok("layer_add", json!({"sceneId": id, "layers": layers}))
        .await;
    for (what, format) in [("d  10 s video, 1st", "mp4"), ("d  10 s video, 2nd", "mp4")] {
        let took = b
            .timed("render", json!({"sceneId": id, "format": format}))
            .await;
        b.report(what, took);
    }
    b.stop().await;
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn e_four_scenes_at_once() {
    let _alone = ALONE.lock().await;
    let b = Bench::start("scenes").await;
    let mut ids = Vec::new();
    for _ in 0..4 {
        ids.push(b.three_photos(six_sizes()).await);
    }
    for format in ["png", "jpeg"] {
        let start = Instant::now();
        let render = |i: usize| {
            b.mcp
                .ok("render", json!({"sceneId": ids[i], "format": format}))
        };
        tokio::join!(render(0), render(1), render(2), render(3));
        b.report(
            &format!("e  {format}, 6 sizes of 4 scenes at once"),
            start.elapsed(),
        );
    }
    let start = Instant::now();
    let edit = |i: usize| {
        let ops = json!([{"target": {"id": "title"}, "set": {"y": 90}}]);
        b.mcp
            .ok("layer_update", json!({"sceneId": ids[i], "ops": ops}))
    };
    // Meanwhile, how long the quickest call there is waits for its reply.
    let edits = async { tokio::join!(edit(0), edit(1), edit(2), edit(3)) };
    let mut edits = Box::pin(edits);
    let mut waited = Duration::ZERO;
    loop {
        let asked = Instant::now();
        let ask = b.mcp.call("scene_describe", json!({"sceneId": "none"}));
        tokio::select! {
            _ = &mut edits => break,
            _ = ask => waited = waited.max(asked.elapsed()),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(edits);
    b.report("e  an edit of 4 scenes at once", start.elapsed());
    b.report("e  longest wait for another reply meanwhile", waited);
    b.stop().await;
}
