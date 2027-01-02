//! The MCP surface: seven batched, verb-shaped tools with terse descriptions
//! and plain-text results, to keep the agent's token spend low.

mod args;
mod cli;
mod draw;
mod handlers;
mod made;
mod render;
mod schema;
mod template;

use std::sync::Arc;

use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde_json::Value;

use crate::describe::{describe, facts, warnings};
use crate::gpu::Backend;
use crate::ops;
use crate::scene::Scene;
use crate::store::Store;
use crate::telemetry;
use crate::telemetry::codes::{ErrorCode, Hint, Tool};

pub use args::{
    AssetAddArgs, LayerAddArgs, LayerUpdateArgs, RenderArgs, SceneCreateArgs, SceneDescribeArgs,
};
pub use cli::{RenderFile, Report};

const INSTRUCTIONS: &str = "Compose images from a JSON scene and export several sizes. \
Author once at the master size; constraints and per-size scale adapt it to every size. \
Fields are master px (a size's scale multiplies them); reply px are at each size. \
Add all layers in one layer_add; give repeated text looks a style. Every edit replies ok or with problems per size: !defects (cut text with the \
size that fits, clipping, hidden or overlapping text) to fix with layer_update, and warn advisories \
for you to judge. It also states each size's smallest text and any upscaled photo; decide whether that suits \
where the design will be used, and adapt a size with media. A stack's or grid's !overflow means its children don't fit: \
make one shorter at that size (media) or let it grow less. A top-level frame with width and height \"fill\" \
already covers the canvas and clips at every size. \
Defects are always wrong; nothing else is judged for you. render's reply is the design as drawn, per size: every layer's box, \
the region of each photo drawn (its px, from where), the largest empty band, how text wrapped. Judge the look from it, not by opening files. \
An animation's reply states its length, frames and looping; opened, it shows only its first frame. \
Omit fields that match defaults. When done, reply in one short line.";

/// Height of each size in the preview contact sheet.
const PREVIEW_HEIGHT: f32 = 384.0;

/// Moments a moving scene's preview shows per size.
const PREVIEW_MOMENTS: usize = 6;

/// Rows of tokens a preview of stills shows, one row of sizes each.
const PREVIEW_ROWS: usize = 6;

