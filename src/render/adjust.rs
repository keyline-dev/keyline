//! A `filter` drawn: the photo's own corrections first (key, tones, color
//! ranges, a look), one Skia color filter after another, then the CSS
//! functions as one color matrix. Sharpening needs a pixel's neighbors, so it
//! redraws the image; halftones are a shader over the image's.

use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use moka::sync::Cache;
use skia_safe::{
    ColorFilter, Data, FilterMode, Image, MipmapMode, Paint, RuntimeEffect, SamplingOptions,
    color_filters, runtime_effect::ChildPtr, surfaces,
};

use super::css_filter::css_filter;
use super::{Ctx, PDF_PX, effects, image};
use crate::layout::Rect;
use crate::photos::{self, Made};
use crate::scene::{Adjust, Color, Hues, Key};

/// Rec. 709 luma weights, red, green, blue.
pub(super) const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The `auto` levels of files, by contents and key: reading them takes some
/// 10 ms for a 24-megapixel photo, which a video would spend on every frame.
static LEVELS: LazyLock<Cache<(photos::Key, String), Option<Levels>>> =
    LazyLock::new(|| Cache::new(1000));

impl Ctx<'_> {
    /// Applies `a` to `paint`, which shows `asset`; `k` scales px lengths
    /// and `origin` is the box's top-left.
    pub(super) fn adjust(
        &mut self,
        paint: &mut Paint,
        a: &Adjust,
        asset: &str,
        k: f32,
        origin: (f32, f32),
    ) -> Result<()> {
        if a.sharpen > 0.0 {
            let dots = if self.pdf { PDF_PX } else { self.px };
            // A clip's frame is another image each time; a file's isn't.
            let file = self.scene.assets.get(asset).filter(|a| a.clip.is_none());
            sharpen_paint(paint, dots, |img, width| {
                let made = Made::Sharpened {
                    from: (img.width(), img.height()),
                    width: width.to_bits(),
                    by: a.sharpen.to_bits(),
                };
                let make = || sharpen(&image::at_most(img, width), a.sharpen);
                let key = file.and_then(|a| photos::Key::new(&a.sha256, made.clone()));
                self.ready.image(asset, made, || match &key {
                    Some(key) => photos::shared().get(key, make),
                    None => make(),
                })
            })?;
        }
        if a.halftone <= 0.0 {
            if let Some(f) = self.color_filter(a, asset)? {
                paint.set_color_filter(f);
            }
            return Ok(());
        }
        // The dots follow the corrected photo; the CSS functions color them.
        if let (Some(f), Some(sh)) = (self.photo_filter(a, asset)?, paint.shader()) {
            let corrected = sh.with_color_filter(f);
            paint.set_shader(corrected);
        }
        effects::halftone(paint, a.halftone * k, origin);
        if let Some(f) = css_filter(a) {
            paint.set_color_filter(f);
        }
        Ok(())
    }

    /// Everything in `a` that changes a pixel by its own color, or `None`
    /// when nothing does.
    pub(super) fn color_filter(&mut self, a: &Adjust, asset: &str) -> Result<Option<ColorFilter>> {
        Ok(chain(self.photo_filter(a, asset)?, css_filter(a)))
    }

    /// The photo corrections: key, tones, color ranges and the look.
    fn photo_filter(&mut self, a: &Adjust, asset: &str) -> Result<Option<ColorFilter>> {
        let mut out = match &a.key {
            Some(key) => Some(key_filter(key)?),
            None => None,
        };
        let auto = if a.auto {
            let photo = self.asset_image(asset)?;
            // A clip's frame is another image each time; a file's isn't.
            let file = self.scene.assets.get(asset).filter(|a| a.clip.is_none());
            let file = file.and_then(|f| {
                let key = photos::Key::new(&f.sha256, Made::Decoded)?;
                // An SVG is read at its own size.
                Some((key, format!("{}×{} {:?}", f.width, f.height, a.key)))
            });
            self.ready.levels(asset, a.key.as_ref(), || {
                let measure = || Levels::of(&photo, out.as_ref());
                match file {
                    Some(file) => LEVELS.get_with(file, measure),
                    None => measure(),
                }
            })
        } else {
            None
        };
        out = chain(out, tone_filter(a, auto.as_ref()));
        if let Some(hues) = &a.colors {
            out = chain(out, Some(hue_filter(hues)?));
        }
        if let Some(id) = &a.lut {
            let strip = self.asset_image(id)?;
            out = chain(out, Some(lut_filter(&strip)?));
        }
        Ok(out)
    }

    /// Asset `id` decoded: a photo, or a look's color strip ([`super::lut::parse`]).
    fn asset_image(&mut self, id: &str) -> Result<Image> {
        let a = self
            .scene
            .assets
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown asset {id}"))?;
        // An SVG is drawn at its own size, enough to read its tones from.
        let own = Rect {
            x: 0.0,
            y: 0.0,
            w: a.width,
            h: a.height,
        };
        self.image(id, &a, own)
    }
}

