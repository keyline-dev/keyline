//! `filter` in photo editors' words: `exposure` in stops, `temperature` and
//! `tint`, `levels`, a curve in 0–255, `chromaKey`; and an editor's −100 to
//! 100 sliders as −1 to 1.

use serde_json::{Map, Value, json};

use super::names::rename;
use crate::telemetry::{codes::Correction, corrected};

/// The `filter` of a layer, a style or a `media` change, and of the images
/// in its `fill`.
pub(super) fn fields(o: &mut Map<String, Value>) {
    if let Some(Value::Object(f)) = o.get_mut("filter") {
        filter(f);
    }
    let fills = match o.get_mut("fill") {
        Some(Value::Array(list)) => list.as_mut_slice(),
        Some(one) => std::slice::from_mut(one),
        None => return,
    };
    for fill in fills {
        if let Some(Value::Object(f)) = fill.get_mut("filter") {
            filter(f);
        }
    }
}

fn filter(f: &mut Map<String, Value>) {
    for (from, to) in [
        ("curves", "curve"),
        ("chromaKey", "key"),
        ("selectiveColor", "colors"),
        ("autoEnhance", "auto"),
        ("saturation", "saturate"),
        ("hue", "hueRotate"),
    ] {
        rename(f, from, to, Correction::FilterName);
    }
    // A stop doubles the light: × 2^(1/2.2) on the values `brightness`
    // multiplies, which is within 1% of it.
    if let Some(stops) = number(f, "exposure") {
        corrected(Correction::FilterExposure);
        let b = f.get("brightness").and_then(Value::as_f64).unwrap_or(1.0);
        let lit = b * 2_f64.powf(stops / 2.2);
        f.insert("brightness".into(), json!((lit * 1000.0).round() / 1000.0));
    }
    // `tint` is a color here; a number is the other half of white balance.
    let warm = number(f, "temperature");
    let magenta = number(f, "tint");
    if (warm.is_some() || magenta.is_some()) && !f.contains_key("whiteBalance") {
        corrected(Correction::FilterWhiteBalance);
        let pair = [warm, magenta].map(|v| slider(v.unwrap_or(0.0)));
        f.insert("whiteBalance".into(), json!(pair));
    }
    for k in ["highlights", "shadows"] {
        if let Some(v) = f.get(k).and_then(Value::as_f64) {
            if v.abs() > 1.0 {
                corrected(Correction::FilterSlider);
            }
            f.insert(k.into(), json!(slider(v)));
        }
    }
    levels(f);
    // Points on the 0–255 scale.
    if let Some(Value::Array(points)) = f.get_mut("curve") {
        let all = || points.iter().filter_map(Value::as_array).flatten();
        if all().filter_map(Value::as_f64).any(|v| v > 1.0) {
            corrected(Correction::FilterCurveBytes);
            for v in points.iter_mut().filter_map(Value::as_array_mut).flatten() {
                if let Some(n) = v.as_f64() {
                    *v = json!(n / 255.0);
                }
            }
        }
    }
    // One range named in the singular, and its fields in HSL words.
    if let Some(Value::Object(colors)) = f.get_mut("colors") {
        for name in ["red", "yellow", "green", "cyan", "blue", "magenta"] {
            let range = format!("{name}s");
            rename(colors, name, &range, Correction::FilterColorNames);
        }
        for shift in colors.values_mut().filter_map(Value::as_object_mut) {
            rename(shift, "hue", "hueRotate", Correction::FilterColorNames);
            rename(
                shift,
                "saturation",
                "saturate",
                Correction::FilterColorNames,
            );
        }
    }
}

/// Takes `k` out when it's a number; anything else stays.
fn number(f: &mut Map<String, Value>, k: &str) -> Option<f64> {
    let n = f.get(k)?.as_f64()?;
    f.remove(k);
    Some(n)
}

/// A −100 to 100 slider as −1 to 1; a value already within ±1 as it is.
fn slider(v: f64) -> f64 {
    if v.abs() > 1.0 { v / 100.0 } else { v }
}

