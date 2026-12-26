//! [`Build`]: whether two programs are the same game.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use md5::{Digest, Md5};
use okami_engine::Project;
use serde::{Deserialize, Serialize};

/// What a program is made of, so that a host and those who join can tell whether they're the
/// same: each steps the same sim, and reads the state the other wrote, so any
/// difference would show as players in the wrong place, or as nonsense.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// The project's name.
    pub project: String,
    /// What the program was compiled for (`macos aarch64`).
    pub platform: String,
    /// The MD5 of the program's own file. The same code comes out as another file for another
    /// platform, so it says something only between two of the same.
    pub program: String,
    /// The MD5 of the project's content, as written, and the sim's settings.
    pub content: String,
}

impl Build {
    /// This program, playing `project`. Reads all of both: only for who plays with others.
    pub fn of(project: &Project) -> io::Result<Self> {
        let mut program = Md5::new();
        program.update(fs::read(std::env::current_exe()?)?);
        let mut content = Md5::new();
        for module in project.engine().modules.iter().filter(|module| module.kind == "sim") {
            content.update(module.settings.table().to_string());
        }
        match add_folder(&mut content, &project.content_dir()) {
            // A project without content.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            done => done?,
        }
        Ok(Self {
            project: project.name().to_owned(),
            platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            program: hex(program),
            content: hex(content),
        })
    }

    /// Why this one (a host's) and `other` can't play together. `None`: they can.
    pub fn refuses(&self, other: &Build) -> Option<String> {
        if self.project != other.project {
            return Some(format!("this is {:?}, not {:?}", self.project, other.project));
        }
        if self.platform == other.platform && self.program != other.program {
            return Some("its program is another build: build both from the same code, and start both again".into());
        }
        (self.content != other.content)
            .then(|| "its content or its sim settings (config/engine.toml) are different: use the same project, and start both again".into())
    }

    /// Whether `other`'s code can't be compared with this one's.
    pub fn is_unsure_of(&self, other: &Build) -> bool {
        self.platform != other.platform
    }
}

fn hex(hash: Md5) -> String {
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every file under `folder`, each its path and what's in it, in the paths' order. Not those
/// whose name starts with a dot: they're the system's (`.DS_Store`), not the project's.
fn add_folder(hash: &mut Md5, folder: &Path) -> io::Result<()> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut folders = vec![(String::new(), folder.to_owned())];
    while let Some((name, folder)) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let file = entry.file_name().to_string_lossy().into_owned();
            if file.starts_with('.') {
                continue;
            }
            // `/` on every platform.
            let name = format!("{name}/{file}");
            // (Follows links, as reading the content does.)
            if fs::metadata(entry.path())?.is_dir() {
                folders.push((name, entry.path()));
            } else {
                files.push((name, entry.path()));
            }
        }
    }
    files.sort();
    for (name, path) in files {
        let mut bytes = fs::read(path)?;
        // Git writes text files with other line ends on Windows.
        if name.ends_with(".toml") {
            bytes.retain(|&byte| byte != b'\r');
        }
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(platform: &str, program: &str, content: &str) -> Build {
        let [platform, program, content] = [platform, program, content].map(str::to_owned);
        Build { project: "demo".into(), platform, program, content }
    }

    #[test]
    fn only_the_same_game_plays_together() {
        let host = build("macos aarch64", "1", "a");
        assert_eq!(host.refuses(&host), None);
        assert!(host.refuses(&build("macos aarch64", "2", "a")).unwrap().contains("another build"));
        assert!(host.refuses(&build("macos aarch64", "1", "b")).unwrap().contains("content"));
        assert!(host.refuses(&Build { project: "other".into(), ..host.clone() }).unwrap().contains("demo"));
        // Another platform's file is always another.
        let windows = build("windows x86_64", "2", "a");
        assert_eq!((host.refuses(&windows), host.is_unsure_of(&windows)), (None, true));
        assert!(host.refuses(&build("windows x86_64", "2", "b")).is_some());
    }

    #[test]
    fn content_is_the_same_with_other_line_ends_only() {
        let folder = std::env::temp_dir().join(format!("okami-net-same-{}", std::process::id()));
        fs::create_dir_all(folder.join("scenes")).unwrap();
        let of = |name: &str, text: &str| {
            fs::write(folder.join(name), text).unwrap();
            let mut hash = Md5::new();
            add_folder(&mut hash, &folder).unwrap();
            hex(hash)
        };
        let first = of("scenes/main.scene.toml", "a = 1\nb = 2\n");
        assert_eq!(of("scenes/main.scene.toml", "a = 1\r\nb = 2\r\n"), first);
        assert_eq!(of(".DS_Store", "x"), first);
        let changed = of("scenes/main.scene.toml", "a = 1\nb = 3\n");
        assert_ne!(changed, first);
        assert_ne!(of("more.toml", ""), changed);
        fs::remove_dir_all(folder).unwrap();
    }
}
