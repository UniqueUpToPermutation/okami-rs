//! `okami-material-preview <content folder> <material>`: the material
//! preview for the VS Code material inspector (see the crate's docs).
//! JSON lines: commands on stdin, events on stdout (frames, errors). Runs
//! until stdin closes.
//!
//! Everything is workstreams of one block engine ([`okami_preview::app`]),
//! shown under VS Code's Workstreams (its structure sent on stdout too,
//! once the extension asks on stdin); this thread only publishes it.

use std::path::PathBuf;

use okami_preview::{app, vscode_link::ErrorLog};

fn main() {
    // Render errors (a shader that doesn't build) are logged by the
    // renderer: they go to the inspector too (once the link's up).
    log::set_logger(&ERRORS).ok();
    log::set_max_level(log::LevelFilter::Warn);

    let mut args = std::env::args().skip(1);
    let (Some(content), Some(material)) = (args.next(), args.next()) else {
        eprintln!("usage: okami-material-preview <content folder> <material, content-relative>");
        std::process::exit(2);
    };
    // Named by the material, so a restarted preview replaces its
    // predecessor in VS Code's list.
    let name = format!("material preview · {material}");
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    match app::build(&PathBuf::from(content), &material, Some(input), Box::new(std::io::stdout()), name) {
        Ok(app) => {
            ERRORS.connect(app.link.clone());
            app.run();
        }
        Err(message) => {
            // Nothing to say it with but stderr (the extension's log).
            eprintln!("error: the preview's workstreams: {message}");
            std::process::exit(1);
        }
    }
}

/// Errors logged (by the renderer) go to the inspector.
static ERRORS: ErrorLog = ErrorLog::new();
