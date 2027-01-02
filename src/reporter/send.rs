//! Batches as POSTs to an OTLP server.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url, redirect};

use super::install_id::InstallId;
use super::otlp::{self, Stamped};

/// How long a server may take to answer.
const TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Before the one retry, when the server names no time.
const RETRY: Duration = Duration::from_secs(1);
/// The longest time a server can name and still get the batch.
const LONGEST_RETRY: Duration = Duration::from_secs(60);

pub(super) struct Sender {
    client: Client,
    to: Url,
    /// Where the install id is.
    data: PathBuf,
    /// The user was told that sending fails.
    told: bool,
}

/// Why a batch didn't arrive.
struct Failed {
    why: String,
    /// When another try may help, and how long until then.
    retry: Option<Duration>,
}

impl Sender {
    /// Sends to `address`, with the header in `header_file`.
    pub(super) fn new(address: &Url, header_file: Option<&Path>, data: PathBuf) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(file) = header_file {
            let (name, value) = header(file)?;
            headers.insert(name, value);
        }
        // A redirect could lead the header and the records to another host.
        let mut client = Client::builder()
            .redirect(redirect::Policy::none())
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT);
        // Plain http is for this machine only, so not for a proxy either.
        if address.scheme() == "http" {
            client = client.no_proxy();
        }
        let mut to = address.clone();
        to.set_path(&format!("{}/v1/logs", address.path().trim_end_matches('/')));
        Ok(Sender {
            client: client.build().context("can't set up --telemetry")?,
            to,
            data,
            told: false,
        })
    }

    /// The address records are posted to.
    pub(super) fn to(&self) -> &Url {
        &self.to
    }

    /// Sends `batch`, trying twice at most; then it's dropped.
    pub(super) async fn send(&mut self, batch: &[Stamped]) {
        let id = InstallId::read_or_make(&self.data);
        let Ok(body) = otlp::request(batch, id) else {
            return;
        };
        let mut sent = self.post(body.clone()).await;
        // ponytail: one fixed delay without jitter; a single retry can't
        // pile up on a server.
        if let Err(Failed { retry: Some(t), .. }) = sent {
            tokio::time::sleep(t).await;
            sent = self.post(body).await;
        }
        if let Err(Failed { why, .. }) = sent
            && !self.told
        {
            self.told = true;
            let _ = writeln!(
                std::io::stderr(),
                "keyline: can't send telemetry to {}: {why}; keyline works without it",
                self.to
            );
        }
    }

    async fn post(&self, body: String) -> Result<(), Failed> {
        let sent = self.client.post(self.to.clone()).body(body).send().await;
        let reply = sent.map_err(|e| Failed {
            why: if e.is_timeout() {
                "no answer in time".to_owned()
            } else {
                "no connection".to_owned()
            },
            retry: Some(RETRY),
        })?;
        let status = reply.status();
        if status.is_success() {
            return Ok(());
        }
        Err(Failed {
            why: format!("HTTP {status}"),
            retry: retryable(status)
                .then(|| retry_after(reply.headers()))
                .flatten(),
        })
    }
}

/// Whether OTLP lets a request that got `status` be sent again.
fn retryable(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504)
}

/// How long to wait before trying again: what `Retry-After` asks, in seconds.
/// `None`, no retry, for a longer wait than is worth keeping a batch for.
// ponytail: a Retry-After given as a date isn't read, so it means no retry
// too; parse it if a collector turns out to send dates.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let Some(value) = headers.get(RETRY_AFTER) else {
        return Some(RETRY);
    };
    let seconds = value.to_str().ok()?.trim().parse().ok()?;
    Some(Duration::from_secs(seconds)).filter(|t| *t <= LONGEST_RETRY)
}

/// The header in `file`: one line, `Name: value`. Errors never repeat it.
fn header(file: &Path) -> Result<(HeaderName, HeaderValue)> {
    let about = || format!("--telemetry-header-file {}", file.display());
    let text = std::fs::read_to_string(file).with_context(about)?;
    let parsed = text.trim().split_once(':').and_then(|(name, value)| {
        let name = name.trim().parse::<HeaderName>().ok()?;
        let mut value = HeaderValue::from_str(value.trim()).ok()?;
        value.set_sensitive(true);
        Some((name, value)).filter(|(_, v)| !v.is_empty())
    });
    parsed
        .ok_or_else(|| anyhow!("it must hold one header, such as Authorization: Bearer <token>"))
        .with_context(about)
}
