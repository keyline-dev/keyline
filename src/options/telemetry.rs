//! `--telemetry`: whether events are recorded, and where they go.

use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Error, Result, anyhow, bail};
use reqwest::Url;

/// Where telemetry goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Telemetry {
    /// Nowhere: nothing is recorded.
    #[default]
    Off,
    /// To keyline's own server.
    On,
    /// To standard error; nothing is sent.
    Show,
    /// To a file on this machine.
    File(PathBuf),
    /// To the OTLP server at this address, which `/v1/logs` is added to.
    Url(Url),
}

impl FromStr for Telemetry {
    type Err = Error;

    /// Errors never repeat the value: it may hold a secret.
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "off" => return Ok(Telemetry::Off),
            "on" => return Ok(Telemetry::On),
            "show" => return Ok(Telemetry::Show),
            _ => {}
        }
        if let Some(path) = s.strip_prefix("file:") {
            if path.is_empty() {
                bail!("--telemetry file: needs a path, such as file:/tmp/keyline.jsonl");
            }
            return Ok(Telemetry::File(path.into()));
        }
        let url = Url::parse(s)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
            .ok_or_else(|| {
                anyhow!("--telemetry takes off, on, show, file:<path> or an https address")
            })?;
        if url.scheme() == "http" && !is_loopback(&url) {
            bail!("--telemetry takes http only for localhost; use https");
        }
        if !url.username().is_empty() || url.password().is_some() {
            bail!("--telemetry takes no password in its address; use --telemetry-header-file");
        }
        if url.query().is_some() || url.fragment().is_some() {
            bail!(
                "--telemetry takes an address without ? or #; for a key, use --telemetry-header-file"
            );
        }
        Ok(Telemetry::Url(url))
    }
}

/// Whether `url` names this machine.
fn is_loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let ip = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost"
        || ip
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Telemetry {
        Telemetry::Url(s.parse().unwrap())
    }

    #[test]
    fn a_setting_is_a_word_a_file_or_an_address() {
        for (s, want) in [
            ("off", Telemetry::Off),
            ("on", Telemetry::On),
            ("show", Telemetry::Show),
            ("file:/tmp/t.jsonl", Telemetry::File("/tmp/t.jsonl".into())),
            ("https://otel.example/x", url("https://otel.example/x")),
            // Private addresses are fine: the user chose this one.
            ("https://10.0.0.7:4318", url("https://10.0.0.7:4318")),
            ("http://localhost:4318", url("http://localhost:4318")),
            ("http://127.0.0.1:4318", url("http://127.0.0.1:4318")),
            ("http://[::1]:4318", url("http://[::1]:4318")),
        ] {
            assert_eq!(s.parse::<Telemetry>().unwrap(), want, "{s}");
        }
    }

    #[test]
    fn a_bad_setting_says_what_to_fix_without_repeating_it() {
        for (s, says) in [
            ("s3cret", "takes off, on, show"),
            ("ftp://s3cret.example", "takes off, on, show"),
            ("file:", "needs a path"),
            ("http://s3cret.example", "http only for localhost"),
            ("http://10.0.0.7:4318", "http only for localhost"),
            ("http://localhost.s3cret.example", "http only for localhost"),
            ("https://me:s3cret@otel.example", "--telemetry-header-file"),
            ("https://s3cret@otel.example", "--telemetry-header-file"),
            (
                "https://otel.example/?key=s3cret",
                "--telemetry-header-file",
            ),
            ("https://otel.example/#s3cret", "--telemetry-header-file"),
        ] {
            let e = s.parse::<Telemetry>().unwrap_err().to_string();
            assert!(e.contains(says) && !e.contains("s3cret"), "{s}: {e}");
        }
    }
}