/// `first`, then `next`.
fn chain(first: Option<ColorFilter>, next: Option<ColorFilter>) -> Option<ColorFilter> {
    match (first, next) {
        (Some(a), Some(b)) => b.composed(a),
        (a, b) => a.or(b),
    }
}

/// `v` as an effect's uniforms, in its declaration order.
fn uniforms(v: &[f32]) -> Data {
    let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_ne_bytes()).collect();
    Data::new_copy(&bytes)
}

/// The color filter `sksl` describes.
// ponytail: compiled per draw, as halftones are; cache the effects if a
// video with filters gets slow.
fn runtime_filter(sksl: &str, values: &[f32], children: &[ChildPtr]) -> Result<ColorFilter> {
    RuntimeEffect::make_for_color_filter(sksl, None)
        .map_err(|e| anyhow!("color filter: {e}"))?
        .make_color_filter(uniforms(values), children)
        .ok_or_else(|| anyhow!("color filter: bad inputs"))
}

/// Blue- and red-difference chroma (Rec. 709) of an RGB color.
fn chroma([r, g, b]: [f32; 3]) -> [f32; 2] {
    [
        -0.1146 * r - 0.3854 * g + 0.5 * b,
        0.5 * r - 0.4542 * g - 0.0458 * b,
    ]
}

/// A color's channels, 0–1.
fn rgb(c: Color) -> [f32; 3] {
    let [_, r, g, b] = c.0.to_be_bytes();
    [r, g, b].map(|v| f32::from(v) / 255.0)
}

/// How strongly `c` is colored, as the length of its chroma: what a key
/// needs, and a gray lacks.
pub fn colorfulness(c: Color) -> f32 {
    let [cb, cr] = chroma(rgb(c));
    cb.hypot(cr)
}

/// A pixel goes by how much of the key's hue it has beyond any other: its
/// chroma along the key's, less its chroma across it. A lit and a shaded
/// part of the same backdrop differ only in amount. That share is also
/// taken out of what stays, so edges and skin lose the backdrop's cast.
const KEY: &str = "
uniform float2 dir;
uniform float len;
uniform float2 edge;
half4 main(half4 c) {
    float3 s = c.a > 0 ? float3(c.rgb / c.a) : float3(0);
    float2 cc = float2(dot(s, float3(-0.1146, -0.3854, 0.5)), dot(s, float3(0.5, -0.4542, -0.0458)));
    float amount = max(dot(cc, dir) - abs(cc.x * dir.y - cc.y * dir.x), 0);
    float a = 1 - smoothstep(edge.x, edge.y, amount / len);
    float2 d = dir * amount;
    s = clamp(s - float3(1.5748 * d.y, -0.1873 * d.x - 0.4681 * d.y, 1.8556 * d.x), 0, 1);
    return half4(half3(s), 1) * half(c.a * a);
}";

fn key_filter(key: &Key) -> Result<ColorFilter> {
    let [cb, cr] = chroma(rgb(key.color));
    let len = cb.hypot(cr).max(1e-3);
    // Gone from `full` up; fading from `full - softness`.
    let full = (1.0 - key.tolerance).max(0.02);
    let start = (full - key.softness).clamp(0.0, full - 0.01);
    runtime_filter(KEY, &[cb / len, cr / len, len, start, full], &[])
}

