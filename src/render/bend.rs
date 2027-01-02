//! `bend`: a layer whose sides bow, like a label around a mug or paper that
//! curls. The layer is drawn flat into an image, which is then drawn over a
//! bent mesh. On a PDF page a photo in perspective takes the same way.

use anyhow::{Result, anyhow};
use skia_safe::{
    BlendMode, Canvas, Color, FilterMode, ImageInfo, Matrix, MipmapMode, Paint, Point,
    SamplingOptions, TileMode, Vertices, surfaces, utils::new_null_canvas, vertices::VertexMode,
};

use super::paint::{sk_blend, sk_rect};
use super::{Ctx, MAX_SVG_PX, PDF_PX, effects};
use crate::layout::Placed;
use crate::scene::{Kind, OneOrMany, Paint as Fill};

/// Mesh squares per side: enough that a bow looks smooth.
const SQUARES: u16 = 32;

impl Ctx<'_> {
    /// Draws layer `p` and its children through a mesh, with its `bend`.
    pub(super) fn draw_bent(&mut self, canvas: &Canvas, p: &Placed, root: &[Placed]) -> Result<()> {
        let failed = || anyhow!("{}: can't allocate its bend", p.layer.id);
        let r = sk_rect(p.rect);
        let area = r.with_outset(reach(p));
        let own = effects::matrix(p).unwrap_or_default();
        // As many pixels as it covers on screen.
        let page = canvas.local_to_device_as_3x3();
        let dense = if self.pdf { PDF_PX } else { 1.0 };
        let scale = (magnified(&Matrix::concat(&page, &own), r) * dense)
            .min(MAX_SVG_PX / area.width().max(area.height()))
            .max(1e-3);
        let info = |w: f32, h: f32, scale: f32| {
            let px = |v: f32| (v * scale).ceil().max(1.0) as i32;
            ImageInfo::new_n32_premul((px(w), px(h)), None)
        };

        if self.ready.is_preparing() {
            return self.draw_flat(&new_null_canvas(), p, root, false);
        }

        let flat = info(area.width(), area.height(), scale);
        let on_gpu = if self.pdf {
            None
        } else {
            canvas.new_surface(&flat, None)
        };
        let mut surface = on_gpu
            .or_else(|| surfaces::raster(&flat, None, None))
            .ok_or_else(failed)?;
        let inner = surface.canvas();
        inner.clear(Color::TRANSPARENT);
        inner.scale((scale, scale));
        inner.translate((-area.left, -area.top));
        let pdf = std::mem::replace(&mut self.pdf, false);
        let drawn = self.draw_flat(inner, p, root, false);
        self.pdf = pdf;
        drawn?;

        let image = surface.image_snapshot();
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
        let mut paint = Paint::default();
        paint.set_shader(
            image
                .to_shader((TileMode::Decal, TileMode::Decal), sampling, None)
                .ok_or_else(failed)?,
        );
        let bend = p.layer.look.bend;
        if pdf {
            // Skia's PDF pages take no meshes, and images in perspective only
            // at 72 dpi: the layer goes in as an image of how it ends up.
            let mesh = mesh(area, scale, |at| own.map_point(bent(r, bend, at)));
            let b = *mesh.bounds();
            let scale = (magnified(&page, r) * PDF_PX)
                .min(MAX_SVG_PX / b.width().max(b.height()))
                .max(1e-3);
            let info = info(b.width(), b.height(), scale);
            let mut surface = surfaces::raster(&info, None, None).ok_or_else(failed)?;
            let c = surface.canvas();
            c.scale((scale, scale));
            c.translate((-b.left, -b.top));
            c.draw_vertices(&mesh, BlendMode::Modulate, &paint);
            let mut over = Paint::default();
            over.set_blend_mode(sk_blend(p.layer.blend_mode));
            let shown = surface.image_snapshot();
            let size = (shown.width() as f32 / scale, shown.height() as f32 / scale);
            canvas.draw_image_rect_with_sampling_options(
                &shown,
                None,
                skia_safe::Rect::from_point_and_size((b.left, b.top), size),
                sampling,
                &over,
            );
        } else {
            paint.set_blend_mode(sk_blend(p.layer.blend_mode));
            canvas.save();
            canvas.concat(&own);
            let mesh = mesh(area, scale, |at| bent(r, bend, at));
            canvas.draw_vertices(&mesh, BlendMode::Modulate, &paint);
            canvas.restore();
        }
        Ok(())
    }
}

