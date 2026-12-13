//! The sound track of a video: the scene's soundtrack and each clip's own
//! sound, timed with the clip and mixed. A clip in a shot is heard only
//! during its shot. The soundtrack drops while somebody talks in a clip.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::anim::shots;
use crate::layout::layout;
use crate::scene::{DUCK, Kind, Scene, Size};

/// Seconds the soundtrack takes to drop: it's down as the talking starts.
const DOWN: f32 = 0.3;
/// Seconds it takes to come back after the talking ends.
const UP: f32 = 0.6;

/// A clip whose sound the video carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// The clip's file.
    pub file: PathBuf,
    /// Seconds into the clip where it starts.
    pub start: f32,
    /// When it starts in the video, seconds.
    pub offset: f32,
    /// When it stops in the video (its shot's end, or the video's).
    pub until: f32,
    /// Playback speed.
    pub speed: f32,
    /// Whether it repeats.
    pub looping: bool,
    /// Loudness, 1 as recorded.
    pub volume: f32,
    /// Seconds rising from silence at its start.
    pub fade_in: f32,
    /// Seconds falling to silence before `until`.
    pub fade_out: f32,
    /// Its level in `quiet`, as a share of `volume`.
    pub duck: f32,
    /// When it drops to `duck`: `(from, to)` in the video, apart by more
    /// than the drop and the return take.
    pub quiet: Vec<(f32, f32)>,
}

/// What a video's sound is made of.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mix {
    /// The soundtrack, then each clip heard.
    pub sources: Vec<Source>,
    /// Clips none of whose `speech` is played, as they're trimmed and timed:
    /// likely given in the video's time.
    pub unheard: Vec<String>,
}

impl Mix {
    /// What the render reply says of the sound: the agent can't hear it.
    /// `None` when there's none.
    pub fn facts(&self) -> Option<String> {
        const SHOWN: usize = 8;
        let first = self.sources.first()?;
        let mut out = "with sound".to_owned();
        let tenth = |v: f32| (v * 10.0).round() / 10.0;
        if !first.quiet.is_empty() {
            let _ = write!(out, ", music at {}%", (first.duck * 100.0).round());
            for (a, b) in first.quiet.iter().take(SHOWN) {
                let _ = write!(out, " {}–{}", tenth(*a), tenth(*b));
            }
            out.push('s');
            if first.quiet.len() > SHOWN {
                let _ = write!(out, " and {} more", first.quiet.len() - SHOWN);
            }
        }
        for id in &self.unheard {
            let _ = write!(out, ", none of {id}'s speech is played");
        }
        Some(out)
    }
}

/// The scene's soundtrack, then the clips drawn at `size` with sound that
/// isn't turned off, in layer order.
pub fn mix(scene: &Scene, size: &Size, assets_dir: &Path) -> Mix {
    let mut sized = scene.for_size(size).into_owned();
    // Shots show in their time, whatever `hidden` says at rest.
    for l in sized.layers.iter_mut().filter(|l| l.time.shot.is_some()) {
        l.hidden = false;
    }
    let scene = &sized;
    let length = shots::length(scene).unwrap_or(0.0);
    let mut sources: Vec<Source> = scene
        .audio
        .iter()
        .filter_map(|m| {
            let a = scene.assets.get(&m.asset)?;
            Some(Source {
                file: assets_dir.join(&a.sha256),
                start: m.trim_start,
                offset: 0.0,
                until: length,
                speed: 1.0,
                looping: false,
                volume: m.volume,
                fade_in: m.fade_in,
                fade_out: m.fade_out,
                duck: 1.0,
                quiet: Vec::new(),
            })
        })
        .collect();
    let music = !sources.is_empty();
    let (mut quiet, mut unheard, mut told) = (Vec::new(), Vec::new(), false);
    let windows = shots::timeline(scene);
    // Laid out, so a clip is heard where it's drawn: not a hidden one, nor
    // an option its `firstFit` passed over.
    for top in &layout(scene, size) {
        let (base, until) = windows
            .iter()
            .find(|w| std::ptr::eq(&raw const scene.layers[w.0], top.layer))
            .map_or((0.0, length), |w| (w.1, w.1 + w.2));
        top.walk(&mut |p| {
            if let Kind::Video {
                asset,
                start,
                delay,
                speed,
                looping,
                audio: true,
                volume,
                speech,
                ..
            } = &p.layer.kind
                && let Some(a) = scene.assets.get(asset)
                && let Some(clip) = a.clip.filter(|c| c.audio)
                // A clip that starts after its shot ends is never heard.
                && base + delay < until
            {
                let source = Source {
                    file: assets_dir.join(&a.sha256),
                    start: *start,
                    offset: base + delay,
                    until,
                    speed: *speed,
                    looping: *looping,
                    volume: *volume,
                    fade_in: 0.0,
                    fade_out: 0.0,
                    duck: 1.0,
                    quiet: Vec::new(),
                };
                if music {
                    let talks = speech.as_ref().is_some_and(|s| !s.is_empty());
                    told |= talks;
                    let spans = spoken(&source, clip.duration, speech.as_deref());
                    if spans.is_empty() && talks {
                        unheard.push(p.layer.id.clone());
                    }
                    quiet.extend(spans);
                }
                sources.push(source);
            }
        });
    }
    let duck = scene
        .audio
        .as_ref()
        .and_then(|a| a.duck)
        .unwrap_or(if told { DUCK } else { 1.0 });
    if let Some(soundtrack) = sources.first_mut().filter(|_| music && duck < 1.0) {
        soundtrack.duck = duck;
        soundtrack.quiet = merged(quiet);
    }
    Mix { sources, unheard }
}

