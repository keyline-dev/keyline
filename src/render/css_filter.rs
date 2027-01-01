//! The CSS `filter` functions, `duotone` and `tint` as one color matrix.

use skia_safe::{ColorFilter, color_filters};

use super::adjust::LUMA;
use crate::scene::{Adjust, Color};

/// One 4 × 5 row-major color matrix for the CSS functions, in the order CSS
/// filters list them, then `duotone` and `tint`; `None` when it changes
/// nothing.
pub(super) fn css_filter(a: &Adjust) -> Option<ColorFilter> {
    let mut m = IDENTITY;
    let [lr, lg, lb] = LUMA;
    if (a.brightness - 1.0).abs() > f32::EPSILON {
        let b = a.brightness.max(0.0);
        m = then(
            m,
            [
                b, 0.0, 0.0, 0.0, 0.0, 0.0, b, 0.0, 0.0, 0.0, 0.0, 0.0, b, 0.0, 0.0, 0.0, 0.0, 0.0,
                1.0, 0.0,
            ],
        );
    }
    if (a.contrast - 1.0).abs() > f32::EPSILON {
        let c = a.contrast.max(0.0);
        let t = 0.5 * (1.0 - c);
        m = then(
            m,
            [
                c, 0.0, 0.0, 0.0, t, 0.0, c, 0.0, 0.0, t, 0.0, 0.0, c, 0.0, t, 0.0, 0.0, 0.0, 1.0,
                0.0,
            ],
        );
    }
    let saturation = |s: f32| {
        [
            lr + (1.0 - lr) * s,
            lg * (1.0 - s),
            lb * (1.0 - s),
            0.0,
            0.0,
            lr * (1.0 - s),
            lg + (1.0 - lg) * s,
            lb * (1.0 - s),
            0.0,
            0.0,
            lr * (1.0 - s),
            lg * (1.0 - s),
            lb + (1.0 - lb) * s,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
        ]
    };
    if (a.saturate - 1.0).abs() > f32::EPSILON {
        m = then(m, saturation(a.saturate.max(0.0)));
    }
    if a.grayscale != 0.0 {
        m = then(m, saturation(1.0 - a.grayscale.clamp(0.0, 1.0)));
    }
    if a.sepia != 0.0 {
        let s = a.sepia.clamp(0.0, 1.0);
        let sep = [
            0.393, 0.769, 0.189, 0.0, 0.0, 0.349, 0.686, 0.168, 0.0, 0.0, 0.272, 0.534, 0.131, 0.0,
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        ];
        m = then(m, lerp(IDENTITY, sep, s));
    }
    if a.hue != 0.0 {
        m = then(m, hue(a.hue));
    }
    if let Some([dark, light]) = a.duotone {
        // Brightness picks a color between the two: a straight line in RGB.
        let ch = |c: Color, shift: u32| ((c.0 >> shift) & 0xFF) as f32 / 255.0;
        let row = |shift| {
            let (d, l) = (ch(dark, shift), ch(light, shift));
            [(l - d) * lr, (l - d) * lg, (l - d) * lb, 0.0, d]
        };
        let (r, g, b) = (row(16), row(8), row(0));
        m = then(
            m,
            [
                r[0], r[1], r[2], r[3], r[4], g[0], g[1], g[2], g[3], g[4], b[0], b[1], b[2], b[3],
                b[4], 0.0, 0.0, 0.0, 1.0, 0.0,
            ],
        );
    }
    if let Some(t) = a.tint {
        let ch = |shift: u32| ((t.0 >> shift) & 0xFF) as f32 / 255.0;
        m = then(
            m,
            [
                0.0,
                0.0,
                0.0,
                0.0,
                ch(16),
                0.0,
                0.0,
                0.0,
                0.0,
                ch(8),
                0.0,
                0.0,
                0.0,
                0.0,
                ch(0),
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
            ],
        );
    }
    (m != IDENTITY).then(|| color_filters::matrix_row_major(&m, None))
}

type ColorMatrix = [f32; 20];

const IDENTITY: ColorMatrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    0.0,
];

/// `a` then `b`: the matrix that applies `a` first.
fn then(a: ColorMatrix, b: ColorMatrix) -> ColorMatrix {
    let mut out = [0.0; 20];
    for row in 0..4 {
        for col in 0..5 {
            let mut v: f32 = (0..4).map(|i| b[row * 5 + i] * a[i * 5 + col]).sum();
            if col == 4 {
                v += b[row * 5 + 4];
            }
            out[row * 5 + col] = v;
        }
    }
    out
}

fn lerp(a: ColorMatrix, b: ColorMatrix, t: f32) -> ColorMatrix {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// The CSS `hue-rotate` matrix.
fn hue(deg: f32) -> ColorMatrix {
    let (s, c) = deg.to_radians().sin_cos();
    [
        0.213 + c * 0.787 - s * 0.213,
        0.715 - c * 0.715 - s * 0.715,
        0.072 - c * 0.072 + s * 0.928,
        0.0,
        0.0,
        0.213 - c * 0.213 + s * 0.143,
        0.715 + c * 0.285 + s * 0.140,
        0.072 - c * 0.072 - s * 0.283,
        0.0,
        0.0,
        0.213 - c * 0.213 - s * 0.787,
        0.715 - c * 0.715 + s * 0.715,
        0.072 + c * 0.928 + s * 0.072,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::{IDENTITY, hue, then};

    #[test]
    fn matrices_compose_in_order() {
        let brighten = [
            1.0, 0.0, 0.0, 0.0, 0.1, 0.0, 1.0, 0.0, 0.0, 0.1, 0.0, 0.0, 1.0, 0.0, 0.1, 0.0, 0.0,
            0.0, 1.0, 0.0,
        ];
        let double = [
            2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
        ];
        // Brighten then double: (x + 0.1) × 2 = 2x + 0.2.
        let m = then(brighten, double);
        assert_eq!((m[0], m[4]), (2.0, 0.2));
        assert_eq!(then(IDENTITY, double), double);
        let h = hue(0.0);
        assert!(h.iter().zip(IDENTITY).all(|(a, b)| (a - b).abs() < 1e-3));
    }
}
