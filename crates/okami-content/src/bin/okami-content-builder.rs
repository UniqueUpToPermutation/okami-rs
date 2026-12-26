//! `okami-content-builder`: compile a content folder (see `okami_content`).
//!
//! ```text
//! okami-content-builder                      # in a project: content/ → target/content/
//! okami-content-builder <content> <out>      # any folders
//! okami-content-builder --force ...          # rebuild everything
//! okami-content-builder --bundle <file>      # in a project: build, then pack it with its config, for the browser
//! okami-content-builder --describe           # print the importers and their parameters (JSON)
//! okami-content-builder --inspect <file> [<content> <out>]
//!                                           # describe a generator output (file.gen.toml#gen.out) or a function for its inspector (JSON)
//! ```
//!
//! `--describe` and `--inspect` are for editors: the VS Code content
//! browser builds its property inspector from the first
//! (`okami_protocol::content::ContentSchema`), the inspector shows the
//! second (`okami_protocol::material::MaterialInspection`; the file, a
//! `.gen.toml` (`#<generator>.<output>` after it for that output) or a
//! `.function.toml`, is a path in the content folder). Both print one line
//! of JSON.
//!
//! Exits with 1 if any file failed (the others are still built).
//!
//! Like a running engine, it shows its graph in the VS Code extension (the
//! defaults → overrides → compile blocks it ran), at `OKAMI_VSCODE`, else the
//! project's `[vscode] address`, else the default; `OKAMI_VSCODE=off` doesn't
//! connect.

use std::{path::PathBuf, process::ExitCode};

use okami_content::{BuildOptions, Importers, Inspect, build, bundle, inspect};
use okami_engine::Project;

const USAGE: &str = "usage: okami-content-builder [--force] [<content folder> <output folder>]\n       okami-content-builder [--force] --bundle <file>\n       okami-content-builder --describe\n       okami-content-builder --inspect <file.gen.toml[#gen.out] or function> [<content folder> <output folder>]";

fn main() -> ExitCode {
    let mut force = false;
    let mut folders = Vec::new();
    // `--inspect <file>`: the generator output or function to describe instead of building.
    let mut inspected = None;
    // `--bundle <file>`: where to write the project, packed.
    let mut packed = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--force") => force = true,
            Some("--describe") => return describe(),
            Some("--bundle") => match args.next() {
                Some(file) => packed = Some(PathBuf::from(file)),
                None => {
                    eprintln!("--bundle needs the file to write");
                    eprintln!("{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            Some("--inspect") => match args.next().and_then(|a| a.into_string().ok()) {
                Some(file) => inspected = Some(file),
                None => {
                    eprintln!("--inspect needs a generator output or a function (its path in the content folder)");
                    eprintln!("{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            Some("-h" | "--help") => {
                println!("{USAGE}");
                println!();
                println!("Without folders, builds the project around the current directory:");
                println!("content/ into target/content/.");
                return ExitCode::SUCCESS;
            }
            Some(flag) if flag.starts_with('-') => {
                eprintln!("unknown option {flag}");
                eprintln!("{USAGE}");
                return ExitCode::FAILURE;
            }
            _ => folders.push(PathBuf::from(arg)),
        }
    }

    if packed.is_some() && !folders.is_empty() {
        eprintln!("--bundle packs the project around the current directory: it takes no folders");
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    }

    // The project around here, if any: its folders by default, and its name
    // and VS Code address for showing the build.
    let project = std::env::current_dir().ok().and_then(|here| Project::find(&here).ok());
    let (content, out) = match (folders.as_slice(), &project) {
        ([content, out], _) => (content.clone(), out.clone()),
        ([], Some(project)) => (project.content_dir(), project.root().join("target").join("content")),
        ([], None) => {
            eprintln!("error: not in an okami project (no okami.toml here or above); give the folders");
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(file) = inspected {
        return print_json(&inspect(&content, &out, &file));
    }
    let vscode = match &project {
        Some(project) => project.vscode_address().map(|address| (address, format!("{} · content", project.name()))),
        None => okami_vscode::address_from_env().map(|address| (address, "okami content".to_owned())),
    }
    .map(|(address, app)| Inspect { address, app });

    println!("{} → {}", content.display(), out.display());
    let report = match build(&content, &out, &Importers::builtin(), &BuildOptions { force, vscode }) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    for file in &report.compiled {
        println!("  compiled {file}");
    }
    for file in &report.removed {
        println!("  removed  {file}");
    }
    for file in &report.shared_written {
        println!("  wrote    {file}");
    }
    for file in &report.shared_removed {
        println!("  removed  {file}");
    }
    for (file, why) in &report.failed {
        eprintln!("  FAILED   {file}: {why}");
    }
    println!(
        "{} compiled, {} up to date, {} removed, {} failed",
        report.compiled.len(),
        report.up_to_date,
        report.removed.len(),
        report.failed.len()
    );
    // Written even if files failed, like the build: the rest still runs.
    if let (Some(file), Some(project)) = (&packed, &project) {
        let written = bundle(project, &out)
            .and_then(|bundle| Ok(bundle.to_bytes()?))
            .and_then(|bytes| Ok(std::fs::write(file, &bytes).map(|()| bytes.len())?));
        match written {
            Ok(size) => println!("bundle → {} ({} KB)", file.display(), size.div_ceil(1024)),
            Err(err) => {
                eprintln!("error: the bundle {}: {err}", file.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if report.failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Print the importers and their parameters as JSON (one line).
fn describe() -> ExitCode {
    print_json(&Importers::builtin().schema())
}

/// Print `value` as one line of JSON.
fn print_json(value: &impl serde::Serialize) -> ExitCode {
    match serde_json::to_string(value) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
