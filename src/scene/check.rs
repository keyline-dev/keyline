//! Checks for paint, effects, masks and shapes: what serde can't express.

use super::{Adjust, Gradient, Kind, Layer, MaskSource, Paint, Scene, Stroke};
use crate::telemetry::{Coded as _, codes::ErrorCode};

/// A gradient needs 2+ stops, each at 0–1.
pub(super) fn gradient(g: &Gradient) -> Result<(), String> {
    if g.stops.len() < 2 || g.stops.iter().any(|s| !(0.0..=1.0).contains(&s.at)) {
        return Err("gradient needs at least 2 stops, each at 0–1".into());
    }
    if g.radius.iter().any(|r| *r <= 0.0) {
        return Err("gradient radius must be > 0".into());
    }
    Ok(())
}

/// A stroke needs a positive width; its dashes can't be negative.
pub(super) fn stroke(s: &Stroke) -> Result<(), String> {
    let widths = match s.width {
        super::StrokeWidth::All(w) => vec![w],
        super::StrokeWidth::Sides(w) => w.to_vec(),
    };
    if s.width.max() <= 0.0 || widths.iter().any(|w| *w < 0.0) {
        return Err("stroke width must be > 0".into());
    }
    if s.dash.iter().any(|d| *d < 0.0) {
        return Err("stroke dash lengths must be >= 0".into());
    }
    s.gradient.as_ref().map_or(Ok(()), gradient)
}

/// Fills, strokes, shadows, blur and transforms.
pub(super) fn look(scene: &Scene, l: &Layer) -> Result<(), String> {
    let look = &l.look;
    for f in look.fills.iter().flat_map(super::OneOrMany::as_slice) {
        paint(scene, f)?;
    }
    for s in look.strokes.iter().flat_map(super::OneOrMany::as_slice) {
        stroke(s)?;
    }
    if look
        .shadows
        .iter()
        .flat_map(super::OneOrMany::as_slice)
        .any(|s| s.blur < 0.0)
    {
        return Err("shadow blur must be >= 0".into());
    }
    if look.blur < 0.0 || look.backdrop_blur < 0.0 {
        return Err("blur and backdropBlur must be >= 0".into());
    }
    if look.scale <= 0.0 {
        return Err("scale must be > 0".into());
    }
    if look.corners.is_some_and(|c| !convex(c)) {
        return Err(
            "corners are the box's top-left, top-right, bottom-right and bottom-left, in that \
order, each [x, y] as a share of the box (0–1), with no side crossing another"
                .into(),
        );
    }
    if look.bend.iter().any(|b| b.abs() >= 0.5) {
        return Err(
            "bend is [top, right, bottom, left], each a share of the box between -0.5 and 0.5"
                .into(),
        );
    }
    Ok(())
}

/// Whether four points, in order, make a shape whose every corner turns the
/// same way: what a flat box can look like in perspective.
fn convex(c: [[f32; 2]; 4]) -> bool {
    let turns = [0, 1, 2, 3].map(|i| {
        let ([ax, ay], [bx, by], [cx, cy]) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        (bx - ax) * (cy - by) - (by - ay) * (cx - bx)
    });
    turns.iter().all(|t| *t > 1e-6) || turns.iter().all(|t| *t < -1e-6)
}

/// A `filter`: its ranges, its look's asset, and a key with a color to key.
pub(super) fn adjust(scene: &Scene, a: &Adjust) -> Result<(), String> {
    let within = |v: f32| (-1.0..=1.0).contains(&v);
    if !a.white_balance.iter().all(|v| within(*v)) {
        return Err("whiteBalance is [warm, magenta], each -1 to 1".into());
    }
    if !within(a.highlights) || !within(a.shadows) {
        return Err("highlights and shadows are -1 to 1".into());
    }
    if !(0.0..=1.0).contains(&a.sharpen) {
        return Err("sharpen is 0 to 1".into());
    }
    let share = |p: &[f32; 2]| p.iter().all(|v| (0.0..=1.0).contains(v));
    let rising = a.curve.windows(2).all(|w| w[1][0] - w[0][0] > 1e-3);
    if a.curve.len() == 1 || !a.curve.iter().all(share) || !rising {
        return Err("curve is 2 or more [in, out] points, 0 to 1, each in above the last".into());
    }
    let shifts = a.colors.iter().flat_map(|h| h.ranges()).flatten();
    if shifts
        .into_iter()
        .any(|s| s.saturate < 0.0 || s.brightness < 0.0)
    {
        return Err("colors: saturate and brightness are 0 or more".into());
    }
    if let Some(key) = &a.key {
        if !(0.0..=1.0).contains(&key.tolerance) || !(0.0..=1.0).contains(&key.softness) {
            return Err("key: tolerance and softness are 0 to 1".into());
        }
        if crate::render::colorfulness(key.color) < 0.05 {
            return Err(
                "key: a gray, white or black backdrop can't be keyed; it works on a colored one, \
such as green"
                    .into(),
            );
        }
    }
    match &a.lut {
        Some(id) if !scene.assets.get(id).is_some_and(|x| x.lut) => Err(format!(
            "lut: {id} isn't a look; add a .cube file with asset_add"
        )),
        _ => Ok(()),
    }
}

