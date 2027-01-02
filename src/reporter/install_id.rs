//! The install id: a random number that ties one installation's records
//! together. It's made the first time records are sent, and kept in the data
//! folder until the user deletes it.

use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::io::Write as _;
use std::path::Path;

/// The id's file, in the data folder.
const FILE: &str = "telemetry-id";

/// A random id. Only a number, so an edited file can't put words in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct InstallId(u128);

impl InstallId {
    /// What `--telemetry show` prints before there is one.
    pub(super) const NONE_YET: InstallId = InstallId(0);

    /// The id kept in `data`, if there is one.
    pub(super) fn read(data: &Path) -> Option<InstallId> {
        let text = std::fs::read_to_string(data.join(FILE)).ok()?;
        let id = u128::from_str_radix(&text.trim().replace('-', ""), 16).ok()?;
        Some(InstallId(id))
    }

    /// The id kept in `data`, made now if there's none. `None` when it can't
    /// be kept: an id that changes each time would say nothing.
    pub(super) fn read_or_make(data: &Path) -> Option<InstallId> {
        Self::read(data).or_else(|| {
            let mut file = tempfile::NamedTempFile::new_in(data).ok()?;
            writeln!(file, "{}", InstallId::random()).ok()?;
            // Another keyline may have made one just now: then it's that.
            let _ = file.persist_noclobber(data.join(FILE));
            Self::read(data)
        })
    }

    /// From the system's randomness, which seeds `RandomState`; marked as a
    /// random (version 4) UUID.
    fn random() -> InstallId {
        let half = || u128::from(RandomState::new().hash_one(()));
        let bits = (half() << 64) | half();
        InstallId(bits & !(0xf << 76) & !(0b11 << 62) | (4 << 76) | (0b10 << 62))
    }
}

impl fmt::Display for InstallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hex = format!("{:032x}", self.0);
        let (a, b, c, d, e) = (
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..],
        );
        write!(f, "{a}-{b}-{c}-{d}-{e}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_made_once_and_deleting_it_makes_another() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(InstallId::read(dir.path()), None);
        let first = InstallId::read_or_make(dir.path()).unwrap();
        assert_eq!(InstallId::read_or_make(dir.path()), Some(first));
        std::fs::remove_file(dir.path().join(FILE)).unwrap();
        let second = InstallId::read_or_make(dir.path()).unwrap();
        assert_ne!(first, second);
        let text = second.to_string();
        assert_eq!(text.len(), 36);
        assert_eq!(&text[14..15], "4", "{text}");
        assert!("89ab".contains(&text[19..20]), "{text}");
        // Nothing else is left in the data folder.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_edited_file_sends_no_words_and_no_folder_sends_no_id() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "Dana's laptop").unwrap();
        assert_eq!(InstallId::read_or_make(dir.path()), None);
        assert_eq!(InstallId::read_or_make(&dir.path().join("gone")), None);
    }
}
