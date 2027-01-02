//! One file of a render: a size (or a PDF of every size) drawn and encoded,
//! with what the reply says about it.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::describe::text_report;
use crate::gpu::Backend;
use crate::render::{
    Format, encode, render_apng, render_gif, render_image, render_pdf, render_png_on,
};
use crate::scene::{Scene, Size};
use crate::telemetry::{self, Coded as _, codes::ErrorCode};
use crate::watch::Watch;

/// How every file of one render is drawn.
pub(super) struct How {
    pub(super) format: Format,
    pub(super) quality: u32,
    pub(super) max_kb: Option<u32>,
    /// A still of this moment, seconds.
    pub(super) time: Option<f32>,
    pub(super) sound: bool,
    pub(super) backend: Backend,
    pub(super) assets: PathBuf,
}

/// An encoded file, and what the reply says after its path.
pub(super) struct Drawn {
    pub(super) bytes: Vec<u8>,
    /// On the path's line: ` (1080×1350, 212 KB) quality 75`.
    pub(super) note: String,
    /// The lines below it: where each layer landed, how text wrapped.
    pub(super) report: String,
}

/// `size` of `scene` (resolved) as `how` asks.
pub(super) fn draw(scene: &Scene, size: &Size, how: &How, watch: &Watch) -> anyhow::Result<Drawn> {
    let (format, quality, max_kb, time) = (how.format, how.quality, how.max_kb, how.time);
    let (sound, backend, assets) = (how.sound, how.backend, how.assets.as_path());
    // A still of a moment: the scene as it is then, at this
    // size (slides travel this size's width).
    // What a still of a moving scene shows, said in its facts.
    let shows = matches!(
        format,
        Format::Png | Format::Jpeg | Format::Webp | Format::Pdf
    )
    .then(|| still_shows(scene, time))
    .flatten();
    let scene = match time {
        Some(t) => Cow::Owned(crate::anim::at_time(scene, t, size)),
        None => Cow::Borrowed(scene),
    };
    let mut note = String::new();
    let mut used_fps = scene.fps;
    let still = matches!(format, Format::Png | Format::Jpeg | Format::Webp);
    let video = crate::video::frame::has_video(&scene);
    if video && format == Format::Pdf {
        return Err(anyhow::anyhow!(
            "pdf can't hold video; render png, jpeg or webp"
        ))
        .code(ErrorCode::UnsupportedFormat);
    }
    // Everything else is drawn on the CPU; `render_png_on` says which it used.
    if format != Format::Png || video || max_kb.is_some() {
        telemetry::drawn_on(false);
    }
    let bytes = match format {
        // A still of a scene with video shows the clips' frames at that moment.
        _ if still && video => {
            let (at, frames) =
                crate::video::frame::still(&scene, size, time.unwrap_or(0.0), assets)?;
            let image = crate::render::render_image_with(&at, size, 1.0, assets, false, frames)?;
            encode(&image, format, quality, max_kb)?.bytes
        }
        Format::Png if max_kb.is_none() => render_png_on(&scene, size, assets, backend)?,
        Format::Pdf => {
            let (bytes, n) = pdf_within(&[(&scene, size)], assets, quality, max_kb)?;
            note = n;
            bytes
        }
        Format::Mp4 | Format::Webm => {
            let container = if format == Format::Mp4 {
                crate::video::encode::Container::Mp4
            } else {
                crate::video::encode::Container::Webm
            };
            let v = crate::video::encode::render_video(
                &scene, size, scene.fps, assets, container, sound, quality, max_kb, watch,
            )
            .code(ErrorCode::FfmpegFailed)?;
            // The reply says how it was encoded, and when
            // even that didn't fit.
            note = match v.rate {
                crate::video::encode::Rate::Quality(q) => {
                    format!(" quality {q}")
                }
                crate::video::encode::Rate::Bitrate(k) => {
                    format!(" bitrate {k}k")
                }
            };
            if v.too_big {
                note.push_str(" !too-big");
            }
            v.bytes
        }
        Format::Apng | Format::Gif => {
            // maxKB: halve the frame rate until it fits.
            let fps = &mut used_fps;
            loop {
                let bytes = if format == Format::Gif {
                    render_gif(&scene, size, *fps, assets, watch)?
                } else {
                    render_apng(&scene, size, *fps, assets, watch)?
                };
                let over = max_kb.is_some_and(|kb| bytes.len() > kb as usize * 1024);
                if !over {
                    break bytes;
                }
                if *fps / 2.0 < 5.0 {
                    note = " !too-big".to_owned();
                    break bytes;
                }
                *fps /= 2.0;
            }
        }
        // ponytail: lossy formats render on the CPU; add a GPU readback if they get hot.
        _ => {
            let image = render_image(&scene, size, 1.0, assets, false)?;
            let e = encode(&image, format, quality, max_kb)?;
            if let Some(q) = e.lowered {
                note = format!(" quality {q}");
            }
            if e.too_big {
                note.push_str(" !too-big");
            }
            e.bytes
        }
    };
    // What the file holds, so the agent needn't open it (a
    // model sees only an animation's first frame).
    let heard = (sound && matches!(format, Format::Mp4 | Format::Webm))
        .then(|| crate::video::audio::mix(&scene, size, assets).facts())
        .flatten();
    let mut facts = facts(
        &scene,
        size,
        format,
        used_fps,
        bytes.len(),
        heard.as_deref(),
    );
    if let Some(shows) = shows {
        // Before the size: `(1080×1920, at rest, shot s1, 212 KB)`.
        let at = facts.rfind(", ").unwrap_or(facts.len());
        facts.insert_str(at, &format!(", {shows}"));
    }
    // What the agent would see: every layer where it
    // landed, what part of each photo shows, the empty
    // space, then how text wrapped.
    let layout: String = crate::describe::describe(&scene, Some(&size.id), true, None)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with(' '))
        .map(|l| format!("{l}\n"))
        .collect();
    Ok(Drawn {
        report: layout + &text_report(&scene, size),
        bytes,
        note: format!(" ({facts}){note}"),
    })
}

