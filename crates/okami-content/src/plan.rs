//! The build's plan: which blocks the content folder needs and how their
//! parameters flow, as plain data. [`build`](crate::build) culls it to what
//! changed, then turns what's left into blocks.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use okami_asset::graph::GeneratorFile;

use crate::{
    ContentError,
    importer::{AnyImporter, Importers},
    load::compiled_path,
    manifest::checksum,
};

pub(crate) struct Plan {
    /// Every node's upstream comes before it.
    pub nodes: Vec<Node>,
    pub importers: Vec<Arc<dyn AnyImporter>>,
    /// Files that look like configuration but configure nothing.
    pub warnings: Vec<String>,
}

pub(crate) struct Node {
    /// Its name in the manifest: a path in the content folder (`/`
    /// separated), or `@defaults/<kind>`.
    pub key: String,
    pub importer: usize,
    pub kind: NodeKind,
    /// Where its parameters come from (`None` for defaults).
    pub upstream: Option<usize>,
    /// MD5 of what it's built from.
    pub checksum: String,
}

pub(crate) enum NodeKind {
    Defaults,
    Override { text: String },
    Compile { source: PathBuf, output: PathBuf },
}

/// Whether a file named `name` is a source of the importer number `i`: it
/// takes it, and none takes it by a longer extension (`a.heightmap.png` is
/// a heightmap, not a texture).
fn handled_by(importers: &[Arc<dyn AnyImporter>], i: usize, name: &str) -> bool {
    let longest = importers.iter().filter_map(|importer| importer.handles(name)).max();
    longest.is_some() && importers[i].handles(name) == longest
}

/// Plan the build of everything in `content` into `out`.
pub(crate) fn plan(content: &Path, out: &Path, importers: &Importers) -> Result<Plan, ContentError> {
    let files = scan(content)?;
    // `@` names the output folder's generated part (`@shaders/`): a source
    // there would be compiled over a shared output.
    if let Some(rel) = files.iter().find(|f| f.starts_with('@')) {
        return Err(ContentError::Invalid(format!(
            "{rel}: a name starting with @ is kept for generated files; rename it"
        )));
    }
    let importers = importers.list.clone();
    let mut nodes = Vec::new();
    let mut warnings = Vec::new();
    let read = |rel: &str| -> Result<Vec<u8>, ContentError> {
        let path = content.join(rel);
        std::fs::read(&path).map_err(ContentError::io(path))
    };

    for (i, importer) in importers.iter().enumerate() {
        let defaults = nodes.len();
        nodes.push(Node {
            key: format!("@defaults/{}", importer.kind()),
            importer: i,
            kind: NodeKind::Defaults,
            upstream: None,
            checksum: checksum(importer.defaults_fingerprint().as_bytes()),
        });

        // Folder overrides, shallowest first, each fed by the nearest one
        // above it (or the defaults).
        let mut folders: BTreeMap<String, usize> = BTreeMap::new();
        let mut configs: Vec<&String> = files.iter().filter(|f| file_name(f) == importer.config()).collect();
        configs.sort_by_key(|f| f.matches('/').count());
        for rel in configs {
            let upstream = nearest(&folders, folder(rel)).unwrap_or(defaults);
            let bytes = read(rel)?;
            folders.insert(folder(rel).to_owned(), nodes.len());
            nodes.push(Node {
                key: rel.clone(),
                importer: i,
                kind: NodeKind::Override { text: String::from_utf8_lossy(&bytes).into_owned() },
                upstream: Some(upstream),
                checksum: checksum(&bytes),
            });
        }

        // Each source file: its own override (`a.png.toml`) if any, then
        // its compile block.
        for rel in files.iter().filter(|f| handled_by(&importers, i, file_name(f))) {
            let mut upstream = nearest(&folders, folder(rel)).unwrap_or(defaults);
            let own = format!("{rel}.toml");
            if files.contains(&own) {
                let bytes = read(&own)?;
                nodes.push(Node {
                    key: own,
                    importer: i,
                    kind: NodeKind::Override { text: String::from_utf8_lossy(&bytes).into_owned() },
                    upstream: Some(upstream),
                    checksum: checksum(&bytes),
                });
                upstream = nodes.len() - 1;
            }
            nodes.push(Node {
                key: rel.clone(),
                importer: i,
                kind: NodeKind::Compile {
                    source: content.join(rel),
                    output: compiled_path(out, rel, importer.output()),
                },
                upstream: Some(upstream),
                checksum: checksum(&read(rel)?),
            });
        }

        // Files of other kinds holding sources of this one (a scene's
        // generators): built from the whole file, rebuilt when its part
        // of it changes. Keyed apart from the file's own kind's build; the
        // file's settings (`a.scene.toml.toml`) are that kind's.
        for rel in &files {
            let Some(part) = importer.hosted(file_name(rel), &read(rel)?) else { continue };
            nodes.push(Node {
                key: hosted_key(rel, importer.kind()),
                importer: i,
                kind: NodeKind::Compile {
                    source: content.join(rel),
                    output: compiled_path(out, rel, importer.output()),
                },
                upstream: Some(nearest(&folders, folder(rel)).unwrap_or(defaults)),
                checksum: checksum(&part),
            });
        }
    }

    // TOML files that configure nothing are probably mistakes, unless a
    // compile reads them (`lambert.function.toml`).
    let read_by_compiles = |rel: &str| {
        let name = file_name(rel);
        importers.iter().flat_map(|i| i.reads()).any(|ext| {
            name.len() > ext.len() + 1
                && name.as_bytes()[name.len() - ext.len() - 1] == b'.'
                && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
        })
    };
    for rel in files.iter().filter(|f| GeneratorFile::is_library(f)) {
        let text = read(rel).ok().and_then(|b| String::from_utf8(b).ok());
        // Named by the kind it makes: views and pickers go by it. (One that
        // doesn't read fails its build, which says why.)
        if let Some(kind) = GeneratorFile::named_kind(rel)
            && let Some(file) = text.as_deref().and_then(|t| GeneratorFile::parse(t).ok())
            // (An effect is its particles and what they're drawn with.)
            && let Some(other) = file.generators.iter().flat_map(|g| &g.outputs).find(|o| {
                let made = o.kind.name();
                made != kind && !(kind == "particles" && matches!(made, "material" | "texture"))
            })
        {
            let made = other.kind.name();
            warnings.push(format!("{rel}: named a {kind}'s, yet `{}` is a {made}: a file making several kinds is a `.gen.toml`", other.name));
        }
        if text.is_some_and(|t| {
            t.parse::<toml::Table>().is_ok_and(|t| ["entity", "track", "sound", "clip", "animation"].iter().any(|key| t.contains_key(*key)))
        }) {
            warnings.push(format!(
                "{rel}: its [[entity]], [[track]] and [[sound]] tables aren't used: it holds generators; entities and their tracks go in a `.scene.toml` (which may hold generators too)"
            ));
        }
    }
    for rel in files.iter().filter(|f| extension(f).is_some_and(|e| e.eq_ignore_ascii_case("toml"))) {
        if !nodes.iter().any(|n| &n.key == rel) && !read_by_compiles(rel) {
            let configs: Vec<&str> = importers.iter().map(|i| i.config()).collect();
            warnings.push(format!(
                "{rel}: not used (a folder's settings are named {}; a file's are the file's name + .toml)",
                configs.join(" or ")
            ));
        }
    }
    Ok(Plan { nodes, importers, warnings })
}

