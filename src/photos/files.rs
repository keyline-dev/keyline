//! Decoded pixels in files, one each, that every keyline process on the
//! machine maps into memory instead of decoding the image or copying it.
//!
//! A file is an image's pixels, then what they are: its color space, size,
//! row length, and formats, a checksum of those, and a mark. Once published
//! it's never written to again, since another process may have it mapped.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use skia_safe::{AlphaType, ColorSpace, ColorType, Data, Image, ImageInfo, images};

use super::{Held, Key, Made};
use crate::store::sha256_hex;

/// Smaller images stay in memory: a look's strip or an icon is made again
/// about as fast as its file is opened.
const SMALLEST: usize = 1 << 20;

/// The layout of the files, and what makes the pixels in them. The versions
/// are those in `Cargo.lock`, which a test compares.
const MADE_BY: &str = concat!(
    "layout 1, keyline ",
    env!("CARGO_PKG_VERSION"),
    ", skia-safe 0.153.3, resvg 0.48.1"
);

/// What the temporary files' names start with.
const UNFINISHED: &str = ".unfinished-";

/// Ends every file; a file cut short lacks it.
const MARK: [u8; 8] = *b"keyline\n";

/// The fixed part of a description: width, height, row bytes, color type,
/// alpha type and the color space's length, all `u32`; then the checksum and
/// the mark.
const TAIL: usize = 6 * 4 + 8 + MARK.len();

/// The formats a file may hold, each saved as its place here.
const COLORS: [ColorType; 7] = [
    ColorType::RGBA8888,
    ColorType::BGRA8888,
    ColorType::Gray8,
    ColorType::Alpha8,
    ColorType::RGBAF16,
    ColorType::RGBAF16Norm,
    ColorType::RGBA1010102,
];
const ALPHAS: [AlphaType; 3] = [AlphaType::Opaque, AlphaType::Premul, AlphaType::Unpremul];

/// The folder of pixel files.
pub(super) struct Files {
    dir: PathBuf,
    /// Ends each name: a short hash of [`MADE_BY`].
    made_by: String,
}

impl Files {
    pub(super) fn new(dir: PathBuf) -> Self {
        let mut made_by = sha256_hex(MADE_BY.as_bytes());
        made_by.truncate(8);
        Files { dir, made_by }
    }

    /// The name of `key`'s file: all that decides its pixels.
    fn path(&self, key: &Key) -> PathBuf {
        let made = match &key.made {
            Made::Decoded => "whole".to_owned(),
            Made::Raster(w, h) => format!("{w}x{h}"),
            Made::Sharpened { from, width, by } => {
                format!("sharp-{}x{}-{width:x}-{by:x}", from.0, from.1)
            }
        };
        let name = format!("{}-{made}-{}.pixels", key.sha256, self.made_by);
        self.dir.join(name)
    }

    /// `key`'s image, its pixels mapped from its file. `None` without a
    /// whole one; a damaged file is deleted.
    pub(super) fn open(&self, key: &Key) -> Option<Held> {
        let path = self.path(key);
        let file = Data::from_filename(&path)?;
        let Some(image) = image_of(file.clone()) else {
            drop(file);
            let _ = std::fs::remove_file(path);
            return None;
        };
        Some(Held {
            image,
            file: Some(file),
        })
    }

    /// Writes `image` to `key`'s file and returns it mapped from there.
    /// `None` when it's too small to be worth a file, or can't be kept: then
    /// it's drawn from memory.
    pub(super) fn put(&self, key: &Key, image: &Image) -> Option<Held> {
        if image.image_info().compute_min_byte_size() < SMALLEST {
            return None;
        }
        let path = self.path(key);
        // Another process may have published it first; its file is as good,
        // and on Windows can't be replaced while it's mapped.
        let _ = self.write(&path, image);
        self.open(key)
    }

    fn write(&self, path: &Path, image: &Image) -> Result<()> {
        let pixmap = image.peek_pixels().context("no pixels in memory")?;
        let pixels = pixmap.bytes().context("no pixels")?;
        let about = description(image.image_info(), pixmap.row_bytes())?;
        std::fs::create_dir_all(&self.dir)?;
        let mut file = tempfile::Builder::new()
            .prefix(UNFINISHED)
            .tempfile_in(&self.dir)?;
        file.write_all(pixels)?;
        file.write_all(&about)?;
        let file = file.persist(path)?;
        flush_later(file);
        Ok(())
    }
}

/// Puts `file` on the disk itself in the background. After a power cut it
/// could otherwise have its full length and mark, but not all its pixels.
fn flush_later(file: File) {
    std::thread::spawn(move || {
        let _ = file.sync_all();
    });
}

/// What follows the pixels of an image like `info`.
fn description(info: &ImageInfo, row_bytes: usize) -> Result<Vec<u8>> {
    let space = info.color_space().map(|s| s.serialize());
    let space = space.as_ref().map_or(&[][..], |s| s.as_bytes());
    let color = COLORS.iter().position(|c| *c == info.color_type());
    let alpha = ALPHAS.iter().position(|a| *a == info.alpha_type());
    let mut out = space.to_vec();
    for n in [
        usize::try_from(info.width())?,
        usize::try_from(info.height())?,
        row_bytes,
        color.context("an unusual color type")?,
        alpha.context("an unusual alpha type")?,
        space.len(),
    ] {
        out.extend(u32::try_from(n)?.to_le_bytes());
    }
    let sum = checksum(&out);
    out.extend(sum);
    out.extend(MARK);
    Ok(out)
}

fn checksum(about: &[u8]) -> [u8; 8] {
    let mut sum = [0; 8];
    sum.copy_from_slice(&sha256_hex(about).as_bytes()[..8]);
    sum
}

/// The image in a pixel file's `data`, which starts with its pixels, so
/// they're used where they are.
fn image_of(data: Data) -> Option<Image> {
    let bytes = data.as_bytes();
    let (rest, tail) = bytes.split_at_checked(bytes.len().checked_sub(TAIL)?)?;
    let (numbers, tail) = tail.split_at(6 * 4);
    if tail[8..] != MARK {
        return None;
    }
    let mut numbers = numbers
        .as_chunks::<4>()
        .0
        .iter()
        .map(|n| u32::from_le_bytes(*n) as usize);
    let mut next = || numbers.next();
    let (width, height, row_bytes) = (next()?, next()?, next()?);
    let (color, alpha) = (*COLORS.get(next()?)?, *ALPHAS.get(next()?)?);
    let (pixels, space) = rest.split_at_checked(rest.len().checked_sub(next()?)?)?;
    let about = &bytes[pixels.len()..bytes.len() - 8 - MARK.len()];
    if checksum(about) != tail[..8] {
        return None;
    }
    let space = (!space.is_empty()).then(|| ColorSpace::deserialize(Data::new_copy(space)));
    let size = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
    let info = ImageInfo::new(size, color, alpha, space);
    if !info.valid_row_bytes(row_bytes) || info.compute_byte_size(row_bytes) != pixels.len() {
        return None;
    }
    images::raster_from_data(&info, data, row_bytes)
}

#[cfg(test)]
mod tests;
