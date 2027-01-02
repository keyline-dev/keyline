//! End-to-end: telemetry leaves only when asked to, holds nothing of a
//! design, and never changes or slows a reply. The server is spoken to in
//! plain JSON-RPC lines, for its environment and its standard error.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use keyline_mcp::telemetry::Event;
use keyline_mcp::telemetry::codes::{
    Correction, ErrorCode, Format, Hint, LayerType, Renderer, Tool, Warning,
};
use serde_json::{Value, json};

/// A word put in everything a design can hold.
const MARK: &str = "quokka";
const ID_FILE: &str = "telemetry-id";

fn command(data: &Path, args: &[&str]) -> Command {
    let home = data.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_keyline-mcp"));
    c.args(["--renderer", "cpu", "--data"])
        .arg(data)
        .args(args)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove("DO_NOT_TRACK");
    c
}

/// A server on a data folder of its own.
struct Mcp {
    server: Child,
    to: ChildStdin,
    from: Lines<BufReader<ChildStdout>>,
    data: tempfile::TempDir,
}

impl Mcp {
    fn start(args: &[&str]) -> Mcp {
        Mcp::start_with(args, |c| c)
    }

    fn start_with(args: &[&str], env: impl Fn(&mut Command) -> &mut Command) -> Mcp {
        let data = tempfile::tempdir().unwrap();
        let errors = std::fs::File::create(data.path().join("stderr")).unwrap();
        let mut server = env(&mut command(data.path(), args))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors)
            .spawn()
            .unwrap();
        let mut mcp = Mcp {
            to: server.stdin.take().unwrap(),
            from: BufReader::new(server.stdout.take().unwrap()).lines(),
            server,
            data,
        };
        let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": MARK, "version": "0"}});
        mcp.request("initialize", &hello);
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        writeln!(mcp.to, "{ready}").unwrap();
        mcp
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.to, "{request}").unwrap();
        loop {
            let line = self.from.next().expect("a reply").unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == 1 {
                return v;
            }
        }
    }

    /// Makes a design full of [`MARK`], with every kind of event: what each
    /// call replied, without the data folder's name, which is random.
    fn design(&mut self) -> Vec<String> {
        let calls = calls();
        calls
            .into_iter()
            .map(|(tool, args)| {
                let reply = self.request("tools/call", &json!({"name": tool, "arguments": args}));
                let real = self.data.path().canonicalize().unwrap();
                let name = real.file_name().unwrap().to_str().unwrap();
                reply.to_string().replace(name, "DATA")
            })
            .collect()
    }

    /// Ends the server as a client does; its standard error, and how long
    /// it took to go.
    fn stop(self) -> (tempfile::TempDir, String, Duration) {
        let Mcp {
            mut server,
            to,
            from,
            data,
        } = self;
        let asked = Instant::now();
        drop(to);
        assert!(server.wait().unwrap().success());
        let took = asked.elapsed();
        drop(from);
        let errors = std::fs::read_to_string(data.path().join("stderr")).unwrap();
        (data, errors, took)
    }
}