/// One PDF of `scene`, a page per size.
pub(super) fn draw_pages(scene: &Scene, sizes: &[Size], how: &How) -> anyhow::Result<Drawn> {
    if crate::video::frame::has_video(scene) {
        telemetry::failed(ErrorCode::UnsupportedFormat);
        anyhow::bail!("pdf can't hold video; render png, jpeg or webp");
    }
    let scenes: Vec<Cow<Scene>> = sizes
        .iter()
        .map(|size| match how.time {
            Some(t) => Cow::Owned(crate::anim::at_time(scene, t, size)),
            None => Cow::Borrowed(scene),
        })
        .collect();
    telemetry::drawn_on(false);
    let pages: Vec<(&Scene, &Size)> = scenes.iter().map(|s| &**s).zip(sizes).collect();
    let (bytes, note) = pdf_within(&pages, &how.assets, how.quality, how.max_kb)?;
    let facts = format!(" ({} pages, {} KB)", pages.len(), bytes.len() / 1024);
    Ok(Drawn {
        bytes,
        note: facts + &note,
        report: String::new(),
    })
}

/// One PDF of `pages`, and the reply's note on it. With `max_kb`, the
/// photos' quality is lowered a step at a time, as for JPEG, until the file
/// fits.
fn pdf_within(
    pages: &[(&Scene, &Size)],
    assets: &Path,
    quality: u32,
    max_kb: Option<u32>,
) -> anyhow::Result<(Vec<u8>, String)> {
    let fits = |b: &[u8]| max_kb.is_none_or(|kb| b.len() <= kb as usize * 1024);
    let mut best = (render_pdf(pages, assets, quality)?, quality);
    for q in [75, 60, 45, 30].into_iter().filter(|q| *q < quality) {
        if fits(&best.0) {
            break;
        }
        let bytes = render_pdf(pages, assets, q)?;
        if bytes.len() < best.0.len() {
            best = (bytes, q);
        }
    }
    let (bytes, q) = best;
    let mut note = if q == quality {
        String::new()
    } else {
        format!(" quality {q}")
    };
    if !fits(&bytes) {
        note.push_str(" !too-big");
    }
    Ok((bytes, note))
}

/// What a still of a moving scene shows: `at rest` (or `at 2.5s`), and
/// for a scene of shots, the shot then (`shot s1`). `None` for a scene
/// that doesn't move.
fn still_shows(scene: &Scene, time: Option<f32>) -> Option<String> {
    crate::anim::shots::length(scene)?;
    let mut out = time.map_or_else(|| "at rest".to_owned(), |t| format!("at {t}s"));
    let shots = crate::anim::shots::timeline(scene);
    let t = time.unwrap_or(0.0);
    if let Some(&(i, ..)) = shots.iter().rev().find(|s| s.1 <= t).or(shots.first()) {
        let _ = write!(out, ", shot {}", scene.layers[i].id);
    }
    Some(out)
}

/// A rendered file's facts for the reply, in parentheses after its path
/// (a path may hold spaces): `1080×1350, 212 KB`, and for a
/// moving format its length, frames and rate, and for GIF and APNG whether
/// it loops (video players decide that themselves).
fn facts(
    scene: &Scene,
    size: &Size,
    format: Format,
    fps: f32,
    bytes: usize,
    sound: Option<&str>,
) -> String {
    let mut out = format!("{}×{}", size.width.round(), size.height.round());
    // A PDF's page is in points, and its photos' print resolution matters.
    if format == Format::Pdf {
        let pt = crate::scene::pdf_points_per_px(&size.id);
        out = format!(
            "{}×{} pt",
            (size.width * pt).round(),
            (size.height * pt).round()
        );
        if let Some(dpi) = crate::describe::image_dpi(scene, size, pt) {
            let _ = write!(out, ", images ≥ {} dpi", dpi.round());
        }
    }
    let moving = matches!(
        format,
        Format::Apng | Format::Gif | Format::Mp4 | Format::Webm
    );
    if let (true, Some(secs)) = (moving, crate::anim::shots::length(scene)) {
        let frames = ((secs * fps).round() as usize).max(1);
        let _ = write!(out, ", {secs}s, {frames} frames at {fps} fps");
        if matches!(format, Format::Apng | Format::Gif) {
            out.push_str(if scene.looping {
                ", loops"
            } else {
                ", plays once"
            });
        }
        if let Some(sound) = sound {
            let _ = write!(out, ", {sound}");
        }
        if let Some(h) = crate::anim::shots::held(scene) {
            let _ = write!(out, ", last shot held {}s", (h * 10.0).round() / 10.0);
        }
    }
    let _ = write!(out, ", {} KB", bytes.div_ceil(1024));
    out
}