/// An asset drawn as a picture can't be a look.
pub(super) fn not_a_look(scene: &Scene, id: &str) -> Result<(), String> {
    if scene.assets.get(id).is_some_and(|a| a.lut) {
        return Err(format!("{id} is a color look; use it in a filter's lut"));
    }
    Ok(())
}

fn paint(scene: &Scene, p: &Paint) -> Result<(), String> {
    let c = p.common();
    if !(0.0..=1.0).contains(&c.opacity) {
        return Err("fill opacity must be 0–1".into());
    }
    if let Paint::Image(i) = p {
        adjust(scene, &i.adjust)?;
        not_a_look(scene, &i.image)?;
    }
    match p {
        Paint::Gradient(g) => gradient(&g.gradient),
        Paint::Image(i) if !scene.assets.contains_key(&i.image) => {
            Err(format!("unknown asset {} in fills", i.image)).code(ErrorCode::UnknownAsset)
        }
        Paint::Image(i) if i.tile_scale <= 0.0 => Err("fill tileScale must be > 0".into()),
        Paint::Pattern(pt) if pt.size <= 0.0 => Err("pattern size must be > 0".into()),
        Paint::Noise(n) if !(0.0..=1.0).contains(&n.noise) => Err("noise must be 0–1".into()),
        _ => Ok(()),
    }
}

/// A mask's gradient, shape, path, layer or image must exist and parse.
pub(super) fn mask(scene: &Scene, l: &Layer) -> Result<(), String> {
    let Some(m) = &l.mask else { return Ok(()) };
    match &m.source {
        MaskSource::Gradient(g) => {
            gradient(g).map_err(|_| "mask needs at least 2 stops, each at 0–1".to_owned())
        }
        MaskSource::Shape(name) => match name.as_str() {
            "rect" | "ellipse" | "circle" => Ok(()),
            n if crate::shapes::path(n).is_some() => Ok(()),
            n => Err(format!(
                "unknown mask shape {n}; shapes: rect, ellipse, {}",
                crate::shapes::names().join(", ")
            )),
        },
        MaskSource::Path(d) => svg_path(d),
        MaskSource::Image(id) if !scene.assets.contains_key(id) => {
            Err(format!("unknown asset {id} in mask")).code(ErrorCode::UnknownAsset)
        }
        MaskSource::Layer(id) => {
            let mut found = false;
            scene.walk(&mut |x| found |= x.id == *id);
            if !found {
                return Err(format!("mask layer {id} not found")).code(ErrorCode::UnknownLayer);
            }
            if *id == l.id {
                return Err("a layer can't mask itself".into());
            }
            Ok(())
        }
        MaskSource::Image(id) => not_a_look(scene, id),
    }
}

/// Shape types' own fields.
pub(super) fn shape(l: &Layer) -> Result<(), String> {
    match &l.kind {
        Kind::Polygon {
            sides,
            inner_radius,
            ..
        } => {
            if *sides < 3 {
                return Err("polygon sides must be >= 3".into());
            }
            if inner_radius.is_some_and(|r| !(0.0..=1.0).contains(&r)) {
                return Err("innerRadius must be 0–1".into());
            }
            Ok(())
        }
        Kind::Path { d, shape, .. } => match (d, shape) {
            (Some(d), None) => svg_path(d),
            (None, Some(s)) if crate::shapes::path(s).is_some() => Ok(()),
            (None, Some(s)) => Err(format!(
                "unknown shape {s}; shapes: {}",
                crate::shapes::names().join(", ")
            )),
            _ => Err("a path needs d or shape (not both)".into()),
        },
        Kind::Frame {
            combine: Some(_),
            children,
            ..
        } => {
            let part = |c: &Layer| {
                matches!(
                    c.kind,
                    Kind::Rect { .. }
                        | Kind::Ellipse { .. }
                        | Kind::Polygon { .. }
                        | Kind::Path { .. }
                        | Kind::Frame { .. }
                )
            };
            if children.len() < 2 {
                return Err("combine needs 2 or more shapes as children".into());
            }
            match children.iter().find(|c| !part(c)) {
                Some(c) => Err(format!(
                    "combine joins shapes (rect, ellipse, polygon, path, frame); {} is {} {}",
                    c.id,
                    if matches!(c.kind, Kind::Icon { .. } | Kind::Image { .. }) {
                        "an"
                    } else {
                        "a"
                    },
                    c.kind.name()
                )),
                None => Ok(()),
            }
        }
        Kind::Ellipse { arc: Some(a), .. } if !(0.0..1.0).contains(&a.inner) => {
            Err("arc inner must be 0–1".into())
        }
        _ => Ok(()),
    }
}

fn svg_path(d: &str) -> Result<(), String> {
    match skia_safe::Path::from_svg(d) {
        Some(p) if !p.bounds().is_empty() => Ok(()),
        _ => Err("bad SVG path d".into()),
    }
}