/// The MCP server: the seven tools over a scene store.
#[derive(Clone)]
pub struct Server {
    store: Arc<Store>,
    /// Final renders: GPU (default) or CPU.
    backend: Backend,
    /// Folders `asset_add` may read local paths from.
    reads: Arc<crate::local::AllowedDirs>,
    /// Motion and video are in the tools (not `--no-motion`).
    motion: bool,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl Server {
    /// A server over `store`, rendering final PNGs on `backend`, reading
    /// local asset paths only inside `reads`; without `motion`, time is
    /// left out of the tools.
    pub fn new(
        store: Store,
        backend: Backend,
        reads: crate::local::AllowedDirs,
        motion: bool,
    ) -> Self {
        let mut tool_router = Self::tool_router();
        schema::compact_all(&mut tool_router, motion, reads.dirs());
        Server {
            store: Arc::new(store),
            backend,
            reads: Arc::new(reads),
            motion,
            tool_router,
        }
    }

    #[tool(
        description = "Create a scene from sizes, or from a template by url or path with its tokens set. Returns its id.",
        annotations(
            title = "Create scene",
            read_only_hint = false,
            destructive_hint = false
        )
    )]
    async fn scene_create(&self, Parameters(a): Parameters<SceneCreateArgs>) -> CallToolResult {
        reply(self.scene_create_impl(a).await.map(|(_, text)| text))
    }

    #[tool(
        description = "Add an image (PNG, JPEG, SVG) or .cube color look from url, path or base64. Returns id and size.",
        annotations(title = "Add image", read_only_hint = false, destructive_hint = false)
    )]
    async fn asset_add(&self, Parameters(a): Parameters<AssetAddArgs>) -> CallToolResult {
        reply(self.asset_add_impl(a).await)
    }

    #[tool(
        description = "Add layers, drawn bottom to top. CSS names and values. Any layer: {type, id?, role?, parent? \
(frame id), x, y (px or \"25%\"), width, height (px, \"hug\", \"fill\", \"40%\"), min/maxWidth, min/maxHeight, aspectRatio, \
place top-left…bottom-right + margin, constraints {horizontal: left|right|center|stretch|scale, \
vertical: top|…}, hidden, opacity, rotate, blendMode, style (name or list), media {size id or \
landscape|square|portrait|wide|tall: {fields}}, fill, stroke, shadow (one or a list), blur, backdropBlur, \
borderRadius (px, [tl,tr,br,bl], \"full\"), mask, scale, translate [x,y], skew, flipX, flipY, corners [tl,tr,br,bl] \
(perspective: each [x,y], 0–1 of the box), bend [t,r,b,l] (sides bow out, ±0.5), edges {sides, depth, seed}}. \
frame: children, clipsContent (true), combine union|subtract|intersect (children as one shape). Stack: flexDirection (a list is \
tried in order), gap, padding, alignItems, justifyContent, flexWrap; children: alignSelf, flexGrow (alone, it fills), \
layoutPriority (lower gives way first), position absolute. Grid: gridTemplateColumns/Rows (CSS \
tracks), gridTemplateAreas, gap, padding; children: gridArea, or \
gridRow/gridColumn. spacer: free space in a \
stack. firstFit: children; the first that fits. text: text (markup <b> <i> <u> <s> <sup> <sub> <br>, \
<span style=\"color:…;font-weight:…\">, style names as tags), fontSize (the max when \
fitting), fontWeight, color, fontFamily (any Google Font), textAlign, textAlignVertical, lineHeight (× \
fontSize), letterSpacing, fill (paints the letters, wins over color), textTransform, fontStyle, textDecoration, maxLines, textWrap balance|pretty, trim \
\"cap\", highlight, padding, curve, leader (\".\" fills a tab gap), knockout. Text box: width+height → shrinks to fit \
(minimumScaleFactor 0.5) then ellipsis; width → wraps down; neither → one line. \
image: asset, fit cover|contain|fill|tile, focus [x,y], subject [x,y,w,h] for crops, crop {x,y,width,height} (all 0–1), filter {brightness, contrast, \
saturate, grayscale, sepia, hueRotate, duotone [dark, light], tint, halftone px, whiteBalance [warm, magenta], shadows, highlights (±1), \
curve [[in,out], …], sharpen (0–1), colors {blues: {saturate, …}, …}, lut (asset), key (backdrop color), auto}. icon: name, set \
lucide|solid|regular|brands, color (24 px). rect, ellipse (arc {start, end, inner}), polygon (sides, innerRadius: \
star), path (d, or shape: ribbon, bubble, arrow, chevron, tag, arch, shield, heart, cloud, wave, burst, blob-1…6, \
brush-stroke). line: from x,y by width,height; drawn by stroke. Fill: CSS color or linear-/radial-gradient(), or \
{color|gradient|image|pattern|noise, opacity, blendMode}; a list stacks, [] none. gradient {type linear|radial|conic, \
angle (180: down) or from/to, stops [colors] or [{offset, color}]}. Stroke: \"#000\" or {width (1), \
color, align inside|center|outside, dash, cap, join, markerStart|markerEnd arrow|triangle|circle|diamond, \
roughness}. Shadow: {x, y, blur, spread, color, inset}. Mask: a gradient, shape name, \
{path}, {layer: id} or {image}; mode luminance, invert. Shared: styles {name: {fields}}; tokens \
{name: value} used as {{name}} in any field or text; components {card: {…, text: \"{{name}}\"}} (props win) placed by {type: use, component: \"card\", each: [{name: \
\"Dana\"}, …]}.",
        annotations(title = "Add layers", read_only_hint = false, destructive_hint = false)
    )]
    async fn layer_add(&self, Parameters(a): Parameters<LayerAddArgs>) -> CallToolResult {
        let styles = Value::Object(a.styles.clone());
        let components = Value::Object(a.components.clone());
        let fetched = match self
            .fetch_fonts(&[&a.layers[..], &[styles, components]].concat())
            .await
        {
            Ok(f) => f,
            Err(e) => return reply(Err(e)),
        };
        telemetry::operations(a.layers.len());
        let edit = self
            .edit(&a.scene_id, move |s| {
                ops::add_layers(
                    s,
                    ops::Shared {
                        styles: a.styles,
                        tokens: a.tokens,
                        components: a.components,
                    },
                    a.layers,
                )
            })
            .await;
        reply(self.edited("added", fetched, edit).await)
    }

    #[tool(
        description = "Change or delete layers atomically. Each op: {target: {id}|{role}|{style}|{component, role?}, \
set: {fields}} or {target, delete: true} or {target: {id}, detach: true} (a use becomes plain layers). A role targets \
every layer with it; a style or component target changes it everywhere it's used. null resets a field. \
{target: {scene: true}, set: {background, sizes, duration, fps, loop, audio [{asset, delay, trimStart, trimEnd, volume, fadeIn, fadeOut, \
duck (level under speech), speech (true: a voiceover)}]}} changes the scene.",
        annotations(
            title = "Change or delete layers",
            read_only_hint = false,
            destructive_hint = true
        )
    )]
    async fn layer_update(&self, Parameters(a): Parameters<LayerUpdateArgs>) -> CallToolResult {
        let sets: Vec<Value> = a
            .ops
            .iter()
            .filter_map(|op| op.set.clone().map(Value::Object))
            .collect();
        let fetched = match self.fetch_fonts(&sets).await {
            Ok(f) => f,
            Err(e) => return reply(Err(e)),
        };
        telemetry::operations(a.ops.len());
        // Changed tokens are named too, so a tokens-only edit says what it did.
        let token_names: Vec<String> = a
            .tokens
            .keys()
            .map(|k| crate::reuse::tokens::braced(k))
            .collect();
        let edit = self
            .edit(&a.scene_id, move |s| {
                ops::update_layers(
                    s,
                    ops::Shared {
                        styles: Default::default(),
                        tokens: a.tokens,
                        components: Default::default(),
                    },
                    &a.ops,
                )
            })
            .await
            .map(|(mut ids, s)| {
                ids.extend(token_names);
                (ids, s)
            });
        reply(self.edited("changed", fetched, edit).await)
    }

    #[tool(
        description = "Problems per size, or ok. Defects: !truncated|!overflow (W×H) !clipped !hidden !overlaps !covered !unsafe \
(safeArea). Advisory: warn contrast.",
        annotations(title = "Check scene", read_only_hint = true, destructive_hint = false)
    )]
    async fn scene_describe(&self, Parameters(a): Parameters<SceneDescribeArgs>) -> CallToolResult {
        if let Some(asset) = &a.view {
            let (server, scene, asset) = (self.clone(), a.scene_id, asset.clone());
            let viewed = blocking(move || server.view_impl(&scene, &asset)).await;
            return match viewed.and_then(|r| r) {
                Ok(content) => CallToolResult::success(content),
                Err(e) => refusal(e),
            };
        }
        let scene = self.store.load(&a.scene_id).map_err(err);
        // Text is measured in its real font, even one another process fetched.
        let fonts = match &scene {
            Ok(s) => self.scene_fonts(s).await,
            Err(_) => Ok(String::new()),
        };
        let scene = match fonts.and(scene) {
            Ok(s) => s,
            Err(e) => return reply(Err(e)),
        };
        if let Err(e) = crate::limits::canvas(&scene) {
            return reply(Err(e));
        }
        let assets = self.store.assets_dir();
        let described =
            blocking(move || describe(&scene.resolved(), a.size.as_deref(), a.full, Some(&assets)));
        reply(described.await.and_then(|r| r))
    }

    #[tool(
        description = "Render each size (PNG, or format jpeg|webp|pdf). Returns each size's path and layout as \
drawn; maxKB lowers quality to fit. preview adds a small image of all sizes.",
        annotations(title = "Render", read_only_hint = false, destructive_hint = false)
    )]
    async fn render(
        &self,
        Parameters(a): Parameters<RenderArgs>,
        client: RequestContext<RoleServer>,
    ) -> CallToolResult {
        match self.render_for(a, &client).await {
            Ok((content, _)) => CallToolResult::success(content),
            Err(e) => refusal(e),
        }
    }

    #[tool(
        description = "keyline's version, and whether ffmpeg (for video and sound) is found.",
        annotations(
            title = "Version and ffmpeg",
            read_only_hint = true,
            destructive_hint = false
        )
    )]
    async fn status(&self) -> CallToolResult {
        let ffmpeg = match crate::video::found() {
            Ok(found) => format!("ffmpeg {found}"),
            Err(why) => format!("no working ffmpeg: {why}"),
        };
        reply(Ok(format!(
            "keyline {}, {ffmpeg}",
            env!("CARGO_PKG_VERSION")
        )))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = Tool::named(&request.name);
        let call = self
            .tool_router
            .call(ToolCallContext::new(self, request, context));
        telemetry::call(tool, call, |reply| match reply {
            Ok(CallToolResponse::Complete(r)) => r.is_error != Some(true),
            Ok(_) => true,
            Err(_) => false,
        })
        .await
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            // Not `Implementation::from_build_env`, which names rmcp itself.
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(format!(
                "{INSTRUCTIONS} Fonts: any Google Fonts family (downloaded once, then cached); installed now: {}.",
                crate::text::families().join(", ")
            ))
    }
}

