//! The address rules, `data:` URLs, and what a second download of a URL does.

use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn data_urls_decode_in_place() {
    assert_eq!(
        data_url("image/svg+xml;utf8,<svg fill=\"%23fff\"/>").unwrap(),
        b"<svg fill=\"#fff\"/>"
    );
    assert_eq!(data_url("text/plain;base64,aGk=").unwrap(), b"hi");
    assert_eq!(data_url("text/plain,100%").unwrap(), b"100%");
    assert_eq!(
        data_url("image/svg+xml,<svg fill=\"#fff\"/>").unwrap(),
        b"<svg fill=\"#fff\"/>"
    );
    assert!(
        data_url("image/png")
            .unwrap_err()
            .to_string()
            .contains("comma")
    );
}

#[test]
fn private_and_local_addresses_are_blocked() {
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "0.0.0.0",
        "100.64.0.1",
        "::1",
        "fc00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "::",
        "::10.0.0.1",
        "64:ff9b::169.254.169.254",
        "64:ff9b:1::1",
        "2002:a9fe:a9fe::1",
    ] {
        assert!(!is_public(ip.parse().unwrap()), "{ip} should be blocked");
    }
    for ip in [
        "8.8.8.8",
        "151.101.1.69",
        "2606:4700::1111",
        "64:ff9b::8.8.8.8",
        "2002:808:808::1",
    ] {
        assert!(is_public(ip.parse().unwrap()), "{ip} should be allowed");
    }
}

#[tokio::test]
async fn non_http_and_localhost_urls_are_rejected() {
    let (_dir, store) = store();
    for url in [
        "file:///etc/passwd",
        "http://localhost/x.png",
        "http://127.0.0.1/x.png",
        "http://[::1]/x.png",
    ] {
        assert!(
            fetch(url, &store).await.is_err(),
            "{url} should be rejected"
        );
    }
}

/// A data folder and a workspace of its own.
fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("data"))
        .unwrap()
        .with_workspace(vec![dir.path().join("work")]);
    (dir, store)
}

