//! The server's command line. Every setting is a flag, so an MCP client's
//! config shows all of it in `args`.

mod telemetry;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::gpu::Backend;
use crate::limits::Limits;
use crate::photos;
pub use telemetry::Telemetry;

/// What `--help` prints: every flag.
pub const HELP: &str = "keyline-mcp: a design engine for AI agents: images and video at every size,
no Chrome, 2× fewer tokens. An MCP server over stdio.

Usage: keyline-mcp [options]                  the MCP server, over stdio
       keyline-mcp render <scene.json> [options]
                                               render a scene file without an agent

Options:
  --folder <folder>...    The workspace: each design gets a folder in the first
                          one, holding its scene and renders/, and the agent may
                          name files in any of them by path (every folder up to
                          the next flag; repeatable). Paths are resolved through
                          symlinks before the check. Default: ~/keyline, created
                          on start.
  --no-motion[=true|false]
                          Leave animation and video out of the tools: stills
                          only, and fewer tokens of tool definitions per turn
  --data <folder>         Scenes, assets, renders and the web-font cache
                          (default: ~/.keyline-mcp)
  --fonts <folder>        An extra folder of .ttf and .otf fonts (repeatable)
  --renderer gpu|cpu      gpu (default: the GPU, falling back to the CPU) or cpu
  --ffmpeg <path>         The ffmpeg program for video (default: ffmpeg on the PATH)
  --encoder <name>        H.264 encoder: auto (default: a working GPU encoder, else
                          libx264), software, or an ffmpeg encoder name
  --jobs <n>              Files, video frames and previews drawn at once, by all
                          renders together (default: one per core)
  --photo-cache <MB>      Memory for decoded images, so a photo is decoded once
                          for all sizes, checks and renders; the least recently
                          used go first (default: 512; 0: keep none)
  --photo-cache-dir <folder>
                          Where their pixels are kept in files, for later runs
                          and for other keyline processes given the same folder
                          (default: photos/ in the --data folder)
  --photo-cache-disk <MB> Disk for those files (default: 2048; 0: keep none)
  --photo-cache-idle <days>
                          Delete files unused for this long (default: 7)
  --photo-cache-policy lru|tiny-lfu
                          Which files go when the disk space is used up: the
                          least recently used (lru, default), or the least often
  --photo-cache-stats     Print what the cache did to standard error
  --telemetry <setting>   Counts and timings of what keyline does, never your
                          designs (default: off, nothing is recorded):
                          file:<path> adds them to a file, an https address
                          sends them to your own OpenTelemetry server, show
                          prints what would be sent, on sends them to keyline.
                          Every field is listed in PRIVACY.md
  --telemetry-header-file <path>
                          A file with one header for that server, such as
                          Authorization: Bearer <token>
  --max-megapixels <n>    The biggest canvas a size may have (default: 150)
  --max-rows <n>          The most rows one render may have (default: 1000)
  --timeout <s>           The longest one render may take (default: 3600)
                          0 turns any of these three limits off
  -h, --help              Print this help

render:
  --out <folder>          Where the files go (default: the current folder)
  --size <id>             A size to draw (repeatable; default: all)
  --rows <rows.json>      A JSON list of token values: one render per row
  --format <format>       png (default), jpeg, webp, pdf, apng, gif, mp4 or webm
  --time <s>              A still of that moment of an animated scene (the
                          file is named <size>-v<n>.at<s>s.<ext>)
  --quality <1-100>       JPEG, WebP and video quality
  --max-kb <n>            Lower a lossy file's quality until it fits
  --pages                 With --format pdf: one file, a page per size
  --preview               Also write <scene>-preview.png: every size, or with
                          an animated --format, key moments of each size
  --check                 Print the problems and facts only: lay out every
                          size (and row), draw and encode nothing
  render reads images beside the scene file, prints what the render tool
  replies, and exits 1 if the design has a ! defect. Files are named by
  size id: give each scene its own --out.

Each flag also takes its value as --flag=value.

Docs: https://github.com/keyline-dev/keyline";

