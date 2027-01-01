//! ffmpeg's filters for a video's sounds: each trimmed, sped, leveled, faded
//! and delayed to its place, then mixed.

use std::fmt::Write;

use super::audio::{DOWN, Source, UP};
use crate::scene::Volume;

/// `volume` changes once per block of samples: small ones make ramps smooth.
const FINE: &str = ",asetnsamples=n=256:p=0";

/// The filters that drop a track to `duck` in `quiet`, which is in the
/// track's own seconds here.
pub(super) fn ducked(quiet: &[(f32, f32)], duck: f32) -> String {
    /// ffmpeg 5 refuses an expression much longer than 90 of these.
    const PER_FILTER: usize = 50;
    let ms = |v: f32| (v * 1000.0).round() / 1000.0;
    let mut out = FINE.to_owned();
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

/// The filters that follow `points` over time, which are in the sound's own
/// seconds here.
fn leveled(points: &[[f32; 2]]) -> String {
    let mut out = format!("{FINE},volume='{}", points.first().map_or(1.0, |p| p[1]));
    for w in points.windows(2) {
        let [[from, a], [to, b]] = [w[0], w[1]];
        // Points a hair apart may meet once moved: still no division by zero.
        let over = (to - from).max(0.001);
        let _ = write!(out, "+({})*clip((t-({from}))/{over},0,1)", b - a);
    }
    out.push_str("':eval=frame");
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
    // The video's time as the sound's own, which the filters before `atempo`
    // and `adelay` count in.
    let own = |t: f32| (t - s.offset) * s.speed;
    let played = own(s.until);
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
    match &s.volume {
        Volume::Level(1.0) => {}
        Volume::Level(v) => {
            let _ = write!(shape, ",volume={v}");
        }
        Volume::Points(p) => {
            let points: Vec<_> = p.iter().map(|[t, v]| [own(*t), *v]).collect();
            shape.push_str(&leveled(&points));
        }
    }
    if s.fade_in > 0.0 {
        let _ = write!(shape, ",afade=t=in:d={}", s.fade_in * s.speed);
    }
    if s.fade_out > 0.0 {
        let lasts = s.fade_out * s.speed;
        let from = (own(s.ends) - lasts).max(0.0);
        let _ = write!(shape, ",afade=t=out:st={from}:d={lasts}");
    }
    if !s.quiet.is_empty() {
        let quiet: Vec<_> = s.quiet.iter().map(|(a, b)| (own(*a), own(*b))).collect();
        shape.push_str(&ducked(&quiet, s.duck));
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
pub(super) fn tempo(speed: f32) -> String {
    let mut rest = speed.clamp(0.01, 100.0);
    let mut steps = Vec::new();
    while rest < 0.5 {
        steps.push("atempo=0.5".to_owned());
        rest /= 0.5;
    }
    steps.push(format!("atempo={rest}"));
    steps.join(",")
}