/// `added a,b v3 ok`, or the problems instead of `ok`, then one line of facts
/// (smallest text, upscaled photos), so the agent never needs a
/// `scene_describe` round trip to check an edit.
fn edited(verb: &str, ids: &[String], scene: &Scene, assets: &std::path::Path) -> String {
    let head = format!("{verb} {} v{}", ids.join(","), scene.version);
    head + &checked(scene, assets)
}

/// ` ok`, or the problems each on a line, then [`notes`].
fn checked(raw: &Scene, assets: &std::path::Path) -> String {
    let scene = &*raw.resolved();
    let mut out = match warnings(scene, Some(assets)) {
        Some(w) => format!("\n{}", w.trim_end()),
        None => " ok".to_owned(),
    };
    out.push_str(&notes(raw, scene));
    out
}

/// What follows a check's problems: the facts line, then hints about
/// fields that do nothing, each on its own line after a newline. `raw` is
/// the scene as stored, `scene` resolved.
pub(crate) fn notes(raw: &Scene, scene: &Scene) -> String {
    let mut out = String::new();
    let facts = facts(scene);
    if !facts.is_empty() {
        out.push('\n');
        out.push_str(&facts);
    }
    for (kind, hints) in [
        (Hint::DollarToken, crate::ops::dollar_hints(raw)),
        (Hint::TagField, crate::text::markup::tag_hints(raw)),
        (Hint::TextFill, crate::describe::fill_hints(scene)),
    ] {
        telemetry::hinted(kind, hints.len());
        for hint in hints {
            out.push('\n');
            out.push_str(&hint);
        }
    }
    out
}

/// Runs `f`, work that fills a core, on the blocking pool in its turn to
/// draw: on an async thread it would hold up whatever waits behind it.
pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(telemetry::carry(move || {
        let _turn = crate::turns::drawing();
        let out = f();
        crate::photos::report();
        out
    }))
    .await
    .map_err(|e| e.to_string())
}

fn reply(r: Result<String, String>) -> CallToolResult {
    match r {
        Ok(s) => CallToolResult::success(vec![ContentBlock::text(s)]),
        Err(e) => refusal(e),
    }
}

/// The reply of a call that failed: `e`, one line.
fn refusal(e: String) -> CallToolResult {
    telemetry::failed(ErrorCode::Other);
    CallToolResult::error(vec![ContentBlock::text(e)])
}

#[expect(clippy::needless_pass_by_value, reason = "shaped for `.map_err(err)`")]
fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}
