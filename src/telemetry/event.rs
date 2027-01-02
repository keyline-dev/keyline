//! The events, and the one form they all leave in: a name and attributes.

use std::time::Duration;

use super::codes::{Code, Correction, ErrorCode, Format, Hint, LayerType, Renderer, Tool, Warning};

/// Something keyline finished.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// A render wrote its files.
    RenderFinished(RenderFinished),
    /// A call changed (or made) a design.
    EditFinished(EditFinished),
    /// One kind of guess was made at what a call's input meant.
    InputCorrected(InputCorrected),
    /// A call failed.
    CallFailed(CallFailed),
}

/// Of one successful render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderFinished {
    /// The files' format.
    pub format: Format,
    /// Width of the largest size drawn, px.
    pub width: u32,
    /// Its height, px.
    pub height: u32,
    /// How many sizes were drawn.
    pub sizes: u32,
    /// How many rows of tokens; 0 without rows.
    pub rows: u32,
    /// Frames of moving files drawn, all files together; 0 for stills.
    pub frames: u32,
    /// From the call to its reply, without downloads.
    pub total: Duration,
    /// Time laying out. This and the next three are added up over files and
    /// threads, so together they can be more than `total`.
    pub layout: Duration,
    /// Time decoding photos and clips.
    pub decode: Duration,
    /// Time drawing.
    pub draw: Duration,
    /// Time encoding; for video, how long ffmpeg ran.
    pub encode: Duration,
    /// What drew the files.
    pub renderer: Renderer,
    /// Photos found held in memory.
    pub cache_hits: u32,
    /// Photos that weren't.
    pub cache_misses: u32,
}

/// Of one successful edit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditFinished {
    /// Which tool made it.
    pub tool: Tool,
    /// Layers or ops in the call; 1 for a new scene or asset.
    pub operations: u32,
    /// From the call to its reply, without downloads.
    pub duration: Duration,
    /// Problems of the whole design after it, one per layer and size, by
    /// `Warning as usize`.
    pub warnings: [u32; Warning::ALL.len()],
    /// Hint lines, by `Hint as usize`.
    pub hints: [u32; Hint::ALL.len()],
    /// Layers added, children too, by `LayerType as usize`.
    pub layers: [u32; LayerType::ALL.len()],
}

/// Of one kind of guess in one call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputCorrected {
    /// The call's tool.
    pub tool: Tool,
    /// The guess.
    pub correction: Correction,
    /// How many times it was made.
    pub count: u32,
}

/// Of one failed call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CallFailed {
    /// The call's tool.
    pub tool: Tool,
    /// Why.
    pub error: ErrorCode,
}

/// An attribute's value: a number or a word from a fixed list, never text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// A count, or pixels.
    Int(u32),
    /// Milliseconds, to a tenth.
    Ms(f64),
    /// A word.
    Code(Code),
}

impl From<Duration> for Value {
    fn from(d: Duration) -> Self {
        Value::Ms((d.as_secs_f64() * 10_000.0).round() / 10.0)
    }
}

impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Value::Int(n)
    }
}

impl From<Code> for Value {
    fn from(c: Code) -> Self {
        Value::Code(c)
    }
}

impl Event {
    /// Every name [`Event::name`] gives.
    pub const NAMES: [&str; 4] = [
        "keyline.render.finished",
        "keyline.edit.finished",
        "keyline.input.corrected",
        "keyline.call.failed",
    ];

    /// The event's name.
    pub fn name(&self) -> &'static str {
        Self::NAMES[match self {
            Event::RenderFinished(_) => 0,
            Event::EditFinished(_) => 1,
            Event::InputCorrected(_) => 2,
            Event::CallFailed(_) => 3,
        }]
    }

    /// Everything the event holds, by name. Warnings, hints and layer types
    /// that didn't occur are left out.
    pub fn attributes(&self) -> Vec<(&'static str, Value)> {
        match *self {
            Event::RenderFinished(e) => vec![
                ("format", e.format.code().into()),
                ("width", e.width.into()),
                ("height", e.height.into()),
                ("sizes", e.sizes.into()),
                ("rows", e.rows.into()),
                ("frames", e.frames.into()),
                ("total_ms", e.total.into()),
                ("layout_ms", e.layout.into()),
                ("decode_ms", e.decode.into()),
                ("draw_ms", e.draw.into()),
                ("encode_ms", e.encode.into()),
                ("renderer", e.renderer.code().into()),
                ("cache_hits", e.cache_hits.into()),
                ("cache_misses", e.cache_misses.into()),
            ],
            Event::EditFinished(e) => {
                let mut out = vec![
                    ("tool", e.tool.code().into()),
                    ("operations", e.operations.into()),
                    ("duration_ms", e.duration.into()),
                ];
                let names = Warning::ALL.iter().map(|w| w.code());
                let names = names.chain(Hint::ALL.iter().map(|h| h.code()));
                let names = names.chain(LayerType::ALL.iter().map(|l| l.code()));
                let counts = e.warnings.iter().chain(&e.hints).chain(&e.layers);
                out.extend(
                    names
                        .zip(counts)
                        .filter(|(_, n)| **n > 0)
                        .map(|(name, n)| (name.as_str(), Value::Int(*n))),
                );
                out
            }
            Event::InputCorrected(e) => vec![
                ("tool", e.tool.code().into()),
                ("correction", e.correction.code().into()),
                ("count", e.count.into()),
            ],
            Event::CallFailed(e) => vec![
                ("tool", e.tool.code().into()),
                ("error", e.error.code().into()),
            ],
        }
    }
}