/// `levels: {black, white, gamma}` or `[black, gamma, white]`, 0–1 or
/// 0–255, as the curve through them.
fn levels(f: &mut Map<String, Value>) {
    if f.contains_key("curve") {
        return;
    }
    let given = match f.get("levels") {
        Some(Value::Object(l)) => {
            let get = |k: &str, or: f64| match l.get(k) {
                Some(v) => v.as_f64(),
                None => Some(or),
            };
            let known = l
                .keys()
                .all(|k| matches!(k.as_str(), "black" | "white" | "gamma"));
            (get("black", 0.0)
                .zip(get("white", 1.0))
                .zip(get("gamma", 1.0)))
            .filter(|_| known)
            .map(|((b, w), g)| (b, g, w))
        }
        Some(Value::Array(l)) => match l.iter().map(Value::as_f64).collect::<Vec<_>>()[..] {
            [Some(b), Some(g), Some(w)] => Some((b, g, w)),
            _ => None,
        },
        _ => None,
    };
    // Anything else stays, for its error.
    let Some((mut black, gamma, mut white)) = given.filter(|(_, g, _)| *g > 0.0) else {
        return;
    };
    if black > 1.0 || white > 1.0 {
        (black, white) = (
            black / 255.0,
            if white > 1.0 { white / 255.0 } else { white },
        );
    }
    // Where the output is half: out = in^(1/gamma).
    let middle = black + (white - black) * 0.5_f64.powf(gamma);
    corrected(Correction::FilterLevels);
    f.remove("levels");
    f.insert(
        "curve".into(),
        json!([[black, 0.0], [middle, 0.5], [white, 1.0]]),
    );
}

#[cfg(test)]
mod tests {
    use super::fields;
    use serde_json::{Value, json};

    fn read(filter: &Value) -> Value {
        let mut v = json!({ "filter": filter });
        fields(v.as_object_mut().unwrap());
        v["filter"].take()
    }

    #[test]
    fn photo_editors_sliders_read_as_the_scenes_fields() {
        assert_eq!(read(&json!({"exposure": 1})), json!({"brightness": 1.37}));
        assert_eq!(
            read(&json!({"exposure": -1, "brightness": 2})),
            json!({"brightness": 1.459})
        );
        assert_eq!(
            read(&json!({"temperature": 30, "tint": -0.1})),
            json!({"whiteBalance": [0.3, -0.1]})
        );
        // A color tint still recolors.
        let tint = json!({"tint": "#FFFFFF"});
        assert_eq!(read(&tint), tint);
        assert_eq!(
            read(&json!({"highlights": -40, "shadows": 0.5})),
            json!({"highlights": -0.4, "shadows": 0.5})
        );
    }

    #[test]
    fn levels_and_byte_curves_are_curves() {
        assert_eq!(
            read(&json!({"levels": {"black": 51, "white": 204}})),
            json!({"curve": [[0.2, 0.0], [0.5, 0.5], [0.8, 1.0]]})
        );
        let v = read(&json!({"levels": [0, 2, 1]}));
        assert_eq!(
            v["curve"][1],
            json!([0.25, 0.5]),
            "gamma 2 lifts the middle"
        );
        assert_eq!(
            read(&json!({"curves": [[0, 0], [255, 255]]})),
            json!({"curve": [[0.0, 0.0], [1.0, 1.0]]})
        );
        let odd = json!({"levels": "auto"});
        assert_eq!(read(&odd), odd, "left for its error");
    }

    #[test]
    fn color_ranges_and_image_fills_are_read_too() {
        let mut v = json!({"fill": [{"image": "a", "filter":
            {"selectiveColor": {"blue": {"saturation": 0, "hue": 10}}, "chromaKey": "#0F0"}}]});
        fields(v.as_object_mut().unwrap());
        assert_eq!(
            v["fill"][0]["filter"],
            json!({"colors": {"blues": {"saturate": 0, "hueRotate": 10}}, "key": "#0F0"})
        );
    }
}
