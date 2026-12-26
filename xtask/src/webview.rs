//! `cargo xtask webview`: build the graph viewer (crate `okami-webview`)
//! to WebAssembly for the VS Code extension.
//!
//! 1. `cargo build -p okami-webview --target wasm32-unknown-unknown --profile wasm`
//! 2. `wasm-bindgen --target web` turns the raw `.wasm` into a module plus
//!    the JavaScript glue that loads it, written to
//!    `tools/okami-vscode/media/webview/` (git-ignored: a build output).

use std::path::{Path, PathBuf};

use crate::wasm::{TARGET, bindgen, cargo, check_tools, run};

const PROFILE: &str = "wasm";

/// okami's own folder.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

pub fn build() -> Result<(), String> {
    let root = root();
    check_tools(&root)?;

    println!("building okami-webview for {TARGET}…");
    let args = ["build", "-p", "okami-webview", "--lib", "--target", TARGET, "--profile", PROFILE];
    run(cargo().current_dir(&root).args(args), "cargo build")?;

    let wasm = root.join("target").join(TARGET).join(PROFILE).join("okami_webview.wasm");
    let out = root.join("tools/okami-vscode/media/webview");
    bindgen(&wasm, &out)?;
    let size = std::fs::metadata(out.join("okami_webview_bg.wasm")).map(|m| m.len()).unwrap_or(0);
    println!("done: {:.1} MB", size as f64 / 1e6);
    Ok(())
}
