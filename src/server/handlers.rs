//! The work behind the tools that need more than a line: creating scenes,
//! adding assets, rendering, fetching fonts and locked edits.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use base64::Engine;
use rmcp::model::ContentBlock;
use serde_json::Value;

use super::{
    AssetAddArgs, PREVIEW_HEIGHT, PREVIEW_MOMENTS, PREVIEW_ROWS, RenderArgs, SceneCreateArgs,
    Server, err,
};
use crate::describe::text_report;
use crate::fetch::{MAX_ASSET_BYTES, fetch};

/// The largest local video file `asset_add` takes.
pub(super) const MAX_VIDEO_BYTES: usize = 500 * 1024 * 1024;
use crate::fonts::{Outcome, ensure as ensure_font};
use crate::render::{
    Cell, Format, contact_sheet, encode, raster_size, render_apng, render_gif, render_image,
    render_pdf, render_png_on, svg_size,
};
use crate::scene::{Asset, Color, SCHEMA_VERSION, Scene, Size, SizeSpec};

/// Turns for sizes to draw, one per core, across every render: sizes past
/// that wait, since they'd only share the cores and hold their frames.
static SIZE_TURNS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| {
    tokio::sync::Semaphore::new(
        std::thread::available_parallelism().map_or(4, std::num::NonZero::get),
    )
});

impl Server {
    /// The new scene's id, and the tool's reply.
    pub(super) async fn scene_create_impl(
        &self,
        a: SceneCreateArgs,
    ) -> Result<(String, String), String> {
        let template = a.url.is_some() || a.path.is_some();
        let name = a.name.clone();
        let (scene, kept) = if template {
            self.template(a).await?
        } else {
            (blank(a)?, Vec::new())
        };
        let fonts = self.scene_fonts(&scene).await?;
        let (id, dir) = self.store.create(name.as_deref(), &scene).map_err(err)?;
        let mut out = format!("{fonts}{id} v0");
        // Where the user puts its files and finds its renders.
        if let Some(dir) = dir {
            let _ = write!(out, " in {}", crate::local::tilde(&dir));
        }
        if template {
            // What the agent can fill in, and whether it fits as it comes.
            if !scene.tokens.is_empty() {
                let names: Vec<_> = scene.tokens.keys().map(String::as_str).collect();
                let _ = write!(out, " tokens: {}", names.join(", "));
            }
            let assets = self.store.assets_dir();
            let resolved = scene.resolved();
            match crate::describe::warnings(&resolved, Some(&assets)) {
                Some(w) => {
                    let _ = write!(out, "\n{}", w.trim_end());
                }
                None => out.push_str(" ok"),
            }
            // The facts and hints an edit's reply carries, so a loaded
            // template (and the CLI) gets them too.
            out.push_str(&super::notes(&scene, &resolved));
            for note in kept {
                let _ = write!(out, "\n{note}");
            }
        }
        // Said up front, so the agent doesn't plan a video it can't make;
        // looked up now, since ffmpeg can be installed while the server runs.
        if self.motion && crate::video::ffmpeg().is_err() {
            let _ = write!(
                out,
                "\nvideo off: no ffmpeg; install it ({}) or pass --ffmpeg <path>; apng, gif work",
                crate::video::INSTALL
            );
        }
        Ok((id, out))
    }