/// A web server at `http://files.test:<port>` that gives `replies` in turn,
/// then goes down.
struct Site {
    addr: SocketAddr,
    /// Each request's head, lower case.
    asked: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Site {
    async fn new(replies: &[&str]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (log, replies) = (asked.clone(), replies.join("\0"));
        let task = tokio::spawn(async move {
            for reply in replies.split('\0').filter(|r| !r.is_empty()) {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(conn.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap().to_lowercase();
                log.lock().unwrap().push(head);
                conn.write_all(reply.as_bytes()).await.unwrap();
                conn.shutdown().await.unwrap();
            }
        });
        Site { addr, asked, task }
    }

    /// Fetches `path`: this server's address is let through, and every
    /// other one checked as always.
    async fn fetch(&self, path: &str, store: &Store) -> Result<Vec<u8>> {
        self.fetched(path, store).await.map(|f| f.bytes)
    }

    /// [`Site::fetch`], with its note.
    async fn fetched(&self, path: &str, store: &Store) -> Result<Fetched> {
        let addr = self.addr;
        let url = format!("http://files.test:{}{path}", addr.port());
        fetch_checked(&url, store, async |url: &Url| {
            if url.host_str() == Some("files.test") {
                return Ok(addr);
            }
            public_addr(url).await
        })
        .await
    }

    /// The requests made, once every reply is given and the server is down.
    async fn down(&mut self) -> Vec<String> {
        (&mut self.task).await.unwrap();
        self.asked.lock().unwrap().clone()
    }
}

/// A reply with `headers`, each ending in `\r\n`, and `body`.
fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn is_conditional(request: &str) -> bool {
    request.contains("if-none-match") || request.contains("if-modified-since")
}

const TAGGED: &str = "etag: \"v1\"\r\nlast-modified: Mon, 01 Jan 2024 00:00:00 GMT\r\n";

/// The files in `downloads/`.
fn records(store: &Store) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(store.root().join("downloads"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .collect()
}

#[tokio::test]
async fn an_unchanged_file_is_not_downloaded_twice() {
    let (_dir, store) = store();
    let mut site = Site::new(&[
        &reply("200 OK", TAGGED, "one"),
        "HTTP/1.1 304 Not Modified\r\n\r\n",
    ])
    .await;
    let path = "/a.png?signature=secret";
    assert_eq!(site.fetch(path, &store).await.unwrap(), b"one");
    assert_eq!(site.fetch(path, &store).await.unwrap(), b"one");
    let asked = site.down().await;
    assert!(!is_conditional(&asked[0]), "{}", asked[0]);
    assert!(
        asked[1].contains("if-none-match: \"v1\"")
            && asked[1].contains("if-modified-since: mon, 01 jan 2024 00:00:00 gmt"),
        "{}",
        asked[1]
    );
    // The bytes are an asset, and a signed link's secret isn't written down.
    let hash = crate::store::sha256_hex(b"one");
    assert!(store.assets_dir().join(hash).is_file());
    let [record] = &records(&store)[..] else {
        panic!("one record: {:?}", records(&store));
    };
    let text = std::fs::read_to_string(record).unwrap();
    assert!(
        !text.contains("files.test") && !text.contains("secret"),
        "{text}"
    );
}

#[tokio::test]
async fn a_changed_file_replaces_the_saved_one() {
    let (_dir, store) = store();
    let mut site = Site::new(&[
        &reply("200 OK", TAGGED, "one"),
        &reply("200 OK", "etag: \"v2\"\r\n", "two"),
        "HTTP/1.1 304 Not Modified\r\n\r\n",
    ])
    .await;
    for want in ["one", "two", "two"] {
        assert_eq!(site.fetch("/a", &store).await.unwrap(), want.as_bytes());
    }
    let last = site.down().await.pop().unwrap();
    assert!(last.contains("if-none-match: \"v2\""), "{last}");
    assert!(!last.contains("if-modified-since"), "{last}");
}

#[tokio::test]
async fn a_file_with_no_version_is_downloaded_again() {
    let (_dir, store) = store();
    let mut site = Site::new(&[&reply("200 OK", "", "one"), &reply("200 OK", "", "two")]).await;
    assert_eq!(site.fetch("/a", &store).await.unwrap(), b"one");
    assert_eq!(site.fetch("/a", &store).await.unwrap(), b"two");
    assert!(!site.down().await.iter().any(|r| is_conditional(r)));
}

#[tokio::test]
async fn a_saved_copy_stands_in_while_the_server_is_down() {
    let (_dir, store) = store();
    let cut = "HTTP/1.1 200 OK\r\ncontent-length: 99\r\n\r\npart";
    let mut site = Site::new(&[
        &reply("200 OK", "", "one"),
        &reply("503 Service Unavailable", "", ""),
        cut,
    ])
    .await;
    // Saved, then a 503, a reply cut short, and no server at all.
    for _ in 0..3 {
        assert_eq!(site.fetch("/a", &store).await.unwrap(), b"one");
    }
    site.down().await;
    let one = site.fetched("/a", &store).await.unwrap();
    assert_eq!(one.bytes, b"one");
    let at = format!("can't fetch http://files.test:{}", site.addr.port());
    let note = one.note.unwrap();
    assert!(
        note.starts_with(&format!("note: {at}/a: "))
            && note.ends_with("; used the copy kept from before, which may be out of date"),
        "{note}"
    );
    // Nothing kept: which url, why and what to do, but not a link's secret.
    let e = site.fetch("/new?key=secret", &store).await.unwrap_err();
    let e = e.to_string();
    assert!(
        e.starts_with(&format!("{at}/new: "))
            && e.ends_with("; check the url, or add the file by path")
            && !e.contains("secret"),
        "{e}"
    );
}

#[tokio::test]
async fn a_file_its_owner_removed_stays_gone() {
    for status in ["403 Forbidden", "404 Not Found", "410 Gone"] {
        let (_dir, store) = store();
        let mut site = Site::new(&[&reply("200 OK", TAGGED, "one"), &reply(status, "", "")]).await;
        site.fetch("/a", &store).await.unwrap();
        let e = site.fetch("/a", &store).await.unwrap_err().to_string();
        assert!(
            e.contains(&format!("/a: HTTP {status}; check the url")),
            "{e}"
        );
        // The server going down later doesn't bring it back.
        site.down().await;
        assert!(site.fetch("/a", &store).await.is_err(), "{status}");
    }
}

#[tokio::test]
async fn a_lost_copy_or_an_unreadable_record_makes_the_url_new() {
    type Spoil = fn(&Store);
    let spoils: [Spoil; 3] = [
        |s| std::fs::remove_file(s.assets_dir().join(crate::store::sha256_hex(b"one"))).unwrap(),
        |s| std::fs::write(s.assets_dir().join(crate::store::sha256_hex(b"one")), "o").unwrap(),
        |s| std::fs::write(&records(s)[0], "{").unwrap(),
    ];
    for spoil in spoils {
        let (_dir, store) = store();
        let ok = reply("200 OK", TAGGED, "one");
        let mut site = Site::new(&[&ok, &ok]).await;
        site.fetch("/a", &store).await.unwrap();
        spoil(&store);
        assert_eq!(site.fetch("/a", &store).await.unwrap(), b"one");
        assert!(!site.down().await.iter().any(|r| is_conditional(r)));
    }
}

#[tokio::test]
async fn a_saved_copy_never_stands_in_for_a_refused_address() {
    let (_dir, store) = store();
    let version = |url: &Url| Version::new(url, Some("\"v1\"".into()), None);
    for url in ["http://127.0.0.1/a.png", "http://localhost/a.png"] {
        let parsed = Url::parse(url).unwrap();
        saved::keep(&store, &parsed, b"one", version(&parsed)).unwrap();
        let e = fetch(url, &store).await.unwrap_err().to_string();
        assert!(e.contains(" is not a public address; "), "{e}");
    }
    // Nor for one a redirect leads to, on the conditional request too.
    let away = reply("302 Found", "location: http://10.0.0.1/a.png\r\n", "");
    let site = Site::new(&[&reply("200 OK", TAGGED, "one"), &away]).await;
    site.fetch("/a", &store).await.unwrap();
    let e = site.fetch("/a", &store).await.unwrap_err().to_string();
    assert!(e.contains(": 10.0.0.1 is not a public address; "), "{e}");
}

#[tokio::test]
async fn a_link_moved_to_another_file_gets_that_file() {
    let (_dir, store) = store();
    let to = |path: &str| reply("302 Found", &format!("location: {path}\r\n"), "");
    let mut site = Site::new(&[
        &to("/v1.png?signed=1"),
        &reply("200 OK", TAGGED, "one"),
        // Signed afresh, it's still the same file.
        &to("/v1.png?signed=2"),
        "HTTP/1.1 304 Not Modified\r\n\r\n",
        &to("/v2.png?signed=3"),
        &reply("200 OK", TAGGED, "two"),
    ])
    .await;
    for want in ["one", "one", "two"] {
        assert_eq!(
            site.fetch("/latest", &store).await.unwrap(),
            want.as_bytes()
        );
    }
    let asked: Vec<bool> = site
        .down()
        .await
        .iter()
        .map(|r| is_conditional(r))
        .collect();
    assert_eq!(asked, [false, false, false, true, false, false]);
}

#[tokio::test]
async fn data_urls_and_the_render_command_record_nothing() {
    let (dir, with) = store();
    assert_eq!(fetch("data:,hi", &with).await.unwrap().bytes, b"hi");
    assert!(records(&with).is_empty());
    // `keyline-mcp render` has no workspace.
    let bare = Store::open(dir.path().join("bare")).unwrap();
    let site = Site::new(&[&reply("200 OK", TAGGED, "one")]).await;
    assert_eq!(site.fetch("/a", &bare).await.unwrap(), b"one");
    assert!(records(&bare).is_empty());
    assert_eq!(std::fs::read_dir(bare.assets_dir()).unwrap().count(), 0);
}

#[test]
fn a_message_names_a_url_without_its_secrets() {
    let url = Url::parse("https://me:pw@files.test/a.png?sig=x#top").unwrap();
    assert_eq!(shown(&url), "https://files.test/a.png");
}
