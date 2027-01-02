//! The `render` tool: every row of tokens at every size, drawn side by side
//! and written in order, then the preview sheet.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use rmcp::RoleServer;
use rmcp::model::{ContentBlock, ProgressNotificationParam};
use rmcp::service::RequestContext;
use serde_json::Value;

use super::draw::{How, draw, draw_pages};
use super::made::{Made, key};
use super::{PREVIEW_HEIGHT, PREVIEW_MOMENTS, PREVIEW_ROWS, RenderArgs, Server, err};
use crate::limits::limits;
use crate::render::{Cell, Format, contact_sheet};
use crate::scene::{Scene, Size};
use crate::telemetry::{self, Coded as _, codes::ErrorCode};
use crate::watch::{StopOnDrop, Watch};

/// How often a client that asked for progress hears of it.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

impl Server {
    /// [`Server::render_impl`] for a `client`: stopped when it cancels the
    /// call, and telling it how far it is when it asked to know.
    pub(super) async fn render_for(
        &self,
        a: RenderArgs,
        client: &RequestContext<RoleServer>,
    ) -> Result<(Vec<ContentBlock>, Vec<PathBuf>), String> {
        let watch = Watch::default();
        let progress = report_progress(client, watch.file(), self.files_in(&a));
        let reply = tokio::select! {
            drawn = self.render_impl(a, watch) => drawn,
            () = progress => Err("the progress reports ended".into()),
            // rmcp sends a cancelled call no reply; this only ends it.
            () = client.ct.cancelled() => {
                Err("cancelled".into()).code(ErrorCode::Cancelled)
            }
        };
        crate::photos::report();
        reply
    }

    /// How many files `a` asks for, when that can be told.
    fn files_in(&self, a: &RenderArgs) -> Option<usize> {
        let sizes = match &a.sizes {
            _ if a.pages => 1,
            Some(ids) => ids.len(),
            None => self.store.load(&a.scene_id).ok()?.sizes.len(),
        };
        Some(sizes * a.rows.len().max(1))
    }

    /// The tool's reply, and the files it wrote.
    pub(super) async fn render_impl(
        &self,
        a: RenderArgs,
        watch: Watch,
    ) -> Result<(Vec<ContentBlock>, Vec<PathBuf>), String> {
        // However this ends, drawing ends with it.
        let stop = StopOnDrop(watch);
        let drawn = self.render_all(a, &stop.0);
        let Some(longest) = limits().time() else {
            return drawn.await;
        };
        tokio::time::timeout(longest, drawn).await.unwrap_or_else(|_| {
            Err(format!(
                "stopped after {} s, the limit for one render; render fewer sizes or rows at once, or start keyline with a higher --timeout",
                longest.as_secs()
            ))
            .code(ErrorCode::TimedOut)
        })
    }

