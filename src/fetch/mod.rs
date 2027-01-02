//! Downloads assets from public http(s) URLs. Blocks `file://`, localhost and
//! private networks, and re-checks every redirect hop. A `data:` URL is
//! decoded in place. A file downloaded before is asked for again only if it
//! changed ([`saved`]).

mod saved;
#[cfg(test)]
mod tests;

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{ETAG, HeaderMap, HeaderName, LAST_MODIFIED, LOCATION};
use reqwest::{StatusCode, Url};

use crate::store::Store;
use crate::telemetry::{self, Coded as _, codes::ErrorCode};
use saved::{Saved, Version};

/// Largest asset accepted from a URL or base64, bytes.
pub const MAX_ASSET_BYTES: usize = 50 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// Why a download failed.
enum Failed {
    /// No answer, or the server's own failure (5xx): a saved copy will do.
    Unreachable(anyhow::Error),
    /// The URL, its address or the answer rules the file out.
    Refused(anyhow::Error),
}

impl From<anyhow::Error> for Failed {
    fn from(e: anyhow::Error) -> Self {
        Failed::Refused(e)
    }
}

/// What came back for a URL.
enum Reply {
    /// The file, and which version of it this is.
    File(Vec<u8>, Version),
    /// The version asked about is still the current one.
    Unchanged,
}

/// A file from a URL.
#[derive(Debug)]
pub struct Fetched {
    /// The file.
    pub bytes: Vec<u8>,
    /// For the agent, when the server couldn't give the file and the copy
    /// kept from before stands in: it may be out of date.
    pub note: Option<String>,
}

impl Fetched {
    /// A file as it is now.
    pub fn new(bytes: Vec<u8>) -> Self {
        Fetched { bytes, note: None }
    }
}

/// The file at a public http(s) URL, re-checking every redirect hop, or the
/// bytes of a `data:` URL. A file `store` has from before is downloaded
/// again only if it changed, and stands in while its server is down.
///
/// # Errors
/// Non-http(s) or non-public URLs, HTTP errors, oversized bodies, too many redirects.
pub async fn fetch(url: &str, store: &Store) -> Result<Fetched> {
    let file = telemetry::download(fetch_checked(url, store, public_addr)).await;
    file.code(ErrorCode::DownloadFailed)
}

/// [`fetch`], with `check` giving the address each hop may connect to:
/// always [`public_addr`] outside this module's tests.
async fn fetch_checked(
    url: &str,
    store: &Store,
    check: impl AsyncFn(&Url) -> Result<SocketAddr, Failed>,
) -> Result<Fetched> {
    if let Some(data) = url.strip_prefix("data:") {
        return data_url(data).map(Fetched::new).code(ErrorCode::BadAsset);
    }
    let url = Url::parse(url)
        .context("bad URL")
        .code(ErrorCode::UrlRefused)?;
    let saved = Saved::load(store, &url);
    let failed = |e: anyhow::Error| format!("can't fetch {}: {e:#}", shown(&url));
    let fix = "check the url, or add the file by path";
    match (
        download(&url, saved.as_ref().map(|s| &s.version), check).await,
        saved,
    ) {
        (Ok(Reply::File(bytes, version)), _) => {
            // A copy that can't be kept only costs the next download.
            let _ = saved::keep(store, &url, &bytes, version);
            Ok(Fetched::new(bytes))
        }
        (Ok(Reply::Unchanged), Some(s)) => Ok(Fetched::new(s.bytes)),
        (Err(Failed::Unreachable(e)), Some(s)) => Ok(Fetched {
            bytes: s.bytes,
            note: Some(format!(
                "note: {}; used the copy kept from before, which may be out of date",
                failed(e)
            )),
        }),
        (Ok(Reply::Unchanged), None) => bail!("HTTP {}", StatusCode::NOT_MODIFIED),
        (Err(Failed::Unreachable(e)), None) => bail!("{}; {fix}", failed(e)),
        (Err(Failed::Refused(e)), _) => {
            // Its owner took it down, say: no copy stands in from now on.
            saved::forget(store, &url);
            bail!("{}; {fix}", failed(e))
        }
    }
}

