//! The sound of a video: the scene's tracks (music, voiceover, effects) and
//! each clip's own sound, timed with the clip. A clip in a shot is heard only
//! during its shot. A track drops while somebody talks in a clip or in
//! another track. `filters` turns the result into ffmpeg's arguments.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::anim::shots;
use crate::layout::layout;
use crate::scene::{Clip, DUCK, Kind, Scene, Size, Soundtrack, Volume};

/// Seconds a track takes to drop: it's down as the talking starts.
pub(super) const DOWN: f32 = 0.3;
/// Seconds it takes to come back after the talking ends.
pub(super) const UP: f32 = 0.6;

/// A track or a clip whose sound the video carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// What the reply calls it: a track's asset, or `music` for the only one;
    /// a clip's layer.
    pub name: String,
    /// The sound's file.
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
    /// Loudness, 1 as recorded; its points are in the video's time.
    pub volume: Volume,
    /// Seconds rising from silence at its start.
    pub fade_in: f32,
    /// Seconds falling to silence before `ends`.
    pub fade_out: f32,
    /// Where its fade-out ends: where it's last heard in the video.
    pub ends: f32,
    /// Its level in `quiet`, as a share of `volume`.
    pub duck: f32,
    /// When it drops to `duck`: `(from, to)` in the video, apart by more
    /// than the drop and the return take.
    pub quiet: Vec<(f32, f32)>,
}

/// What a video's sound is made of.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mix {
    /// The scene's tracks, then each clip heard.
    pub sources: Vec<Source>,
    /// What plays none of its `speech`, as it's trimmed and timed: likely
    /// given in the video's time.
    pub unheard: Vec<String>,
    /// Tracks that start after the video ends, or past their own end.
    pub silent: Vec<String>,
}

impl Mix {
    /// What the render reply says of the sound: the agent can't hear it.
    /// `None` when there's none.
    pub fn facts(&self) -> Option<String> {
        const SHOWN: usize = 8;
        if self.sources.is_empty() && self.silent.is_empty() {
            return None;
        }
        let mut out = if self.sources.is_empty() {
            "no sound".to_owned()
        } else {
            "with sound".to_owned()
        };
        let tenth = |v: f32| (v * 10.0).round() / 10.0;
        for s in self.sources.iter().filter(|s| !s.quiet.is_empty()) {
            let _ = write!(out, ", {} at {}%", s.name, (s.duck * 100.0).round());
            for (a, b) in s.quiet.iter().take(SHOWN) {
                let _ = write!(out, " {}–{}", tenth(*a), tenth(*b));
            }
            out.push('s');
            if s.quiet.len() > SHOWN {
                let _ = write!(out, " and {} more", s.quiet.len() - SHOWN);
            }
        }
        for id in &self.unheard {
            let _ = write!(out, ", none of {id}'s speech is played");
        }
        for id in &self.silent {
            let _ = write!(out, ", {id} isn't heard");
        }
        Some(out)
    }
}

