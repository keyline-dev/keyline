//! Files downloaded before, so one that hasn't changed isn't downloaded
//! again: the bytes are an asset like any other, and `downloads/` in the
//! data directory holds a small record per URL. Records are named by the
//! URL's hash and never hold the URL: a signed link carries its secret.

use std::path::PathBuf;

use anyhow::Result;
use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};

use crate::store::{Store, sha256_hex, write_atomic};

/// Which version of a file a server gave, in the server's words.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Version {
    /// Hash of the address that gave it, after redirects.
    from: String,
    /// Its `ETag`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    /// Its `Last-Modified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modified: Option<String>,
}

impl Version {
    /// The version `url` gave with these headers.
    pub(super) fn new(url: &Url, etag: Option<String>, modified: Option<String>) -> Self {
        Version {
            from: place(url),
            etag,
            modified,
        }
    }

    /// The headers asking `url` for any version but this one. `None` when
    /// the server named no version, or another address gave it: a link that
    /// now leads to another file must get that file.
    pub(super) fn conditions(&self, url: &Url) -> Option<HeaderMap> {
        if self.from != place(url) {
            return None;
        }
        let headers: HeaderMap = [
            (IF_NONE_MATCH, &self.etag),
            (IF_MODIFIED_SINCE, &self.modified),
        ]
        .into_iter()
        .filter_map(|(name, v)| Some((name, HeaderValue::from_str(v.as_deref()?).ok()?)))
        .collect();
        (!headers.is_empty()).then_some(headers)
    }
}

/// Hash of `url` without its query: a redirect is often signed afresh each
/// time, and leads to the same file.
fn place(url: &Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    sha256_hex(url.as_str().as_bytes())
}

/// A URL's record.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The content's hash: its file in `assets/`.
    sha256: String,
    #[serde(flatten)]
    version: Version,
}

/// A file downloaded before.
pub(super) struct Saved {
    /// The version it is.
    pub(super) version: Version,
    /// The file.
    pub(super) bytes: Vec<u8>,
}

impl Saved {
    /// What `url` gave last time. `None` when it's new, or its record or
    /// file is missing or damaged.
    pub(super) fn load(store: &Store, url: &Url) -> Option<Self> {
        let record = std::fs::read(record_path(store, url)?).ok()?;
        let Record { sha256, version } = serde_json::from_slice(&record).ok()?;
        let bytes = std::fs::read(store.assets_dir().join(&sha256)).ok()?;
        (sha256_hex(&bytes) == sha256).then_some(Saved { version, bytes })
    }
}

/// Keeps what `url` gave for next time.
///
/// # Errors
/// I/O failure.
pub(super) fn keep(store: &Store, url: &Url, bytes: &[u8], version: Version) -> Result<()> {
    let (Some(dir), Some(path)) = (store.downloads_dir(), record_path(store, url)) else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    let sha256 = store.put_asset(bytes)?;
    write_atomic(&path, &serde_json::to_vec(&Record { sha256, version })?)
}

/// Makes `url` new again.
pub(super) fn forget(store: &Store, url: &Url) {
    if let Some(path) = record_path(store, url) {
        let _ = std::fs::remove_file(path); // usually there is none
    }
}

/// The record of `url`; `None` when `store` keeps none.
fn record_path(store: &Store, url: &Url) -> Option<PathBuf> {
    let name = sha256_hex(url.as_str().as_bytes());
    Some(store.downloads_dir()?.join(format!("{name}.json")))
}
