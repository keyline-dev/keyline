//! What a draw gets when its photos' pixels are in files.

use serde_json::json;

use super::*;
use crate::photos::{self, Key};
use crate::store::sha256_hex;

/// A big photo's asset folder and a scene that shows it as it is, sharpened,
/// and shrunk.
fn photo_scene(name: &str) -> (tempfile::TempDir, String, Scene) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = surfaces::raster_n32_premul((900, 600)).unwrap();
    s.canvas().clear(skia_safe::Color::from_rgb(200, 120, 40));
    let mut dark = Paint::default();
    dark.set_color(skia_safe::Color::from_rgb(40, 30, name.len() as u8));
    s.canvas().draw_circle((300, 250), 190.0, &dark);
    let png = encode_png(&s.image_snapshot()).unwrap();
    let sha = sha256_hex(&png);
    std::fs::write(dir.path().join(&sha), png).unwrap();
    let image = |w: u32, h: u32, filter| json!({"type": "image", "asset": "p", "width": w, "height": h, "filter": filter});
    let scene = serde_json::from_value(json!({
        "width": 900, "height": 600, "sizes": [{"id": "a", "width": 900, "height": 600}],
        "assets": {"p": {"sha256": sha, "width": 900, "height": 600}},
        "layers": [image(900, 600, json!({})), image(700, 500, json!({"sharpen": 0.5})), image(300, 200, json!({"auto": true}))]
    }))
    .unwrap();
    (dir, sha, scene)
}

fn start(image: &Image) -> *const u8 {
    image.peek_pixels().unwrap().bytes().unwrap().as_ptr()
}

#[test]
fn what_is_drawn_is_the_mapped_file_not_a_copy() {
    let (dir, sha, scene) = photo_scene("address");
    let mut surface = surfaces::raster_n32_premul((900, 600)).unwrap();
    let mut ready = Ready::default();
    let size = &scene.sizes[0];
    let canvas = surface.canvas();
    draw_scene(
        canvas,
        &scene,
        size,
        1.0,
        dir.path(),
        false,
        &mut ready,
        false,
    )
    .unwrap();
    let key = Key::new(&sha, Made::Decoded).unwrap();
    let data = photos::shared().mapped(&key).expect("it has a file");
    assert_eq!(start(&ready.photos["p"]), data.as_bytes().as_ptr());
}

#[test]
fn a_mapped_photo_draws_the_same_pixels_as_a_decoded_one() {
    let (dir, sha, scene) = photo_scene("pixels");
    let size = &scene.sizes[0];
    let draw = |seeded| {
        let image = render_image_with(&scene, size, 1.0, dir.path(), false, seeded).unwrap();
        image.peek_pixels().unwrap().bytes().unwrap().to_vec()
    };
    let bytes = std::fs::read(dir.path().join(sha)).unwrap();
    let decoded = Image::from_encoded(skia_safe::Data::new_copy(&bytes)).unwrap();
    let decoded = decoded.make_raster_image(None, None).unwrap();
    let first = draw(HashMap::new());
    assert!(first == draw(HashMap::new()));
    assert!(first == draw([("p".to_owned(), decoded)].into()));
}