    pub(super) async fn asset_add_impl(&self, a: AssetAddArgs) -> Result<String, String> {
        let mut note = String::new();
        let bytes = match (&a.url, &a.path, &a.base64) {
            (Some(url), None, None) => {
                let file = fetch(url, &self.store).await.map_err(err)?;
                note = file.note.map_or_else(String::new, |n| format!("\n{n}"));
                file.bytes
            }
            // Local files may be video, so their limit is video's.
            (None, Some(path), None) => self.reads.read(path, MAX_VIDEO_BYTES)?,
            (None, None, Some(b64)) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .map_err(|e| format!("bad base64: {e}"))?;
                if bytes.len() > MAX_ASSET_BYTES {
                    return Err(format!("asset larger than {} MB", MAX_ASSET_BYTES >> 20));
                }
                bytes
            }
            _ => return Err("give exactly one of url, path or base64".into()),
        };
        let asset = self.ingest(&bytes, a.base64.is_some())?;
        let (width, height, clip) = (asset.width, asset.height, asset.clip);
        let lut = asset.lut;
        let id = a.id.unwrap_or_else(|| format!("a{}", &asset.sha256[..6]));
        let (_, scene) = self
            .edit(&a.scene_id, |s| {
                s.assets.insert(id.clone(), asset);
                s.version += 1;
                Ok(())
            })
            .await?;
        if lut {
            return Ok(format!("{id} lut v{}{note}", scene.version));
        }
        if let (Some(c), 0.0) = (clip, width) {
            // A sound file: no picture to measure.
            let secs = (c.duration * 10.0).round() / 10.0;
            return Ok(format!("{id} sound {secs}s v{}{note}", scene.version));
        }
        let length = clip.map_or_else(String::new, |c| {
            format!(
                " {}s {}fps{}",
                (c.duration * 10.0).round() / 10.0,
                c.fps.round(),
                if c.audio { " sound" } else { "" }
            )
        });
        Ok(format!(
            "{id} {width}×{height}{length} v{}{note}",
            scene.version
        ))
    }

    /// Stores an image or video's `bytes` and measures it. `inline` bytes
    /// came through the model, so they may only be a still.
    pub(super) fn ingest(&self, bytes: &[u8], inline: bool) -> Result<Asset, String> {
        let still = raster_size(bytes)
            .map(|(w, h)| (w, h, false))
            .or_else(|| svg_size(bytes).ok().map(|(w, h)| (w, h, true)));
        if still.is_some() && bytes.len() > MAX_ASSET_BYTES {
            return Err(format!("image larger than {} MB", MAX_ASSET_BYTES >> 20));
        }
        if still.is_none() && crate::render::is_cube(bytes) {
            crate::render::parse_lut(bytes).map_err(err)?;
            return Ok(Asset {
                sha256: self.store.put_asset(bytes).map_err(err)?,
                width: 0.0,
                height: 0.0,
                svg: false,
                lut: true,
                clip: None,
            });
        }
        if still.is_none() && inline {
            return Err("not a PNG, JPEG or SVG; a video comes by path or url, not base64".into());
        }
        let sha256 = self.store.put_asset(bytes).map_err(err)?;
        let (width, height, svg, clip) = match still {
            Some((w, h, svg)) => (w, h, svg, None),
            None => {
                let file = self.store.assets_dir().join(&sha256);
                let (w, h, clip) = crate::video::probe::probe(&file)?
                    .ok_or("not a PNG, JPEG, SVG, video, sound (MP3, M4A, WAV) or .cube look")?;
                (w, h, false, Some(clip))
            }
        };
        Ok(Asset {
            sha256,
            width,
            height,
            svg,
            lut: false,
            clip,
        })
    }

    /// Photo `asset` as the agent can look at it: 512 px wide, with
    /// rulers and faint lines every step of its own px, so what it sees can
    /// be told back as a `subject` box.
    // ponytail: built as a small scene and rendered, rulers and all.
    pub(super) fn view_impl(
        &self,
        scene_id: &str,
        asset: &str,
    ) -> Result<Vec<ContentBlock>, String> {
        let scene = self.store.load(scene_id).map_err(err)?;
        let a = scene
            .assets
            .get(asset)
            .ok_or_else(|| format!("no asset {asset}"))?;
        let (iw, ih) = (a.width, a.height);
        let k = 512.0 / iw;
        let (left, top) = (44.0_f32, 22.0_f32);
        let (w, h) = ((left + 512.0 + 24.0).round(), (top + ih * k + 10.0).round());
        // Tenths of the photo's width and height, as `subject` reads them.
        let label = |t: f32| {
            if t == 0.0 || t >= 1.0 {
                format!("{}", t.round())
            } else {
                format!("{t:.1}")
            }
        };
        let mut layers = vec![
            serde_json::json!({"type": "rect", "width": "fill", "height": "fill", "fill": "#FFFFFF"}),
            serde_json::json!({"type": "image", "asset": asset, "x": left, "y": top, "width": 512, "height": ih * k, "fit": "fill"}),
        ];
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            let x = left + t * 512.0;
            layers.push(serde_json::json!({"type": "rect", "x": x, "y": top, "width": 1, "height": ih * k, "fill": "#FFFFFF66"}));
            layers.push(serde_json::json!({"type": "text", "text": label(t), "x": x - 20.0, "y": 3, "width": 40, "fontSize": 11, "textAlign": "center", "color": "#111111"}));
        }
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            let y = top + t * ih * k;
            layers.push(serde_json::json!({"type": "rect", "x": left, "y": y, "width": 512, "height": 1, "fill": "#FFFFFF66"}));
            layers.push(serde_json::json!({"type": "text", "text": label(t), "x": 0, "y": y - 7.0, "width": left - 4.0, "fontSize": 11, "textAlign": "right", "color": "#111111"}));
        }
        let view: Scene = serde_json::from_value(serde_json::json!({
            "width": w, "height": h,
            "sizes": [{"id": "view", "width": w, "height": h}],
            "assets": {asset: a},
            "layers": layers,
        }))
        .map_err(|e| e.to_string())?;
        let size = view.sizes.first().ok_or("no size")?.clone();
        let image =
            render_image(&view, &size, 1.0, &self.store.assets_dir(), false).map_err(err)?;
        let png = encode(&image, Format::Png, 90, None).map_err(err)?.bytes;
        Ok(vec![
            ContentBlock::text(format!(
                "{asset} {iw}×{ih}; rulers in tenths of its width and height, as subject reads them"
            )),
            ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(png),
                "image/png",
            ),
        ])
    }

    /// The tool's reply, and the files it wrote.
    pub(super) async fn render_impl(
        &self,
        a: RenderArgs,
    ) -> Result<(Vec<ContentBlock>, Vec<PathBuf>), String> {
        let raw = self.store.load(&a.scene_id).map_err(err)?;
        let fetched = self.scene_fonts(&raw).await?;
        let variants = variants(&raw, &a.rows)?;
        if a.time.is_some()
            && matches!(
                a.format,
                Format::Apng | Format::Gif | Format::Mp4 | Format::Webm
            )
        {
            return Err("time renders a still; leave it out for moving formats".into());
        }
        let sizes: Vec<Size> = match &a.sizes {
            None => raw.sizes.clone(),
            Some(ids) => ids
                .iter()
                .map(|id| {
                    raw.sizes
                        .iter()
                        .find(|s| s.id == *id)
                        .cloned()
                        .ok_or_else(|| format!("no size {id}"))
                })
                .collect::<Result<_, _>>()?,
        };

        let mut text = String::new();
        let mut drawn = Vec::new();
        let mut files = Vec::new();
        for (tag, scene) in variants {
            let scene = Arc::new(scene);
            drawn.push(Arc::clone(&scene));
            if a.pages {
                let assets = self.store.assets_dir();
                let (sizes, time) = (sizes.clone(), a.time);
                let (quality, max_kb) = (a.quality.unwrap_or(90), a.max_kb);
                let (bytes, note) = tokio::task::spawn_blocking(move || {
                    if crate::video::frame::has_video(&scene) {
                        anyhow::bail!("pdf can't hold video; render png, jpeg or webp");
                    }
                    let scenes: Vec<Arc<Scene>> = sizes
                        .iter()
                        .map(|size| match time {
                            Some(t) => Arc::new(crate::anim::at_time(&scene, t, size)),
                            None => Arc::clone(&scene),
                        })
                        .collect();
                    let pages: Vec<(&Scene, &Size)> =
                        scenes.iter().map(|s| &**s).zip(&sizes).collect();
                    let (bytes, note) = pdf_within(&pages, &assets, quality, max_kb)?;
                    let facts = format!(" ({} pages, {} KB)", pages.len(), bytes.len() / 1024);
                    Ok((bytes, facts + &note))
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(err)?;
                let path = self
                    .store
                    .render_path(&a.scene_id, raw.version, "pages", &format!("{tag}pdf"))
                    .map_err(err)?;
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                let _ = writeln!(text, "{tag}pages {}{note}", path.display());
                files.push(path);
                continue;
            }
            // Each size renders on the blocking pool, as many at once as
            // there are cores.
            let jobs: Vec<_> = sizes
                .iter()
                .cloned()
                .map(|size| {
                    let scene = Arc::clone(&scene);
                    let assets = self.store.assets_dir();
                    let backend = self.backend;
                    let (format, quality, max_kb) = (a.format, a.quality.unwrap_or(90), a.max_kb);
                    let time = a.time;
                    let sound = !a.muted;
                    tokio::task::spawn_blocking(move || {
                        // The semaphore is never closed; without a turn, draw anyway.
                        let _turn = tokio::runtime::Handle::current()
                            .block_on(SIZE_TURNS.acquire())
                            .ok();
                        // A still of a moment: the scene as it is then, at this
                        // size (slides travel this size's width).
                        // What a still of a moving scene shows, said in its facts.
                        let shows = matches!(
                            format,
                            Format::Png | Format::Jpeg | Format::Webp | Format::Pdf
                        )
                        .then(|| still_shows(&scene, time))
                        .flatten();
                        let scene = match time {
                            Some(t) => Arc::new(crate::anim::at_time(&scene, t, &size)),
                            None => scene,
                        };
                        let mut note = String::new();
                        let mut used_fps = scene.fps;
                        let still = matches!(format, Format::Png | Format::Jpeg | Format::Webp);
                        let video = crate::video::frame::has_video(&scene);
                        if video && format == Format::Pdf {
                            return Err(anyhow::anyhow!(
                                "pdf can't hold video; render png, jpeg or webp"
                            ));
                        }
                        let bytes = match format {
                            // A still of a scene with video shows the clips' frames at that moment.
                            _ if still && video => {
                                let (at, frames) = crate::video::frame::still(
                                    &scene,
                                    &size,
                                    time.unwrap_or(0.0),
                                    &assets,
                                )?;
                                let image = crate::render::render_image_with(
                                    &at, &size, 1.0, &assets, false, frames,
                                )?;
                                encode(&image, format, quality, max_kb)?.bytes
                            }
                            Format::Png if max_kb.is_none() => {
                                render_png_on(&scene, &size, &assets, backend)?
                            }
                            Format::Pdf => {
                                let (bytes, n) =
                                    pdf_within(&[(&scene, &size)], &assets, quality, max_kb)?;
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
                                    &scene, &size, scene.fps, &assets, container, sound, quality,
                                    max_kb,
                                )?;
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
                                        render_gif(&scene, &size, *fps, &assets)?
                                    } else {
                                        render_apng(&scene, &size, *fps, &assets)?
                                    };
                                    let over =
                                        max_kb.is_some_and(|kb| bytes.len() > kb as usize * 1024);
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
                                let image = render_image(&scene, &size, 1.0, &assets, false)?;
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
                            .then(|| crate::video::audio::mix(&scene, &size, &assets).facts())
                            .flatten();
                        let mut facts = facts(
                            &scene,
                            &size,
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
                        let layout: String =
                            crate::describe::describe(&scene, Some(&size.id), true, None)
                                .unwrap_or_default()
                                .lines()
                                .filter(|l| l.starts_with(' '))
                                .map(|l| format!("{l}\n"))
                                .collect();
                        anyhow::Ok((
                            layout + &text_report(&scene, &size),
                            size.id,
                            bytes,
                            format!(" ({facts}){note}"),
                        ))
                    })
                })
                .collect();

            for job in jobs {
                let (report, size_id, bytes, note) =
                    job.await.map_err(|e| e.to_string())?.map_err(err)?;
                let path = self
                    .store
                    .render_path(
                        &a.scene_id,
                        raw.version,
                        &size_id,
                        // A still at a moment gets its own file: `main-v3.at2.5s.png`;
                        // a row too: `main-v3.r2.png`.
                        &format!(
                            "{tag}{}{}",
                            a.time.map_or_else(String::new, |t| format!("at{t}s.")),
                            a.format.ext()
                        ),
                    )
                    .map_err(err)?;
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                let row = tag.trim_end_matches('.');
                let row = if row.is_empty() {
                    String::new()
                } else {
                    format!("{row} ")
                };
                text.push_str(&format!(
                    "{row}{size_id} {}{note}\n{report}",
                    path.display()
                ));
                files.push(path);
            }
        }
        // The fonts actually drawn, so a fallback weight or family shows.
        if let Some(scene) = drawn.first() {
            let fonts = crate::describe::fonts_line(&scene.resolved());
            if !fonts.is_empty() {
                let _ = writeln!(text, "{fonts}");
            }
        }
        // The preview shows what was rendered: stills side by side, a row
        // per row of tokens; a moving format, moments through it, a row per
        // size (of the first row of tokens).
        let moving = matches!(
            a.format,
            Format::Apng | Format::Gif | Format::Mp4 | Format::Webm
        );
        let times = match drawn.first() {
            Some(scene) if a.preview && moving => {
                crate::anim::moments::moments(scene, PREVIEW_MOMENTS)
            }
            _ => Vec::new(),
        };
        if !times.is_empty() {
            let at: Vec<String> = times
                .iter()
                .map(|t| format!("{}", (t * 10.0).round() / 10.0))
                .collect();
            let rows = if drawn.len() > 1 { " (row 1)" } else { "" };
            let _ = write!(text, "\npreview at {}s{rows}", at.join(" "));
            // Which cell is which shot.
            let shots: Vec<String> = drawn
                .first()
                .map(|s| crate::anim::shots::timeline(s))
                .unwrap_or_default()
                .iter()
                .map(|(_, start, dur, _)| {
                    let s = |v: f32| (v * 10.0).round() / 10.0;
                    format!("{}–{}", s(*start), s(start + dur))
                })
                .collect();
            if !shots.is_empty() {
                let _ = write!(text, " · shots {}", shots.join(" "));
            }
        }
        let mut content = vec![ContentBlock::text(format!("{fetched}{}", text.trim_end()))];
        if a.preview && !drawn.is_empty() {
            let assets = self.store.assets_dir();
            let time = a.time;
            let sheet = tokio::task::spawn_blocking(move || {
                let rows: Vec<Vec<Cell>> = if times.is_empty() {
                    drawn
                        .iter()
                        .take(PREVIEW_ROWS)
                        .map(|scene| {
                            sizes
                                .iter()
                                .map(|size| Cell {
                                    scene,
                                    size,
                                    at: time,
                                })
                                .collect()
                        })
                        .collect()
                } else {
                    sizes
                        .iter()
                        .map(|size| {
                            times
                                .iter()
                                .map(|&t| Cell {
                                    scene: &drawn[0],
                                    size,
                                    at: Some(t),
                                })
                                .collect()
                        })
                        .collect()
                };
                contact_sheet(&rows, PREVIEW_HEIGHT, &assets)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?;
            content.push(ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(sheet),
                "image/png",
            ));
        }
        Ok((content, files))
    }

    /// Makes every family `scene` uses available before it's measured or
    /// drawn: a render must never quietly fall back to Inter.
    pub(super) async fn scene_fonts(&self, scene: &Scene) -> Result<String, String> {
        let v = serde_json::to_value(scene).map_err(|e| e.to_string())?;
        self.fetch_fonts(&[v]).await
    }

    /// Makes every `fontFamily` in `values` available, downloading missing
    /// ones (CSS-style web fonts). Returns a note per download, for the reply.
    pub(super) async fn fetch_fonts(&self, values: &[Value]) -> Result<String, String> {
        fn collect<'v>(v: &'v Value, out: &mut Vec<&'v str>) {
            match v {
                Value::Object(o) => {
                    if let Some(Value::String(f)) = o.get("fontFamily") {
                        out.push(f);
                    }
                    o.values().for_each(|c| collect(c, out));
                }
                Value::Array(a) => a.iter().for_each(|c| collect(c, out)),
                _ => {}
            }
        }
        let mut wanted = Vec::new();
        values.iter().for_each(|v| collect(v, &mut wanted));
        wanted.sort_unstable();
        wanted.dedup();
        let dir = self.store.root().join("fonts");
        let mut notes = String::new();
        for family in wanted {
            if let Outcome::Fetched(n) = ensure_font(family, &dir).await.map_err(err)? {
                notes.push_str(&format!("fetched font {family} ({n} files)\n"));
            }
        }
        Ok(notes)
    }

    /// Load, mutate and save a scene under the lock. Returns the saved scene.
    pub(super) async fn edit<T>(
        &self,
        scene_id: &str,
        f: impl FnOnce(&mut Scene) -> Result<T, String>,
    ) -> Result<(T, Scene), String> {
        let _guard = self.lock.lock().await;
        let mut scene = self.store.load(scene_id).map_err(err)?;
        let out = f(&mut scene)?;
        self.store.save(scene_id, &scene).map_err(err)?;
        Ok((out, scene))
    }
}

/// The scene to render once per row of token values, each tagged for its
/// file names (`r2.`), or the scene alone when there are no rows. Each
/// row's tokens apply as `layer_update` would, to a copy.
pub(super) fn variants(
    scene: &Scene,
    rows: &[serde_json::Map<String, Value>],
) -> Result<Vec<(String, Scene)>, String> {
    if rows.is_empty() {
        return Ok(vec![(String::new(), scene.resolved().into_owned())]);
    }
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let n = i + 1;
            if let Some(k) = row.keys().find(|k| !scene.tokens.contains_key(*k)) {
                let names: Vec<_> = scene.tokens.keys().map(String::as_str).collect();
                return Err(format!(
                    "row {n}: no token {k}; tokens: {}",
                    names.join(", ")
                ));
            }
            let mut s = scene.clone();
            let tokens = crate::ops::Shared {
                tokens: row.clone(),
                ..Default::default()
            };
            crate::ops::update_layers(&mut s, tokens, &[]).map_err(|e| format!("row {n}: {e}"))?;
            Ok((format!("r{n}."), s.resolved().into_owned()))
        })
        .collect()
}

/// A new, empty scene from `a`'s fields.
fn blank(a: SceneCreateArgs) -> Result<Scene, String> {
    if a.sizes.is_empty() {
        return Err("give sizes, or a template by url or path".into());
    }
    let background = match a.background {
        Some(b) => Color::parse(&b).ok_or_else(|| format!("bad color {b}"))?,
        None => Color(0xFFFF_FFFF),
    };
    let sizes = a
        .sizes
        .into_iter()
        .map(SizeSpec::resolve)
        .collect::<Result<Vec<_>, _>>()?;
    let first = sizes.first().map_or((0.0, 0.0), |s| (s.width, s.height));
    let scene = Scene {
        schema_version: SCHEMA_VERSION,
        width: a.width.unwrap_or(first.0),
        height: a.height.unwrap_or(first.1),
        background,
        sizes,
        assets: Default::default(),
        styles: Default::default(),
        tokens: Default::default(),
        components: Default::default(),
        duration: a.duration,
        fps: a.fps.unwrap_or(30.0),
        looping: a.looping,
        audio: Vec::new(),
        layers: Vec::new(),
        version: 0,
    };
    scene.validate()?;
    Ok(scene)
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
