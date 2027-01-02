//! Where on the stack a CPU draw starts. Skia keeps what it reads for every
//! pixel there, and when that lies across two memory pages, a draw takes up
//! to four times as long. How deep the stack is depends only on how keyline
//! was compiled, so a whole release could be slow for no visible reason.

/// The biggest memory page of the systems keyline runs on (macOS's).
const PAGE: usize = 16 << 10;

/// `draw` from the top of a page, far from where that happens: it was
/// measured 9 to 11 KB into one, and nowhere else.
pub(super) fn from_the_top<T>(draw: impl FnOnce() -> T) -> T {
    below(0, draw)
}

/// Goes down the stack a frame at a time, and runs `draw` in the first one on
/// another page than the frame before, which was on page `last`.
#[inline(never)]
fn below<T>(last: usize, draw: impl FnOnce() -> T) -> T {
    let pad = [0_u8; 64];
    let page = std::hint::black_box(&pad).as_ptr().addr() / PAGE;
    let out = if page < last {
        draw()
    } else {
        below(page, draw)
    };
    // Still needed here, so the frames can't be merged into a loop.
    std::hint::black_box(&pad);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far below the top of its page a draw starts, `deep` frames down.
    fn start(deep: usize) -> usize {
        let pad = [0_u8; 400];
        let at = if deep == 0 {
            from_the_top(|| {
                let here = 0_u8;
                PAGE - (&raw const here).addr() % PAGE
            })
        } else {
            start(deep - 1)
        };
        std::hint::black_box(&pad);
        at
    }

    #[test]
    fn a_draw_starts_at_the_top_of_a_page_however_deep_the_stack_is() {
        for deep in 0..100 {
            let from_top = start(deep);
            assert!(from_top < 2048, "{from_top} bytes down, {deep} deep");
        }
    }
}
