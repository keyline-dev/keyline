//! Arguments of the MCP tools, with the field docs the agent sees.

use serde::Deserialize;
use serde_json::Value;

use crate::ops::Op;
use crate::scene::SizeSpec;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `scene_create`.
pub struct SceneCreateArgs {
    /// Id and folder (summer-sale)
    pub(super) name: Option<String>,
    /// Master size, px; the first size's when omitted.
    pub(super) width: Option<f32>,
    pub(super) height: Option<f32>,
    /// Target sizes: {id, width, height, scale, safeArea}, a preset (instagram-portrait|-square|-story,
    /// facebook-feed, linkedin-post, x-post, youtube-thumbnail, iab-medium-rectangle|-leaderboard|-skyscraper|-half-page,
    /// a4-portrait) or "WxH". `scale` (default 1) shrinks everything, fonts included, before constraints apply.
    #[serde(default)]
    pub(super) sizes: Vec<SizeSpec>,
    /// Or start from a template: a scene JSON file by url
    pub(super) url: Option<String>,
    /// or local path
    pub(super) path: Option<String>,
    /// The template's variables to set: {name: value}
    #[serde(default)]
    pub(super) tokens: serde_json::Map<String, Value>,
    /// Any CSS color (#FFFFFF).
    pub(super) background: Option<String>,
    /// Seconds: makes it move
    pub(super) duration: Option<f32>,
    /// (30)
    pub(super) fps: Option<f32>,
    #[serde(default, rename = "loop")]
    pub(super) looping: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `asset_add`.
pub struct AssetAddArgs {
    pub(super) scene_id: String,
    /// Public http(s) URL.
    pub(super) url: Option<String>,
    /// Or a local file, in a folder the server allows (--folder).
    pub(super) path: Option<String>,
    /// Or the file bytes, base64: small images only (a logo); a photo goes by url or path.
    pub(super) base64: Option<String>,
    /// Id for layers; generated if omitted.
    pub(super) id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `layer_add`.
pub struct LayerAddArgs {
    pub(super) scene_id: String,
    /// Named styles to add or replace: layer fields a layer's `style` pulls in.
    #[serde(default)]
    pub(super) styles: serde_json::Map<String, Value>,
    /// Named values to add or replace, used as {{name}} in any field or text.
    #[serde(default)]
    pub(super) tokens: serde_json::Map<String, Value>,
    /// Named layer trees to add or replace, placed by `use` layers.
    #[serde(default)]
    pub(super) components: serde_json::Map<String, Value>,
    pub(super) layers: Vec<Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `layer_update`.
pub struct LayerUpdateArgs {
    pub(super) scene_id: String,
    /// Tokens to change; every field using one follows.
    #[serde(default)]
    pub(super) tokens: serde_json::Map<String, Value>,
    pub(super) ops: Vec<Op>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `scene_describe`.
pub struct SceneDescribeArgs {
    pub(super) scene_id: String,
    /// One size id; all sizes if omitted.
    pub(super) size: Option<String>,
    /// Every layer's box, not just warnings.
    #[serde(default)]
    pub(super) full: bool,
    /// Image id: the photo, with px rulers.
    pub(super) view: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Arguments of `render`.
pub struct RenderArgs {
    pub(super) scene_id: String,
    /// Size ids; all if omitted.
    pub(super) sizes: Option<Vec<String>>,
    // Undocumented here: the tool's description says what these do.
    #[serde(default)]
    pub(super) preview: bool,
    pub(super) time: Option<f32>,
    #[serde(default)]
    pub(super) muted: bool,
    /// Variants: one render per row of token values, e.g. [{"headline": "Sale"}]
    #[serde(default)]
    pub(super) rows: Vec<serde_json::Map<String, Value>>,
    /// png|jpeg|webp|pdf|apng|gif|mp4|webm
    #[serde(default)]
    pub(super) format: crate::render::Format,
    /// 0–100 (90)
    pub(super) quality: Option<u32>,
    #[serde(rename = "maxKB")]
    pub(super) max_kb: Option<u32>,
    /// `render --pages`, the command line's alone: one PDF, a page per size.
    #[serde(skip)]
    pub(super) pages: bool,
}
