//! What the program does with the library's events when `--telemetry` is on:
//! a thread of its own takes them from a queue and writes or sends them, so
//! a tool call never waits for a disk or a server.

mod file;
mod install_id;
mod otlp;
mod queue;
mod send;
#[cfg(test)]
mod tests;

use std::io::Write as _;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use keyline_mcp::options::{Options, Telemetry};
use keyline_mcp::store::default_root;
use keyline_mcp::telemetry;
use reqwest::Url;

use file::File;
use install_id::InstallId;
use otlp::Stamped;
use queue::Queue;
use send::Sender;

/// Where `--telemetry on` sends. Empty: that setting is an error. Before
/// it's filled in, PRIVACY.md must say who runs the server, how long records
/// are kept and how to have them deleted.
const KEYLINE_ADDRESS: &str = "";

/// How long a batch waits for more events before it's sent.
const LINGER: Duration = Duration::from_secs(5);
/// How long the last events get to leave when keyline stops.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// The thread events leave by.
pub(crate) struct Reporter {
    queue: Arc<Queue>,
    /// Disconnects when the thread ends.
    ended: Receiver<()>,
}

/// Where batches go.
enum Outlet {
    /// Standard error, as they'd be sent from this data folder.
    Show(std::path::PathBuf),
    File(File),
    Send(Box<Sender>),
}

/// Starts recording if `o` turns telemetry on.
///
/// # Errors
/// `--telemetry on` while keyline has no server, or a file or header file
/// that can't be used.
pub(crate) fn start(o: &Options) -> Result<Option<Reporter>> {
    let data = || default_root(o.data.clone());
    let outlet = match &o.telemetry {
        Telemetry::Off => return Ok(None),
        Telemetry::On if do_not_track(std::env::var_os("DO_NOT_TRACK").as_deref()) => {
            say("keyline: telemetry is off, because DO_NOT_TRACK is set");
            return Ok(None);
        }
        Telemetry::On => Outlet::to(&keyline(KEYLINE_ADDRESS)?, o, data()?)?,
        Telemetry::Url(url) => Outlet::to(url, o, data()?)?,
        Telemetry::Show => Outlet::Show(data()?),
        Telemetry::File(path) => Outlet::File(File::open(path)?),
    };
    let queue = Arc::<Queue>::default();
    let (running, ended) = channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("can't start telemetry")?;
    let from = Arc::clone(&queue);
    std::thread::Builder::new()
        .name("telemetry".to_owned())
        .spawn(move || {
            runtime.block_on(outlet.drain(&from));
            drop(running);
        })
        .context("can't start telemetry")?;
    let to = Arc::clone(&queue);
    telemetry::listen(move |event| to.push(event));
    Ok(Some(Reporter { queue, ended }))
}

impl Reporter {
    /// Gives what's left a second to leave.
    pub(crate) fn finish(self) {
        self.queue.close();
        // An error either way: the thread ended, or the second is over.
        let _ = self.ended.recv_timeout(LAST_WORDS);
    }
}

impl Outlet {
    /// Sending to `address`, which the user is told.
    fn to(address: &Url, o: &Options, data: std::path::PathBuf) -> Result<Outlet> {
        let sender = Sender::new(address, o.telemetry_header_file.as_deref(), data)?;
        say(&format!(
            "keyline: sending telemetry (counts and timings, never your designs) to {}; to stop, remove --telemetry and restart keyline",
            sender.to()
        ));
        Ok(Outlet::Send(Box::new(sender)))
    }

    /// Passes on every batch until `queue` is closed.
    async fn drain(mut self, queue: &Queue) {
        let linger = match self {
            Outlet::Send(_) => LINGER,
            Outlet::Show(_) | Outlet::File(_) => Duration::ZERO,
        };
        while let Some(batch) = queue.batch(linger).await {
            match &mut self {
                Outlet::Send(sender) => sender.send(&batch).await,
                Outlet::File(file) => file.add(&lines(&batch, None)),
                Outlet::Show(data) => {
                    let id = InstallId::read(data).unwrap_or(InstallId::NONE_YET);
                    say(lines(&batch, Some(id)).trim_end());
                }
            }
        }
    }
}

/// Each event as a request of its own, one to a line.
fn lines(batch: &[Stamped], id: Option<InstallId>) -> String {
    batch
        .iter()
        .filter_map(|e| otlp::request(std::slice::from_ref(e), id).ok())
        .map(|line| line + "\n")
        .collect()
}

/// A line on standard error, which may be closed.
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// keyline's own server.
fn keyline(address: &str) -> Result<Url> {
    if address.is_empty() {
        bail!(
            "--telemetry on has no server to send to in this version; give an https address of your own, file:<path> or show"
        );
    }
    address.parse().context("keyline's telemetry address")
}

/// Whether `DO_NOT_TRACK` has this value asks not to be tracked.
fn do_not_track(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0" && v != "false")
}
