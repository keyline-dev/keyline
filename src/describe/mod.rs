//! The server's verification, so the agent can check a design without
//! looking at pixels. Three kinds of output:
//!
//! - defects, `!truncated` etc.: objectively broken, always fix;
//! - advisories, `warn contrast`: a standard says it's weak; the agent decides;
//! - facts ([`facts`]): smallest text and image upscaling per size, with no
//!   threshold, because what's too small or too soft depends on the medium.
//!
//! `scene_describe` returns only warning lines by default (or `ok`); `full`
//! lists every layer in every size:
//!
//! ```text
//! portrait 1080×1350
//!  headline text 60,30 960×136 56px 2L
//!  photo image 0,180 1080×560 fill crop 17%w
//!  cta frame 0,900 1080×90
//!   label text 330,18 380×58 48px !clipped by cta: bottom 4px
//! ```

mod contrast;
mod facts;
mod group;
mod invisible;
mod overlap;
mod parts;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod tests;
mod views;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;

use skia_safe::Pixmap;

use crate::layout::{Placed, Rect, layout};
use crate::render::{image_scale, render_image};
use crate::scene::{Fit, Kind, Position, Scene};
use crate::telemetry::codes::{ErrorCode, Warning};
use crate::telemetry::{self, Coded as _};

use contrast::contrast;
use group::{grouped, named, shown};
use overlap::{covers, ink, overlaps};
use parts::{motion, motion_cut, shadow_cut, text_cut};
use views::{hide, knockout_frames, unplayed, views};

pub use facts::{facts, facts_for, fill_hints, fonts_line, image_dpi, text_report};

/// `assets` enables the contrast check, which renders each size without its
/// text and samples what lies behind every text. `None` skips it.
pub fn describe(
    scene: &Scene,
    size_id: Option<&str>,
    full: bool,
    assets: Option<&Path>,
) -> Result<String, String> {
    let sizes: Vec<_> = match size_id {
        Some(id) => vec![
            scene
                .sizes
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("no size {id}"))
                .code(ErrorCode::UnknownSize)?,
        ],
        None => scene.sizes.iter().collect(),
    };
    Ok(check(scene, &sizes, full, assets))
}

/// Problem lines for some of the sizes (a render of only those), or `None`
/// when they're clean; `all` in a grouped line means all of these.
pub fn warnings_for(
    scene: &Scene,
    sizes: &[&crate::scene::Size],
    assets: Option<&Path>,
) -> Option<String> {
    Some(check(scene, sizes, false, assets)).filter(|w| w != "ok")
}

