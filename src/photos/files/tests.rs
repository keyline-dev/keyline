//! Pixel files: exact, mapped where they are, and never trusted when broken.

use skia_safe::{Color, ISize, surfaces};

use super::*;

/// A 600×500 image (1.2 MB, enough for a file) in `space`, all its own colors.
fn image(space: Option<ColorSpace>) -> Image {
    let info = ImageInfo::new(
        ISize::new(600, 500),
        ColorType::RGBA8888,
        AlphaType::Premul,
        space,
    );
    let mut surface = surfaces::raster(&info, None, None).unwrap();
    surface.canvas().clear(Color::from_argb(200, 10, 90, 170));
    let mut paint = skia_safe::Paint::default();
    paint.set_color(Color::RED);
    surface.canvas().draw_circle((200, 200), 120.0, &paint);
    surface.image_snapshot()
}

fn key(name: &str) -> Key {
    Key::new(&sha256_hex(name.as_bytes()), Made::Decoded).unwrap()
}

fn files() -> (tempfile::TempDir, Files) {
    let dir = tempfile::tempdir().unwrap();
    let counts = Arc::default();
    let files = Files::new(dir.path().join("photos"), &Settings::default(), counts);
    (dir, files)
}

fn pixels(image: &Image) -> &[u8] {
    image.peek_pixels().unwrap().bytes().unwrap()
}

#[test]
fn a_file_gives_back_exactly_the_image_it_was_made_of() {
    let (_dir, files) = files();
    let spaces = [
        None,
        Some(ColorSpace::new_srgb()),
        Some(ColorSpace::new_srgb_linear()),
    ];
    for (i, space) in spaces.into_iter().enumerate() {
        let (image, key) = (image(space), key(&i.to_string()));
        assert!(files.open(&key).is_none());
        for mapped in [files.put(&key, &image), files.open(&key)] {
            let mapped = mapped.unwrap().image;
            assert!(mapped.image_info() == image.image_info(), "{i}");
            assert!(pixels(&mapped) == pixels(&image));
        }
    }
}

#[test]
fn a_mapped_image_has_its_pixels_in_the_file_s_own_memory() {
    let data = {
        let (_dir, files) = files();
        files.put(&key("a"), &image(None)).unwrap();
        Data::from_filename(files.dir.join(files.name(&key("a")))).unwrap()
    };
    let start = data.as_bytes().as_ptr();
    let mapped = image_of(data).unwrap();
    assert_eq!(pixels(&mapped).as_ptr(), start);
    assert_eq!(pixels(&mapped.clone()).as_ptr(), start);
    let raster = mapped.make_raster_image(None, None).unwrap();
    assert_eq!(pixels(&raster).as_ptr(), start);
}

#[test]
fn a_damaged_file_is_deleted_and_made_again() {
    let (_dir, files) = files();
    let (image, key) = (image(Some(ColorSpace::new_srgb())), key("a"));
    files.put(&key, &image).unwrap();
    let path = files.dir.join(files.name(&key));
    let whole = std::fs::read(&path).unwrap();
    let end = whole.len();
    // Cut short, too long, and a byte changed in each part of what follows
    // the pixels.
    let mut broken = vec![
        Vec::new(),
        whole[..1000].to_vec(),
        whole[..end - 1].to_vec(),
    ];
    broken.push([&whole[..], b"more"].concat());
    broken.push(whole[4..].to_vec());
    for at in (image.image_info().compute_min_byte_size()..end).step_by(5) {
        let mut bad = whole.clone();
        bad[at] ^= 0x40;
        broken.push(bad);
    }
    for (i, bad) in broken.iter().enumerate() {
        std::fs::write(&path, bad).unwrap();
        assert!(files.open(&key).is_none(), "{i}");
        // An empty file can't be mapped to be looked at; it's replaced.
        assert!(!path.exists() || bad.is_empty(), "{i}");
        assert!(pixels(&files.put(&key, &image).unwrap().image) == pixels(&image));
    }
}

#[test]
fn small_images_and_full_disks_leave_no_file() {
    let (dir, files) = files();
    let small = surfaces::raster_n32_premul((100, 100))
        .unwrap()
        .image_snapshot();
    assert!(files.put(&key("small"), &small).is_none());
    // No folder can be made where a file is.
    std::fs::write(dir.path().join("photos"), b"").unwrap();
    assert!(files.put(&key("a"), &image(None)).is_none());
}

#[test]
fn what_changes_the_pixels_changes_the_name() {
    let (_dir, files) = files();
    let made = [
        Made::Decoded,
        Made::Raster(100, 50),
        Made::Raster(50, 100),
        Made::Sharpened {
            from: (9, 9),
            width: 1,
            by: 2,
        },
        Made::Sharpened {
            from: (9, 9),
            width: 2,
            by: 1,
        },
    ];
    let keys = ["a", "b"].into_iter().flat_map(|name| {
        let sha = sha256_hex(name.as_bytes());
        made.clone().map(|m| Key::new(&sha, m).unwrap())
    });
    let names: std::collections::HashSet<_> = keys.map(|k| files.name(&k)).collect();
    assert_eq!(names.len(), 10);
    for bad in ["", "p", "../../etc/passwd", &"A".repeat(64)] {
        assert!(Key::new(bad, Made::Decoded).is_none());
    }
}

/// New decoders may make other pixels, so their files need other names.
#[test]
fn the_decoders_named_are_the_ones_built_in() {
    let lock = include_str!("../../../Cargo.lock").replace('\r', "");
    for name in ["skia-safe", "resvg"] {
        let at = format!("name = \"{name}\"\nversion = \"");
        let version = lock.split(&at).nth(1).unwrap().split('"').next().unwrap();
        let named = format!("{name} {version}");
        assert!(MADE_BY.contains(&named), "put {named} in MADE_BY");
    }
}

#[test]
fn a_real_photo_gets_a_file() {
    let (_dir, files) = files();
    let bytes = std::fs::read("tests/fixtures/photos/farmhouse.jpg").unwrap();
    let lazy = Image::from_encoded(Data::new_copy(&bytes)).unwrap();
    let photo = lazy.make_raster_image(None, None).unwrap();
    files
        .write(&files.dir.join(files.name(&key("a"))), &photo)
        .unwrap();
    let mapped = files.open(&key("a")).unwrap().image;
    assert!(mapped.image_info() == photo.image_info());
    assert!(pixels(&mapped) == pixels(&photo));
}
