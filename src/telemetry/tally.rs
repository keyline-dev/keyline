//! What one call does, added up where it happens. The tally is the call's
//! task-local, so the code that decodes a photo needn't be told whose it is;
//! work that moves to another thread takes it along ([`carry`]). Without a
//! listener no call has one, and each of these is a failed lookup.

use std::cell::Cell;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::codes::{Correction, ErrorCode, Format, Hint, LayerType, Renderer, Tool, Warning};
use super::event::{CallFailed, EditFinished, Event, InputCorrected, RenderFinished};
use crate::scene::{Layer, Size};

tokio::task_local! {
    pub(super) static CALL: Arc<Tally>;
}

thread_local! {
    /// Time already given to stages inside the one being timed.
    static INSIDE: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    /// Input is being read again, so its corrections were counted before.
    static AGAIN: Cell<bool> = const { Cell::new(false) };
}

/// A part of a render that's timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Layout,
    Decode,
    Draw,
    Encode,
    /// For the GPU, or for a photo another thread decodes: nobody's work.
    Wait,
}

/// One call's tally.
#[derive(Default)]
pub(super) struct Tally(Mutex<Counts>);

#[derive(Clone, Copy, Default)]
struct Counts {
    /// By `Stage as usize`.
    stages: [Duration; 5],
    downloads: Duration,
    hits: u32,
    misses: u32,
    gpu: bool,
    cpu: bool,
    frames: u32,
    operations: u32,
    asked: Option<Asked>,
    warnings: [u32; Warning::ALL.len()],
    hints: [u32; Hint::ALL.len()],
    layers: [u32; LayerType::ALL.len()],
    corrections: Corrections,
    failed: Option<ErrorCode>,
}

/// Counts by `Correction as usize` (`Default` stops at 32 for arrays).
#[derive(Clone, Copy)]
struct Corrections([u32; Correction::ALL.len()]);

impl Default for Corrections {
    fn default() -> Self {
        Corrections([0; Correction::ALL.len()])
    }
}

/// What a render was asked for.
#[derive(Clone, Copy)]
struct Asked {
    format: Format,
    width: u32,
    height: u32,
    sizes: u32,
    rows: u32,
}

/// `n` as a count that stops at the largest there is.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn add(to: &mut u32, n: usize) {
    *to = to.saturating_add(count(n));
}

fn note(f: impl FnOnce(&mut Counts)) {
    let _ = CALL.try_with(|t| f(&mut t.0.lock().unwrap_or_else(PoisonError::into_inner)));
}

/// Whether a listener hears of this call.
pub(crate) fn recording() -> bool {
    CALL.try_with(|_| ()).is_ok()
}

/// `f` for another thread, still counted for this call.
pub(crate) fn carry<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let call = CALL.try_with(Arc::clone).ok();
    move || match call {
        Some(call) => CALL.sync_scope(call, f),
        None => f(),
    }
}

/// Times a stage until dropped, without the stages inside it.
#[must_use = "the stage ends when this drops"]
pub(crate) struct Timer(Option<(Stage, Instant, Duration)>);

pub(crate) fn stage(stage: Stage) -> Timer {
    Timer(recording().then(|| (stage, Instant::now(), INSIDE.take())))
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some((stage, started, outer)) = self.0 {
            let all = started.elapsed();
            let own = all.saturating_sub(INSIDE.replace(outer + all));
            note(|c| c.stages[stage as usize] += own);
        }
    }
}

/// Gives `time`, already measured, to `stage`, and takes it from the stage
/// around it.
pub(crate) fn took(stage: Stage, time: Duration) {
    INSIDE.set(INSIDE.get() + time);
    note(|c| c.stages[stage as usize] += time);
}

/// `work`, a download, whose time isn't the call's own.
pub(crate) async fn download<T>(work: impl Future<Output = T>) -> T {
    if !recording() {
        return work.await;
    }
    let started = Instant::now();
    let out = work.await;
    note(|c| c.downloads += started.elapsed());
    out
}

pub(crate) fn cache_hit() {
    note(|c| add(&mut c.hits, 1));
}

pub(crate) fn cache_miss() {
    note(|c| add(&mut c.misses, 1));
}

/// A file was drawn on the GPU, or not.
pub(crate) fn drawn_on(gpu: bool) {
    note(|c| *if gpu { &mut c.gpu } else { &mut c.cpu } = true);
}

pub(crate) fn frame_drawn() {
    note(|c| add(&mut c.frames, 1));
}

pub(crate) fn operations(n: usize) {
    note(|c| c.operations = count(n));
}

