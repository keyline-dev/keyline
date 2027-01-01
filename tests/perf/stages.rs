//! One render's stages, each timed on its own in this process: what the
//! end-to-end numbers are made of.

use std::time::Instant;

use serde_json::{Value, json};
use skia_safe::{
    Data, EncodedImageFormat, FilterMode, Image, MipmapMode, Paint, Rect, SamplingOptions, images,
};

use super::{ALONE, MP12, MP24, cube, photo};

/// The middle of five runs, in milliseconds.
fn ms<T>(mut f: impl FnMut() -> T) -> f64 {
    let mut runs: Vec<f64> = (0..5)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(f());
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    runs.sort_by(f64::total_cmp);
    runs[2]
}

/// Where a render's time goes, one stage at a time, in this process.
#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn stages_of_one_size() {
    let _alone = ALONE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    for (name, px) in [("12 MP", MP12), ("24 MP", MP24)] {
        let jpeg = photo(px, 0.0);
        std::fs::write(dir.path().join("p"), &jpeg).unwrap();
        std::fs::write(dir.path().join("look"), cube()).unwrap();
        let scene = |filter: Value| -> keyline_mcp::scene::Scene {
            serde_json::from_value(json!({
                "width": 1080, "height": 1350, "sizes": [{"id": "a", "width": 1080, "height": 1350}],
                "assets": {"p": {"sha256": "p", "width": px.0, "height": px.1},
                           "look": {"sha256": "look", "width": 0, "height": 0, "lut": true}},
                "layers": [
                    {"id": "p", "type": "image", "asset": "p", "width": 1080, "height": 1350, "filter": filter},
                    {"id": "t", "type": "text", "text": "Come and see the farm", "x": 60, "y": 80, "width": 960,
                     "fontSize": 96}
                ]
            }))
            .unwrap()
        };
        let (plain, size) = (scene(json!({})), scene(json!({})).sizes[0].clone());
        let decode = || {
            let lazy = Image::from_encoded(Data::new_copy(&jpeg)).unwrap();
            lazy.make_raster_image(None, None).unwrap()
        };
        let decoded = decode();
        let draw = |scene: &keyline_mcp::scene::Scene| {
            let seeded = [("p".to_owned(), decoded.clone())].into();
            keyline_mcp::render::render_image_with(scene, &size, 1.0, dir.path(), false, seeded)
                .unwrap()
        };
        let drawn = draw(&plain);
        let encoded = |f, q| drawn.encode(None, f, q).unwrap();
        let line = |what: &str, ms: f64| println!("stage  {name}  {what:<34} {ms:>8.2} ms");
        line("decode", ms(decode));
        line(
            "layout",
            ms(|| keyline_mcp::layout::layout(&plain, &size).len()),
        );
        line("draw on the CPU, photo decoded", ms(|| draw(&plain)));
        for (what, filter) in [
            ("  with auto", json!({"auto": true})),
            (
                "  with colors",
                json!({"colors": {"blues": {"saturate": 1.4}}}),
            ),
            ("  with lut", json!({"lut": "look"})),
            ("  with sharpen", json!({"sharpen": 0.5})),
        ] {
            let filtered = scene(filter);
            line(what, ms(|| draw(&filtered)));
        }
        // Next to no pixels: what's left is compiling effects, reading the
        // look and measuring the photo.
        for (what, filter) in [
            ("8×8 px, no filter", json!({})),
            ("8×8 px, auto", json!({"auto": true})),
            ("8×8 px, lut", json!({"lut": "look"})),
            (
                "8×8 px, colors, key",
                json!({"colors": {"blues": {"saturate": 1.4}}, "key": "#00FF00"}),
            ),
        ] {
            let mut tiny = scene(filter);
            let box_ = json!({"id": "p", "type": "image", "asset": "p", "width": 8, "height": 8});
            let small: keyline_mcp::scene::Layer = serde_json::from_value(box_).unwrap();
            (tiny.layers[0].width, tiny.layers[0].height) = (small.width, small.height);
            tiny.layers.truncate(1);
            line(what, ms(|| draw(&tiny)));
        }
        line("encode PNG", ms(|| encoded(EncodedImageFormat::PNG, None)));
        line(
            "encode JPEG",
            ms(|| encoded(EncodedImageFormat::JPEG, Some(90))),
        );
        gpu_stages(&decode, line);
    }
}

/// The GPU's share: a photo drawn for the first time (uploaded) and again.
fn gpu_stages(decode: &dyn Fn() -> Image, line: impl Fn(&str, f64)) {
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear);
    let (mut first, mut again) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        let photo = images::raster_from_data(
            decode().image_info(),
            Data::new_copy(decode().peek_pixels().unwrap().bytes().unwrap()),
            decode().peek_pixels().unwrap().row_bytes(),
        )
        .unwrap();
        let drawn = keyline_mcp::gpu::render_png(1080, 1350, |canvas| {
            for times in [&mut first, &mut again] {
                let start = Instant::now();
                let all = Rect::from_wh(1080.0, 1350.0);
                canvas.draw_image_rect_with_sampling_options(
                    &photo,
                    None,
                    all,
                    sampling,
                    &Paint::default(),
                );
                if let Some(mut gpu) = canvas.direct_context() {
                    gpu.flush_submit_and_sync_cpu();
                }
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            Ok(())
        });
        if drawn.unwrap().is_none() {
            return println!("no GPU");
        }
    }
    first.sort_by(f64::total_cmp);
    again.sort_by(f64::total_cmp);
    line("GPU: upload, mipmaps and draw", first[2]);
    line("GPU: draw again, already uploaded", again[2]);
}
