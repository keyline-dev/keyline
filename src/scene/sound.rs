//! The scene's own sounds: music, voiceover and effects, each a track with
//! its place in the video, and loudness that changes over time.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::defaults::{is_default, is_zero};
use super::{Clip, Scene};

/// A track's level under speech when none is given: 14 dB down.
pub const DUCK: f32 = 0.2;

/// Points a `volume` takes: ffmpeg 5 refuses a much longer expression.
const MAX_POINTS: usize = 50;

/// `speech: true`, all of a sound: as long as the longest scene.
const ALL: [f32; 2] = [0.0, 86_400.0];

/// One sound of the scene: an asset (or a clip's sound) and when it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Soundtrack {
    /// The asset whose sound plays: an MP3, M4A or WAV, or a video clip.
    pub asset: String,
    /// When it starts in the video, seconds (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay: f32,
    /// Loudness, 1 as recorded (1), or points over the video's time.
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume: Volume,
    /// Seconds into the sound where it starts (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub trim_start: f32,
    /// Seconds into the sound where it stops (its end).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_end: Option<f32>,
    /// Seconds it takes to rise from silence at its start (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_in: f32,
    /// Seconds it takes to fall to silence where it ends (0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_out: f32,
    /// Its level while somebody talks in a clip or another track, 0–1 of
    /// `volume`: `true` is 0.2, `false` is 1 (no drop). Without it, 0.2 when
    /// any has `speech`, else 1; a track with `speech` of its own stays at 1.
    #[serde(
        default,
        deserialize_with = "duck",
        skip_serializing_if = "Option::is_none"
    )]
    pub duck: Option<f32>,
    /// When somebody talks in it, `[start, end]` in seconds of the sound's
    /// file, or `true` for all of it: the other tracks drop then (never).
    #[serde(
        default,
        deserialize_with = "speech",
        skip_serializing_if = "Option::is_none"
    )]
    pub speech: Option<Vec<[f32; 2]>>,
}

/// Loudness: one level, or levels at moments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "volume is a level, or [[seconds, level], …] over time"
)]
pub enum Volume {
    /// The same throughout; 1 is as recorded.
    Level(f32),
    /// `[seconds, level]`, a straight line from each to the next; the first
    /// level holds before them and the last after.
    Points(Vec<[f32; 2]>),
}

impl Default for Volume {
    fn default() -> Self {
        Volume::Level(1.0)
    }
}

impl Volume {
    /// Whether it's turned all the way down, throughout.
    pub(crate) fn is_silent(&self) -> bool {
        match self {
            Volume::Level(v) => *v <= 0.0,
            Volume::Points(p) => p.iter().all(|[_, v]| *v <= 0.0),
        }
    }

    /// Says what's wrong with it.
    pub(super) fn check(&self) -> Result<(), String> {
        let ok = match self {
            Volume::Level(v) => *v >= 0.0,
            Volume::Points(p) => {
                (1..=MAX_POINTS).contains(&p.len())
                    && p.iter().flatten().all(|v| *v >= 0.0)
                    && p.windows(2).all(|w| w[0][0] < w[1][0])
            }
        };
        ok.then_some(()).ok_or_else(|| {
            format!(
                "volume is 0 or more, or up to {MAX_POINTS} [seconds, level] points, each later than the last"
            )
        })
    }
}

/// Says what's wrong with a `speech` list.
pub(super) fn check_speech(speech: Option<&[[f32; 2]]>) -> Result<(), String> {
    if speech
        .unwrap_or_default()
        .iter()
        .any(|[a, b]| *a < 0.0 || a >= b)
    {
        return Err(
            "speech is [[start, end], …], seconds into the clip, each start before its end".into(),
        );
    }
    Ok(())
}

/// The scene's tracks from one (an object, or its asset's id alone), a list
/// of them, or `null` for none.
pub(crate) fn read_tracks(v: Value) -> Result<Vec<Soundtrack>, serde_json::Error> {
    let items = match v {
        Value::Null => Vec::new(),
        Value::Array(items) => items,
        one => vec![one],
    };
    items
        .into_iter()
        .map(|v| match v {
            Value::String(asset) => serde_json::from_value(json!({"asset": asset})),
            v => serde_json::from_value(v),
        })
        .collect()
}

/// `audio` in the scene's JSON: [`read_tracks`], and one track on its own
/// written as an object.
pub(super) mod tracks {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    use super::{Soundtrack, Value, read_tracks};

    pub(crate) fn serialize<S: Serializer>(t: &[Soundtrack], s: S) -> Result<S::Ok, S::Error> {
        match t {
            [one] => one.serialize(s),
            _ => t.serialize(s),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<Soundtrack>, D::Error> {
        read_tracks(Value::deserialize(d)?).map_err(D::Error::custom)
    }
}

/// `duck` as a level, or as `true` or `false`.
fn duck<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f32>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged, expecting = "duck is a level from 0 to 1, or true or false")]
    enum Given {
        On(bool),
        Level(f32),
    }
    Ok(Option::<Given>::deserialize(d)?.map(|g| match g {
        Given::On(true) => DUCK,
        Given::On(false) => 1.0,
        Given::Level(l) => l,
    }))
}