/// [`describe`] for these sizes.
fn check(
    scene: &Scene,
    sizes: &[&crate::scene::Size],
    full: bool,
    assets: Option<&Path>,
) -> String {
    let mut out = String::new();
    let mut problems = Vec::new();
    // The intrinsic sizes, so the agent can place images without cropping.
    if full && !scene.assets.is_empty() {
        let list: Vec<_> = scene
            .assets
            .iter()
            .map(|(id, a)| {
                if a.lut {
                    return format!("{id} lut");
                }
                if let (Some(c), 0.0) = (a.clip, a.width) {
                    return format!("{id} sound {}s", (c.duration * 10.0).round() / 10.0);
                }
                let clip = a.clip.map_or_else(String::new, |c| {
                    let sound = if c.audio { " sound" } else { "" };
                    format!(" {}s{sound}", (c.duration * 10.0).round() / 10.0)
                });
                format!("{id} {}×{}{clip}", n(a.width), n(a.height))
            })
            .collect();
        let _ = writeln!(out, "assets {}", list.join(", "));
    }
    for &size in sizes {
        let sized = &*scene.for_size(size);
        for (view, t, first) in views(sized, &unplayed(scene, size)) {
            let scene = &view;
            let placed = layout(scene, size);
            // A backdrop that fails to render (e.g. an asset missing from the
            // store) only skips the contrast check; `render` reports the error.
            let backdrop = assets.and_then(|dir| {
                telemetry::tried(|| {
                    // Text is read against the video under it, not an empty canvas;
                    // without ffmpeg there is no backdrop and no contrast check.
                    if crate::video::frame::has_video(scene) {
                        let (at, frames) = crate::video::frame::still(scene, size, t, dir).ok()?;
                        crate::render::render_image_with(&at, size, 1.0, dir, true, frames).ok()
                    } else {
                        render_image(scene, size, 1.0, dir, true).ok()
                    }
                })
            });
            // What knockout letters show: the scene without the frames they
            // cut through.
            let knocked = knockout_frames(&placed);
            let through = if knocked.is_empty() || crate::video::frame::has_video(scene) {
                None
            } else {
                assets.and_then(|dir| {
                    let mut open = scene.clone();
                    hide(&mut open.layers, &knocked);
                    telemetry::tried(|| render_image(&open, size, 1.0, dir, true)).ok()
                })
            };
            let [st, sr, sb, sl] = size.safe;
            let checks = Checks {
                scene,
                full,
                shots: crate::anim::shots::timeline(scene)
                    .iter()
                    .map(|&(i, start, dur, _)| (scene.layers[i].id.as_str(), (start, start + dur)))
                    .collect(),
                safe: (size.safe != [0.0; 4]).then_some(Rect {
                    x: sl,
                    y: st,
                    w: size.width - sl - sr,
                    h: size.height - st - sb,
                }),
                overlaps: overlaps(&placed),
                covers: covers(scene, &placed),
                masks: invisible::masks(scene),
                backdrop: backdrop.as_ref().and_then(skia_safe::Image::peek_pixels),
                through: through.as_ref().and_then(skia_safe::Image::peek_pixels),
            };
            let clip = Clip {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: size.width,
                    h: size.height,
                },
                by: ["canvas"; 4],
                hug: [false; 4],
                quiet: false,
                cut: false,
            };
            let mut lines = Vec::new();
            // After the first shot, only the shot is new: the layers around it
            // were listed with the first.
            for p in placed
                .iter()
                .filter(|p| first || p.layer.time.shot.is_some())
            {
                line(
                    &mut lines,
                    &checks,
                    p,
                    clip,
                    1,
                    (1.0, &skia_safe::Matrix::new_identity()),
                );
            }
            if full {
                let _ = writeln!(out, "{} {}×{}", size.id, n(size.width), n(size.height));
                for l in lines {
                    let _ = writeln!(out, "{l}");
                }
                if first && let Some((a, b)) = parts::empty_band(&placed, (size.width, size.height))
                {
                    let _ = writeln!(
                        out,
                        " empty y {}–{} ({}%)",
                        n(a),
                        n(b),
                        ((b - a) / size.height * 100.0).round()
                    );
                }
            } else {
                problems
                    .extend(shown(&lines).map(|l| (size.id.as_str(), l.trim_start().to_owned())));
            }
        }
    }
    // Every asset's file is still in the store: a design that fits can
    // still fail to render without one (the data folder cleaned, the scene
    // moved to another machine). Assets were decoded when added and are
    // stored by content hash, so being there is being ready.
    if let Some(dir) = assets {
        let used = used_strings(scene);
        for (id, a) in &scene.assets {
            if used.contains(id.as_str()) && !dir.join(&a.sha256).is_file() {
                telemetry::warned(Warning::MissingAsset);
                let _ = writeln!(
                    out,
                    "asset {id} !missing from the store; add it again with asset_add"
                );
            }
        }
    }
    out.push_str(&grouped(&problems, sizes.len()));
    if out.is_empty() {
        out.push_str("ok");
    }
    out
}

