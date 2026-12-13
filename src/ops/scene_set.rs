//! `layer_update` on the scene itself: `{target: {scene: true}, set: {…}}`
//! changes its background, sizes, master size, timing or soundtrack after
//! creation.

use serde_json::{Map, Value};

use crate::scene::{Scene, SizeSpec};

/// Applies `set` to the scene's own fields; `null` resets one.
///
/// # Errors
/// A field the scene doesn't take, or a value that doesn't parse.
pub(super) fn set_scene(scene: &mut Scene, set: &Map<String, Value>) -> Result<(), String> {
    fn read<T: serde::de::DeserializeOwned>(k: &str, v: &Value) -> Result<T, String> {
        serde_json::from_value(v.clone()).map_err(|e| format!("{k}: {e}"))
    }
    for (k, v) in set {
        let null = v.is_null();
        match k.as_str() {
            "background" if null => scene.background = crate::scene::white(),
            "background" => scene.background = read(k, v)?,
            "sizes" => {
                scene.sizes = read::<Vec<SizeSpec>>(k, v)?
                    .into_iter()
                    .map(SizeSpec::resolve)
                    .collect::<Result<_, _>>()?;
            }
            "width" => scene.width = read(k, v)?,
            "height" => scene.height = read(k, v)?,
            "duration" => scene.duration = read(k, v)?,
            "fps" if null => scene.fps = crate::scene::thirty(),
            "fps" => scene.fps = read(k, v)?,
            "loop" => scene.looping = !null && read::<bool>(k, v)?,
            // A soundtrack by its other names, or by its asset alone.
            "audio" | "music" | "soundtrack" if null => scene.audio = None,
            "audio" | "music" | "soundtrack" => {
                scene.audio = Some(match v {
                    Value::String(asset) => read(k, &serde_json::json!({"asset": asset}))?,
                    // Without an asset, a change to the soundtrack there is.
                    Value::Object(change) if !change.contains_key("asset") => {
                        let mut now = serde_json::to_value(&scene.audio).unwrap_or_default();
                        if now.is_null() {
                            return Err(format!("{k}: needs an asset, a sound from asset_add"));
                        }
                        super::merge_patch(&mut now, v);
                        read(k, &now)?
                    }
                    _ => read(k, v)?,
                });
            }
            other => {
                return Err(format!(
                    "the scene takes background, sizes, width, height, duration, fps, loop and audio, not {other}"
                ));
            }
        }
    }
    Ok(())
}
