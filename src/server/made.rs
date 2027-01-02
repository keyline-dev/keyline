//! Files already rendered. One whose scene at that size, settings, fonts and
//! ffmpeg are the same as now is used again instead of drawn again, so an
//! edit for one size, or a second render, draws only what changed. Known
//! for as long as the process runs; keyline itself can't change meanwhile.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use moka::sync::Cache;

use super::draw::{Drawn, How};
use crate::scene::{Layer, Scene, Size};
use crate::store::{sha256_hex, write_shared};

/// Each a path and what the reply says, a few KB.
const MOST: u64 = 4096;

static MADE: LazyLock<Cache<String, Written>> = LazyLock::new(|| Cache::new(MOST));

/// A file on disk, and what the reply says about it.
#[derive(Clone)]
struct Written {
    path: PathBuf,
    sha256: String,
    note: String,
    report: String,
}

/// A file's bytes, just drawn or found.
pub(super) struct Made {
    key: String,
    sha256: String,
    /// Where it was found.
    found: Option<PathBuf>,
    pub(super) drawn: Drawn,
}

impl Made {
    /// `drawn`, for `key`.
    pub(super) fn new(key: String, drawn: Drawn) -> Self {
        Made {
            key,
            sha256: sha256_hex(&drawn.bytes),
            found: None,
            drawn,
        }
    }

    /// The file written for `key`, unless it was changed or removed since.
    pub(super) fn find(key: &str) -> Option<Self> {
        let Written {
            path,
            sha256,
            note,
            report,
        } = MADE.get(key)?;
        let bytes = std::fs::read(&path).ok()?;
        (sha256_hex(&bytes) == sha256).then(|| Made {
            key: key.to_owned(),
            sha256,
            found: Some(path),
            drawn: Drawn {
                bytes,
                note,
                report,
            },
        })
    }

    /// Writes it to `path`, unless that's where it was found.
    ///
    /// # Errors
    /// I/O failure.
    pub(super) fn write(self, path: &Path) -> anyhow::Result<()> {
        if self.found.as_deref() != Some(path) {
            write_shared(path, &self.drawn.bytes)?;
        }
        let written = Written {
            path: path.to_owned(),
            sha256: self.sha256,
            note: self.drawn.note,
            report: self.drawn.report,
        };
        MADE.insert(self.key, written);
        Ok(())
    }
}

/// Names everything that decides what a file of `sizes` of `scene` (resolved)
/// holds and what the reply says about it; `pages`: it's one PDF of them all.
pub(super) fn key(scene: &Scene, sizes: &[Size], pages: bool, how: &How) -> String {
    let How {
        format,
        quality,
        max_kb,
        time,
        sound,
        backend,
        assets,
    } = how;
    let mut all = format!("{pages} {format:?} {quality} {max_kb:?} {time:?} {sound} {backend:?} ");
    let _ = write!(all, "{} {:?}", crate::text::generation(), ffmpeg());
    for size in sizes {
        let mut scene = scene.for_size(size).into_owned();
        scene.version = 0;
        scene.sizes = vec![size.clone()];
        forget_other_sizes(&mut scene.layers);
        // Named by their contents, which the scene has; but one may be gone,
        // which drawing reports, or replaced under a name written by hand.
        for asset in scene.assets.values() {
            let _ = write!(all, "{:?} ", stamp(&assets.join(&asset.sha256)));
        }
        // Not as JSON, which leaves some fields out.
        let _ = write!(all, "{scene:?}");
    }
    sha256_hex(all.as_bytes())
}

/// Drops the changes layers have for sizes other than the one applied.
fn forget_other_sizes(layers: &mut [Layer]) {
    for l in layers {
        l.at.clear();
        if let Some(children) = l.kind.children_mut() {
            forget_other_sizes(children);
        }
    }
}

/// Which ffmpeg there is: another version is another file. Running it to ask
/// would take longer than many renders.
fn ffmpeg() -> Option<(PathBuf, Stamp)> {
    let program = crate::video::ffmpeg().ok()?.canonicalize().ok()?;
    let stamp = stamp(&program)?;
    Some((program, stamp))
}

