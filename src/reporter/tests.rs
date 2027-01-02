use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use keyline_mcp::telemetry::codes::{ErrorCode, Format, Renderer, Tool};
use keyline_mcp::telemetry::{CallFailed, Event, RenderFinished};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::time::Instant;

use super::*;

fn failed() -> Event {
    Event::CallFailed(CallFailed {
        tool: Tool::Render,
        error: ErrorCode::UnknownSize,
    })
}

fn batch() -> Vec<Stamped> {
    vec![(UNIX_EPOCH, failed())]
}

#[test]
fn a_record_is_the_one_privacy_md_shows() {
    let page = include_str!("../../PRIVACY.md");
    let example = page.split("```json\n").nth(1).unwrap();
    let mut example: Value = serde_json::from_str(example.split("```").next().unwrap()).unwrap();
    let ms = |tenths: u64| Duration::from_micros(tenths * 100);
    let event = Event::RenderFinished(RenderFinished {
        format: Format::Png,
        width: 1080,
        height: 1920,
        sizes: 3,
        rows: 0,
        frames: 0,
        total: ms(2124),
        layout: ms(91),
        decode: ms(963),
        draw: ms(417),
        encode: ms(2385),
        renderer: Renderer::Gpu,
        cache_hits: 2,
        cache_misses: 1,
    });
    let at = UNIX_EPOCH + Duration::from_secs(1_798_761_600);
    let dir = tempfile::tempdir().unwrap();
    let id = "3f0c9a52-7d1e-4b86-9a44-c25e8b1f6d70";
    std::fs::write(dir.path().join("telemetry-id"), id).unwrap();
    let sent = otlp::request(&[(at, event)], InstallId::read(dir.path())).unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    // The version and machine are whichever this is.
    for i in 1..4 {
        let at = format!("/resourceLogs/0/resource/attributes/{i}/value/stringValue");
        *example.pointer_mut(&at).unwrap() = sent.pointer(&at).unwrap().clone();
    }
    assert_eq!(sent, example);
}

#[test]
fn a_file_or_show_line_is_one_record() {
    let text = lines(&[batch(), batch()].concat(), None);
    assert_eq!(text.lines().count(), 2);
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let logs = &v["resourceLogs"][0];
        assert_eq!(
            logs["scopeLogs"][0]["logRecords"].as_array().unwrap().len(),
            1
        );
        assert!(!logs["resource"].to_string().contains("install_id"));
    }
}

#[test]
fn keylines_own_server_has_no_address() {
    let e = keyline(KEYLINE_ADDRESS).unwrap_err().to_string();
    assert!(e.contains("no server to send to"), "{e}");
}

#[test]
fn do_not_track_is_on_for_anything_but_no() {
    let on = |v: &str| do_not_track(Some(v.as_ref()));
    assert!(on("1") && on("true"));
    assert!(!on("") && !on("0") && !on("false") && !do_not_track(None));
}

#[tokio::test]
async fn a_batch_is_full_late_or_last() {
    let (soon, never) = (Duration::from_millis(50), Duration::from_secs(3600));
    let queue = Queue::default();
    for _ in 0..queue::BATCH + 1 {
        queue.push(failed());
    }
    assert_eq!(queue.batch(never).await.unwrap().len(), queue::BATCH);
    let start = Instant::now();
    assert_eq!(queue.batch(soon).await.unwrap().len(), 1);
    assert!(start.elapsed() >= soon);
    queue.push(failed());
    queue.close();
    assert_eq!(queue.batch(never).await.unwrap().len(), 1);
    assert_eq!(queue.batch(never).await, None);
}

#[tokio::test]
async fn a_full_queue_drops_the_oldest() {
    let queue = Queue::default();
    let first = Event::CallFailed(CallFailed {
        tool: Tool::Status,
        error: ErrorCode::Other,
    });
    queue.push(first);
    for _ in 0..1000 {
        queue.push(failed());
    }
    queue.close();
    let mut all = Vec::new();
    while let Some(batch) = queue.batch(LINGER).await {
        all.extend(batch.into_iter().map(|(_, e)| e));
    }
    assert_eq!(all, vec![failed(); 1000]);
}

