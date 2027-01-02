//! Pixel tests of photo adjustments, perspective, bend and combined shapes.

use serde_json::{Value, json};
use skia_safe::Color as C;

use super::tests::{count, pixels, pixels_with, two_tone};

type Rgb = (u8, u8, u8);

/// A photo of two flat colors under `filter`, as its left and right color.
fn halves(left: Rgb, right: Rgb, filter: &Value) -> (Rgb, Rgb) {
    let c = |(r, g, b): Rgb| C::from_rgb(r, g, b);
    let px = pixels_with(
        json!([{"type": "image", "asset": "p", "width": 100, "height": 100, "filter": filter}]),
        &[
            ("p", two_tone(100, 100, c(left), c(right))),
            ("swap", SWAP.into()),
        ],
    );
    (px(25, 50), px(75, 50))
}

/// A 2-step look that swaps red and blue.
const SWAP: &str = "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";

fn near(a: Rgb, b: Rgb, tol: u8) -> bool {
    a.0.abs_diff(b.0) <= tol && a.1.abs_diff(b.1) <= tol && a.2.abs_diff(b.2) <= tol
}

const WHITE: Rgb = (255, 255, 255);
const GRAY: Rgb = (128, 128, 128);

#[test]
fn white_balance_warms_and_keeps_a_grays_brightness() {
    let (gray, black) = halves(GRAY, (0, 0, 0), &json!({"whiteBalance": [0.5, 0]}));
    assert!(gray.0 > 135 && gray.2 < 120, "{gray:?}");
    let luma = 0.2126 * f32::from(gray.0) + 0.7152 * f32::from(gray.1) + 0.0722 * f32::from(gray.2);
    assert!((luma - 128.0).abs() < 2.0, "{luma}");
    assert_eq!(black, (0, 0, 0));
    let (green, _) = halves(GRAY, GRAY, &json!({"whiteBalance": [0, -1]}));
    assert!(green.1 > green.0 && green.1 > green.2, "{green:?}");
}

#[test]
fn shadows_and_highlights_move_their_own_end() {
    let (dark, light) = halves((50, 50, 50), (205, 205, 205), &json!({"shadows": 1}));
    assert!(dark.0 > 85, "{dark:?}");
    assert!(light.0.abs_diff(205) < 8, "{light:?}");
    let (dark, light) = halves((50, 50, 50), (205, 205, 205), &json!({"highlights": -1}));
    assert!(dark.0.abs_diff(50) < 8, "{dark:?}");
    assert!(light.0 < 170, "{light:?}");
}

#[test]
fn a_curve_passes_its_points_and_is_flat_past_them() {
    let levels = json!({"curve": [[0.2, 0], [0.5, 0.25], [0.8, 1]]});
    let (dark, light) = halves((40, 40, 40), (215, 215, 215), &levels);
    assert_eq!((dark, light), ((0, 0, 0), WHITE));
    let (mid, _) = halves((128, 128, 128), GRAY, &levels);
    assert!(near(mid, (64, 64, 64), 2), "{mid:?}");
}

#[test]
fn a_color_range_changes_alone() {
    // A sky blue, between blue and cyan, is a blue when only blues are set.
    let (sky, skin) = halves(
        (90, 150, 220),
        (220, 170, 140),
        &json!({"colors": {"blues": {"saturate": 0}}}),
    );
    assert!(sky.0.abs_diff(sky.2) < 6, "{sky:?}");
    assert_eq!(skin, (220, 170, 140));
    let (red, gray) = halves(
        (200, 0, 0),
        GRAY,
        &json!({"colors": {"reds": {"hueRotate": 120}}}),
    );
    assert!(red.1 > 180 && red.0 < 20, "red turned green: {red:?}");
    assert_eq!(gray, GRAY);
}

#[test]
fn a_look_maps_colors_through_its_cube() {
    let (orange, half) = halves((255, 128, 0), (64, 128, 192), &json!({"lut": "swap"}));
    assert!(near(orange, (0, 128, 255), 1), "{orange:?}");
    assert!(near(half, (192, 128, 64), 1), "between steps: {half:?}");
}

#[test]
fn a_key_clears_a_backdrop_lit_unevenly_and_keeps_the_subject() {
    // A real screen's green, and the same in shadow, keyed by one color.
    let green = json!({"key": "#3CA046"});
    let (lit, shaded) = halves((60, 160, 70), (35, 95, 42), &green);
    assert_eq!((lit, shaded), (WHITE, WHITE));
    let (skin, black) = halves((220, 170, 140), (20, 20, 20), &green);
    assert_eq!((skin, black), ((220, 170, 140), (20, 20, 20)));
    // Green light on gray hair: it stays, without the green.
    let (hair, _) = halves((120, 134, 122), GRAY, &green);
    assert!(hair.1.abs_diff(hair.0) < 6, "{hair:?}");
}

#[test]
fn auto_stretches_a_flat_photo_and_leaves_a_full_one() {
    let (dark, light) = halves((90, 90, 90), (170, 170, 170), &json!({"auto": true}));
    assert!(dark.0 < 60 && light.0 > 220, "{dark:?} {light:?}");
    let (dark, light) = halves((0, 0, 0), WHITE, &json!({"auto": true}));
    assert_eq!((dark, light), ((0, 0, 0), WHITE));
}

#[test]
fn auto_is_read_once_for_each_photo_and_key() {
    let green = ((60, 160, 70), (150, 120, 110));
    let auto = json!({"auto": true});
    let keyed = json!({"auto": true, "key": "#3CA046"});
    let first = [&auto, &keyed].map(|f| halves(green.0, green.1, f));
    // Kept now; neither takes the other's place, nor another photo's.
    let other = halves((90, 90, 90), (170, 170, 170), &auto);
    let again = [&auto, &keyed].map(|f| halves(green.0, green.1, f));
    assert_eq!(first, again);
    assert!(first[0].1 != first[1].1 && first[0] != other, "{first:?}");
}