/// The parsed command line.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    /// `--folder`: the workspace folders, as given.
    pub folders: Vec<PathBuf>,
    /// `--no-motion` (or `--no-motion=true`): leave animation and video
    /// out of the tools.
    pub no_motion: bool,
    /// `--data`: the data directory (default `~/.keyline-mcp`).
    pub data: Option<PathBuf>,
    /// `--fonts`: extra font folders.
    pub fonts: Vec<PathBuf>,
    /// `--renderer`: GPU (default) or CPU.
    pub renderer: Backend,
    /// `--ffmpeg`: the ffmpeg program (default: `ffmpeg` on the PATH).
    pub ffmpeg: Option<PathBuf>,
    /// `--encoder`: the H.264 encoder (default `auto`).
    pub encoder: Option<String>,
    /// `--jobs`: things drawn at once (default: one per core).
    pub jobs: Option<usize>,
    /// `--max-megapixels`, `--max-rows` and `--timeout`.
    pub limits: Limits,
    /// The flags that start with `--photo-cache`.
    pub photos: photos::Settings,
    /// `--telemetry`: where events go (default: nowhere).
    pub telemetry: Telemetry,
    /// `--telemetry-header-file`: a file with a header for the telemetry
    /// server, kept out of the arguments because it's a secret.
    pub telemetry_header_file: Option<PathBuf>,
    /// `-h`/`--help`: print [`HELP`] and exit.
    pub help: bool,
    /// Arguments that aren't flags: a subcommand and its operands.
    pub operands: Vec<String>,
    /// `--out`: where `render` writes its files.
    pub out: Option<PathBuf>,
    /// `--size`: the sizes `render` draws (default: all).
    pub sizes: Vec<String>,
    /// `--rows`: a JSON file of token rows, one render per row.
    pub rows: Option<PathBuf>,
    /// `--format`: `render`'s file format (default `png`).
    pub format: Option<String>,
    /// `--time`: `render` a still at this moment, seconds.
    pub time: Option<f64>,
    /// `--quality`: `render`'s lossy quality, 1–100.
    pub quality: Option<u32>,
    /// `--max-kb` (or `--maxKB`): `render`'s file size cap, KB.
    pub max_kb: Option<u32>,
    /// `--pages`: `render` writes one PDF, a page per size.
    pub pages: bool,
    /// `--preview`: `render` also writes its preview sheet.
    pub preview: bool,
    /// `--check`: `render` prints its checks without drawing anything.
    pub check: bool,
}

