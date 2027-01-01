//! `filter`: adjustments to a photo or a clip. CSS `filter` functions on
//! their CSS scales, and what photo editors add to them: white balance, a
//! tone curve, color ranges, a color look (LUT) and a chroma key.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Color;
use super::defaults::{is_default, is_false, is_one, is_zero, one};

/// Adjustments to an image, a clip or an image fill. Applied in this order:
/// `sharpen`, `key`, `auto`, `whiteBalance`, `shadows` and `highlights`,
/// `curve`, `colors`, `lut`, then the CSS functions, `duotone` and `tint`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Adjust {
    /// × each channel: 0 is black, 1 unchanged, 1.5 lighter (1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub brightness: f32,
    /// 0 is flat gray, 1 unchanged, 2 punchier (1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub contrast: f32,
    /// 0 is gray, 1 unchanged, 2 more vivid (1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub saturate: f32,
    /// 0…1: toward black and white.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub grayscale: f32,
    /// 0…1: toward sepia.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sepia: f32,
    /// Hue rotation, degrees (CSS `hue-rotate`).
    #[serde(rename = "hueRotate", default, skip_serializing_if = "is_zero")]
    pub hue: f32,
    /// Maps shadows to the first color and highlights to the second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duotone: Option<[Color; 2]>,
    /// Recolors every visible pixel, keeping its alpha (a logo in white).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<Color>,
    /// Halftone dot spacing, px: the image redrawn as black dots, bigger
    /// where it's darker, on transparent (0: off). `tint` recolors the dots.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub halftone: f32,
    /// `[warm, magenta]`, each −1…1: toward orange (or blue, below 0), and
    /// toward magenta (or green); grays keep their brightness ([0, 0]).
    #[serde(default, skip_serializing_if = "is_default")]
    pub white_balance: [f32; 2],
    /// −1…1: brightens the light tones, or brings them down (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub highlights: f32,
    /// −1…1: opens the dark tones up, or deepens them (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shadows: f32,
    /// The tone curve: `[in, out]` points, 0–1, left to right, joined
    /// smoothly and flat past the ends, so `[[0.1, 0], [0.9, 1]]` are levels
    /// (none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve: Vec<[f32; 2]>,
    /// Sharpening, 0–1 (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sharpen: f32,
    /// Changes to one range of colors, such as only the blues (none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<Box<Hues>>,
    /// A color look: the id of a `.cube` LUT asset (none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut: Option<String>,
    /// Chroma key: the background color made transparent (none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Key>,
    /// Levels, gamma and white balance set from the photo itself (false).
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto: bool,
}

impl Default for Adjust {
    fn default() -> Self {
        Adjust {
            brightness: 1.0,
            contrast: 1.0,
            saturate: 1.0,
            grayscale: 0.0,
            sepia: 0.0,
            hue: 0.0,
            duotone: None,
            tint: None,
            halftone: 0.0,
            white_balance: [0.0, 0.0],
            highlights: 0.0,
            shadows: 0.0,
            curve: Vec::new(),
            sharpen: 0.0,
            colors: None,
            lut: None,
            key: None,
            auto: false,
        }
    }
}

impl Adjust {
    /// True when nothing is adjusted.
    pub fn is_none(&self) -> bool {
        *self == Adjust::default()
    }
}

/// Changes per range of hues. Grays belong to none.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hues {
    /// Around 0°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reds: Option<HueShift>,
    /// Around 60°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yellows: Option<HueShift>,
    /// Around 120°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greens: Option<HueShift>,
    /// Around 180°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyans: Option<HueShift>,
    /// Around 240°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blues: Option<HueShift>,
    /// Around 300°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magentas: Option<HueShift>,
}

impl Hues {
    /// The six ranges, 60° apart from red.
    pub fn ranges(&self) -> [Option<HueShift>; 6] {
        [
            self.reds,
            self.yellows,
            self.greens,
            self.cyans,
            self.blues,
            self.magentas,
        ]
    }
}

/// What changes in one range of hues, on the CSS scales.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HueShift {
    /// Hue rotation, degrees (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hue_rotate: f32,
    /// 0 is gray, 1 unchanged, 2 more vivid (1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub saturate: f32,
    /// × each channel (1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub brightness: f32,
}

/// A chroma key: a color string, or `{color, tolerance, softness}`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Key {
    /// The background's color; its hue is what counts.
    pub color: Color,
    /// How far from `color` still goes, 0–1: higher also takes the
    /// background's shadows and folds (0.7).
    #[serde(skip_serializing_if = "is_tolerance")]
    pub tolerance: f32,
    /// How gradual the edge is, 0–1 (0.2).
    #[serde(skip_serializing_if = "is_softness")]
    pub softness: f32,
}

// Not derived: a bare color string is a key too, and serde's `untagged`
// would hide what's wrong with an object.
impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Given {
            color: Color,
            #[serde(default = "tolerance")]
            tolerance: f32,
            #[serde(default = "softness")]
            softness: f32,
        }
        let given = match Value::deserialize(d)? {
            v @ Value::Object(_) => v,
            color => serde_json::json!({ "color": color }),
        };
        let g: Given = serde_json::from_value(given)
            .map_err(|e| serde::de::Error::custom(format!("key: {e}")))?;
        Ok(Key {
            color: g.color,
            tolerance: g.tolerance,
            softness: g.softness,
        })
    }
}

fn tolerance() -> f32 {
    0.7
}
fn is_tolerance(v: &f32) -> bool {
    *v == tolerance()
}
fn softness() -> f32 {
    0.2
}
fn is_softness(v: &f32) -> bool {
    *v == softness()
}

#[cfg(test)]
mod tests {
    use super::{Adjust, Key};
    use serde_json::json;

    #[test]
    fn adjustments_omit_their_defaults() {
        let a: Adjust = serde_json::from_value(json!({})).unwrap();
        assert!(a.is_none());
        let v = json!({"whiteBalance": [0.5, 0.0], "curve": [[0.0, 0.0], [1.0, 1.0]],
            "colors": {"blues": {"saturate": 0.0}}, "key": {"color": "#00FF00"}, "auto": true});
        let a: Adjust = serde_json::from_value(v.clone()).unwrap();
        assert!(!a.is_none());
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
    }

    #[test]
    fn a_key_is_a_color_or_an_object() {
        let key = |v| serde_json::from_value::<Key>(v);
        assert_eq!(
            key(json!("#00FF00")).unwrap(),
            key(json!({"color": "#00FF00", "tolerance": 0.7, "softness": 0.2})).unwrap()
        );
        let e = key(json!({"color": "#00FF00", "fuzz": 1}))
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("key: unknown field `fuzz`"), "{e}");
    }
}