/// A file's length and when it was written.
type Stamp = (u64, SystemTime);

/// `None` when there's no such file.
fn stamp(file: &Path) -> Option<Stamp> {
    let about = file.metadata().ok()?;
    Some((about.len(), about.modified().ok()?))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::gpu::Backend;
    use crate::render::Format;

    fn how() -> How {
        How {
            format: Format::Png,
            quality: 90,
            max_kb: None,
            time: None,
            sound: true,
            backend: Backend::Cpu,
            assets: PathBuf::new(),
        }
    }

    /// A scene of sizes `a` and `b`, its rectangle with `more` fields.
    fn scene(more: &Value) -> Scene {
        let mut rect =
            json!({"id": "r", "type": "rect", "width": 50, "height": 50, "fill": "#FF0000"});
        let fields = more.as_object().unwrap().clone();
        rect.as_object_mut().unwrap().extend(fields);
        serde_json::from_value(json!({
            "width": 100, "height": 100, "layers": [rect],
            "sizes": [{"id": "a", "width": 100, "height": 100}, {"id": "b", "width": 200, "height": 100}]
        }))
        .unwrap()
    }

    fn key_of(scene: &Scene, size: usize, how: &How) -> String {
        key(scene, &scene.sizes[size..=size], false, how)
    }

    #[test]
    fn a_change_for_one_size_leaves_the_others_as_they_were() {
        let (before, mut after) = (
            scene(&json!({})),
            scene(&json!({"media": {"b": {"width": 80}}})),
        );
        after.version = 7;
        assert_eq!(key_of(&before, 0, &how()), key_of(&after, 0, &how()));
        assert_ne!(key_of(&before, 1, &how()), key_of(&after, 1, &how()));
        // Another size's own measures don't matter either.
        after.sizes[1].width = 300.0;
        assert_eq!(key_of(&before, 0, &how()), key_of(&after, 0, &how()));
    }

    #[test]
    fn whatever_a_file_depends_on_makes_it_another() {
        let plain = scene(&json!({}));
        let was = key_of(&plain, 0, &how());
        assert_eq!(was, key_of(&plain, 0, &how()));
        let hows = [
            How {
                format: Format::Jpeg,
                ..how()
            },
            How {
                quality: 80,
                ..how()
            },
            How {
                max_kb: Some(100),
                ..how()
            },
            How {
                time: Some(1.0),
                ..how()
            },
            How {
                sound: false,
                ..how()
            },
            How {
                backend: Backend::Gpu,
                ..how()
            },
        ];
        for h in &hows {
            assert_ne!(was, key_of(&plain, 0, h));
        }
        let blue = scene(&json!({"fill": "#0000FF"}));
        assert_ne!(was, key_of(&blue, 0, &how()));
        // The same size as the one page of a PDF reads otherwise in the reply.
        assert_ne!(was, key(&plain, &plain.sizes[..1], true, &how()));
    }

    #[test]
    fn a_file_is_found_only_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a-v1.png");
        let drawn = || Drawn {
            bytes: b"pixels".to_vec(),
            note: " (1×1)".into(),
            report: "  r 0,0\n".into(),
        };
        let key = || dir.path().display().to_string();
        assert!(Made::find(&key()).is_none());
        Made::new(key(), drawn()).write(&path).unwrap();
        let found = Made::find(&key()).unwrap();
        assert_eq!(found.found.as_deref(), Some(&*path));
        assert_eq!(
            (found.drawn.note, found.drawn.report),
            (drawn().note, drawn().report)
        );
        // For a later version it's copied there, and found there next.
        let later = dir.path().join("a-v2.png");
        Made::find(&key()).unwrap().write(&later).unwrap();
        assert_eq!(std::fs::read(&later).unwrap(), b"pixels");
        // Of the same length, so only its contents tell.
        std::fs::write(&later, b"pixelz").unwrap();
        assert!(Made::find(&key()).is_none());
        Made::new(key(), drawn()).write(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(Made::find(&key()).is_none());
    }
}
