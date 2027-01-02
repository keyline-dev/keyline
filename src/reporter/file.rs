//! Records in a file on this machine, a line each.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// How big the file gets before it's set aside.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

pub(super) struct File {
    path: PathBuf,
    max: u64,
}

impl File {
    /// The file at `path`, made if there's none.
    pub(super) fn open(path: &Path) -> Result<File> {
        let about = || format!("--telemetry file:{}", path.display());
        // Opening a pipe would wait for its reader.
        if path.exists() && !path.is_file() {
            bail!("{}: not a file", about());
        }
        let file = File {
            path: path.to_owned(),
            max: MAX_BYTES,
        };
        file.append("").with_context(about)?;
        Ok(file)
    }

    /// Adds `lines`. A full disk loses them: telemetry never gets in the way.
    pub(super) fn add(&self, lines: &str) {
        let size = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        if size > 0 && size + lines.len() as u64 > self.max {
            let mut old = self.path.clone().into_os_string();
            old.push(".1");
            // ponytail: two processes that fill it at once may both rename,
            // and lose the older half; give each its own file if it matters.
            if std::fs::rename(&self.path, old).is_err() {
                return;
            }
        }
        let _ = self.append(lines);
    }

    /// In one write, so lines of other keyline processes don't mix in.
    fn append(&self, lines: &str) -> std::io::Result<()> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(lines.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_file_is_set_aside_and_replaces_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut file = File::open(&path).unwrap();
        file.max = 10;
        for line in ["first\n", "second\n", "third\n", "4\n"] {
            file.add(line);
        }
        let read = |name| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read("t.jsonl"), "third\n4\n");
        assert_eq!(read("t.jsonl.1"), "second\n");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_path_that_cant_hold_a_file_is_refused_at_the_start() {
        let dir = tempfile::tempdir().unwrap();
        assert!(File::open(dir.path()).is_err());
        assert!(File::open(&dir.path().join("no/folder.jsonl")).is_err());
    }
}