/// Every string in the scene outside its asset list: an asset whose id isn't
/// among them isn't drawn (layers, fills, masks, the soundtrack and tokens
/// all name assets by id), so its file can't stop a render.
fn used_strings(scene: &Scene) -> HashSet<String> {
    fn walk(v: &serde_json::Value, out: &mut HashSet<String>) {
        match v {
            serde_json::Value::String(s) => {
                out.insert(s.clone());
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            serde_json::Value::Object(o) => o.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = HashSet::new();
    if let Ok(serde_json::Value::Object(mut o)) = serde_json::to_value(scene) {
        o.remove("assets");
        o.values().for_each(|v| walk(v, &mut out));
    }
    out
}

/// Defect and advisory lines for every size, or `None` when the design is clean.
/// Edit tools append these so the agent needn't call `scene_describe`.
pub fn warnings(scene: &Scene, assets: Option<&Path>) -> Option<String> {
    describe(scene, None, false, assets)
        .ok()
        .filter(|w| w != "ok")
}

/// Per-size context the warnings need beyond a single layer.
struct Checks<'s, 'i> {
    scene: &'s Scene,
    /// Listing every layer (`full`), with its motion.
    full: bool,
    /// Each shot's frame id and when it plays, seconds.
    shots: HashMap<&'s str, (f32, f32)>,
    /// The part of the canvas the platform doesn't cover, when it covers any.
    safe: Option<Rect>,
    /// Text ids whose ink overlaps other texts' ink.
    overlaps: HashMap<&'s str, Vec<&'s str>>,
    /// Text ids whose ink a later layer or highlight covers, and how much.
    covers: HashMap<&'s str, Vec<(String, f32)>>,
    /// Layers another layer uses as its mask: not drawn on their own.
    masks: HashSet<String>,
    /// The size rendered without text: what each text is read against.
    backdrop: Option<Pixmap<'i>>,
    /// The size without text or the frames knockout text cuts through:
    /// what shows in its letters. `None` when there's no knockout text.
    through: Option<Pixmap<'i>>,
}

/// The visible area: the canvas intersected with every clipping ancestor,
/// and the innermost of those, named in `!clipped` warnings.
#[derive(Clone, Copy)]
struct Clip<'a> {
    rect: Rect,
    /// Who draws each edge of `rect`, left, top, right, bottom: the canvas
    /// or the clipping frame that's tightest there, named in `!clipped`.
    by: [&'a str; 4],
    /// Whether each edge belongs to a frame that sizes to its content: a
    /// child filling it fills it by being its content, not to run past it.
    hug: [bool; 4],
    /// Inside a stack already reported `!overflow`: its children falling
    /// outside it are that one problem, not one each.
    quiet: bool,
    /// Inside a content-sized frame already reported `!clipped`: what it
    /// cuts of its children is that one problem.
    cut: bool,
}

impl<'a> Clip<'a> {
    /// This area inside a clipping frame `by` drawn at `r`, sizing to its
    /// content across and down as `hugs` says.
    fn within(self, r: Rect, by: &'a str, hugs: (bool, bool)) -> Self {
        let v = self.rect;
        let (mut edges, mut hug) = (self.by, self.hug);
        for (i, tighter) in [
            r.x > v.x,
            r.y > v.y,
            r.right() < v.right(),
            r.bottom() < v.bottom(),
        ]
        .into_iter()
        .enumerate()
        {
            if tighter {
                edges[i] = by;
                hug[i] = if i % 2 == 0 { hugs.0 } else { hugs.1 };
            }
        }
        Clip {
            rect: intersect(r, v).unwrap_or(Rect {
                w: 0.0,
                h: 0.0,
                ..r
            }),
            by: edges,
            hug,
            ..self
        }
    }

    /// `!clipped by <who>: <side> <px>…` for a box `r` that reaches past
    /// this area, named by the edge that cuts the most, or `None`.
    fn cut(&self, r: Rect) -> Option<String> {
        let v = self.rect;
        let sides = [
            ("left", v.x - r.x),
            ("top", v.y - r.y),
            ("right", r.right() - v.right()),
            ("bottom", r.bottom() - v.bottom()),
        ];
        let worst = (0..4)
            .filter(|&i| sides[i].1 > 0.5)
            .max_by(|&a, &b| sides[a].1.total_cmp(&sides[b].1))?;
        let mut out = format!(" !clipped by {}:", self.by[worst]);
        for (side, px) in sides.iter().filter(|(_, px)| *px > 0.5) {
            let _ = write!(out, " {side} {}px", px.ceil());
        }
        Some(out)
    }
}

/// `opacity` is the product of the ancestors' opacities, each at its peak
/// (a frame that fades in counts as shown), `m` their visual transforms.
fn line(
    lines: &mut Vec<String>,
    checks: &Checks,
    p: &Placed,
    clip: Clip,
    depth: usize,
    (opacity, m): (f32, &skia_safe::Matrix),
) {
    let visible = clip.rect;
    let r = p.rect;
    let l = p.layer;
    // Judged as shown: a text that fades in from opacity 0 reads at its peak.
    let opacity = opacity * crate::anim::peak_opacity(l);
    let m = &overlap::through(m, p);
    let mut out = String::new();
    let _ = write!(
        out,
        "{:depth$}{} {} {},{} {}×{}",
        "",
        l.id,
        l.kind.name(),
        n(r.x),
        n(r.y),
        n(r.w),
        n(r.h)
    );
    if l.rotation != 0.0 {
        let _ = write!(out, " rot {}°", n(l.rotation));
    }
    // What an adaptive layout picked here: a stack's direction, a firstFit's child.
    if let Some((w, h)) = p.overflow {
        telemetry::warned(Warning::Overflow);
        let _ = write!(out, " !overflow needs {}×{}", n(w), n(h));
        if let Some(why) = &p.cause {
            let _ = write!(out, " ({why})");
        }
    }
    if let Some(c) = &p.chosen {
        let _ = write!(out, " → {c}");
    }
    if let Some(why) = &p.skipped {
        let _ = write!(out, " ({why})");
    }
    if checks.full {
        motion(&mut out, l, checks.shots.get(l.id.as_str()).copied());
    }
    match &l.kind {
        Kind::Text {
            font_size,
            max_lines,
            ..
        } => {
            let max = font_size * p.k;
            if let Some((_, fit)) = &p.text {
                let _ = write!(out, " {}px", n(fit.font_size));
                if n(max) != n(fit.font_size) {
                    let _ = write!(out, " {}", shrunk(max, fit));
                }
                if fit.lines > 1 {
                    let _ = write!(out, " {}L", fit.lines);
                }
                // Text that doesn't fit its box, cut or not: one marker.
                // Cut at `maxLines`, the fix is more lines or a wider box.
                if fit.truncated && max_lines.is_some_and(|m| fit.lines >= m) {
                    telemetry::warned(Warning::Truncated);
                    let _ = write!(out, " !truncated at maxLines {}", fit.lines);
                    // With a height too, text shrinks to fit before it's cut.
                    if l.height.is_none() {
                        out.push_str(" (a height lets it shrink instead)");
                    }
                } else if fit.truncated || fit.overflow {
                    telemetry::warned(Warning::Truncated);
                    let _ = write!(
                        out,
                        " !truncated needs {}×{} (one line: {} wide)",
                        n(r.w),
                        n(fit.need_height),
                        n(fit.one_line_width)
                    );
                }
            }
            // Inside a stack reported `!overflow`, its size is wrong: breaks
            // and overlaps there follow from it, and change once it's fixed.
            if let (Some((para, _)), Some(t), false) =
                (&p.text, crate::text::Text::of(l, p.k), clip.quiet)
                && let Some((word, wide)) = t.broken_word(para)
            {
                telemetry::warned(Warning::Breaks);
                let _ = write!(out, " !breaks \"{word}\" (needs {} wide)", n(wide.ceil()));
            }
            // What the platform's bars would cover: the letters, where
            // they're drawn (rotated, scaled or moved, the box around them).
            let letters = overlap::mapped(m, ink(p).unwrap_or(r));
            // How far its letters reach under each bar, so the fix is one move.
            if let Some(safe) = checks.safe.filter(|safe| !contains(*safe, letters)) {
                telemetry::warned(Warning::Unsafe);
                out.push_str(" !unsafe");
                for (side, px) in [
                    ("top", safe.y - letters.y),
                    ("bottom", letters.bottom() - safe.bottom()),
                    ("left", safe.x - letters.x),
                    ("right", letters.right() - safe.right()),
                ] {
                    if px > 0.5 {
                        let _ = write!(out, " {side} {}px", px.ceil());
                    }
                }
            }
            if let Some(others) = checks.overlaps.get(l.id.as_str()).filter(|_| !clip.quiet) {
                telemetry::warned(Warning::Overlaps);
                let _ = write!(out, " !overlaps {}", others.join(","));
            }
            if let Some(by) = checks.covers.get(l.id.as_str()) {
                let by: Vec<String> = by
                    .iter()
                    .map(|(who, share)| format!("{who} {}%", (share * 100.0).round().max(1.0)))
                    .collect();
                telemetry::warned(Warning::Covered);
                let _ = write!(out, " !covered by {}", by.join(", "));
            }
            for (left, right) in crate::render::leader_clashes(p) {
                let short: String = left.chars().take(20).collect();
                let more = if short.len() < left.len() { "…" } else { "" };
                telemetry::warned(Warning::Leader);
                let _ = write!(out, " !leader \"{short}{more}\" meets \"{right}\"");
            }
            if let (Some(backdrop), Some(ink)) = (&checks.backdrop, ink(p))
                && let Some((ratio, min)) =
                    contrast(p, ink, (backdrop, checks.through.as_ref()), (opacity, m))
            {
                telemetry::warned(Warning::Contrast);
                let _ = write!(out, " warn contrast {ratio:.1}:1 (WCAG {min})");
            }
        }
        kind if let Some((asset, fit, crop, tile_scale)) = kind.picture() => {
            if let Some(a) = checks.scene.assets.get(asset) {
                out.push_str(match fit {
                    Fit::Cover => " cover",
                    Fit::Contain => " contain",
                    Fit::Stretch => " fill",
                    Fit::Tile => " tile",
                });
                // What part of the image is in view, as the agent's eyes:
                // no verdict, it knows what's in its photo.
                if fit == Fit::Cover {
                    let focus = crate::render::aim(
                        kind.focus().unwrap_or([0.5, 0.5]),
                        kind.subject(),
                        r,
                        (a.width, a.height),
                        crop,
                    );
                    let c = crop.map_or([0.0, 0.0, 1.0, 1.0], |c| [c.x, c.y, c.width, c.height]);
                    let (rw, rh) = (a.width * c[2], a.height * c[3]);
                    let s = (r.w / rw).max(r.h / rh);
                    let (vw, vh) = (r.w / s, r.h / s);
                    let x0 = c[0] + (rw - vw) * focus[0] / a.width;
                    let y0 = c[1] + (rh - vh) * focus[1] / a.height;
                    // In the image's own pixels: the region drawn, from
                    // where, of how much.
                    let _ = write!(
                        out,
                        " shows {}×{} from {},{} of {}×{}",
                        n(vw),
                        n(vh),
                        n(x0 * a.width),
                        n(y0 * a.height),
                        n(a.width),
                        n(a.height)
                    );
                    // How much of the subject the agent marked is drawn.
                    if let Some([sx, sy, sw, sh]) = kind
                        .subject()
                        .map(|[x, y, w, h]| [x * a.width, y * a.height, w * a.width, h * a.height])
                    {
                        let (wx, wy) = (x0 * a.width, y0 * a.height);
                        let ix = (sx + sw).min(wx + vw) - sx.max(wx);
                        let iy = (sy + sh).min(wy + vh) - sy.max(wy);
                        let share = ix.max(0.0) * iy.max(0.0) / (sw * sh).max(1.0);
                        let _ = write!(out, " (subject {}%)", (share * 100.0).round());
                    }
                }
                let up = image_scale(r, a.width, a.height, fit, crop, tile_scale * p.k);
                if !a.svg && up > 1.005 {
                    let _ = write!(out, " upscaled {up:.1}x");
                }
            }
        }
        _ => {}
    }
    // A line's box has no area; its stroke is what shows.
    let shown = match &l.kind {
        Kind::Line { stroke_width, .. } => {
            let t = stroke_width * p.k / 2.0;
            Rect {
                x: r.x - t,
                y: r.y - t,
                w: r.w + 2.0 * t,
                h: r.h + 2.0 * t,
            }
        }
        _ => r,
    };
    // Checked where it's drawn: the box around it rotated, scaled or moved.
    let shown = overlap::mapped(m, shown);
    // A frame that sizes to its content, cut: its content is lost, and the
    // cut is reported here once, not on each child it takes.
    let hugged = sized_by_content(p);
    let cut_here = (!clip.quiet && !clip.cut)
        .then(|| {
            let mut r = shown;
            // Only the sides its content sizes count: a fixed or filling
            // side may run off the canvas on purpose (a full-bleed band).
            if !hugged.0 {
                (r.x, r.w) = (visible.x.max(r.x), r.w.min(visible.w));
            }
            if !hugged.1 {
                (r.y, r.h) = (visible.y.max(r.y), r.h.min(visible.h));
            }
            (hugged.0 || hugged.1).then(|| clip.cut(r)).flatten()
        })
        .flatten();
    // Pushed out of an overflowing stack, or cut with a frame reported
    // above: reported once, there. A spacer draws nothing, so an empty one
    // hides nothing.
    if clip.quiet || clip.cut {
    } else if intersect(shown, visible).is_none() && !matches!(l.kind, Kind::Spacer { .. }) {
        telemetry::warned(Warning::Hidden);
        out.push_str(" !hidden");
    } else if let Some(r) = text_cut(p, m, visible) {
        if let Some(cut) = clip.cut(r) {
            telemetry::warned(Warning::Clipped);
            out.push_str(&cut);
        }
    } else if let Some(cut) = &cut_here {
        telemetry::warned(Warning::Clipped);
        out.push_str(cut);
    } else if let Some(cut) = motion_cut(p, shown, &clip) {
        telemetry::warned(Warning::Clipped);
        // Whole at rest, cut while it moves: said with when.
        out.push_str(&cut);
    } else if let Some(by) = clip.by.iter().find(|b| **b != "canvas")
        && shadow_cut(p, visible)
    {
        telemetry::warned(Warning::ShadowClipped);
        let _ = write!(out, " warn shadow clipped by {by}");
    }
    if !out.contains(" !hidden") && !checks.masks.contains(&l.id) && invisible::paints_nothing(l) {
        telemetry::warned(Warning::Invisible);
        out.push_str(" warn invisible (no visible fill or stroke)");
    }
    // An unnamed text's words, when there's something to fix or judge.
    if (out.contains(" !") || out.contains(" warn "))
        && let Some(name) = named(l)
    {
        let at = depth + l.id.len();
        out.insert_str(at, &format!(" {name}"));
    }
    lines.push(out);
    // Its children are its outline, not layers that show.
    if let Kind::Frame {
        combine: Some(_), ..
    } = l.kind
    {
        return;
    }
    let inner = match &l.kind {
        Kind::Frame { clip: true, .. } => clip.within(shown, &l.id, hugged),
        _ => clip,
    };
    for c in &p.children {
        let pushed = p.overflow.is_some() && c.layer.position != Position::Absolute;
        let own = Clip {
            quiet: inner.quiet || pushed,
            cut: inner.cut || cut_here.is_some(),
            ..inner
        };
        line(lines, checks, c, own, depth + 1, (opacity, m));
    }
}

/// Whether a frame with children sizes to them, across and down: no
/// width (or height) of its own, or `hug`.
fn sized_by_content(p: &Placed) -> (bool, bool) {
    let Kind::Frame { children, .. } = &p.layer.kind else {
        return (false, false);
    };
    let hug = |len: Option<crate::scene::Length>| {
        !children.is_empty() && matches!(len, None | Some(crate::scene::Length::Hug))
    };
    (hug(p.layer.width), hug(p.layer.height))
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    (right > x && bottom > y).then_some(Rect {
        x,
        y,
        w: right - x,
        h: bottom - y,
    })
}

/// Whether `inner` lies inside `outer`, with half a pixel of slack so
/// subpixel rounding isn't reported.
fn contains(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x - 0.5
        && inner.y >= outer.y - 0.5
        && inner.right() <= outer.right() + 0.5
        && inner.bottom() <= outer.bottom() + 0.5
}

/// A shrunk text's `(max 180, height)`: its size before shrinking, and
/// the side that kept it from being bigger.
fn shrunk(max: f32, fit: &crate::text::Fit) -> String {
    match fit.bound {
        Some(side) => format!("(max {}, {side})", n(max)),
        None => format!("(max {})", n(max)),
    }
}

/// Rounds to whole pixels for display.
fn n(v: f32) -> i64 {
    v.round() as i64
}