/// What a server that gives each of `replies` in turn is asked by sending
/// one batch; "" hangs up without a word.
async fn sent(replies: &'static [&'static str]) -> Vec<String> {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/otel/", server.local_addr().unwrap());
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let heard = Arc::clone(&asked);
    tokio::spawn(async move {
        for reply in replies.iter().chain(std::iter::repeat(&"200 OK")) {
            let (mut to, _) = server.accept().await.unwrap();
            let mut request = String::new();
            // Everything asked here ends in "}".
            while !request.ends_with('}') {
                let mut part = [0; 4096];
                let n = to.read(&mut part).await.unwrap();
                request.push_str(std::str::from_utf8(&part[..n]).unwrap());
            }
            heard.lock().unwrap().push(request);
            if !reply.is_empty() {
                let reply =
                    format!("HTTP/1.1 {reply}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                to.write_all(reply.as_bytes()).await.unwrap();
            }
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let header = dir.path().join("header");
    std::fs::write(&header, "Authorization: Bearer s3cret\n").unwrap();
    let url = address.parse().unwrap();
    let mut sender = Sender::new(&url, Some(&header), dir.path().to_owned()).unwrap();
    sender.send(&batch()).await;
    let asked = asked.lock().unwrap();
    asked.clone()
}

#[tokio::test]
async fn only_what_otlp_says_may_be_retried_is_and_once() {
    for (replies, times) in [
        (&["200 OK"] as &'static [&str], 1),
        (&["400 Bad Request"], 1),
        (&["401 Unauthorized"], 1),
        (&["500 Internal Server Error"], 1),
        (&["503 Service Unavailable\r\nretry-after: 0"], 2),
        (&["429 Too Many Requests\r\nretry-after: 0"; 3], 2),
        // Too long to keep a batch for.
        (&["503 Service Unavailable\r\nretry-after: 86400"], 1),
        // No answer.
        (&[""; 3], 2),
        // Nowhere else.
        (&["307 Temporary Redirect\r\nlocation: /elsewhere"], 1),
        (&["302 Found\r\nlocation: http://localhost:9/"], 1),
    ] {
        let asked = sent(replies).await;
        assert_eq!(asked.len(), times, "{replies:?}");
        for request in asked {
            assert!(
                request.starts_with("POST /otel/v1/logs HTTP/1.1\r\n"),
                "{request}"
            );
            assert!(request.contains("content-type: application/json\r\n"));
            assert!(request.contains("authorization: Bearer s3cret\r\n"));
        }
    }
}

#[test]
fn a_bad_header_file_is_refused_without_repeating_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("h");
    let url = "https://otel.example".parse().unwrap();
    let new = || Sender::new(&url, Some(&file), dir.path().to_owned());
    assert!(new().is_err(), "no file");
    for text in [
        "",
        "s3cret",
        "Authorization:",
        "a s3cret: b",
        "A: s3cret\nB: s3cret",
    ] {
        std::fs::write(&file, text).unwrap();
        let e = format!("{:#}", new().err().unwrap());
        assert!(
            e.contains("must hold one header") && !e.contains("s3cret"),
            "{e}"
        );
    }
}

#[test]
fn a_record_has_only_these_parts() {
    let v: Value = serde_json::from_str(&otlp::request(&batch(), None).unwrap()).unwrap();
    assert_eq!(
        v["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0],
        json!({
            "timeUnixNano": "0", "observedTimeUnixNano": "0", "severityNumber": 9,
            "eventName": "keyline.call.failed",
            "attributes": [
                {"key": "tool", "value": {"stringValue": "render"}},
                {"key": "error", "value": {"stringValue": "unknown_size"}},
            ]
        })
    );
}
