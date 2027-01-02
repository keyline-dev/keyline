//! Events as OTLP log records in JSON: the body of a POST to `/v1/logs`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use keyline_mcp::telemetry::{Event, Value};
use serde::Serialize;

use super::install_id::InstallId;

/// An event and when it happened.
pub(super) type Stamped = (SystemTime, Event);

/// `SEVERITY_NUMBER_INFO`.
const INFO: u8 = 9;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    resource_logs: [ResourceLogs; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResourceLogs {
    resource: Resource,
    scope_logs: [ScopeLogs; 1],
}

#[derive(Serialize)]
struct Resource {
    attributes: Vec<Attribute>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopeLogs {
    scope: Scope,
    log_records: Vec<LogRecord>,
}

#[derive(Serialize)]
struct Scope {
    name: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogRecord {
    time_unix_nano: String,
    observed_time_unix_nano: String,
    severity_number: u8,
    event_name: &'static str,
    attributes: Vec<Attribute>,
}

#[derive(Serialize)]
struct Attribute {
    key: &'static str,
    value: AnyValue,
}

#[derive(Serialize)]
enum AnyValue {
    #[serde(rename = "stringValue")]
    Text(String),
    /// 64-bit integers are strings in OTLP's JSON.
    #[serde(rename = "intValue")]
    Int(String),
    #[serde(rename = "doubleValue")]
    Double(f64),
}

impl From<Value> for AnyValue {
    fn from(v: Value) -> Self {
        match v {
            Value::Int(n) => AnyValue::Int(n.to_string()),
            Value::Ms(ms) => AnyValue::Double(ms),
            Value::Code(c) => AnyValue::Text(c.as_str().to_owned()),
        }
    }
}

/// What OpenTelemetry calls this OS.
const OS: &str = if cfg!(target_os = "macos") {
    "darwin"
} else {
    std::env::consts::OS
};

/// What OpenTelemetry calls this processor.
const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else if cfg!(target_arch = "x86_64") {
    "amd64"
} else {
    std::env::consts::ARCH
};

/// One request holding `events`, as JSON on one line.
pub(super) fn request(events: &[Stamped], id: Option<InstallId>) -> serde_json::Result<String> {
    let text = |key, value: String| Attribute {
        key,
        value: AnyValue::Text(value),
    };
    let mut attributes = vec![
        text("service.name", "keyline-mcp".to_owned()),
        text("service.version", env!("CARGO_PKG_VERSION").to_owned()),
        text("os.type", OS.to_owned()),
        text("host.arch", ARCH.to_owned()),
    ];
    attributes.extend(id.map(|id| text("keyline.install_id", id.to_string())));
    serde_json::to_string(&Request {
        resource_logs: [ResourceLogs {
            resource: Resource { attributes },
            scope_logs: [ScopeLogs {
                scope: Scope { name: "keyline" },
                log_records: events.iter().map(record).collect(),
            }],
        }],
    })
}

fn record((at, event): &Stamped) -> LogRecord {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let time = since.as_nanos().to_string();
    LogRecord {
        time_unix_nano: time.clone(),
        observed_time_unix_nano: time,
        severity_number: INFO,
        event_name: event.name(),
        attributes: event
            .attributes()
            .into_iter()
            .map(|(key, value)| Attribute {
                key,
                value: value.into(),
            })
            .collect(),
    }
}
