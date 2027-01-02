//! Events about what keyline did: how long renders take, what gets used,
//! and where agents go wrong. The library only tells them to the listener
//! the program registers; it never saves or sends anything, and without a
//! listener nothing is counted.
//!
//! Events hold numbers and words from fixed lists ([`codes`]), never text.

pub mod codes;
mod event;
mod tally;
#[cfg(test)]
mod tests;

use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub use event::{CallFailed, EditFinished, Event, InputCorrected, RenderFinished, Value};
pub(crate) use tally::{
    Coded, Stage, again, asked, cache_hit, cache_miss, carry, corrected, download, drawn_on,
    failed, frame_drawn, hinted, layers_added, operations, recording, stage, took, tried, warned,
};

use codes::Tool;

type Listener = Box<dyn Fn(Event) + Send + Sync>;

static LISTENER: OnceLock<Listener> = OnceLock::new();

/// Calls `listener` with every event from now on. Once per process: a later
/// one is ignored, and `false` says so.
///
/// It runs inside the tool call it tells about, just before the reply, so it
/// must be quick and not panic: put the event in a queue.
///
/// ```
/// keyline_mcp::telemetry::listen(|event| {
///     println!("{} {:?}", event.name(), event.attributes());
/// });
/// ```
pub fn listen(listener: impl Fn(Event) + Send + Sync + 'static) -> bool {
    LISTENER.set(Box::new(listener)).is_ok()
}

/// Runs `work`, a call of `tool`, and tells the listener what came of it;
/// `ok` is whether the call succeeded.
pub(crate) async fn call<T>(
    tool: Tool,
    work: impl Future<Output = T>,
    ok: impl FnOnce(&T) -> bool,
) -> T {
    let Some(listener) = LISTENER.get() else {
        return work.await;
    };
    let tally = Arc::<tally::Tally>::default();
    let started = Instant::now();
    let out = tally::CALL.scope(Arc::clone(&tally), work).await;
    for event in tally.events(tool, started.elapsed(), ok(&out)) {
        listener(event);
    }
    out
}
