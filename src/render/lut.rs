//! Color looks: Adobe's `.cube` 3D tables, read into an image strip the
//! `lut` filter samples.

use anyhow::{Context, Result, bail, ensure};
use skia_safe::{AlphaType, ColorType, Data, Image, ImageInfo, images};

/// The most steps per channel: a strip is their square wide, and some GPUs
/// stop at 4,096 px textures, a little under what 65 needs.
const MAX_STEPS: usize = 64;

/// Whether `bytes` look like a `.cube` file: its size line comes early.
pub fn is_cube(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(16 * 1024)];
    String::from_utf8_lossy(head).lines().any(|l| {
        l.trim_start().starts_with("LUT_3D_SIZE") || l.trim_start().starts_with("LUT_1D_SIZE")
    })
}

/// A `.cube` file's table as an image: one square per step of blue, left to
/// right, red across each and green down. Its height is the steps per channel.
///
/// # Errors
/// A 1D table, an input range other than 0–1, too many steps, or a table
/// that isn't as long as its size says.
pub fn parse(bytes: &[u8]) -> Result<Image> {
    let text = String::from_utf8_lossy(bytes);
    let mut steps = None;
    let mut colors: Vec<[u8; 3]> = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let numbers = |w: &[&str]| -> Result<Vec<f32>> {
            w.iter()
                .map(|n| n.parse().with_context(|| format!("bad .cube line: {line}")))
                .collect()
        };
        match words.as_slice() {
            ["LUT_1D_SIZE", ..] => bail!("a 1D .cube; export the look as a 3D one"),
            ["LUT_3D_SIZE", n] => {
                let n: usize = n.parse().context("bad LUT_3D_SIZE")?;
                ensure!(
                    (2..=MAX_STEPS).contains(&n),
                    "a {n}-step .cube; export it at 2 to {MAX_STEPS} (33 is usual)"
                );
                colors.reserve(n * n * n);
                steps = Some(n);
            }
            ["DOMAIN_MIN", range @ ..] => ensure!(
                numbers(range)?.iter().all(|v| *v == 0.0),
                "a .cube whose input isn't 0–1 (a log look); export it for sRGB"
            ),
            ["DOMAIN_MAX", range @ ..] => ensure!(
                numbers(range)?.iter().all(|v| *v == 1.0),
                "a .cube whose input isn't 0–1 (a log look); export it for sRGB"
            ),
            [first, _, _]
                if first.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) =>
            {
                let Some(n) = steps else {
                    bail!("a .cube with colors before its LUT_3D_SIZE");
                };
                ensure!(
                    colors.len() < n * n * n,
                    "a .cube with more colors than its size"
                );
                let mut color = [0; 3];
                for (c, v) in color.iter_mut().zip(numbers(&words)?) {
                    *c = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
                colors.push(color);
            }
            // A comment, the title, or another program's own line.
            _ => {}
        }
    }
    let n = steps.context("a .cube without LUT_3D_SIZE")?;
    ensure!(
        colors.len() == n * n * n,
        "a .cube cut short: {} of {} colors",
        colors.len(),
        n * n * n
    );
    let mut pixels = vec![255_u8; n * n * n * 4];
    for (i, color) in colors.iter().enumerate() {
        // Red runs fastest, then green, then blue.
        let (red, green, blue) = (i % n, i / n % n, i / (n * n));
        let at = (green * n * n + blue * n + red) * 4;
        pixels[at..at + 3].copy_from_slice(color);
    }
    let info = ImageInfo::new(
        (i32::try_from(n * n)?, i32::try_from(n)?),
        ColorType::RGBA8888,
        AlphaType::Opaque,
        None,
    );
    images::raster_from_data(&info, Data::new_copy(&pixels), n * n * 4)
        .context("can't make the look's table")
}

#[cfg(test)]
mod tests {
    use super::{is_cube, parse};

    /// A 2-step look that swaps red and blue.
    const SWAP: &str =
        "# a comment\nTITLE \"swap\"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n
0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1.0 1.0 1.0\n";

    #[test]
    fn a_cube_becomes_a_strip_of_blue_slices() {
        assert!(is_cube(SWAP.as_bytes()));
        let img = parse(SWAP.as_bytes()).unwrap();
        assert_eq!((img.width(), img.height()), (4, 2));
        let px = img.peek_pixels().unwrap();
        let at = |x, y| {
            let c = px.get_color((x, y));
            (c.r(), c.g(), c.b())
        };
        // Red in (slice 0, x 1) comes out blue; blue in (slice 1, x 0), red.
        assert_eq!(at(1, 0), (0, 0, 255));
        assert_eq!(at(2, 0), (255, 0, 0));
        assert_eq!(at(0, 1), (0, 255, 0));
    }

    #[test]
    fn bad_cubes_say_what_is_wrong() {
        let e = |s: &str| parse(s.as_bytes()).unwrap_err().to_string();
        assert!(e("LUT_1D_SIZE 2\n").contains("1D .cube"));
        assert!(e("LUT_3D_SIZE 200\n").contains("200-step"));
        assert!(e("LUT_3D_SIZE 2\n0 0 0\n").contains("cut short: 1 of 8"));
        assert!(e("LUT_3D_SIZE 2\nDOMAIN_MAX 4 4 4\n").contains("isn't 0–1"));
        assert!(e("LUT_3D_SIZE 2\n0 zero 0\n").contains("bad .cube line"));
        assert!(e("0 0 0\n").contains("before its LUT_3D_SIZE"));
        assert!(!is_cube(b"<svg/>"));
    }
}