    /// [`Server::render_impl`], until `watch` stops it.
    async fn render_all(
        &self,
        a: RenderArgs,
        watch: &Watch,
    ) -> Result<(Vec<ContentBlock>, Vec<PathBuf>), String> {
        limits().rows(a.rows.len())?;
        let raw = self.store.load(&a.scene_id).map_err(err)?;
        let fetched = self.scene_fonts(&raw).await?;
        let variants = variants(&raw, &a.rows)?;
        if a.time.is_some()
            && matches!(
                a.format,
                Format::Apng | Format::Gif | Format::Mp4 | Format::Webm
            )
        {
            return Err("time renders a still; leave it out for moving formats".into())
                .code(ErrorCode::UnsupportedFormat);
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
                        .code(ErrorCode::UnknownSize)
                })
                .collect::<Result<_, _>>()?,
        };

        let how = Arc::new(How {
            format: a.format,
            quality: a.quality.unwrap_or(90),
            max_kb: a.max_kb,
            time: a.time,
            sound: !a.muted,
            backend: self.backend,
            assets: self.store.assets_dir(),
        });
        // A still at a moment gets its own file: `main-v3.at2.5s.png`; a
        // row too: `main-v3.r2.png`.
        let at = a.time.map_or_else(String::new, |t| format!("at{t}s."));
        let drawn: Vec<(String, Arc<Scene>)> = variants
            .into_iter()
            .map(|(tag, scene)| (tag, Arc::new(scene)))
            .collect();
        // Every file, in the reply's order: the row, and its size, or `None`
        // for one PDF of them all.
        let mut next = drawn.iter().flat_map(|row| {
            let sizes = if a.pages {
                vec![None]
            } else {
                sizes.iter().cloned().map(Some).collect()
            };
            sizes.into_iter().map(move |size| (row, size))
        });
        limits().canvas(&sizes)?;
        telemetry::asked(a.format, &sizes, a.rows.len());
        let mut text = String::new();
        let mut files = Vec::new();
        let moving = matches!(
            a.format,
            Format::Apng | Format::Gif | Format::Mp4 | Format::Webm
        );
        let jobs_at_once = crate::turns::jobs();
        // Files being drawn, or waiting for an earlier one to be written:
        // only as many as draw at once, so finished ones don't pile up in
        // memory. A moving file draws many frames at once on its own: a
        // row's sizes at once are plenty.
        let at_once = if moving {
            sizes.len().clamp(1, jobs_at_once)
        } else {
            jobs_at_once
        };
        let mut jobs = VecDeque::with_capacity(at_once);
        loop {
            while jobs.len() < at_once
                && let Some(((tag, scene), size)) = next.next()
            {
                let (name, label) = match &size {
                    Some(s) if tag.is_empty() => (s.id.clone(), s.id.clone()),
                    Some(s) => (
                        s.id.clone(),
                        format!("{} {}", tag.trim_end_matches('.'), s.id),
                    ),
                    None => ("pages".to_owned(), format!("{tag}pages")),
                };
                let ext = match size {
                    Some(_) => format!("{tag}{at}{}", a.format.ext()),
                    None => format!("{tag}pdf"),
                };
                let file = watch.file();
                let (scene, how, sizes) = (Arc::clone(scene), Arc::clone(&how), sizes.clone());
                let job = tokio::task::spawn_blocking(telemetry::carry(move || {
                    let shown = size.as_ref().map_or(&*sizes, std::slice::from_ref);
                    let key = key(&scene, shown, size.is_none(), &how);
                    // Before waiting for a turn to draw.
                    if let Some(made) = Made::find(&key) {
                        file.reach(1.0);
                        return Ok(made);
                    }
                    let _turn = if moving {
                        crate::turns::moving()
                    } else {
                        crate::turns::drawing()
                    };
                    file.check()?;
                    let drawn = match &size {
                        Some(size) => draw(&scene, size, &how, &file),
                        None => draw_pages(&scene, &sizes, &how),
                    };
                    file.reach(1.0);
                    drawn.map(|drawn| Made::new(key, drawn))
                }));
                jobs.push_back((name, label, ext, job));
            }
            let Some((name, label, ext, job)) = jobs.pop_front() else {
                break;
            };
            // The first failure, in the reply's order, is the render's: files
            // before it are written, none after it.
            let made = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|f| f.map_err(err))
                .code(ErrorCode::RenderFailed)?;
            let path = self
                .store
                .render_path(&a.scene_id, raw.version, &name, &ext)
                .map_err(err)?;
            let _ = write!(
                text,
                "{label} {}{}\n{}",
                path.display(),
                made.drawn.note,
                made.drawn.report
            );
            made.write(&path).map_err(err).code(ErrorCode::DiskFailed)?;
            files.push(path);
        }
        let drawn: Vec<Arc<Scene>> = drawn.into_iter().map(|(_, scene)| scene).collect();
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
            let sheet = tokio::task::spawn_blocking(telemetry::carry(move || {
                let _turn = crate::turns::drawing();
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
            }))
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)
            .code(ErrorCode::RenderFailed)?;
            content.push(ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(sheet),
                "image/png",
            ));
        }
        Ok((content, files))
    }
}

/// Tells `client` how many of its `files` are done every [`PROGRESS_EVERY`],
/// when it asked to know and there's news: a quick render sends nothing.
/// Never returns.
async fn report_progress(client: &RequestContext<RoleServer>, watch: Watch, files: Option<usize>) {
    let Some(token) = client.meta.get_progress_token() else {
        return std::future::pending().await;
    };
    let mut told = 0.0;
    loop {
        tokio::time::sleep(PROGRESS_EVERY).await;
        let done = watch.files_done();
        if done <= told {
            continue;
        }
        told = done;
        let mut news = ProgressNotificationParam::new(token.clone(), done);
        news.total = files.map(|n| n as f64);
        // A client that's gone cancels the call; nothing to do here.
        let _ = client.peer.notify_progress(news).await;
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
                ))
                .code(ErrorCode::UnknownToken);
            }
            let mut s = scene.clone();
            let tokens = crate::ops::Shared {
                tokens: row.clone(),
                ..Default::default()
            };
            crate::ops::update_layers(&mut s, tokens, &[])
                .map_err(|e| format!("row {n}: {e}"))
                .code(ErrorCode::BadValue)?;
            Ok((format!("r{n}."), s.resolved().into_owned()))
        })
        .collect()
}