impl Options {
    /// Reads the command line, without the program name.
    ///
    /// # Errors
    /// An unknown flag, a flag without its value, or a bad `--renderer`
    /// or `--no-motion` value.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut o = Options::default();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            // A client's setting left empty can arrive as "", or as its
            // placeholder unfilled (Claude Desktop: `${user_config.folders}`).
            if unset(&arg) {
                continue;
            }
            if !arg.starts_with('-') {
                o.operands.push(arg);
                continue;
            }
            let (flag, inline) = match arg.split_once('=') {
                Some((f, v)) if f.starts_with("--") => (f, Some(v.to_owned())),
                _ => (arg.as_str(), None),
            };
            if flag == "--folder" {
                // Every folder up to the next flag, so a client can pass a
                // list (Claude Desktop's folder picker); none is fine.
                o.folders
                    .extend(inline.filter(|d| !unset(d)).map(PathBuf::from));
                while let Some(dir) = args.next_if(|a| !a.starts_with('-')) {
                    if !unset(&dir) {
                        o.folders.push(dir.into());
                    }
                }
                continue;
            }
            let mut value = || {
                inline
                    .clone()
                    .or_else(|| args.next())
                    .with_context(|| format!("{flag} needs a value; see keyline-mcp --help"))
            };
            match flag {
                "-h" | "--help" => o.help = true,
                "--preview" => o.preview = true,
                "--check" => o.check = true,
                "--pages" => o.pages = true,
                // A value too, for clients that can only fill one in.
                "--no-motion" => {
                    o.no_motion = match inline.as_deref() {
                        None | Some("true") => true,
                        Some(v) if v == "false" || unset(v) => false,
                        Some(v) => bail!("--no-motion takes true or false, not {v}"),
                    }
                }
                "--data" => o.data = Some(value()?.into()),
                "--fonts" => o.fonts.push(value()?.into()),
                "--renderer" => o.renderer = value()?.parse()?,
                "--ffmpeg" => o.ffmpeg = Some(value()?.into()),
                "--encoder" => o.encoder = Some(value()?),
                "--jobs" => {
                    let n = number(flag, &value()?)?;
                    if n == 0 {
                        bail!("--jobs takes 1 or more; leave it out for one per core");
                    }
                    o.jobs = Some(n);
                }
                "--max-megapixels" => o.limits.megapixels = number(flag, &value()?)?,
                "--max-rows" => o.limits.rows = number(flag, &value()?)?,
                "--timeout" => o.limits.timeout = number(flag, &value()?)?,
                "--photo-cache" => o.photos.memory_mb = number(flag, &value()?)?,
                "--photo-cache-dir" => o.photos.dir = Some(value()?.into()),
                "--photo-cache-disk" => o.photos.disk_mb = number(flag, &value()?)?,
                "--photo-cache-idle" => {
                    let days: u32 = number(flag, &value()?)?;
                    o.photos.idle = Duration::from_secs(u64::from(days) * 24 * 3600);
                }
                "--photo-cache-policy" => o.photos.policy = value()?.parse()?,
                "--photo-cache-stats" => o.photos.stats = true,
                "--telemetry" => {
                    let v = value()?;
                    if !unset(&v) {
                        o.telemetry = v.parse()?;
                    }
                }
                "--telemetry-header-file" => {
                    o.telemetry_header_file = Some(value()?).filter(|v| !unset(v)).map(Into::into);
                }
                "--out" => o.out = Some(value()?.into()),
                "--size" => o.sizes.push(value()?),
                "--rows" => o.rows = Some(value()?.into()),
                "--format" => o.format = Some(value()?),
                "--time" => o.time = Some(number(flag, &value()?)?),
                "--quality" => o.quality = Some(number(flag, &value()?)?),
                "--max-kb" | "--maxKB" => o.max_kb = Some(number(flag, &value()?)?),
                _ => bail!("unknown argument {arg}; see keyline-mcp --help"),
            }
        }
        Ok(o)
    }
}

/// `v` as the number `flag` takes.
fn number<T: std::str::FromStr>(flag: &str, v: &str) -> Result<T> {
    v.parse()
        .map_err(|_| anyhow::anyhow!("{flag} takes a number, not {v}"))
}