/// `speech` as `[[start, end], …]`, or `true` (all of it) or `false` (none).
pub(super) fn speech<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<[f32; 2]>>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        None => None,
        Some(Value::Bool(all)) => Some(if all { vec![ALL] } else { Vec::new() }),
        Some(v) => Some(serde_json::from_value(v).map_err(|_| {
            serde::de::Error::custom("speech is [[start, end], …], seconds into the clip's file")
        })?),
    })
}

impl Scene {
    /// Checks the scene's tracks; with several, the message names which.
    pub(super) fn check_audio(&self) -> Result<(), String> {
        for t in &self.audio {
            let clip = self.assets.get(&t.asset).and_then(|x| x.clip);
            t.check(clip).map_err(|e| match self.audio.len() {
                1 => format!("audio: {e}"),
                _ => format!("audio {}: {e}", t.asset),
            })?;
        }
        Ok(())
    }
}

impl Soundtrack {
    fn check(&self, clip: Option<Clip>) -> Result<(), String> {
        if !clip.is_some_and(|c| c.audio) {
            return Err(format!(
                "{} isn't a sound; add an MP3, M4A or WAV with asset_add",
                self.asset
            ));
        }
        if [self.delay, self.trim_start, self.fade_in, self.fade_out]
            .iter()
            .any(|v| *v < 0.0)
        {
            return Err("delay, trimStart, fadeIn and fadeOut must be ≥ 0".into());
        }
        if self.trim_end.is_some_and(|end| end <= self.trim_start) {
            return Err("trimEnd is where the sound stops, after trimStart".into());
        }
        if self.duck.is_some_and(|d| !(0.0..=1.0).contains(&d)) {
            return Err("duck is the level under speech, 0 to 1".into());
        }
        self.volume.check()?;
        check_speech(self.speech.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(v: Value) -> Result<Vec<Soundtrack>, String> {
        read_tracks(v).map_err(|e| e.to_string())
    }

    #[test]
    fn tracks_read_one_a_list_or_an_id_alone() {
        let assets = |v| -> Vec<String> { read(v).unwrap().into_iter().map(|t| t.asset).collect() };
        assert_eq!(assets(json!("song")), ["song"]);
        assert_eq!(assets(json!({"asset": "song"})), ["song"]);
        assert_eq!(
            assets(json!(["song", {"asset": "voice", "delay": 2}])),
            ["song", "voice"]
        );
        assert_eq!(assets(json!(null)), [""; 0]);
        let e = read(json!([{"asset": "a", "pan": 1}])).unwrap_err();
        assert!(e.contains("unknown field `pan`"), "{e}");
    }

    #[test]
    fn one_track_is_stored_as_it_always_was() {
        let scene = |audio: Value| -> Value {
            let s: Scene = serde_json::from_value(json!({"width": 1, "height": 1,
                "sizes": [], "audio": audio}))
            .unwrap();
            serde_json::to_value(s).unwrap()["audio"].clone()
        };
        let one = json!({"asset": "song", "volume": 0.5, "fadeOut": 2.0});
        assert_eq!(scene(one.clone()), one);
        let two = json!([{"asset": "song"}, {"asset": "hit", "delay": 1.5}]);
        assert_eq!(scene(two.clone()), two);
        assert_eq!(scene(json!([])), Value::Null, "none is left out");
    }

    #[test]
    fn volume_is_a_level_or_points_in_order() {
        let check = |v: Value| -> Result<(), String> {
            read(json!({"asset": "a", "volume": v}))?[0].volume.check()
        };
        assert_eq!(check(json!(0.4)), Ok(()));
        assert_eq!(check(json!([[0, 1], [2.5, 0]])), Ok(()));
        for bad in [
            json!(-1),
            json!([]),
            json!([[0, -1]]),
            json!([[-1, 1]]),
            json!([[2, 1], [2, 0]]),
            json!([[2, 1], [1, 0]]),
            json!(vec![[0, 1]; 51]),
        ] {
            let e = check(bad.clone()).unwrap_err();
            assert!(e.starts_with("volume is 0 or more, or up to 50"), "{bad}");
        }
        let e = check(json!("loud")).unwrap_err();
        assert!(e.contains("volume is a level, or [[seconds"), "{e}");
    }

    #[test]
    fn a_bad_track_is_named_among_several() {
        let check = |audio: Value| {
            let s: Scene = serde_json::from_value(json!({"width": 1, "height": 1, "sizes": [],
                "assets": {"song": {"sha256": "s", "width": 0, "height": 0,
                    "clip": {"duration": 9, "fps": 0, "audio": true}}},
                "audio": audio}))
            .unwrap();
            s.check_audio().unwrap_err()
        };
        let cut = json!({"asset": "song", "trimStart": 3, "trimEnd": 2});
        let why = "trimEnd is where the sound stops, after trimStart";
        assert_eq!(check(cut.clone()), format!("audio: {why}"));
        assert_eq!(check(json!(["song", cut])), format!("audio song: {why}"));
        assert!(check(json!({"asset": "song", "delay": -1})).contains("must be ≥ 0"));
        assert!(check(json!({"asset": "song", "speech": [[3, 1]]})).contains("speech is"));
        assert!(check(json!(["song", "hit"])).starts_with("audio hit: hit isn't a sound"));
    }
}