/// Each range's change, weighed by how close the pixel's hue is: whole
/// within 30° of the range, gone past 50°, shared where two meet. Near-grays
/// keep their color. Hue turns about the gray axis.
const HUES: &str = "
uniform float4 shift[6];
half4 main(half4 c) {
    float3 s = c.a > 0 ? float3(c.rgb / c.a) : float3(0);
    float hi = max(s.r, max(s.g, s.b));
    float span = hi - min(s.r, min(s.g, s.b));
    if (span < 0.01) { return c; }
    float h = hi == s.r ? (s.g - s.b) / span : hi == s.g ? 2 + (s.b - s.r) / span : 4 + (s.r - s.g) / span;
    float3 sum = float3(0);
    float total = 0;
    for (int i = 0; i < 6; i++) {
        float d = abs(h - float(i));
        d = min(d, abs(d - 6));
        float w = shift[i].w * (1 - smoothstep(0.5, 0.833, d));
        sum += w * shift[i].xyz;
        total += w;
    }
    sum /= max(total, 1);
    sum *= smoothstep(0.03, 0.15, span);
    float3 k = float3(0.57735);
    float cs = cos(sum.x);
    s = s * cs + cross(k, s) * sin(sum.x) + k * dot(k, s) * (1 - cs);
    s = mix(float3(dot(s, float3(0.2126, 0.7152, 0.0722))), s, 1 + sum.y) * (1 + sum.z);
    return half4(half3(clamp(s, 0, 1)), 1) * c.a;
}";

fn hue_filter(hues: &Hues) -> Result<ColorFilter> {
    // Changes from "unchanged", so ranges can be weighed and added up.
    let values: Vec<f32> = hues
        .ranges()
        .iter()
        .flat_map(|r| {
            r.map_or([0.0; 4], |r| {
                [
                    r.hue_rotate.to_radians(),
                    r.saturate - 1.0,
                    r.brightness - 1.0,
                    1.0,
                ]
            })
        })
        .collect();
    runtime_filter(HUES, &values, &[])
}

/// Looks a color up in the strip [`super::lut::parse`] makes: bilinear within a
/// slice, and between the two slices around its blue.
const LUT: &str = "
uniform shader strip;
uniform float n;
half4 main(half4 c) {
    float3 s = clamp(c.a > 0 ? float3(c.rgb / c.a) : float3(0), 0, 1) * (n - 1);
    float b = min(floor(s.b), n - 2);
    half3 near = strip.eval(float2(b * n + s.r + 0.5, s.g + 0.5)).rgb;
    half3 far = strip.eval(float2((b + 1) * n + s.r + 0.5, s.g + 0.5)).rgb;
    return half4(mix(near, far, half(s.b - b)), 1) * c.a;
}";

fn lut_filter(strip: &Image) -> Result<ColorFilter> {
    let shader = strip
        .to_raw_shader(
            None,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            None,
        )
        .ok_or_else(|| anyhow!("lut: can't make a shader"))?;
    runtime_filter(LUT, &[strip.height() as f32], &[shader.into()])
}

/// One table per channel for everything that maps a tone to a tone, so a
/// photo is rounded to 8 bits once: `auto`, white balance, shadows and
/// highlights, then the curve.
fn tone_filter(a: &Adjust, auto: Option<&Levels>) -> Option<ColorFilter> {
    let untouched = auto.is_none()
        && a.white_balance == [0.0, 0.0]
        && a.shadows == 0.0
        && a.highlights == 0.0
        && a.curve.is_empty();
    if untouched {
        return None;
    }
    let gains = balance(a.white_balance);
    let slopes = slopes(&a.curve);
    let table = |c: usize| -> [u8; 256] {
        std::array::from_fn(|i| {
            let mut x = i as f32 / 255.0;
            if let Some(l) = auto {
                x = l.apply(c, x);
            }
            x = (x * gains[c]).min(1.0);
            x = lift(x, a.shadows);
            x = 1.0 - lift(1.0 - x, -a.highlights);
            x = curve(&a.curve, &slopes, x);
            (x.clamp(0.0, 1.0) * 255.0).round() as u8
        })
    };
    color_filters::table_argb(None, &table(0), &table(1), &table(2))
}