/// When somebody talks in `s`, a clip `length` long, in the video's time:
/// its `speech`, or without it all that's heard of the clip.
fn spoken(s: &Source, length: f32, speech: Option<&[[f32; 2]]>) -> Vec<(f32, f32)> {
    // One play of the clip, in the video's seconds.
    let play = (length - s.start).max(0.0) / s.speed;
    let end = if s.looping && play > 0.0 {
        s.until
    } else {
        s.until.min(s.offset + play)
    };
    if end <= s.offset {
        return Vec::new(); // trimmed past its end: nothing to hear
    }
    let Some(speech) = speech else {
        // Turned all the way down, it isn't heard.
        return if s.volume > 0.0 {
            vec![(s.offset, end)]
        } else {
            Vec::new()
        };
    };
    let mut out = Vec::with_capacity(speech.len());
    for &[a, b] in speech {
        let from = (a - s.start).max(0.0) / s.speed;
        let to = ((b - s.start) / s.speed).min(play);
        if from >= to || s.offset + from >= end {
            continue;
        }
        if s.looping && play < DOWN + UP {
            // Round again before the soundtrack could return.
            out.push((s.offset + from, end));
            continue;
        }
        let mut at = s.offset;
        while at + from < end {
            out.push((at + from, (at + to).min(end)));
            if !s.looping {
                break;
            }
            at += play;
        }
    }
    out
}

