//! Real photos, one at a time: drawn first, again, after a restart, from a
//! disk that's cold, and by two processes at once. `KEYLINE_PHOTOS=<folder>`
//! holds the JPEG and PNG files.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{ALONE, server_args};
use crate::common::Mcp;

/// A process's memory in MiB: its own now, its own at most, and files'.
pub(super) fn memory(pid: u32) -> [u64; 3] {
    let pid = pid.to_string();
    let run = |program: &str, args: &[&str]| {
        let out = Command::new(program).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let number = |text: &str, after: &str| -> u64 {
        let line = text.lines().find_map(|l| l.trim().strip_prefix(after));
        let digits = line.and_then(|l| l.split_whitespace().next());
        digits.and_then(|d| d.parse().ok()).unwrap_or(0)
    };
    if cfg!(target_os = "macos") {
        let own = run("footprint", &["-p", &pid, "-f", "bytes"]);
        let regions = run("vmmap", &["-summary", &pid]);
        let files = regions.lines().find(|l| l.starts_with("mapped file"));
        // Its virtual size, then how much of it is in memory: `91.6M`.
        let resident = files
            .and_then(|l| l.split_whitespace().nth(3))
            .unwrap_or("0M");
        let files = resident
            .strip_suffix('M')
            .and_then(|n| n.parse::<f64>().ok());
        return [
            number(&own, "phys_footprint:") >> 20,
            number(&own, "phys_footprint_peak:") >> 20,
            files.unwrap_or(0.0) as u64,
        ];
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    [
        number(&status, "RssAnon:") >> 10,
        0,
        number(&status, "RssFile:") >> 10,
    ]
}

/// Puts a fresh copy in place of each pixel file, one the system hasn't kept
/// in memory.
fn cool(data: &Path) {
    const COPY: &str = "
import fcntl, mmap, os, sys
for path in sys.argv[1:]:
    data = open(path, 'rb').read()
    whole = len(data) // mmap.PAGESIZE * mmap.PAGESIZE
    block = mmap.mmap(-1, len(data) + 1)
    block[:len(data)] = data
    out = os.open(path + '.copy', os.O_RDWR | os.O_CREAT, 0o600)
    if sys.platform == 'darwin':
        fcntl.fcntl(out, 48, 1)
    os.write(out, memoryview(block)[:whole])
    os.write(out, memoryview(block)[whole:len(data)])
    os.fsync(out)
    if sys.platform == 'linux':
        os.posix_fadvise(out, 0, 0, os.POSIX_FADV_DONTNEED)
    os.rename(path + '.copy', path)
";
    let photos = std::fs::read_dir(data.join("photos"));
    let files = photos.into_iter().flatten().map(|e| e.unwrap().path());
    let files = files.filter(|p| p.extension().is_some_and(|e| e == "pixels"));
    let done = Command::new("python3")
        .args(["-I", "-c", COPY])
        .args(files)
        .status();
    assert!(done.unwrap().success());
}

async fn start(data: &Path) -> Mcp {
    let args = server_args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Mcp::start_with(data.to_path_buf(), &args).await
}

async fn draw(mcp: &Mcp, scene: &str) -> Duration {
    let start = Instant::now();
    mcp.ok("render", json!({"sceneId": scene, "format": "jpeg"}))
        .await;
    start.elapsed()
}

fn line(name: &str, what: &str, took: Duration, pid: Option<u32>) {
    let [own, peak, files] = memory(pid.unwrap());
    println!(
        "f  {name:<10} {what:<24} {:>7.1} ms   own {own:>4} MiB (peak {peak:>4})   mapped {files:>4} MiB",
        took.as_secs_f64() * 1000.0
    );
}

#[tokio::test]
#[ignore = "a benchmark; see the top of the file"]
async fn f_real_photos() {
    let _alone = ALONE.lock().await;
    let Some(folder) = std::env::var_os("KEYLINE_PHOTOS") else {
        return println!("f  set KEYLINE_PHOTOS to a folder of photos");
    };
    let mut photos: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg" || e == "png"))
        .collect();
    photos.sort();
    for photo in photos {
        let name = photo.file_name().unwrap().to_str().unwrap().to_owned();
        let dir = tempfile::tempdir().unwrap();
        let mcp = start(dir.path()).await;
        let size = json!([{"id": "a", "width": 1080, "height": 1350}]);
        let made = mcp.ok("scene_create", json!({"sizes": size})).await;
        let id = made.split(' ').next().unwrap().to_owned();
        let here = mcp.workspace().join(&name);
        std::fs::copy(&photo, &here).unwrap();
        mcp.ok("asset_add", json!({"sceneId": id, "id": "p", "path": here}))
            .await;
        let layer = json!({"type": "image", "asset": "p", "width": 1080, "height": 1350});
        // Adding the layer checks it, which is the photo's first use.
        let began = Instant::now();
        mcp.ok("layer_add", json!({"sceneId": id, "layers": [layer]}))
            .await;
        line(&name, "first use: a check", began.elapsed(), mcp.pid);
        for what in ["then a render", "and again"] {
            line(&name, what, draw(&mcp, &id).await, mcp.pid);
        }
        let data = mcp.shut_down().await;
        let mcp = start(&data).await;
        line(&name, "after a restart", draw(&mcp, &id).await, mcp.pid);
        mcp.shut_down().await;
        cool(&data);
        let mcp = start(&data).await;
        line(&name, "from a cold disk", draw(&mcp, &id).await, mcp.pid);
        mcp.shut_down().await;
        let (one, two) = (start(&data).await, start(&data).await);
        let (first, second) = tokio::join!(draw(&one, &id), draw(&two, &id));
        line(&name, "two processes: one", first, one.pid);
        line(&name, "two processes: the other", second, two.pid);
        one.shut_down().await;
        two.shut_down().await;
    }
}