/// Each channel's gain for `[warm, magenta]`, scaled so a gray keeps its
/// brightness.
fn balance([warm, magenta]: [f32; 2]) -> [f32; 3] {
    let gains = [
        1.0 + 0.25 * warm + 0.08 * magenta,
        1.0 - 0.16 * magenta,
        1.0 - 0.25 * warm + 0.08 * magenta,
    ];
    let luma: f32 = gains.iter().zip(LUMA).map(|(g, l)| g * l).sum();
    gains.map(|g| g / luma)
}

/// A dark tone raised (`by` up to 1) or lowered (down to −1), most around a
/// quarter of the way up; black, white and the order of tones stay.
fn lift(x: f32, by: f32) -> f32 {
    let strength = if by > 0.0 { 2.0 * by } else { by };
    x + strength * x * (1.0 - x).powi(3)
}

/// The slope of the curve at each point: Fritsch and Carlson's, which never
/// overshoots between points.
fn slopes(points: &[[f32; 2]]) -> Vec<f32> {
    let secants: Vec<f32> = points
        .windows(2)
        .map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]))
        .collect();
    (0..points.len())
        .map(|i| {
            let before = i.checked_sub(1).and_then(|j| secants.get(j));
            match (before, secants.get(i)) {
                (Some(a), Some(b)) if a * b > 0.0 => 2.0 * a * b / (a + b),
                (Some(_), Some(_)) | (None, None) => 0.0,
                (Some(s), None) | (None, Some(s)) => *s,
            }
        })
        .collect()
}

/// `x` through the curve: flat past its ends, and unchanged without points.
fn curve(points: &[[f32; 2]], slopes: &[f32], x: f32) -> f32 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return x;
    };
    if x <= first[0] {
        return first[1];
    }
    if x >= last[0] {
        return last[1];
    }
    let i = points.iter().rposition(|p| p[0] <= x).unwrap_or(0);
    let ([x0, y0], [x1, y1]) = (points[i], points[i + 1]);
    let (h, t) = (x1 - x0, (x - x0) / (x1 - x0));
    let (t2, t3) = (t * t, t * t * t);
    y0 * (2.0 * t3 - 3.0 * t2 + 1.0)
        + h * slopes[i] * (t3 - 2.0 * t2 + t)
        + y1 * (3.0 * t2 - 2.0 * t3)
        + h * slopes[i + 1] * (t3 - t2)
}

/// `img` with `filter` applied.
fn filtered(img: &Image, filter: &ColorFilter) -> Option<Image> {
    let mut surface = surfaces::raster_n32_premul(img.dimensions())?;
    let mut paint = Paint::default();
    paint.set_color_filter(filter.clone());
    surface.canvas().draw_image(img, (0, 0), Some(&paint));
    Some(surface.image_snapshot())
}

/// What `auto` corrects, read from the photo: where its black and white
/// are, how bright its middle is and its color cast. Each is held back, so
/// a night scene stays dark and a sunset warm.
#[derive(Clone, Copy)]
pub(super) struct Levels {
    black: f32,
    span: f32,
    gamma: f32,
    gains: [f32; 3],
}