/// `spans` in order, those too close for the soundtrack to return between
/// them as one.
fn merged(mut spans: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(spans.len());
    for (from, to) in spans {
        match out.last_mut() {
            Some(last) if from - last.1 < DOWN + UP => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// The filters that drop a soundtrack to `duck` in `quiet`, its own time
/// being the video's.
fn ducked(quiet: &[(f32, f32)], duck: f32) -> String {
    /// ffmpeg 5 refuses an expression much longer than 90 of these.
    const PER_FILTER: usize = 50;
    let ms = |v: f32| (v * 1000.0).round() / 1000.0;
    // `volume` changes once per block of samples: small ones make the ramps
    // smooth.
    let mut out = ",asetnsamples=n=256:p=0".to_owned();
    for spans in quiet.chunks(PER_FILTER) {
        let _ = write!(out, ",volume='1-{}*(", ms(1.0 - duck));
        for (i, (from, to)) in spans.iter().enumerate() {
            let plus = if i > 0 { "+" } else { "" };
            let (down, back) = (ms(from - DOWN), ms(to + UP));
            let _ = write!(
                out,
                "{plus}clip(min((t-({down}))/{DOWN},({back}-t)/{UP}),0,1)"
            );
        }
        out.push_str(")':eval=frame");
    }
    out
}

/// ffmpeg's arguments for the sounds as inputs 1, 2, …: the input options,
/// and the filter making `[a]`, the tracks mixed, each starting, playing
/// and stopping in time.
pub fn ffmpeg_args(sources: &[Source]) -> (Vec<String>, String) {
    let mut inputs = Vec::new();
    let mut filters = Vec::new();
    for (i, s) in sources.iter().enumerate() {
        let (input, filter) = one(s, i + 1);
        inputs.extend(input);
        filters.push(filter);
    }
    let labels: String = (1..=sources.len()).map(|i| format!("[a{i}]")).collect();
    // normalize=0: each clip keeps its own loudness.
    filters.push(format!(
        "{labels}amix=inputs={}:duration=longest:normalize=0[a]",
        sources.len()
    ));
    (inputs, filters.join(";"))
}

/// One clip as input `n`, filtered to `[a<n>]`.
fn one(s: &Source, n: usize) -> (Vec<String>, String) {
    let input = vec!["-i".into(), s.file.display().to_string()];
    // How much of the clip plays: its time in the video, at its speed.
    let played = (s.until - s.offset) * s.speed;
    let delay_ms = (s.offset * 1000.0).round();
    let tempo = tempo(s.speed);
    // A loop repeats from `start`, as the pictures do.
    let looped = if s.looping {
        ",aloop=loop=-1:size=2147483647"
    } else {
        ""
    };
    let start = s.start;
    let mut shape = String::new();
    if s.volume != 1.0 {
        let _ = write!(shape, ",volume={}", s.volume);
    }
    if s.fade_in > 0.0 {
        let _ = write!(shape, ",afade=t=in:d={}", s.fade_in);
    }
    if s.fade_out > 0.0 {
        let from = (played - s.fade_out).max(0.0);
        let _ = write!(shape, ",afade=t=out:st={from}:d={}", s.fade_out);
    }
    if !s.quiet.is_empty() {
        shape.push_str(&ducked(&s.quiet, s.duck));
    }
    // `adelay` gives its silence no time of its own when `atempo` holds the
    // first samples back, and `amix` keeps the first sound's clock: MP4 then
    // plays nothing, or fails when the sound is trimmed past its end and
    // only the padding is left. Counting samples (`N/SR/TB`) last gives
    // every one a time.
    let filter = format!(
        "[{n}:a]atrim=start={start},asetpts=PTS-STARTPTS{looped},atrim=0:{played},\
         asetpts=PTS-STARTPTS{shape},{tempo},adelay={delay_ms}:all=1,apad,asetpts=N/SR/TB[a{n}]"
    );
    (input, filter)
}

/// `atempo` filters for `speed`: one takes 0.5–100, so slower speeds
/// chain halvings.
fn tempo(speed: f32) -> String {
    let mut rest = speed.clamp(0.01, 100.0);
    let mut steps = Vec::new();
    while rest < 0.5 {
        steps.push("atempo=0.5".to_owned());
        rest /= 0.5;
    }
    steps.push(format!("atempo={rest}"));
    steps.join(",")
}

#[cfg(test)]
mod tests {
    use super::{Mix, Source, ffmpeg_args, merged, mix, spoken, tempo};

    #[test]
    fn slow_motion_chains_tempo_steps() {
        assert_eq!(tempo(0.25), "atempo=0.5,atempo=0.5");
        assert_eq!(tempo(0.2), "atempo=0.5,atempo=0.5,atempo=0.8");
        assert_eq!(tempo(2.0), "atempo=2");
    }
    use crate::scene::Scene;
    use serde_json::json;

    #[test]
    fn each_shot_is_heard_in_its_time_and_muted_clips_not_at_all() {
        let clip = json!({"sha256": "c", "width": 10, "height": 10,
            "clip": {"duration": 5, "fps": 30, "audio": true}});
        let scene: Scene = serde_json::from_value(json!({"width": 10,
            "height": 10,
            "sizes": [{"id": "a", "width": 10, "height": 10}],
            "assets": {"v": clip},
            "layers": [
                {"type": "frame", "shot": {"duration": 1}, "children": [{"type": "video", "asset": "v", "muted": true}]},
                {"type": "frame", "hidden": true, "shot": {"duration": 2, "transition": {"type": "fade", "duration": 0.4}}, "children": [{"type": "video", "asset": "v", "delay": 0.1}]}]}))
        .unwrap();
        let s = mix(&scene, &scene.sizes[0], "/a".as_ref()).sources;
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(
            (s[0].offset - 0.7).abs() < 1e-5 && (s[0].until - 2.6).abs() < 1e-5,
            "{s:?}"
        );
    }

    #[test]
    fn a_size_hears_the_clips_it_draws() {
        let clip = |sha: &str| {
            json!({"sha256": sha, "width": 10, "height": 10,
                "clip": {"duration": 5, "fps": 30, "audio": true}})
        };
        let video = |asset: &str, w: u32| json!({"type": "video", "asset": asset, "width": w, "height": 10});
        let scene: Scene = serde_json::from_value(json!({"width": 100, "height": 100, "duration": 4,
            "sizes": [{"id": "a", "width": 100, "height": 100}, {"id": "b", "width": 100, "height": 100}],
            "assets": {"v": clip("v"), "wide": clip("wide"), "thin": clip("thin")},
            "layers": [
                {"type": "video", "asset": "v", "width": 10, "height": 10,
                 "media": {"b": {"trimStart": 3}}},
                {"type": "video", "asset": "v", "width": 10, "height": 10,
                 "media": {"b": {"muted": true}}},
                {"type": "firstFit", "width": 50, "height": 10, "media": {"b": {"width": 90}},
                 "children": [video("wide", 80), video("thin", 40)]}]}))
        .unwrap();
        let heard = |i: usize| -> Vec<(String, f32)> {
            mix(&scene, &scene.sizes[i], "/a".as_ref())
                .sources
                .iter()
                .map(|s| {
                    (
                        s.file.file_name().unwrap().to_string_lossy().into_owned(),
                        s.start,
                    )
                })
                .collect()
        };
        let v = |start: f32| ("v".to_owned(), start);
        assert_eq!(heard(0), [v(0.0), v(0.0), ("thin".to_owned(), 0.0)]);
        assert_eq!(heard(1), [v(3.0), ("wide".to_owned(), 0.0)]);
    }

    #[test]
    fn the_soundtrack_plays_first_cut_to_the_video_with_its_fades() {
        let sound = json!({"sha256": "m", "width": 0, "height": 0,
            "clip": {"duration": 60, "fps": 0, "audio": true}});
        let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
            "duration": 4, "sizes": [{"id": "a", "width": 10, "height": 10}],
            "assets": {"m": sound},
            "audio": {"asset": "m", "volume": 0.5, "trimStart": 3, "fadeIn": 1, "fadeOut": 2}}))
        .unwrap();
        scene.validate().unwrap();
        let s = mix(&scene, &scene.sizes[0], "/a".as_ref()).sources;
        assert_eq!(s.len(), 1, "{s:?}");
        let (input, filter) = ffmpeg_args(&s);
        let path = std::path::Path::new("/a").join("m").display().to_string();
        assert_eq!(input, ["-i", path.as_str()]);
        assert_eq!(
            filter,
            "[1:a]atrim=start=3,asetpts=PTS-STARTPTS,atrim=0:4,asetpts=PTS-STARTPTS,volume=0.5,\
             afade=t=in:d=1,afade=t=out:st=2:d=2,atempo=1,adelay=0:all=1,apad,asetpts=N/SR/TB[a1];\
             [a1]amix=inputs=1:duration=longest:normalize=0[a]"
        );
    }

    #[test]
    fn a_soundtrack_must_be_a_sound() {
        let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
            "sizes": [{"id": "a", "width": 10, "height": 10}],
            "assets": {"p": {"sha256": "p", "width": 10, "height": 10}},
            "audio": {"asset": "p"}}))
        .unwrap();
        let e = scene.validate().unwrap_err();
        assert!(e.starts_with("audio: p isn't a sound"), "{e}");
    }

    #[test]
    fn a_sound_is_not_a_picture() {
        let sound = json!({"sha256": "m", "width": 0, "height": 0,
            "clip": {"duration": 60, "fps": 0, "audio": true}});
        for kind in ["image", "video"] {
            let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
                "sizes": [{"id": "a", "width": 10, "height": 10}], "assets": {"m": sound},
                "layers": [{"id": "l", "type": kind, "asset": "m"}]}))
            .unwrap();
            let e = scene.validate().unwrap_err();
            assert_eq!(e, "l: m is a sound; play it as the scene's audio", "{kind}");
        }
    }

    #[test]
    fn the_track_is_trimmed_sped_and_delayed_to_its_clip() {
        let s = heard(2.0, 1.5, 4.0, 2.0, false);
        let later = Source {
            offset: 3.0,
            looping: true,
            ..s.clone()
        };
        let (input, filter) = ffmpeg_args(&[s, later]);
        assert_eq!(input, ["-i", "/a/clip", "-i", "/a/clip"]);
        assert_eq!(
            filter,
            "[1:a]atrim=start=2,asetpts=PTS-STARTPTS,atrim=0:5,asetpts=PTS-STARTPTS,atempo=2,\
             adelay=1500:all=1,apad,asetpts=N/SR/TB[a1];\
             [2:a]atrim=start=2,asetpts=PTS-STARTPTS,aloop=loop=-1:size=2147483647,atrim=0:2,\
             asetpts=PTS-STARTPTS,atempo=2,adelay=3000:all=1,apad,asetpts=N/SR/TB[a2];\
             [a1][a2]amix=inputs=2:duration=longest:normalize=0[a]"
        );
    }

    /// A clip heard from `offset` to `until`.
    fn heard(start: f32, offset: f32, until: f32, speed: f32, looping: bool) -> Source {
        Source {
            file: "/a/clip".into(),
            start,
            offset,
            until,
            speed,
            looping,
            volume: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            duck: 1.0,
            quiet: Vec::new(),
        }
    }

    #[test]
    fn speech_in_the_clips_time_lands_in_the_videos() {
        let at = |s: &Source, speech: &[[f32; 2]]| spoken(s, 10.0, Some(speech));
        // From 2 s in, at double speed, playing from 1 s.
        let s = heard(2.0, 1.0, 20.0, 2.0, false);
        assert_eq!(at(&s, &[[4.0, 6.0]]), [(2.0, 3.0)]);
        assert_eq!(at(&s, &[[0.0, 4.0]]), [(1.0, 2.0)], "cut by the trim");
        assert_eq!(at(&s, &[[8.0, 99.0]]), [(4.0, 5.0)], "cut by the end");
        assert_eq!(spoken(&s, 10.0, None), [(1.0, 5.0)], "all that's heard");
        assert_eq!(at(&s, &[]), [], "nobody talks");
        assert_eq!(at(&s, &[[0.0, 1.0]]), [], "trimmed off");
        let past = heard(12.0, 1.0, 20.0, 1.0, false);
        assert_eq!(spoken(&past, 10.0, None), [], "nothing left to hear");
        let past = heard(12.0, 1.0, 20.0, 1.0, true);
        assert_eq!(spoken(&past, 10.0, None), [], "nor to loop");
        let silent = Source {
            volume: 0.0,
            ..s.clone()
        };
        assert_eq!(spoken(&silent, 10.0, None), [], "turned all the way down");
        assert_eq!(
            at(&silent, &[[4.0, 6.0]]),
            [(2.0, 3.0)],
            "told all the same"
        );
        // A shot that ends first.
        let cut = heard(0.0, 0.0, 3.0, 1.0, false);
        assert_eq!(at(&cut, &[[2.0, 5.0], [6.0, 7.0]]), [(2.0, 3.0)]);
        // A loop says it again each time round.
        let round = heard(6.0, 0.0, 9.0, 1.0, true);
        assert_eq!(at(&round, &[[7.0, 8.0]]), [(1.0, 2.0), (5.0, 6.0)]);
        // One too short for the soundtrack to return in ends all the same.
        let tiny = heard(9.9999, 0.0, 9.0, 1.0, true);
        assert_eq!(at(&tiny, &[[9.0, 10.0]]), [(0.0, 9.0)]);
    }

    #[test]
    fn close_speech_is_one_drop() {
        assert_eq!(
            merged(vec![(5.0, 6.0), (1.0, 2.0), (2.5, 3.0), (1.2, 1.4)]),
            [(1.0, 3.0), (5.0, 6.0)]
        );
    }

    /// Two 3 s shots, a clip in each, over music; `clip` and `audio` are
    /// merged into the first clip and the soundtrack.
    fn talking(clip: &serde_json::Value, audio: &serde_json::Value) -> Scene {
        let sound = |fps: u32| {
            json!({"sha256": "c", "width": 10, "height": 10,
                "clip": {"duration": 60, "fps": fps, "audio": true}})
        };
        let mut first = json!({"id": "dana", "type": "video", "asset": "v"});
        crate::ops::merge_patch(&mut first, clip);
        let mut music = json!({"asset": "m"});
        crate::ops::merge_patch(&mut music, audio);
        let shot = |id: &str, child: serde_json::Value| json!({"id": id, "type": "frame", "shot": {"duration": 3}, "children": [child]});
        let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
            "sizes": [{"id": "a", "width": 10, "height": 10}],
            "assets": {"v": sound(30), "m": sound(0)},
            "audio": music,
            "layers": [shot("s1", first), shot("s2", json!({"id": "b", "type": "video", "asset": "v"}))]}))
        .unwrap();
        scene
    }

    #[test]
    fn the_music_drops_for_speech_or_when_told_to() {
        let says = |clip: serde_json::Value, audio: serde_json::Value| {
            let scene = talking(&clip, &audio);
            scene.validate().unwrap();
            mix(&scene, &scene.sizes[0], "/a".as_ref()).facts().unwrap()
        };
        assert_eq!(says(json!({}), json!({})), "with sound");
        assert_eq!(
            says(json!({"speech": [[0.5, 1.5]]}), json!({})),
            "with sound, music at 20% 0.5–1.5 3–6s"
        );
        assert_eq!(
            says(json!({}), json!({"duck": 0.35})),
            "with sound, music at 35% 0–6s"
        );
        assert_eq!(
            says(json!({"speech": [[0.5, 1.5]]}), json!({"duck": false})),
            "with sound"
        );
        assert_eq!(
            says(json!({"trimStart": 40, "speech": [[0, 4]]}), json!({})),
            "with sound, music at 20% 3–6s, none of dana's speech is played"
        );
        assert_eq!(
            says(json!({"muted": true}), json!({"duck": true})),
            "with sound, music at 20% 3–6s"
        );
        // Saying nobody talks in one clip says nothing of the other.
        assert_eq!(says(json!({"speech": []}), json!({})), "with sound");
        assert_eq!(
            says(json!({"speech": []}), json!({"duck": true})),
            "with sound, music at 20% 3–6s"
        );
        assert_eq!(
            says(json!({"volume": 0}), json!({"duck": true})),
            "with sound, music at 20% 3–6s"
        );
    }

    #[test]
    fn only_the_first_drops_are_listed() {
        let music = Source {
            duck: 0.2,
            quiet: (0..10u8)
                .map(|i| (f32::from(i) * 2.0, f32::from(i) * 2.0 + 1.0))
                .collect(),
            ..heard(0.0, 0.0, 20.0, 1.0, false)
        };
        let mix = Mix {
            sources: vec![music],
            unheard: Vec::new(),
        };
        assert_eq!(
            mix.facts().unwrap(),
            "with sound, music at 20% 0–1 2–3 4–5 6–7 8–9 10–11 12–13 14–15s and 2 more"
        );
    }

    #[test]
    fn a_drop_ends_as_speech_starts_and_long_lists_are_split() {
        let filter = super::ducked(&[(0.0, 1.0), (4.0, 5.5)], 0.2);
        assert_eq!(
            filter,
            ",asetnsamples=n=256:p=0,volume='1-0.8*(clip(min((t-(-0.3))/0.3,(1.6-t)/0.6),0,1)\
             +clip(min((t-(3.7))/0.3,(6.1-t)/0.6),0,1))':eval=frame"
        );
        let many: Vec<(f32, f32)> = (0..120)
            .map(|i| (i as f32 * 3.0, i as f32 * 3.0 + 1.0))
            .collect();
        assert_eq!(super::ducked(&many, 0.2).matches(",volume=").count(), 3);
    }

    #[test]
    fn bad_speech_and_duck_say_how_to_write_them() {
        let e = |clip: serde_json::Value, audio: serde_json::Value| {
            talking(&clip, &audio).validate().unwrap_err()
        };
        assert!(
            e(json!({"speech": [[3, 1]]}), json!({})).starts_with("dana: speech is [[start, end]")
        );
        assert!(e(json!({"volume": -1}), json!({})).contains("volume are 0 or more"));
        assert_eq!(
            e(json!({}), json!({"duck": 3})),
            "audio: duck is the level under speech, 0 to 1"
        );
        // A size's own values are checked as the layer's are.
        for bad in [
            json!({"volume": -1}),
            json!({"speech": [[3, 1]]}),
            json!({"trimStart": -1}),
            json!({"playbackRate": 0}),
        ] {
            let e = e(json!({"media": {"a": bad}}), json!({}));
            assert!(e.starts_with("dana: "), "{bad}: {e}");
        }
    }
}