/// The build of what `rel` (another kind's file) holds of `kind`:
/// `scenes/main.scene.toml (generator)`.
pub(crate) fn hosted_key(rel: &str, kind: &str) -> String {
    format!("{rel} ({kind})")
}

/// Every file under `content`, relative and `/` separated, sorted. Hidden
/// files and folders (`.git`, `.DS_Store`) are skipped.
fn scan(content: &Path) -> Result<Vec<String>, ContentError> {
    let mut files = Vec::new();
    let walk = walkdir::WalkDir::new(content).sort_by_file_name().into_iter();
    for entry in walk.filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')) {
        let entry = entry.map_err(|err| {
            let path = err.path().unwrap_or(content).to_path_buf();
            ContentError::Io { path, source: err.into() }
        })?;
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(content).expect("under the content folder");
            let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            files.push(parts.join("/"));
        }
    }
    Ok(files)
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// The folder part of `a/b/c.png`: `a/b` (`""` at the top).
fn folder(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn extension(rel: &str) -> Option<&str> {
    file_name(rel).rsplit_once('.').map(|(_, ext)| ext)
}

/// The override of `dir` or of the closest folder above it.
fn nearest(folders: &BTreeMap<String, usize>, mut dir: &str) -> Option<usize> {
    loop {
        if let Some(&node) = folders.get(dir) {
            return Some(node);
        }
        if dir.is_empty() {
            return None;
        }
        dir = folder(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!((folder("a/b/c.png"), folder("c.png")), ("a/b", ""));
        assert_eq!((extension("a/b.c/d.PNG"), extension("a/README")), (Some("PNG"), None));
        let folders = BTreeMap::from([("".to_owned(), 0), ("a/b".to_owned(), 1)]);
        assert_eq!(nearest(&folders, "a/b/c"), Some(1));
        assert_eq!(nearest(&folders, "a"), Some(0));
        assert_eq!(nearest(&BTreeMap::new(), "a"), None);
    }
}
