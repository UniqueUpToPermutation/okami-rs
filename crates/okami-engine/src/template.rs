//! Creating a project from the template in `crates/okami-engine/template/`
//! (see [`crate::project`] for the layout), as a git repository with okami
//! as a submodule (docs/design/projects.md).
//!
//! **A project carries its okami.** `.okami` is a git submodule of okami's
//! repository: the project pins the okami commit it builds against, a clone
//! (`git clone --recurse-submodules`) builds the same engine anywhere, and
//! the engine can be changed right there (commit in `.okami`, then the
//! project's new pointer). `Cargo.toml` names okami's crates by
//! `.okami/crates/...`, so no file names a machine's folders.
//!
//! The template's files are compiled into this crate (`include_str!`).
//! `{{name}}` is replaced; `.in` suffixes (which keep Cargo from treating
//! template manifests as real ones) are dropped. `tests/template.rs`
//! creates a project and runs its modules.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

const FILES: &[(&str, &str)] = &[
    ("okami.toml", include_str!("../template/okami.toml")),
    ("Cargo.toml.in", include_str!("../template/Cargo.toml.in")),
    ("README.md", include_str!("../template/README.md")),
    (".gitignore", include_str!("../template/.gitignore")),
    (".vscode/tasks.json", include_str!("../template/.vscode/tasks.json")),
    (".vscode/launch.json", include_str!("../template/.vscode/launch.json")),
    (".vscode/extensions.json", include_str!("../template/.vscode/extensions.json")),
    ("config/engine.toml", include_str!("../template/config/engine.toml")),
    ("config/render.toml", include_str!("../template/config/render.toml")),
    ("config/audio.toml", include_str!("../template/config/audio.toml")),
    ("content/README.md", include_str!("../template/content/README.md")),
    ("crates/app/Cargo.toml.in", include_str!("../template/crates/app/Cargo.toml.in")),
    ("crates/app/src/main.rs", include_str!("../template/crates/app/src/main.rs")),
];

/// The folder inside a project holding okami: a git submodule.
pub const OKAMI_FOLDER: &str = ".okami";

/// okami's repository: where a new project's submodule comes from.
pub const OKAMI_REPOSITORY: &str = "https://github.com/UniqueUpToPermutation/okami-rs.git";

/// The environment variable naming the okami source folder.
pub const SOURCE_VAR: &str = "OKAMI_SOURCE";

/// The project's own git settings, so working on okami inside it takes no
/// extra steps: pulls and checkouts update `.okami` too, and pushing the
/// project first pushes the okami commits it points at.
const GIT_SETTINGS: &[(&str, &str)] = &[("submodule.recurse", "true"), ("push.recurseSubmodules", "on-demand")];

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("{0} already exists and isn't empty")]
    NotEmpty(PathBuf),
    #[error("a project name can't be empty, or contain quotes, backslashes or line breaks")]
    BadName,
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("`git {command}` failed: {message}")]
    Git { command: String, message: String },
}

/// Whether `dir` is the okami source folder.
pub fn is_okami_source(dir: &Path) -> bool {
    dir.join("crates/okami-engine/Cargo.toml").is_file()
}

/// Find the okami source folder at run time (never a path built in): the
/// `OKAMI_SOURCE` variable, else a folder above this program (tools run
/// from okami's `target/`), else a folder at or above the current one.
pub fn find_okami_source() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(SOURCE_VAR).map(PathBuf::from) {
        return is_okami_source(&dir).then_some(dir);
    }
    let exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    [exe, cwd]
        .into_iter()
        .flatten()
        .find_map(|start| start.ancestors().find(|dir| is_okami_source(dir)).map(Path::to_path_buf))
}

/// `project`'s okami: its `.okami` folder, if it holds the okami source
/// (the submodule is checked out).
pub fn project_okami(project: &Path) -> Option<PathBuf> {
    let okami = project.join(OKAMI_FOLDER);
    is_okami_source(&okami).then_some(okami)
}

/// The okami commit `project` builds against (its submodule's, short), if
/// it's checked out.
pub fn okami_commit(project: &Path) -> Option<String> {
    let okami = project_okami(project)?;
    let out = Command::new("git").arg("-C").arg(okami).args(["rev-parse", "--short", "HEAD"]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Run `git <args>` in `dir`.
fn git(dir: &Path, args: &[&str]) -> Result<(), CreateError> {
    let failed = |message: String| CreateError::Git { command: args.join(" "), message };
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| failed(e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(failed(String::from_utf8_lossy(&out.stderr).trim().to_owned()))
    }
}

/// Create a project called `name` in `dir` (created if missing; must be
/// empty if it exists): the template's files, in a new git repository
/// (branch `main`) with okami's `repository` (usually [`OKAMI_REPOSITORY`];
/// a URL or a folder) as the submodule `.okami`, at its default branch. The
/// project's git settings ([`GIT_SETTINGS`]) are set and everything is
/// staged, ready for a first commit. Copies okami's `Cargo.lock`, so the
/// project starts on the same dependency versions okami is tested with.
pub fn create_project(dir: &Path, name: &str, repository: &str) -> Result<(), CreateError> {
    if name.trim().is_empty() || name.contains(['"', '\\', '\n', '\r']) {
        return Err(CreateError::BadName);
    }
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| CreateError::Io { path, source }
    };
    if dir.exists() && std::fs::read_dir(dir).map_err(io(dir))?.next().is_some() {
        return Err(CreateError::NotEmpty(dir.to_owned()));
    }
    for (relative, text) in FILES {
        let path = dir.join(relative.strip_suffix(".in").unwrap_or(relative));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        std::fs::write(&path, text.replace("{{name}}", name.trim())).map_err(io(&path))?;
    }
    git(dir, &["init", "--quiet", "--initial-branch=main"])?;
    // A folder as the repository (tests, an offline clone) needs git's
    // file transport, which submodules don't allow by default.
    git(dir, &["-c", "protocol.file.allow=always", "submodule", "add", "--quiet", repository, OKAMI_FOLDER])?;
    for (key, value) in GIT_SETTINGS {
        git(dir, &["config", key, value])?;
    }
    let lock = dir.join(OKAMI_FOLDER).join("Cargo.lock");
    if lock.is_file() {
        std::fs::copy(&lock, dir.join("Cargo.lock")).map_err(io(&lock))?;
    }
    git(dir, &["add", "--all"])
}
