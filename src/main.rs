//! keyline-mcp: speaks MCP over stdio, or renders a scene file
//! (`keyline-mcp render scene.json`).

mod reporter;

use std::process::ExitCode;

use anyhow::Context as _;
use keyline_mcp::options::{HELP, Options};
use keyline_mcp::server::{RenderFile, Server};
use keyline_mcp::{fonts, limits, local::AllowedDirs, photos, store::Store, text, turns, video};
use rmcp::ServiceExt;

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    keyline_mcp::memory::give_back_big_blocks();
    let o = Options::parse(std::env::args().skip(1))?;
    if o.help {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let reporter = reporter::start(&o)?;
    let done = run(o).await;
    if let Some(reporter) = reporter {
        reporter.finish();
    }
    done
}

/// Serves, or renders the scene file `o` names.
async fn run(mut o: Options) -> anyhow::Result<ExitCode> {
    let render = match o.operands.as_slice() {
        [] => None,
        [cmd, scene] if cmd == "render" => Some(scene.clone()),
        _ => anyhow::bail!(
            "unexpected {}; see keyline-mcp --help",
            o.operands.join(" ")
        ),
    };
    let render_only = o.out.is_some()
        || !o.sizes.is_empty()
        || o.rows.is_some()
        || o.format.is_some()
        || o.time.is_some()
        || o.quality.is_some()
        || o.max_kb.is_some()
        || o.preview
        || o.pages
        || o.check;
    if render.is_none() && render_only {
        anyhow::bail!(
            "--out, --size, --rows, --format, --time, --quality, --max-kb, --pages, --preview and --check go with render; see keyline-mcp --help"
        );
    }
    // A scene's images are beside it: rendering one may read its folder.
    // The server's designs go in a workspace: --folder, else ~/keyline.
    let workspace = if let Some(scene) = &render {
        let dir = std::path::Path::new(scene)
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        o.folders.push(dir.to_path_buf());
        false
    } else {
        if o.folders.is_empty() {
            let home = std::env::home_dir()
                .context("no home folder; pass --folder <folder>")?
                .join("keyline");
            std::fs::create_dir_all(&home)
                .with_context(|| format!("creating {}", home.display()))?;
            o.folders.push(home);
        }
        true
    };
    // Local paths are read only inside the workspace folders.
    let reads = AllowedDirs::new(&o.folders)?;
    let mut store = Store::open_default(o.data)?;
    if workspace {
        store = store.with_workspace(reads.dirs().to_vec());
    }
    // Web fonts cached in the data dir, plus fonts dropped there or in the
    // --fonts folders, join the bundled Inter.
    let fonts_dir = store.root().join("fonts");
    let dirs: Vec<&std::path::Path> = std::iter::once(fonts_dir.as_path())
        .chain(o.fonts.iter().map(std::path::PathBuf::as_path))
        .collect();
    fonts::load_cache(&fonts_dir)?;
    text::load_fonts(&dirs)?;
    limits::limit(o.limits);
    if let Some(n) = o.jobs {
        turns::limit_jobs(n);
    }
    o.photos
        .dir
        .get_or_insert_with(|| store.root().join("photos"));
    photos::configure(o.photos);
    video::configure(video::Settings {
        ffmpeg: o.ffmpeg,
        encoder: o.encoder,
    });
    let server = Server::new(store, o.renderer, reads, !o.no_motion);
    if let Some(scene) = render {
        let report = server
            .render_file(&RenderFile {
                scene: scene.into(),
                out: o.out,
                sizes: o.sizes,
                rows: o.rows,
                format: o.format,
                time: o.time,
                quality: o.quality,
                max_kb: o.max_kb,
                pages: o.pages,
                preview: o.preview,
                check: o.check,
            })
            .await
            .map_err(anyhow::Error::msg)?;
        print!("{}", report.text);
        photos::report();
        // A script or CI job fails on a broken design.
        return Ok(ExitCode::from(u8::from(report.defects)));
    }
    server
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(ExitCode::SUCCESS)
}