/// What this render draws.
pub(crate) fn asked(format: crate::render::Format, sizes: &[Size], rows: usize) {
    note(|c| {
        let area = |s: &&Size| s.width * s.height;
        let largest = sizes.iter().max_by(|a, b| area(a).total_cmp(&area(b)));
        let (width, height) = largest.map_or((0.0, 0.0), |s| (s.width, s.height));
        c.asked = Some(Asked {
            format: format.into(),
            width: width.round() as u32,
            height: height.round() as u32,
            sizes: count(sizes.len()),
            rows: count(rows),
        });
    });
}

pub(crate) fn warned(w: Warning) {
    note(|c| add(&mut c.warnings[w as usize], 1));
}

pub(crate) fn hinted(h: Hint, n: usize) {
    note(|c| add(&mut c.hints[h as usize], n));
}

/// `layers` were added, with their children.
pub(crate) fn layers_added<'a>(layers: impl IntoIterator<Item = &'a Layer>) {
    fn go<'a>(layers: impl IntoIterator<Item = &'a Layer>, to: &mut [u32]) {
        for l in layers {
            add(&mut to[LayerType::from(&l.kind) as usize], 1);
            go(l.kind.children().into_iter().flatten(), to);
        }
    }
    note(|c| go(layers, &mut c.layers));
}

pub(crate) fn corrected(x: Correction) {
    if !AGAIN.get() {
        note(|c| add(&mut c.corrections.0[x as usize], 1));
    }
}

/// `f`, which reads input that was read before: its corrections are known.
pub(crate) fn again<T>(f: impl FnOnce() -> T) -> T {
    /// Puts the flag back, also when `f` panics.
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            AGAIN.set(self.0);
        }
    }
    let _back = Back(AGAIN.replace(true));
    f()
}

/// An error's code, for the call it fails. The first one noted stays: it's
/// where the error was made, and those after it are on its way out.
pub(crate) fn failed(code: ErrorCode) {
    note(|c| {
        c.failed.get_or_insert(code);
    });
}

/// `f`, whose error the call gets over: a later one is why it fails.
pub(crate) fn tried<T>(f: impl FnOnce() -> T) -> T {
    let mut before = None;
    note(|c| before = c.failed);
    let out = f();
    note(|c| c.failed = before);
    out
}

/// Names an error's code without touching the error.
pub(crate) trait Coded {
    /// Notes `code` if this is an error that has none yet.
    fn code(self, code: ErrorCode) -> Self;
}

impl<T, E> Coded for Result<T, E> {
    fn code(self, code: ErrorCode) -> Self {
        if self.is_err() {
            failed(code);
        }
        self
    }
}

impl Tally {
    /// The events of a call of `tool` that took `time`.
    pub(super) fn events(&self, tool: Tool, time: Duration, ok: bool) -> Vec<Event> {
        let c = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let time = time.saturating_sub(c.downloads);
        let mut out = Vec::new();
        for (correction, &count) in Correction::ALL.iter().zip(&c.corrections.0) {
            if count > 0 {
                let correction = *correction;
                out.push(Event::InputCorrected(InputCorrected {
                    tool,
                    correction,
                    count,
                }));
            }
        }
        if !ok {
            // Every error of ours has a code by the time it's a reply: none
            // means the arguments were refused before the tool saw them.
            let error = c.failed.unwrap_or(ErrorCode::BadArguments);
            out.push(Event::CallFailed(CallFailed { tool, error }));
            return out;
        }
        match tool {
            Tool::SceneCreate | Tool::AssetAdd | Tool::LayerAdd | Tool::LayerUpdate => {
                out.push(Event::EditFinished(EditFinished {
                    tool,
                    operations: c.operations,
                    duration: time,
                    warnings: c.warnings,
                    hints: c.hints,
                    layers: c.layers,
                }));
            }
            // `--check` draws nothing, so nothing was asked for.
            Tool::Render => out.extend(c.asked.map(|asked| c.render(asked, time))),
            Tool::SceneDescribe | Tool::Status | Tool::Unknown => {}
        }
        out
    }
}

impl Counts {
    fn render(&self, asked: Asked, total: Duration) -> Event {
        let stage = |s: Stage| self.stages[s as usize];
        Event::RenderFinished(RenderFinished {
            format: asked.format,
            width: asked.width,
            height: asked.height,
            sizes: asked.sizes,
            rows: asked.rows,
            frames: self.frames,
            total,
            layout: stage(Stage::Layout),
            decode: stage(Stage::Decode),
            draw: stage(Stage::Draw),
            encode: stage(Stage::Encode),
            renderer: match (self.gpu, self.cpu) {
                (true, false) => Renderer::Gpu,
                (true, true) => Renderer::Mixed,
                (false, _) => Renderer::Cpu,
            },
            cache_hits: self.hits,
            cache_misses: self.misses,
        })
    }
}
