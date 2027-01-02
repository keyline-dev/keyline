//! Guesses at a track's or a clip's sound: when it starts, when somebody
//! talks, and its loudness over time.

use serde_json::{Map, Value, json};

use super::names::rename;
use crate::telemetry::{codes::Correction, corrected};

/// The scene's `audio`, one track or a list, in the scene's own names.
pub(crate) fn tracks(v: &mut Value) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(tracks),
        Value::Object(o) => {
            // Where it starts in the video, by a timeline's names.
            for from in ["start", "startTime", "at"] {
                rename(o, from, "delay", Correction::SoundStart);
            }
            fields(o);
        }
        _ => {}
    }
}

/// The sound fields a track and a video layer share.
pub(super) fn fields(o: &mut Map<String, Value>) {
    // One stretch of speech on its own, or each as `{start, end}`
    // or `{from, to}`.
    if let Some(speech) = o.get_mut("speech") {
        if speech.is_object() || speech.get(0).is_some_and(Value::is_number) {
            // An object is a guess of its own, counted below.
            if !speech.is_object() {
                corrected(Correction::SoundSpeech);
            }
            *speech = json!([speech]);
        }
        pairs(
            speech,
            &["start", "from"],
            &["end", "to"],
            Correction::SoundSpeech,
        );
    }
    // Points as keyframes: `{time, volume}`, `{t, value}`, …
    if let Some(volume) = o.get_mut("volume") {
        pairs(
            volume,
            &["time", "t", "at"],
            &["volume", "level", "value", "gain"],
            Correction::SoundVolume,
        );
    }
}

/// Each object in the list `v` as `[a, b]`, from whichever names it uses:
/// the guess `as_what`.
fn pairs(v: &mut Value, a: &[&str], b: &[&str], as_what: Correction) {
    for item in v.as_array_mut().into_iter().flatten() {
        let first = |names: &[&str]| names.iter().find_map(|k| item.get(*k));
        if let (Some(a), Some(b)) = (first(a), first(b)) {
            corrected(as_what);
            *item = json!([a, b]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_read_timeline_names_and_keyframes() {
        let mut v = json!(["song", {"asset": "hit", "start": 2,
            "volume": [{"time": 0, "volume": 1}, {"t": 2, "value": 0.2}]}]);
        tracks(&mut v);
        assert_eq!(
            v,
            json!(["song", {"asset": "hit", "delay": 2, "volume": [[0, 1], [2, 0.2]]}])
        );
        let mut level = json!({"asset": "a", "volume": 0.5, "speech": true});
        let as_written = level.clone();
        tracks(&mut level);
        assert_eq!(level, as_written);
    }
}
