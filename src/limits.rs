//! What one call may ask for, so a mistake (a size in the wrong unit, a
//! million rows) is an error and not a full machine.

use std::sync::OnceLock;
use std::time::Duration;

use crate::scene::{Scene, Size};
use crate::telemetry::{Coded as _, codes::ErrorCode};

/// The limits, from the command line; 0 means none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `--max-megapixels`: the biggest canvas.
    pub megapixels: u32,
    /// `--max-rows`: the most rows in one render.
    pub rows: usize,
    /// `--timeout`: the longest one render may take, seconds.
    pub timeout: u64,
}

impl Default for Limits {
    /// Past any real design: an A0 poster at 300 dpi is 139 megapixels.
    fn default() -> Self {
        Limits {
            megapixels: 150,
            rows: 1000,
            timeout: 3600,
        }
    }
}

static LIMITS: OnceLock<Limits> = OnceLock::new();

/// Sets the limits, once, at startup.
pub fn limit(limits: Limits) {
    let _ = LIMITS.set(limits);
}

/// The limits in force.
pub(crate) fn limits() -> &'static Limits {
    LIMITS.get_or_init(Limits::default)
}

impl Limits {
    /// Whether `sizes` may be drawn.
    ///
    /// # Errors
    /// The first canvas over the limit, and how to fix it.
    pub fn canvas<'a>(&self, sizes: impl IntoIterator<Item = &'a Size>) -> Result<(), String> {
        let most = f64::from(self.megapixels);
        let over = |s: &&Size| f64::from(s.width) * f64::from(s.height) > most * 1e6;
        match sizes.into_iter().find(over) {
            Some(s) if self.megapixels > 0 => Err(format!(
                "size {}: {}×{} is over the limit of {most} megapixels; make it smaller, or start keyline with a higher --max-megapixels",
                s.id, s.width, s.height
            ))
            .code(ErrorCode::OverLimit),
            _ => Ok(()),
        }
    }

    /// Whether one render may have `n` rows.
    ///
    /// # Errors
    /// Too many, and how to fix it.
    pub fn rows(&self, n: usize) -> Result<(), String> {
        if self.rows > 0 && n > self.rows {
            return Err(format!(
                "{n} rows is over the limit of {}; split them over several renders, or start keyline with a higher --max-rows",
                self.rows
            ))
            .code(ErrorCode::OverLimit);
        }
        Ok(())
    }

    /// How long a render may take, when there's a limit.
    pub fn time(&self) -> Option<Duration> {
        (self.timeout > 0).then(|| Duration::from_secs(self.timeout))
    }
}

/// [`Limits::canvas`] for every size of `scene`, with the limits in force.
pub(crate) fn canvas(scene: &Scene) -> Result<(), String> {
    limits().canvas(&scene.sizes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: f32, height: f32) -> Size {
        let size = serde_json::json!({"id": "a", "width": width, "height": height});
        serde_json::from_value(size).unwrap()
    }

    #[test]
    fn a_canvas_over_the_limit_says_how_to_fix_it() {
        let limits = Limits::default();
        assert_eq!(limits.canvas(&[size(9933.0, 14043.0)]), Ok(()), "A0");
        let e = limits
            .canvas(&[size(100.0, 100.0), size(1e6, 1e6)])
            .unwrap_err();
        assert!(
            e.contains("1000000×1000000 is over the limit of 150 megapixels"),
            "{e}"
        );
        assert!(e.contains("--max-megapixels"), "{e}");
    }

    #[test]
    fn rows_over_the_limit_say_how_to_fix_it() {
        let limits = Limits::default();
        assert_eq!(limits.rows(1000), Ok(()));
        let e = limits.rows(1001).unwrap_err();
        assert!(
            e.contains("1001 rows is over the limit of 1000") && e.contains("--max-rows"),
            "{e}"
        );
    }

    #[test]
    fn zero_is_no_limit() {
        let none = Limits {
            megapixels: 0,
            rows: 0,
            timeout: 0,
        };
        assert_eq!(none.canvas(&[size(1e6, 1e6)]), Ok(()));
        assert_eq!((none.rows(usize::MAX), none.time()), (Ok(()), None));
    }
}