/// A value a client left unset: empty, or its `${…}` placeholder unfilled.
fn unset(v: &str) -> bool {
    v.is_empty() || (v.starts_with("${") && v.ends_with('}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options> {
        Options::parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn no_flags_means_every_default() {
        assert_eq!(parse(&[]).unwrap(), Options::default());
        assert_eq!(Options::default().renderer, Backend::Gpu);
    }

    #[test]
    fn flags_take_their_value_after_a_space_or_an_equals_sign() {
        let o = parse(&[
            "--data",
            "/d",
            "--fonts=/f1",
            "--fonts",
            "/f2",
            "--renderer=cpu",
            "--ffmpeg",
            "/bin/ffmpeg",
            "--encoder",
            "software",
            "--jobs",
            "3",
            "--max-megapixels=20",
            "--max-rows",
            "0",
            "--timeout=60",
            "--photo-cache=64",
            "--photo-cache-dir",
            "/shared",
            "--photo-cache-disk=100",
            "--photo-cache-idle=2",
            "--photo-cache-policy=tiny-lfu",
            "--photo-cache-stats",
            "--telemetry=show",
            "--telemetry-header-file",
            "/h",
            "--folder",
            "/a",
            "--no-motion",
        ])
        .unwrap();
        assert_eq!(o.data, Some("/d".into()));
        assert_eq!(o.fonts, [PathBuf::from("/f1"), PathBuf::from("/f2")]);
        assert_eq!(o.renderer, Backend::Cpu);
        assert_eq!(o.ffmpeg, Some("/bin/ffmpeg".into()));
        assert_eq!(o.encoder.as_deref(), Some("software"));
        let limits = (o.limits.megapixels, o.limits.rows, o.limits.timeout);
        assert_eq!(limits, (20, 0, 60));
        assert_eq!(o.jobs, Some(3));
        let photos = photos::Settings {
            memory_mb: 64,
            dir: Some("/shared".into()),
            disk_mb: 100,
            idle: Duration::from_secs(2 * 24 * 3600),
            policy: photos::Policy::TinyLfu,
            stats: true,
        };
        assert_eq!(o.photos, photos);
        assert_eq!(o.telemetry, Telemetry::Show);
        assert_eq!(o.telemetry_header_file, Some("/h".into()));
        assert_eq!(o.folders, [PathBuf::from("/a")]);
        assert!(o.no_motion && !o.help);
    }

    #[test]
    fn folder_takes_every_folder_up_to_the_next_flag() {
        let o = parse(&[
            "--folder",
            "/a",
            "",
            "/b",
            "--no-motion=false",
            "--folder",
            "",
        ])
        .unwrap();
        assert_eq!(o.folders, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(!o.no_motion);
        assert!(parse(&["--no-motion=true"]).unwrap().no_motion);
        let o = parse(&["render", "ad.json", "--size", "wide", "--out=dist"]).unwrap();
        assert_eq!(o.operands, ["render", "ad.json"]);
        assert_eq!(o.sizes, ["wide"]);
        assert_eq!(o.out, Some("dist".into()));
        let o = parse(&[
            "render",
            "ad.json",
            "--time=2.5",
            "--quality",
            "80",
            "--maxKB",
            "300",
        ])
        .unwrap();
        assert_eq!(
            (o.time, o.quality, o.max_kb),
            (Some(2.5), Some(80), Some(300))
        );
        assert_eq!(parse(&["--max-kb=9"]).unwrap().max_kb, Some(9));
        assert!(parse(&["render", "ad.json", "--preview"]).unwrap().preview);
        assert!(parse(&["render", "ad.json", "--pages"]).unwrap().pages);
        assert!(parse(&["render", "ad.json", "--check"]).unwrap().check);
    }

    #[test]
    fn help_states_the_defaults_in_use() {
        let p = photos::Settings::default();
        for mb in [p.memory_mb as u64, p.disk_mb] {
            assert!(HELP.contains(&format!("(default: {mb}; 0: keep none)")));
        }
        let days = p.idle.as_secs() / 24 / 3600;
        assert!(HELP.contains(&format!("unused for this long (default: {days})")));
        let l = Limits::default();
        for (flag, n) in [
            ("canvas a size may have", u64::from(l.megapixels)),
            ("rows one render may have", l.rows as u64),
            ("longest one render may take", l.timeout),
        ] {
            assert!(HELP.contains(&format!("{flag} (default: {n})")), "{flag}");
        }
    }

    #[test]
    fn placeholders_a_client_left_unfilled_mean_unset() {
        // What Claude Desktop passed with no folder picked.
        let o = parse(&[
            "--no-motion=${user_config.stills_only}",
            "--folder",
            "${user_config.folders}",
            "--telemetry=",
            "--telemetry-header-file=${user_config.header}",
        ])
        .unwrap();
        assert!(o.folders.is_empty() && !o.no_motion && o.operands.is_empty());
        assert_eq!(o.telemetry, Telemetry::Off);
        assert_eq!(o.telemetry_header_file, None);
    }

    #[test]
    fn bad_command_lines_say_what_to_fix() {
        let e = |args: &[&str]| parse(args).unwrap_err().to_string();
        assert!(e(&["--bogus"]).contains("unknown argument --bogus"));
        assert!(e(&["--data"]).contains("--data needs a value"));
        assert!(e(&["--renderer", "metal"]).contains("gpu or cpu"));
        assert!(e(&["--no-motion=maybe"]).contains("true or false"));
        assert!(e(&["--jobs=0"]).contains("--jobs takes 1 or more"));
        assert!(e(&["--photo-cache=big"]).contains("--photo-cache takes a number, not big"));
        assert!(e(&["--telemetry", "yes"]).contains("--telemetry takes off, on, show"));
        assert!(e(&["--time", "soon"]).contains("--time takes a number, not soon"));
    }
}
