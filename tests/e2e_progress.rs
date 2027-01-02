//! End-to-end: a long render tells a client that asked how far it is, and
//! stops with its ffmpeg when the client cancels. The messages are written
//! by hand, because rmcp's client asks for progress on every call.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Long enough for anything here on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// A server spoken to in plain JSON-RPC lines.
struct Raw {
    server: Child,
    to: ChildStdin,
    from: Receiver<Value>,
    data: PathBuf,
}

impl Raw {
    fn start(name: &str) -> Raw {
        let data =
            std::env::temp_dir().join(format!("keyline-mcp-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let home = data.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut server = Command::new(env!("CARGO_BIN_EXE_keyline-mcp"))
            .args(["--renderer", "cpu", "--encoder", "software", "--data"])
            .arg(&data)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = server.stdin.take().unwrap();
        let lines = BufReader::new(server.stdout.take().unwrap()).lines();
        let (send, from) = channel();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let _ = send.send(serde_json::from_str(&line).unwrap());
            }
        });
        let mut raw = Raw {
            server,
            to,
            from,
            data,
        };
        let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": "test", "version": "0"}});
        raw.send(json!({"id": 0, "method": "initialize", "params": hello}));
        raw.reply(0);
        raw.send(json!({"method": "notifications/initialized"}));
        raw
    }

    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        writeln!(self.to, "{message}").unwrap();
    }

    fn call(&mut self, id: u32, tool: &str, args: &Value, meta: Value) {
        let mut params = json!({"name": tool, "arguments": args});
        if !meta.is_null() {
            params["_meta"] = meta;
        }
        self.send(json!({"id": id, "method": "tools/call", "params": params}));
    }

    /// The text replied to call `id`, and the messages that came before it.
    fn reply(&mut self, id: u32) -> (String, Vec<Value>) {
        let mut before = Vec::new();
        loop {
            let m = self.from.recv_timeout(PATIENCE).expect("a reply");
            if m["id"] == id {
                let text = m["result"]["content"][0]["text"].as_str();
                return (text.unwrap_or_default().to_owned(), before);
            }
            before.push(m);
        }
    }

    /// A video of `seconds` at `size` with something to draw in every frame.
    fn video(&mut self, size: &str, seconds: u32) -> String {
        let scene = json!({"sizes": [size], "duration": seconds, "fps": 30});
        self.call(1, "scene_create", &scene, Value::Null);
        let id = self.reply(1).0.split(' ').next().unwrap().to_owned();
        let layer = json!({"type": "rect", "width": 250, "height": 250, "fill": {"noise": 0.5},
                           "blur": 20, "animate": {"rotate": [0, 360], "duration": seconds}});
        let add = json!({"sceneId": id, "layers": [layer]});
        self.call(2, "layer_add", &add, Value::Null);
        self.reply(2);
        id
    }

    fn children(&self) -> usize {
        let pid = self.server.id().to_string();
        let out = Command::new("pgrep").args(["-P", &pid]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count()
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// Waits for `done`; panics after [`PATIENCE`].
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn rendered(data: &Path, id: &str) -> usize {
    let dir = data.join("home/keyline").join(id).join("renders");
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

#[test]
fn a_long_render_reports_progress_only_when_asked() {
    let mut mcp = Raw::start("progress");
    let id = mcp.video("300x300", 4);
    let args = json!({"sceneId": id, "format": "gif"});
    mcp.call(3, "render", &args, json!({"progressToken": "p1"}));
    let (asked, news) = mcp.reply(3);
    mcp.call(4, "render", &args, Value::Null);
    let (unasked, silence) = mcp.reply(4);
    assert!(asked.contains(".gif"), "{asked}");
    assert_eq!(asked, unasked, "the reply is the same either way");
    assert!(silence.is_empty(), "{silence:?}");
    assert!(!news.is_empty(), "no progress");
    let mut before = 0.0;
    for m in &news {
        assert_eq!(m["method"], "notifications/progress");
        assert_eq!(m["params"]["progressToken"], "p1");
        assert_eq!(m["params"]["total"], 1.0);
        let now = m["params"]["progress"].as_f64().unwrap();
        assert!(now > before && now <= 1.0, "{before} then {now}");
        before = now;
    }
}

#[test]
fn cancelling_a_render_stops_it_and_its_ffmpeg() {
    // ffmpeg is looked for among the server's children, with pgrep.
    if cfg!(windows) || Command::new("ffmpeg").arg("-version").output().is_err() {
        return;
    }
    let mut mcp = Raw::start("cancel");
    let id = mcp.video("1080x1080", 120);
    let args = json!({"sceneId": id, "format": "mp4"});
    mcp.call(3, "render", &args, json!({"progressToken": 7}));
    // Encoding, not just starting: progress has come.
    let news = mcp.from.recv_timeout(PATIENCE).unwrap();
    assert_eq!(news["params"]["progressToken"], 7, "{news}");
    assert_eq!(mcp.children(), 1);
    mcp.send(json!({"method": "notifications/cancelled", "params": {"requestId": 3}}));
    until("ffmpeg stops", || mcp.children() == 0);
    assert_eq!(rendered(&mcp.data, &id), 0);
    // The server goes on, and nothing more comes about the cancelled call.
    while mcp.from.try_recv().is_ok() {}
    mcp.call(4, "scene_describe", &json!({"sceneId": id}), Value::Null);
    let (_, late) = mcp.reply(4);
    assert!(late.is_empty(), "{late:?}");
}
