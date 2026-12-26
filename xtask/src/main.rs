//! Project automation, run as `cargo xtask <command>` (see `.cargo/config.toml`).
//!
//! The "xtask" pattern: helper commands are an ordinary Rust binary in the
//! workspace instead of shell scripts, so they work the same on every OS.

mod env_brdf;
mod golden;
mod models;
mod wasm;
mod web;
mod webview;

use std::process::ExitCode;

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  golden                 review golden-image test failures (opens a report,
                         asks whether to accept each one)
  golden accept <name>…  accept the new rendering(s) of the named examples
  golden accept --all    accept every failing example
  golden clean           delete leftover .actual.png / .diff.png files
  webview                build the VS Code graph viewer (WebAssembly) into
                         tools/okami-vscode/media/webview
  web [options]          build the okami project around the current folder as
                         a web page, into its target/web/. From a project:
                         cargo run --manifest-path .okami/Cargo.toml -p xtask -- web
      --dev              quicker to build, bigger and slower to run; into
                         target/web-dev/
      --serve            then serve it on this machine until Ctrl-C
      --open [<scene>]   serve it and open it in the browser, starting that
                         scene (scenes/level.scene.toml; else OKAMI_SCENE's,
                         else the project's)
  env-brdf               bake the environment BRDF table (ambient light's
                         reflections) into okami-asset
  models                 download the example projects' models that aren't
                         in the repository (the chess set)
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args.as_slice() {
        ["golden"] | ["golden", "review"] => golden::review(),
        ["golden", "accept", names @ ..] if !names.is_empty() => golden::accept(names),
        ["golden", "clean"] => golden::clean(),
        ["webview"] => webview::build(),
        ["web", options @ ..] => web::build(options),
        ["models"] => models::fetch(),
        ["env-brdf"] => env_brdf::write(),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
