//! What one draw makes of the scene's files before it can draw: decoded
//! photos, rasterized SVGs, looks, sharpened photos and `auto` levels.
//!
//! The GPU is shared, so none of that may happen in a render's turn on it.
//! A GPU render first draws on a canvas that keeps nothing
//! ([`Ready::prepare`]), which makes exactly what the real draw will ask
//! for, whatever its layout and masks, and holds it until that's done.

use std::collections::HashMap;

use anyhow::Result;
use skia_safe::{Canvas, Image, utils::new_null_canvas};

use super::adjust::Levels;
use crate::photos::Made;
use crate::scene::Key;

/// Everything one draw has made so far.
#[derive(Default)]
pub(super) struct Ready {
    /// Photos and looks by asset id, and the clips' frames of this moment.
    pub(super) photos: HashMap<String, Image>,
    /// SVGs and sharpened photos, by asset id (an icon: its SVG).
    images: HashMap<(String, Made), Image>,
    /// `auto` levels by asset id and key settings; `None`: nothing to level.
    levels: HashMap<(String, Option<[u32; 3]>), Option<Levels>>,
    stage: Stage,
}

/// Where a draw gets what isn't made yet.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    /// It makes it as it goes.
    #[default]
    Drawing,
    /// It makes it, and draws nothing.
    Preparing,
    /// It's all made.
    Prepared,
}

impl Ready {
    /// For a draw with some photos already decoded, by asset id.
    pub(super) fn with(photos: HashMap<String, Image>) -> Self {
        Ready {
            photos,
            ..Ready::default()
        }
    }

    /// Everything `draw` needs, by running it without drawing.
    ///
    /// # Errors
    /// `draw`'s: a missing asset, say.
    pub(super) fn prepare(draw: impl FnOnce(&Canvas, &mut Ready) -> Result<()>) -> Result<Self> {
        let mut ready = Ready {
            stage: Stage::Preparing,
            ..Ready::default()
        };
        draw(&new_null_canvas(), &mut ready)?;
        ready.stage = Stage::Prepared;
        Ok(ready)
    }

    /// Whether what's drawn now is thrown away.
    pub(super) fn is_preparing(&self) -> bool {
        self.stage == Stage::Preparing
    }

    /// Keeps photo or look `name` for the rest of this draw.
    pub(super) fn keep(&mut self, name: &str, image: &Image) {
        self.load(image);
        self.photos.insert(name.to_owned(), image.clone());
    }

    /// Before a turn on the GPU, reads `image`'s pixels from disk if they
    /// aren't in memory: a mapped file's are otherwise read as they're used.
    fn load(&self, image: &Image) {
        if self.is_preparing()
            && let Some(pixels) = image.peek_pixels().and_then(|p| p.bytes())
        {
            // The smallest memory page there is; one byte brings all of it.
            pixels.iter().step_by(4096).for_each(|b| {
                std::hint::black_box(*b);
            });
        }
    }

    /// Called before anything slow is made. A miss here would stall every
    /// other GPU render, so it's a bug, though the picture is still right.
    pub(super) fn making(&self, what: &str) {
        debug_assert!(
            self.stage != Stage::Prepared,
            "{what} wasn't ready before the GPU's turn"
        );
    }

    /// The image `made` of `name`, from `make` the first time.
    ///
    /// # Errors
    /// `make`'s.
    pub(super) fn image(
        &mut self,
        name: &str,
        made: Made,
        make: impl FnOnce() -> Result<Image>,
    ) -> Result<Image> {
        let key = (name.to_owned(), made);
        if let Some(image) = self.images.get(&key) {
            return Ok(image.clone());
        }
        self.making(name);
        let image = make()?;
        self.load(&image);
        self.images.insert(key, image.clone());
        Ok(image)
    }

    /// The `auto` levels of photo `name` under `key`, from `measure` the
    /// first time.
    pub(super) fn levels(
        &mut self,
        name: &str,
        key: Option<&Key>,
        measure: impl FnOnce() -> Option<Levels>,
    ) -> Option<Levels> {
        let key = key.map(|k| [k.color.0, k.tolerance.to_bits(), k.softness.to_bits()]);
        let entry = (name.to_owned(), key);
        if let Some(levels) = self.levels.get(&entry) {
            return *levels;
        }
        self.making(name);
        let levels = measure();
        self.levels.insert(entry, levels);
        levels
    }
}