impl Levels {
    /// The levels of what `key` keeps of `img` (all of it without one), or
    /// `None` when that is next to nothing.
    fn of(img: &Image, key: Option<&ColorFilter>) -> Option<Levels> {
        let mut small = image::at_most(img, 128.0);
        if let Some(key) = key {
            small = filtered(&small, key)?;
        }
        let pixels = super::animated::rgba(&small).ok()?;
        let mut histogram = [0_u32; 256];
        let (mut sums, mut count) = ([0.0_f64; 3], 0_u32);
        for px in pixels.as_chunks::<4>().0.iter().filter(|px| px[3] > 127) {
            let luma: f32 = px.iter().zip(LUMA).map(|(v, l)| f32::from(*v) * l).sum();
            histogram[(luma.round() as usize).min(255)] += 1;
            for (sum, v) in sums.iter_mut().zip(px) {
                *sum += f64::from(*v);
            }
            count += 1;
        }
        if count < 16 {
            return None;
        }
        let at = |share: f32| {
            let goal = (count as f32 * share) as u32;
            let mut seen = 0;
            let tone = histogram.iter().position(|n| {
                seen += n;
                seen > goal
            });
            tone.unwrap_or(255) as f32 / 255.0
        };
        let (black, white) = (at(0.002).min(0.25), at(0.995).max(0.6));
        let span = white - black;
        // Half of the way to a middle tone at 0.45.
        let middle = ((at(0.5) - black) / span).clamp(0.02, 0.98);
        let gamma = (1.0 + (0.45_f32.ln() / middle.ln() - 1.0) * 0.5).clamp(0.75, 1.1);
        let gray = sums.iter().sum::<f64>() / 3.0;
        let gains = sums.map(|s| (gray / s.max(1.0)).powf(0.25).clamp(0.95, 1.05) as f32);
        Some(Levels {
            black,
            span,
            gamma,
            gains,
        })
    }

    /// Channel `c`'s value `x`, corrected.
    fn apply(&self, c: usize, x: f32) -> f32 {
        ((x * self.gains[c] - self.black) / self.span)
            .clamp(0.0, 1.0)
            .powf(self.gamma)
    }
}

/// An unsharp mask over the 8 pixels around each, which count by their
/// alpha, so a cutout's edge isn't brightened by the nothing beside it.
const SHARPEN: &str = "
uniform shader image;
uniform float amount;
half4 main(float2 p) {
    half4 c = image.eval(p);
    if (c.a <= 0) { return c; }
    half4 sum = 4 * c;
    for (int i = -1; i <= 1; i++) {
        for (int j = -1; j <= 1; j++) {
            if (i != 0 || j != 0) {
                sum += image.eval(p + float2(i, j)) * ((i == 0 || j == 0) ? 2.0 : 1.0);
            }
        }
    }
    half3 blurred = sum.rgb / sum.a * c.a;
    return half4(clamp(c.rgb + half(amount) * (c.rgb - blurred), 0, c.a), c.a);
}";

/// `img` with its edges crisper; `by` is 0–1.
pub(super) fn sharpen(img: &Image, by: f32) -> Result<Image> {
    let failed = || anyhow!("sharpen: can't draw");
    let plain = img
        .to_shader(None, SamplingOptions::default(), None)
        .ok_or_else(failed)?;
    let sharp = RuntimeEffect::make_for_shader(SHARPEN, None)
        .map_err(|e| anyhow!("sharpen: {e}"))?
        .make_shader(uniforms(&[by * 1.5]), &[plain.into()], None)
        .ok_or_else(failed)?;
    let mut surface = surfaces::raster_n32_premul(img.dimensions()).ok_or_else(failed)?;
    let mut paint = Paint::default();
    paint.set_shader(sharp);
    surface.canvas().draw_paint(&paint);
    Ok(surface.image_snapshot())
}

/// Sharpens the image `paint` shows, as it lands at `dots` pixels per layer
/// px: a shader over the shrunk image would read the full-size one on the
/// CPU, without mipmaps, and sharpen noise. `sharp` makes an image at most
/// a width sharper.
fn sharpen_paint(
    paint: &mut Paint,
    dots: f32,
    sharp: impl FnOnce(&Image, f32) -> Result<Image>,
) -> Result<()> {
    let Some((img, to_drawn, modes)) = paint.shader().and_then(|s| s.image()) else {
        return Ok(());
    };
    let drawn = img.width() as f32 * to_drawn.scale_x() * dots;
    let sharp = sharp(&img, drawn)?;
    let mut matrix = to_drawn;
    matrix.pre_scale(
        (
            img.width() as f32 / sharp.width() as f32,
            img.height() as f32 / sharp.height() as f32,
        ),
        None,
    );
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear);
    paint.set_shader(sharp.to_shader(modes, sampling, &matrix));
    Ok(())
}