#[test]
fn auto_reads_only_what_the_key_keeps() {
    // The subject comes out as it would from a photo with no backdrop.
    let screen = (60, 160, 70);
    for subject in [GRAY, (200, 150, 125), (70, 60, 60)] {
        let (backdrop, keyed) = halves(screen, subject, &json!({"key": "#3CA046", "auto": true}));
        let (alone, _) = halves(subject, subject, &json!({"auto": true}));
        assert_eq!(backdrop, WHITE);
        assert!(
            near(keyed, alone, 1),
            "{subject:?}: {keyed:?}, not {alone:?}"
        );
    }
}

/// A `side` px square photo of 1 px black and white stripes.
fn stripes(side: i32) -> Vec<u8> {
    let mut surface = skia_safe::surfaces::raster_n32_premul((side, side)).unwrap();
    surface.canvas().clear(C::WHITE);
    let black = skia_safe::Paint::default();
    for x in (0..side).step_by(2) {
        let stripe = skia_safe::Rect::from_xywh(x as f32, 0.0, 1.0, side as f32);
        surface.canvas().draw_rect(stripe, &black);
    }
    super::encode_png(&surface.image_snapshot()).unwrap()
}

#[test]
fn a_shrunk_photo_is_sharpened_as_it_is_drawn() {
    // Stripes too fine to show at this size: gray, and still gray sharpened.
    let px = pixels_with(
        json!([{"type": "image", "asset": "p", "width": 100, "height": 100, "filter": {"sharpen": 1}}]),
        &[("p", stripes(800))],
    );
    let (at, next) = (px(50, 50), px(51, 50));
    assert!(
        near(at, (128, 128, 128), 6) && near(next, at, 2),
        "{at:?} {next:?}"
    );
}

#[test]
fn sharpening_deepens_an_edge_and_only_an_edge() {
    let layer = |filter: Value| {
        pixels_with(
            json!([{"type": "image", "asset": "p", "width": 100, "height": 100, "filter": filter}]),
            &[(
                "p",
                two_tone(
                    100,
                    100,
                    C::from_rgb(100, 100, 100),
                    C::from_rgb(160, 160, 160),
                ),
            )],
        )
    };
    let px = layer(json!({"sharpen": 1}));
    assert!(px(49, 50).0 < 90 && px(50, 50).0 > 170, "{:?}", px(49, 50));
    assert_eq!(px(20, 50), (100, 100, 100));
    assert_eq!(px(0, 50), (100, 100, 100), "the photo's own edge");
}

#[test]
fn corners_put_a_layer_in_perspective() {
    let px = pixels(
        json!([{"type": "rect", "width": 100, "height": 100, "fill": "#F00",
        "corners": [[0.1, 0.1], [0.9, 0.3], [0.9, 0.7], [0.1, 0.9]]}]),
    );
    let red = (255, 0, 0);
    assert_eq!((px(12, 15), px(12, 85), px(88, 50)), (red, red, red));
    assert_eq!((px(88, 20), px(88, 80), px(5, 50)), (WHITE, WHITE, WHITE));
}

#[test]
fn bent_sides_bow_and_the_middle_follows() {
    // Top bows in, bottom bows out: a label on a mug.
    let px = pixels(
        json!([{"type": "frame", "x": 10, "y": 30, "width": 80, "height": 40,
        "bend": [-0.25, 0, 0.25, 0], "fill": "#F00"}]),
    );
    let red = (255, 0, 0);
    assert_eq!(
        (px(50, 35), px(50, 75)),
        (WHITE, red),
        "the middle is lower"
    );
    assert_eq!((px(12, 33), px(12, 75)), (red, WHITE), "the corners stay");
}

#[test]
fn combined_shapes_draw_one_outline() {
    let drawn = |how: &str| {
        pixels(
            json!([{"type": "frame", "width": 100, "height": 100, "combine": how,
            "fill": "#F00", "stroke": {"width": 4, "color": "#00F"}, "children": [
                {"type": "rect", "x": 10, "y": 30, "width": 50, "height": 40},
                {"type": "ellipse", "x": 40, "y": 30, "width": 40, "height": 40}]}]),
        )
    };
    let (red, blue) = ((255, 0, 0), (0, 0, 255));
    let px = drawn("union");
    assert_eq!((px(25, 50), px(50, 50), px(70, 50)), (red, red, red));
    let px = drawn("subtract");
    assert_eq!((px(25, 50), px(70, 50)), (red, WHITE));
    // The stroke runs along the bite, not the two shapes' own outlines.
    assert_eq!((px(39, 50), px(59, 50)), (blue, WHITE));
    let px = drawn("intersect");
    assert_eq!((px(25, 50), px(50, 50), px(70, 50)), (WHITE, red, WHITE));
}

#[test]
fn a_turned_part_cuts_where_it_is_drawn() {
    let px = pixels(
        json!([{"type": "frame", "width": 100, "height": 100, "combine": "subtract",
        "fill": "#F00", "children": [
            {"type": "rect", "width": 100, "height": 100},
            {"type": "rect", "x": 10, "y": 45, "width": 80, "height": 10, "rotate": 90}]}]),
    );
    assert_eq!((px(50, 20), px(20, 50)), (WHITE, (255, 0, 0)));
    assert!(count(&px, |c| c == WHITE) > 700);
}
