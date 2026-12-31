//! The project template: creating a project, loading it, and running it
//! with its settings.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use okami_block::{Delivery, InterfaceKind};
use okami_engine::{OKAMI_FOLDER, Project, Registry, Runtime, create_project, find_okami_source, okami_commit, project_okami};

/// This checkout, found at run time (the test runs inside it): the
/// repository new projects take okami from here (a real project takes it
/// from GitHub), cloned locally, so the tests need no network.
fn okami() -> PathBuf {
    find_okami_source().expect("tests run inside the okami repository").canonicalize().unwrap()
}

/// As git takes it: on Windows, `canonicalize` gives `\\?\C:\...`, which git
/// reads as a network host, and `.gitmodules` would escape the backslashes.
fn repository() -> String {
    let path = okami().to_string_lossy().into_owned();
    if cfg!(windows) { path.trim_start_matches(r"\\?\").replace('\\', "/") } else { path }
}

/// Every file under `dir`, not inside okami's checkout or git's own folder.
fn files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && entry.file_name() != OKAMI_FOLDER && entry.file_name() != ".git" {
            out.extend(files(&entry.path()));
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
    out
}

/// `git <args>` in `dir`, its output.
fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("okami-{name}-{}-{nanos}", std::process::id()))
}

#[test]
fn creates_a_loadable_project() {
    let dir = scratch("project");
    create_project(&dir, "My Show", &repository()).unwrap();

    for file in [
        "okami.toml",
        "Cargo.toml",
        "Cargo.lock",
        "config/engine.toml",
        "config/render.toml",
        "config/audio.toml",
        "content/README.md",
        "crates/app/Cargo.toml",
        "crates/app/src/main.rs",
        ".vscode/tasks.json",
        ".gitmodules",
    ] {
        assert!(dir.join(file).is_file(), "{file} missing");
    }
    assert!(!dir.join("Cargo.toml.in").exists());
    // okami is the submodule .okami, reached by a relative path...
    let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains(r#"path = ".okami/crates/okami-engine""#), "{cargo}");
    assert!(cargo.contains(r#"exclude = [".okami"]"#), "okami's crates must keep their own workspace: {cargo}");
    assert_eq!(project_okami(&dir), Some(dir.join(OKAMI_FOLDER)));
    assert!(okami_commit(&dir).is_some_and(|c| !c.is_empty()));
    let modules = std::fs::read_to_string(dir.join(".gitmodules")).unwrap();
    assert!(modules.contains("path = .okami") && modules.contains(&repository()), "{modules}");
    assert!(!std::fs::read_to_string(dir.join(".gitignore")).unwrap().contains(".okami"), "the submodule is committed");
    // ...and no other file names this machine's folders (Cargo.lock is
    // okami's own, copied; it holds no paths either). `.gitmodules` names
    // where okami came from: here this checkout, for a real project GitHub.
    let here = okami().to_string_lossy().into_owned();
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    for file in files(&dir).into_iter().filter(|f| !f.ends_with(".gitmodules")) {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&here), "{} names the okami folder", file.display());
        assert!(home.is_empty() || !text.contains(&home), "{} names the home folder", file.display());
        assert!(!text.contains("{{"), "{} has a placeholder left", file.display());
    }

    // A git repository on `main`, everything staged for a first commit,
    // set up so working on okami inside it takes no extra steps.
    assert_eq!(git(&dir, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
    let staged = git(&dir, &["status", "--porcelain"]);
    for path in ["okami.toml", "Cargo.lock", ".okami", ".gitmodules", "crates/app/src/main.rs"] {
        assert!(staged.lines().any(|l| l.starts_with("A ") && l.ends_with(path)), "{path} isn't staged:\n{staged}");
    }
    assert_eq!(git(&dir, &["config", "submodule.recurse"]).trim(), "true");
    assert_eq!(git(&dir, &["config", "push.recurseSubmodules"]).trim(), "on-demand");

    let project = Project::load(&dir).unwrap();
    assert_eq!(project.name(), "My Show");
    let modules: Vec<&str> = project.engine().modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(modules, ["winit", "content", "render", "audio", "sim"]);
    // Found from inside, too (what `cargo run -p app` relies on).
    assert_eq!(Project::find(&dir.join("crates/app/src")).unwrap().name(), "My Show");

    // Not over an existing project.
    assert!(create_project(&dir, "Again", &repository()).unwrap_err().to_string().contains("isn't empty"));
    assert!(create_project(&scratch("bad"), "a\"b", &repository()).is_err());
    // A repository that isn't one: git's error, not a half-made project
    // passed off as done.
    let broken = scratch("broken");
    let err = create_project(&broken, "Broken", &scratch("nowhere").to_string_lossy()).unwrap_err();
    assert!(err.to_string().contains("submodule add"), "{err}");
    let _ = std::fs::remove_dir_all(&broken);

    // Cleaning up removes the project and its clone of okami, not okami.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(okami().join("crates/okami-engine/Cargo.toml").is_file());
}

#[test]
fn the_template_sim_runs() {
    let dir = scratch("sim");
    create_project(&dir, "Sim test", &repository()).unwrap();
    // Only the sim (no sound card or window in tests), no VS Code.
    let config = std::fs::read_to_string(dir.join("config/engine.toml"))
        .unwrap()
        .replace(r#"modules = ["winit", "content", "render", "audio", "sim"]"#, r#"modules = ["sim"]"#)
        .replace(r#"address = "127.0.0.1:7878""#, r#"address = "off""#);
    std::fs::write(dir.join("config/engine.toml"), config).unwrap();

    let mut registry = Registry::builtin();
    okami_sim::register(&mut registry);
    let mut runtime = Runtime::start(Project::load(&dir).unwrap(), &registry);
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());

    // Listen to the deltas it publishes, by ID, as a tool would (once
    // started, the runner is on its thread, so not by handle).
    let receiver = {
        let mut engine = runtime.engine().lock().unwrap();
        let snapshot = engine.snapshot();
        let out = snapshot.workstreams[0]
            .blocks
            .iter()
            .flat_map(|b| &b.interfaces)
            .find(|i| i.kind == InterfaceKind::Outbox && i.path == "publish/render_delta")
            .expect("the delta outbox")
            .id;
        engine.listen_id::<okami_visual::RenderDelta>(out, Delivery::Queue(16)).unwrap()
    };
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), ["sim"]);

    // No renderer hands deltas back: the template's one is published, then
    // the sim waits (until shutdown wakes it).
    let start = Instant::now();
    let mut deltas = Vec::new();
    while deltas.is_empty() && start.elapsed() < Duration::from_secs(5) {
        deltas.extend(receiver.drain());
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    deltas.extend(receiver.drain());
    // No content module, so no scene: nothing in them (a scene's root
    // would carry the clear colour, docs/design/scene-forest.md).
    assert_eq!(deltas.len(), 1);
    drop(runtime);
    std::fs::remove_dir_all(&dir).unwrap();
}