fn calls() -> Vec<(&'static str, Value)> {
    let id = MARK;
    vec![
        (
            "scene_create",
            json!({"name": id, "sizes": [{"id": "quokka-wide", "width": 400, "height": 300}, {"id": "quokka-tall", "width": 200, "height": 400}]}),
        ),
        ("scene_create", json!({"name": id, "sizes": ["400x300"]})),
        (
            "asset_add",
            json!({"sceneId": id, "id": "quokka-dot", "url": "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9' fill='red' id='quokka'/></svg>"}),
        ),
        (
            "asset_add",
            json!({"sceneId": id, "path": "/quokka/secret.png"}),
        ),
        (
            "asset_add",
            json!({"sceneId": id, "url": "http://127.0.0.1/quokka.png"}),
        ),
        (
            "layer_add",
            json!({"sceneId": id,
            "tokens": {"quokka": "Quokka & Sons"},
            "styles": {"quokkaTitle": {"fontSize": 30}},
            "components": {"quokkaCard": {"type": "stack", "children": [{"type": "text", "role": "quokka", "text": "{{quokka}}"}]}},
            "layers": [
                {"id": "quokka-bg", "type": "rectangle", "cornerRadius": 8, "width": 100, "height": 50, "fill": "#eee"},
                {"id": "quokka-title", "type": "text", "role": "quokka-role", "style": "quokkaTitle", "text": "Quokkaquokkaquokkaquokka $quokka", "width": 60, "color": "#f8f8f8"},
                {"id": "quokka-pic", "type": "image", "asset": "quokka-dot", "width": 50, "height": 50},
                {"id": "quokka-use", "type": "use", "component": "quokkaCard"}]}),
        ),
        (
            "layer_add",
            json!({"sceneId": id, "layers": [{"type": "text", "text": "x", "quokka": 1}]}),
        ),
        (
            "layer_add",
            json!({"sceneId": id, "layers": [{"type": "icon", "name": "quokka", "width": 9, "height": 9}]}),
        ),
        (
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"id": "quokka-bg"}, "set": {"opacity": 0.5}}]}),
        ),
        (
            "layer_update",
            json!({"sceneId": id, "ops": [{"target": {"id": "no-quokka"}, "delete": true}]}),
        ),
        ("scene_describe", json!({"sceneId": "no-quokka"})),
        (
            "render",
            json!({"sceneId": id, "preview": true, "rows": [{"quokka": "Quokka one"}, {"quokka": "Quokka two"}]}),
        ),
        ("render", json!({"sceneId": id, "sizes": ["no-quokka"]})),
        ("render", json!({"sceneId": {"quokka": 1}})),
        ("quokka_tool", json!({"quokka": 1})),
    ]
}