/// The scene's tracks, then the clips drawn at `size` with sound that isn't
/// turned off, in layer order.
pub fn mix(scene: &Scene, size: &Size, assets_dir: &Path) -> Mix {
    let mut sized = scene.for_size(size).into_owned();
    // Shots show in their time, whatever `hidden` says at rest.
    for l in sized.layers.iter_mut().filter(|l| l.time.shot.is_some()) {
        l.hidden = false;
    }
    let scene = &sized;
    let length = shots::length(scene).unwrap_or(0.0);
    let mut out = Mix::default();
    // When somebody talks, and in which track (none: in a clip).
    let mut voices: Vec<(Option<usize>, (f32, f32))> = Vec::new();
    let mut told = false;
    // The track each of the first sources plays.
    let mut tracks: Vec<&Soundtrack> = Vec::with_capacity(scene.audio.len());
    for t in &scene.audio {
        let Some(a) = scene.assets.get(&t.asset) else {
            continue;
        };
        let file = assets_dir.join(&a.sha256);
        let source = track(t, scene.audio.len() == 1, length, a.clip, file);
        if source.ends <= source.offset {
            out.silent.push(t.asset.clone());
            continue;
        }
        if let (Some(speech), Some(clip)) = (&t.speech, a.clip)
            && !speech.is_empty()
        {
            told = true;
            let spans = spoken(&source, clip.duration, Some(speech));
            if spans.is_empty() {
                out.unheard.push(t.asset.clone());
            }
            let by = Some(out.sources.len());
            voices.extend(spans.into_iter().map(|s| (by, s)));
        }
        out.sources.push(source);
        tracks.push(t);
    }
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
                fade_in,
                fade_out,
                speech,
                ..
            } = &p.layer.kind
                && let Some(a) = scene.assets.get(asset)
                && let Some(clip) = a.clip.filter(|c| c.audio)
                // A clip that starts after its shot ends is never heard.
                && base + delay < until
            {
                let offset = base + delay;
                let source = Source {
                    name: p.layer.id.clone(),
                    file: assets_dir.join(&a.sha256),
                    start: *start,
                    offset,
                    until,
                    speed: *speed,
                    looping: *looping,
                    volume: later(volume, base),
                    fade_in: *fade_in,
                    fade_out: *fade_out,
                    ends: if *looping {
                        until
                    } else {
                        until.min(offset + (clip.duration - start).max(0.0) / speed)
                    },
                    duck: 1.0,
                    quiet: Vec::new(),
                };
                if !tracks.is_empty() {
                    let talks = speech.as_ref().is_some_and(|s| !s.is_empty());
                    told |= talks;
                    let spans = spoken(&source, clip.duration, speech.as_deref());
                    if spans.is_empty() && talks {
                        out.unheard.push(p.layer.id.clone());
                    }
                    voices.extend(spans.into_iter().map(|s| (None, s)));
                }
                out.sources.push(source);
            }
        });
    }
    for (i, (t, source)) in tracks.iter().zip(&mut out.sources).enumerate() {
        let talks = t.speech.as_ref().is_some_and(|s| !s.is_empty());
        let duck = t.duck.unwrap_or(if told && !talks { DUCK } else { 1.0 });
        if duck < 1.0 {
            source.duck = duck;
            source.quiet = merged(
                voices
                    .iter()
                    // Its own voice doesn't drop it.
                    .filter(|(by, _)| *by != Some(i))
                    .map(|(_, span)| span)
                    // Only what it's playing under.
                    .filter(|(from, to)| from - DOWN < source.ends && to + UP > source.offset)
                    .copied()
                    .collect(),
            );
        }
    }
    out
}

/// The scene's track `t` in a video `length` long; `only` when it has no
/// other.
fn track(t: &Soundtrack, only: bool, length: f32, clip: Option<Clip>, file: PathBuf) -> Source {
    let until = t.trim_end.map_or(length, |end| {
        length.min(t.delay + (end - t.trim_start).max(0.0))
    });
    // Music on its own fades out with the video, however long it is.
    let ends = if only && t.delay == 0.0 && t.trim_end.is_none() {
        until
    } else {
        let left = clip.map_or(0.0, |c| (c.duration - t.trim_start).max(0.0));
        until.min(t.delay + left)
    };
    Source {
        name: if only {
            "music".to_owned()
        } else {
            t.asset.clone()
        },
        file,
        start: t.trim_start,
        offset: t.delay,
        until,
        speed: 1.0,
        looping: false,
        volume: t.volume.clone(),
        fade_in: t.fade_in,
        fade_out: t.fade_out,
        ends,
        duck: 1.0,
        quiet: Vec::new(),
    }
}

/// `v` with its points `by` seconds later: a shot's time as the video's.
fn later(v: &Volume, by: f32) -> Volume {
    match v {
        Volume::Level(l) => Volume::Level(*l),
        Volume::Points(p) => Volume::Points(p.iter().map(|[t, l]| [t + by, *l]).collect()),
    }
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
        return if s.volume.is_silent() {
            Vec::new()
        } else {
            vec![(s.offset, end)]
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

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