/// Whether `p` shows a photo, itself or in a child.
pub(super) fn has_photo(p: &Placed) -> bool {
    matches!(p.layer.kind, Kind::Image { .. })
        || super::fills_of(p.layer)
            .iter()
            .any(|f| matches!(f, Fill::Image(_)))
        || p.children.iter().any(has_photo)
}

/// How much larger `m` draws `r`, by whichever side grows the most.
fn magnified(m: &Matrix, r: skia_safe::Rect) -> f32 {
    let [a, b, c, d] = r.to_quad(None).map(|corner| m.map_point(corner));
    let across = Point::distance(a, b).max(Point::distance(d, c));
    let down = Point::distance(b, c).max(Point::distance(a, d));
    (across / r.width().max(1e-3)).max(down / r.height().max(1e-3))
}

/// How far past its box a layer may draw, px: its shadows, strokes and
/// blur, and a tenth of its size for children and letters that stick out.
fn reach(p: &Placed) -> (f32, f32) {
    let look = &p.layer.look;
    let shadows = look.shadows.iter().flat_map(OneOrMany::as_slice);
    let shadow = shadows
        .map(|s| s.x.abs().max(s.y.abs()) + s.blur * 1.5 + s.spread.max(0.0))
        .fold(0.0, f32::max);
    let stroke = super::strokes_of(p.layer)
        .iter()
        .map(|s| s.width.max())
        .fold(0.0, f32::max);
    let px = (shadow.max(stroke) + look.blur * 1.5) * p.k + 2.0;
    (px + p.rect.w * 0.1, px + p.rect.h * 0.1)
}

/// A mesh over `area` whose points land where `place` puts them, its texture
/// at `scale` px per layer px.
fn mesh(area: skia_safe::Rect, scale: f32, place: impl Fn(Point) -> Point) -> Vertices {
    let side = SQUARES + 1;
    let (mut to, mut from) = (Vec::new(), Vec::new());
    for j in 0..side {
        for i in 0..side {
            let share = |n: u16| f32::from(n) / f32::from(SQUARES);
            let flat = Point::new(
                area.left + share(i) * area.width(),
                area.top + share(j) * area.height(),
            );
            to.push(place(flat));
            from.push(Point::new(
                (flat.x - area.left) * scale,
                (flat.y - area.top) * scale,
            ));
        }
    }
    let squares = (0..SQUARES).flat_map(|j| (0..SQUARES).map(move |i| j * side + i));
    let corners: Vec<u16> = squares
        .flat_map(|a| [a, a + 1, a + side, a + 1, a + side + 1, a + side])
        .collect();
    let white = vec![Color::WHITE; to.len()];
    Vertices::new_copy(VertexMode::Triangles, &to, &from, &white, Some(&corners))
}

/// Where point `p` of box `r` lands: each side bows as a parabola, the
/// whole way at the side and fading to nothing at the one across.
fn bent(r: skia_safe::Rect, [top, right, bottom, left]: [f32; 4], p: Point) -> Point {
    let (w, h) = (r.width().max(1e-3), r.height().max(1e-3));
    let (u, v) = ((p.x - r.left) / w, (p.y - r.top) / h);
    let bow = |t: f32| (4.0 * t * (1.0 - t)).max(0.0);
    Point::new(
        p.x + w * bow(v) * (right * u - left * (1.0 - u)),
        p.y + h * bow(u) * (bottom * v - top * (1.0 - v)),
    )
}

#[cfg(test)]
mod tests {
    use super::bent;
    use skia_safe::{Point, Rect};

    #[test]
    fn sides_bow_at_their_middle_and_corners_stay() {
        let r = Rect::from_xywh(10.0, 20.0, 100.0, 50.0);
        let at = |x: f32, y: f32| {
            let p = bent(r, [-0.1, 0.0, 0.2, 0.3], Point::new(x, y));
            Point::new(p.x.round(), p.y.round())
        };
        for (x, y) in [(10.0, 20.0), (110.0, 20.0), (110.0, 70.0), (10.0, 70.0)] {
            assert_eq!(at(x, y), Point::new(x, y), "a corner");
        }
        assert_eq!(at(60.0, 20.0), Point::new(60.0, 25.0), "top, in");
        assert_eq!(at(60.0, 70.0), Point::new(60.0, 80.0), "bottom, out");
        assert_eq!(at(10.0, 45.0), Point::new(-20.0, 45.0), "left, out");
    }
}