/// A telemetry server that answers each request with `status` after
/// `delay`: its address, and the requests it gets.
fn stub(status: &'static str, delay: Duration) -> (String, Receiver<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let (heard, requests) = channel();
    std::thread::spawn(move || {
        for to in server.incoming() {
            let heard = heard.clone();
            std::thread::spawn(move || {
                let mut to = to.unwrap();
                while let Some(request) = request(&mut to) {
                    let _ = heard.send(request);
                    std::thread::sleep(delay);
                    let reply = format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\n\r\n{{}}");
                    if to.write_all(reply.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (address, requests)
}

/// One HTTP request, headers and body; `None` when the client hung up.
fn request(from: &mut TcpStream) -> Option<String> {
    let mut all = Vec::new();
    let mut byte = [0];
    while !all.ends_with(b"\r\n\r\n") {
        from.read_exact(&mut byte).ok()?;
        all.push(byte[0]);
    }
    let head = String::from_utf8(all).unwrap();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .unwrap();
    let mut body = vec![0; length.parse().unwrap()];
    from.read_exact(&mut body).ok()?;
    Some(head + std::str::from_utf8(&body).unwrap())
}

/// The log records of a request's JSON.
fn records(body: &str) -> Vec<Value> {
    let v: Value = serde_json::from_str(body).unwrap();
    let records = &v["resourceLogs"][0]["scopeLogs"][0]["logRecords"];
    records.as_array().unwrap().clone()
}

/// Fails unless every string of `record` is from telemetry's fixed lists.
fn check_words(record: &Value) {
    let mut words: Vec<&str> = Vec::new();
    macro_rules! all {
        ($($list:ident)+) => { $(words.extend($list::ALL.iter().map(|c| c.code().as_str()));)+ };
    }
    all!(Tool Format Renderer Warning Hint LayerType Correction ErrorCode);
    assert!(Event::NAMES.contains(&record["eventName"].as_str().unwrap()));
    for a in record["attributes"].as_array().unwrap() {
        let (kind, value) = a["value"].as_object().unwrap().iter().next().unwrap();
        match kind.as_str() {
            "stringValue" => assert!(words.contains(&value.as_str().unwrap()), "{a}"),
            "intValue" => assert!(value.as_str().unwrap().parse::<u32>().is_ok(), "{a}"),
            "doubleValue" => assert!(value.is_f64(), "{a}"),
            _ => panic!("{a}"),
        }
    }
}

/// `name=value` of each attribute of each record named `event`.
fn told(records: &[Value], event: &str) -> Vec<String> {
    let of = records.iter().filter(|r| r["eventName"] == event);
    of.map(|r| {
        let all = r["attributes"].as_array().unwrap().iter().map(|a| {
            let value = a["value"].as_object().unwrap().values().next().unwrap();
            format!(
                "{}={}",
                a["key"].as_str().unwrap(),
                value.as_str().unwrap_or("ms")
            )
        });
        all.collect::<Vec<_>>().join(" ")
    })
    .collect()
}

/// Every file in `dir`, folders' too.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files(&path));
        } else {
            all.push(path);
        }
    }
    all
}

#[test]
fn without_the_setting_nothing_is_recorded_or_said() {
    let mut mcp = Mcp::start(&[]);
    mcp.design();
    let (data, errors, _) = mcp.stop();
    assert_eq!(errors, "");
    let named = |p: &PathBuf| {
        p.file_name()
            .unwrap()
            .to_string_lossy()
            .contains("telemetry")
    };
    assert!(!files(data.path()).iter().any(named));
}

#[test]
fn do_not_track_turns_off_on_which_is_an_error_otherwise() {
    let mut mcp = Mcp::start_with(&["--telemetry", "on"], |c| c.env("DO_NOT_TRACK", "1"));
    mcp.design();
    let (data, errors, _) = mcp.stop();
    assert_eq!(
        errors,
        "keyline: telemetry is off, because DO_NOT_TRACK is set\n"
    );
    assert!(!data.path().join(ID_FILE).exists());

    let data = tempfile::tempdir().unwrap();
    let out = command(data.path(), &["--telemetry", "on"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(
        errors.contains("no server to send to in this version"),
        "{errors}"
    );
}

#[test]
fn what_is_sent_holds_nothing_of_the_design() {
    let (address, requests) = stub("200 OK", Duration::ZERO);
    let header = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(header.path(), "x-key: s3cret").unwrap();
    let header = header.path().to_str().unwrap();
    let mut mcp = Mcp::start(&["--telemetry", &address, "--telemetry-header-file", header]);
    mcp.design();
    let (data, errors, _) = mcp.stop();
    let said = format!("to {address}/v1/logs; to stop, remove --telemetry");
    assert!(errors.contains(&said), "{errors}");
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(!errors.contains("s3cret"));

    let id = std::fs::read_to_string(data.path().join(ID_FILE)).unwrap();
    let mut all = Vec::new();
    for request in requests.try_iter() {
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("POST /v1/logs "), "{head}");
        assert!(head.contains("x-key: s3cret"), "{head}");
        assert!(body.contains(id.trim()), "{body}");
        let lower = request.to_lowercase();
        for text in [MARK, "secret.png", "/home", "sons", "#eee"] {
            assert!(!lower.contains(text), "{text}: {request}");
        }
        all.extend(records(body));
    }
    all.iter().for_each(check_words);

    let failed = told(&all, "keyline.call.failed");
    assert_eq!(
        failed,
        [
            "tool=scene_create error=name_taken",
            "tool=asset_add error=file_not_found",
            "tool=asset_add error=url_refused",
            "tool=layer_add error=unknown_field",
            "tool=layer_add error=unknown_icon",
            "tool=layer_update error=unknown_layer",
            "tool=scene_describe error=unknown_scene",
            "tool=render error=unknown_size",
            "tool=render error=bad_arguments",
            "tool=unknown error=bad_arguments",
        ]
    );
    let corrected = told(&all, "keyline.input.corrected");
    assert_eq!(
        corrected,
        [
            "tool=layer_add correction=type_stack count=1",
            "tool=layer_add correction=type_rectangle count=1",
            "tool=layer_add correction=corner_radius count=1",
        ]
    );
    let edits = told(&all, "keyline.edit.finished");
    assert_eq!(edits.len(), 4, "{edits:?}");
    assert!(
        edits[2].starts_with("tool=layer_add operations=4 duration_ms=ms "),
        "{edits:?}"
    );
    for part in [
        "warnings.breaks=",
        "hints.dollar_token=1",
        "layers.rect=1",
        "layers.use=1",
    ] {
        assert!(edits[2].contains(part), "{part}: {edits:?}");
    }
    let renders = told(&all, "keyline.render.finished");
    assert_eq!(renders.len(), 1, "{renders:?}");
    let (drawn, cache) = renders[0].split_once(" cache_hits=").unwrap();
    assert_eq!(
        drawn,
        "format=png width=400 height=300 sizes=2 rows=2 frames=0 total_ms=ms layout_ms=ms decode_ms=ms draw_ms=ms encode_ms=ms renderer=cpu"
    );
    // The same picture every time: read once, then held.
    assert!(
        !cache.starts_with("0 ") && cache.ends_with(" cache_misses=1"),
        "{cache}"
    );
}

#[test]
fn a_file_and_show_hold_the_same_records_without_sending() {
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("t.jsonl");
    let mut mcp = Mcp::start(&["--telemetry", &format!("file:{}", path.display())]);
    mcp.design();
    let (data, errors, _) = mcp.stop();
    assert_eq!(errors, "");
    assert!(!data.path().join(ID_FILE).exists());
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(!file.contains("install_id") && !file.to_lowercase().contains(MARK));

    let mut mcp = Mcp::start(&["--telemetry=show"]);
    mcp.design();
    let (data, shown, _) = mcp.stop();
    assert!(!data.path().join(ID_FILE).exists());
    assert!(shown.contains("00000000-0000-0000-0000-000000000000"));
    let names = |text: &str| -> Vec<String> {
        let one = |line: &str| match &records(line)[..] {
            [r] => {
                check_words(r);
                r["eventName"].as_str().unwrap().to_owned()
            }
            more => panic!("{} records in a line", more.len()),
        };
        text.lines().map(one).collect()
    };
    assert_eq!(names(&file), names(&shown));
    assert_eq!(names(&file).len(), 18);
}

#[test]
fn rendering_a_file_is_told_too() {
    let data = tempfile::tempdir().unwrap();
    let scene = data.path().join("quokka.json");
    std::fs::write(
        &scene,
        json!({"sizes": [{"id": "quokka", "width": 90, "height": 60}], "layers": []}).to_string(),
    )
    .unwrap();
    let out = data.path().join("out");
    let args = [
        "render",
        scene.to_str().unwrap(),
        "--telemetry=show",
        // A still needs no ffmpeg, so no failure is put on it.
        "--ffmpeg=/no/ffmpeg",
        "--out",
    ];
    let run = |more: &[&str]| {
        let mut c = command(data.path(), &args);
        let done = c.arg(&out).args(more).output().unwrap();
        String::from_utf8(done.stderr).unwrap()
    };
    let shown = run(&[]);
    assert_eq!(
        told(&records(shown.trim()), "keyline.render.finished").len(),
        1,
        "{shown}"
    );
    assert!(!shown.contains(MARK));
    // A check draws nothing.
    assert_eq!(run(&["--check"]), "");
    let shown = run(&["--size", "nope"]);
    let failed = told(
        &records(shown.lines().next().unwrap()),
        "keyline.call.failed",
    );
    assert_eq!(failed, ["tool=render error=unknown_size"]);
}

#[test]
fn a_bad_server_changes_no_reply_and_holds_nothing_up() {
    let mut plain = Mcp::start(&[]);
    let started = Instant::now();
    let want = plain.design();
    let usual = started.elapsed();
    plain.stop();
    let hours = Duration::from_secs(3600);
    // Nobody listens on a port just given back.
    let gone = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    for address in [
        format!("http://{gone}"),
        stub("200 OK", hours).0,
        stub("500 Internal Server Error", Duration::ZERO).0,
        stub("503 Service Unavailable", Duration::ZERO).0,
    ] {
        let mut mcp = Mcp::start(&["--telemetry", &address]);
        let started = Instant::now();
        let replies = mcp.design();
        let took = started.elapsed();
        assert_eq!(replies, want);
        // Far below the server's five seconds, and room for a busy machine.
        assert!(
            took < usual * 3 + Duration::from_secs(2),
            "{took:?}, usually {usual:?}"
        );
        let (_, errors, going) = mcp.stop();
        assert!(going < Duration::from_secs(4), "{going:?} to stop");
        assert!(errors.lines().count() <= 2, "{errors}");
    }
}
