//! Building for WebAssembly: what `webview` and `web` share.

use std::{path::Path, process::Command};

pub const TARGET: &str = "wasm32-unknown-unknown";

/// The cargo running this xtask.
pub fn cargo() -> Command {
    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
}

/// Run `command`; `what` names it if it fails.
pub fn run(command: &mut Command, what: &str) -> Result<(), String> {
    let status = command.status().map_err(|e| format!("running {what}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what} failed")) }
}

/// Turn the raw `wasm` into a module and the JavaScript that loads it, in `out`.
pub fn bindgen(wasm: &Path, out: &Path) -> Result<(), String> {
    println!("wasm-bindgen → {}", out.display());
    run(
        Command::new("wasm-bindgen").arg(wasm).arg("--out-dir").arg(out).args(["--target", "web", "--no-typescript"]),
        "wasm-bindgen",
    )
}

/// The wasm target and a `wasm-bindgen` matching the crate version in the
/// Cargo.lock of the workspace `root` (they must be identical), with instructions if not.
pub fn check_tools(root: &Path) -> Result<(), String> {
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).map_err(|e| format!("reading Cargo.lock: {e}"))?;
    let wanted = lock
        .split("[[package]]")
        // Compare whole lines: `lines()` strips `\r` too, and git may check
        // Cargo.lock out with CRLF endings (core.autocrlf on Windows).
        .find(|p| p.lines().any(|l| l == "name = \"wasm-bindgen\""))
        .and_then(|p| p.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"')))
        .ok_or("wasm-bindgen isn't in Cargo.lock")?
        .to_owned();
    let install = format!("cargo install wasm-bindgen-cli --version {wanted} --locked");
    let output = Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .map_err(|_| format!("wasm-bindgen isn't installed; run:\n  {install}"))?;
    let have = String::from_utf8_lossy(&output.stdout);
    if have.split_whitespace().nth(1) != Some(wanted.as_str()) {
        return Err(format!("wasm-bindgen is {}, the project needs {wanted}; run:\n  {install}", have.trim()));
    }
    let targets = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if let Ok(targets) = targets
        && !String::from_utf8_lossy(&targets.stdout).lines().any(|t| t == TARGET)
    {
        return Err(format!("the {TARGET} target isn't installed; run:\n  rustup target add {TARGET}"));
    }
    Ok(())
}