/// Requests `url`, following redirects, each hop's address checked and
/// pinned. With `known`, asks only for a version other than that one.
async fn download(
    url: &Url,
    known: Option<&Version>,
    check: impl AsyncFn(&Url) -> Result<SocketAddr, Failed>,
) -> Result<Reply, Failed> {
    let lost = |e: reqwest::Error| Failed::Unreachable(e.without_url().into());
    let mut url = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let addr = check(&url).await?;
        let host = url.host_str().unwrap_or_default().to_owned();
        // Pin the checked address so DNS can't change between check and connect.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve(&host, addr)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .context("can't set up the download")?;
        let asked = known.and_then(|v| v.conditions(&url));
        let conditional = asked.is_some();
        let mut resp = client
            .get(url.clone())
            .headers(asked.unwrap_or_default())
            .send()
            .await
            .map_err(lost)?;
        let status = resp.status();
        if conditional && status == StatusCode::NOT_MODIFIED {
            return Ok(Reply::Unchanged);
        }
        if status.is_redirection() {
            let loc = header(resp.headers(), &LOCATION)
                .ok_or_else(|| anyhow!("redirect without Location"))?;
            url = url.join(&loc).map_err(anyhow::Error::from)?;
            continue;
        }
        if status.is_server_error() {
            return Err(Failed::Unreachable(anyhow!("HTTP {status}")));
        }
        if !status.is_success() {
            return Err(anyhow!("HTTP {status}").into());
        }
        let too_big = || {
            telemetry::failed(ErrorCode::AssetTooLarge);
            anyhow!("asset larger than {} MB", MAX_ASSET_BYTES >> 20)
        };
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_ASSET_BYTES as u64)
        {
            return Err(too_big().into());
        }
        let version = Version::new(
            &url,
            header(resp.headers(), &ETAG),
            header(resp.headers(), &LAST_MODIFIED),
        );
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(lost)? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_ASSET_BYTES {
                return Err(too_big().into());
            }
        }
        return Ok(Reply::File(body, version));
    }
    Err(anyhow!("too many redirects").into())
}

/// `url` as a message names it: without its query or password, which may be
/// secret.
fn shown(url: &Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_password(None); // only a URL without a host refuses
    let _ = url.set_username("");
    url.into()
}

/// A header's text, if it has one.
fn header(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    Some(headers.get(name)?.to_str().ok()?.to_owned())
}

/// The bytes of a `data:` URL (after `data:`): base64, or percent-encoded
/// text such as an inline SVG.
fn data_url(data: &str) -> Result<Vec<u8>> {
    use base64::Engine as _;
    let (meta, body) = data
        .split_once(',')
        .ok_or_else(|| anyhow!("data: URL needs a comma before its data"))?;
    let bytes = if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(body.trim())
            .context("bad base64 in data: URL")?
    } else {
        // A stray `%` stays as it is, and so does `#`: inline SVGs often
        // carry an unescaped `fill="#fff"`.
        percent_encoding::percent_decode_str(body).collect()
    };
    if bytes.len() > MAX_ASSET_BYTES {
        telemetry::failed(ErrorCode::AssetTooLarge);
        bail!("asset larger than {} MB", MAX_ASSET_BYTES >> 20);
    }
    Ok(bytes)
}

/// Resolves the URL's host and returns an address only if it's public.
async fn public_addr(url: &Url) -> Result<SocketAddr, Failed> {
    if !matches!(url.scheme(), "http" | "https") {
        telemetry::failed(ErrorCode::UrlRefused);
        return Err(anyhow!("only http(s) URLs are allowed").into());
    }
    let host = url.host_str().ok_or_else(|| anyhow!("URL has no host"))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
        .await
        .with_context(|| format!("can't resolve {host}"))
        .map_err(Failed::Unreachable)?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !is_public(a.ip())) {
        telemetry::failed(ErrorCode::UrlRefused);
        return Err(anyhow!("{host} is not a public address").into());
    }
    Ok(addrs[0])
}

fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT
                || (a == 198 && (18..20).contains(&b))) // benchmarking
        }
        IpAddr::V6(v6) => {
            // Ranges that carry an IPv4 address are judged by that address.
            let o = v6.octets();
            let embedded = match v6.segments() {
                // NAT64, and IPv4-compatible (which covers :: and ::1).
                [0x64, 0xff9b, 0, 0, 0, 0, _, _] | [0, 0, 0, 0, 0, 0, _, _] => {
                    Some([o[12], o[13], o[14], o[15]])
                }
                [0x64, 0xff9b, ..] => return false, // local-use NAT64
                [0x2002, ..] => Some([o[2], o[3], o[4], o[5]]), // 6to4
                _ => None,
            };
            if let Some(v4) = embedded {
                return is_public(IpAddr::from(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00 // unique local
                || (first & 0xffc0) == 0xfe80) // link-local
        }
    }
}
