//! The work behind the tools that need more than a line: creating scenes,
//! adding assets, fetching fonts and locked edits.

use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine;
use rmcp::model::ContentBlock;
use serde_json::Value;

use super::{AssetAddArgs, SceneCreateArgs, Server, blocking, edited, err};
use crate::fetch::{MAX_ASSET_BYTES, fetch};

/// The largest local video file `asset_add` takes.
pub(super) const MAX_VIDEO_BYTES: usize = 500 * 1024 * 1024;
use crate::fonts::{Outcome, ensure as ensure_font};
use crate::render::{Format, encode, raster_size, render_image, svg_size};
use crate::scene::{Asset, Color, SCHEMA_VERSION, Scene, SizeSpec};
use crate::telemetry::{self, Coded as _, codes::ErrorCode};

impl Server {
    /// The new scene's id, and the tool's reply.
    pub(super) async fn scene_create_impl(
        &self,
        a: SceneCreateArgs,
    ) -> Result<(String, String), String> {
        telemetry::operations(1);
        let template = a.url.is_some() || a.path.is_some();
        let name = a.name.clone();
        let (scene, kept) = if template {
            self.template(a).await.code(ErrorCode::BadTemplate)?
        } else {
            (blank(a).code(ErrorCode::BadValue)?, Vec::new())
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
            // The facts and hints an edit's reply carries too, so a loaded
            // template (and the CLI) gets them.
            out.push_str(&blocking(move || super::checked(&scene, &assets)).await?);
            for note in kept {
                let _ = write!(out, "\n{note}");
            }
        }
        // Said up front, so the agent doesn't plan a video it can't make;
        // looked up now, since ffmpeg can be installed while the server runs.
        if self.motion && telemetry::tried(crate::video::ffmpeg).is_err() {
            let _ = write!(
                out,
                "\nvideo off: no ffmpeg; install it ({}) or pass --ffmpeg <path>; apng, gif work",
                crate::video::INSTALL
            );
        }
        Ok((id, out))
    }

    pub(super) async fn asset_add_impl(&self, a: AssetAddArgs) -> Result<String, String> {
        telemetry::operations(1);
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
                    .map_err(|e| format!("bad base64: {e}"))
                    .code(ErrorCode::BadAsset)?;
                if bytes.len() > MAX_ASSET_BYTES {
                    return Err(format!("asset larger than {} MB", MAX_ASSET_BYTES >> 20))
                        .code(ErrorCode::AssetTooLarge);
                }
                bytes
            }
            _ => {
                return Err("give exactly one of url, path or base64".into())
                    .code(ErrorCode::BadArguments);
            }
        };
        let (server, inline) = (self.clone(), a.base64.is_some());
        let asset = blocking(move || server.ingest(&bytes, inline))
            .await?
            .code(ErrorCode::BadAsset)?;
        let (width, height, clip) = (asset.width, asset.height, asset.clip);
        let lut = asset.lut;
        let id = a.id.unwrap_or_else(|| format!("a{}", &asset.sha256[..6]));
        let name = id.clone();
        let (_, scene) = self
            .edit(&a.scene_id, move |s| {
                s.assets.insert(name, asset);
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
            return Err(format!("image larger than {} MB", MAX_ASSET_BYTES >> 20))
                .code(ErrorCode::AssetTooLarge);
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
            .ok_or_else(|| format!("no asset {asset}"))
            .code(ErrorCode::UnknownAsset)?;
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
            let font = telemetry::download(ensure_font(family, &dir)).await;
            if let Outcome::Fetched(n) = font.map_err(err).code(ErrorCode::FontUnavailable)? {
                notes.push_str(&format!("fetched font {family} ({n} files)\n"));
            }
        }
        Ok(notes)
    }

    /// The reply to an `edit`: [`edited`], after the `fetched` fonts' notes.
    pub(super) async fn edited(
        &self,
        verb: &'static str,
        fetched: String,
        edit: Result<(Vec<String>, Scene), String>,
    ) -> Result<String, String> {
        let (ids, scene) = edit?;
        let assets = self.store.assets_dir();
        blocking(move || fetched + &edited(verb, &ids, &scene, &assets)).await
    }

    /// [`crate::store::Store::edit`], off the async threads: it may wait for
    /// another process's edit, though never for anything being drawn.
    pub(super) async fn edit<T: Send + 'static>(
        &self,
        scene_id: &str,
        f: impl FnOnce(&mut Scene) -> Result<T, String> + Send + 'static,
    ) -> Result<(T, Scene), String> {
        let (store, id) = (Arc::clone(&self.store), scene_id.to_owned());
        tokio::task::spawn_blocking(telemetry::carry(move || store.edit(&id, f)))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// A new, empty scene from `a`'s fields.
fn blank(a: SceneCreateArgs) -> Result<Scene, String> {
    if a.sizes.is_empty() {
        return Err("give sizes, or a template by url or path".into())
            .code(ErrorCode::BadArguments);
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
