//! [`build`]: compile a content folder, rebuilding only what changed.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use okami_block::{Block, BlockId, Engine, InterfaceId, Key, LinkError, Linker, Ports, Registrar, Workstream};
use okami_vscode::{ClientOptions, Inspection};

use crate::{
    ContentError, Importers, Outcome,
    importer::AnyImporter,
    manifest::{Manifest, checksum},
    params::write_atomically,
    plan::{NodeKind, Plan, plan},
};

/// The label of the build graph's workstream (as VS Code shows it).
pub const BUILD_WORKSTREAM: &str = "build";

/// How to build.
#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// Rebuild everything, whatever the manifest says.
    pub force: bool,
    /// Show the build graph in VS Code, as a running engine shows its own.
    pub vscode: Option<Inspect>,
}

/// Where and as what the build shows up in VS Code.
#[derive(Debug, Clone)]
pub struct Inspect {
    /// The extension's address (`host:port`), e.g.
    /// `Project::vscode_address()`.
    pub address: String,
    /// The session's name there. A later build with the same name replaces
    /// it.
    pub app: String,
}

/// What a build did. Paths are as named in the content folder.
#[derive(Debug, Default, PartialEq)]
pub struct BuildReport {
    pub compiled: Vec<String>,
    /// (file, why)
    pub failed: Vec<(String, String)>,
    /// Files that were already built from what's there now.
    pub up_to_date: usize,
    /// Sources gone since the last build, whose outputs were deleted.
    pub removed: Vec<String>,
    /// Problems that don't stop the build (unused TOML files).
    pub warnings: Vec<String>,
    /// Shared outputs written (`@shaders/<key>.shader`), relative to the
    /// output folder: new, or changed.
    pub shared_written: Vec<String>,
    /// Shared outputs deleted because nothing names them any more.
    pub shared_removed: Vec<String>,
}

/// Compile everything in `content` that changed since the last build into
/// `out` (see the [crate docs](crate)). A file that fails is reported and
/// tried again next time; the others are built regardless.
pub fn build(
    content: &Path,
    out: &Path,
    importers: &Importers,
    options: &BuildOptions,
) -> Result<BuildReport, ContentError> {
    // The engine VS Code is shown: the connection's own workstreams, then
    // the build's. Connecting starts now, on their threads, while the
    // folder is read.
    let mut engine = Engine::new();
    let vscode = options.vscode.as_ref().and_then(|inspect| {
        // A short connect timeout: a build shouldn't wait long for a VS Code
        // that isn't there (on Windows a refused loopback connection takes
        // the whole timeout).
        let options = ClientOptions {
            app: inspect.app.clone(),
            connect_timeout: Duration::from_millis(300),
            ..Default::default()
        };
        match Inspection::add(&mut engine, &inspect.address, options) {
            Ok(mut vscode) => {
                vscode.run(&mut engine);
                Some(vscode)
            }
            Err(err) => {
                log::warn!("no connection to VS Code: {err}");
                None
            }
        }
    });
    let plan = plan(content, out, importers)?;
    let old = if options.force { Manifest::default() } else { Manifest::load(out) };
    let mut report = BuildReport { warnings: plan.warnings.clone(), ..Default::default() };

    // Dirty: changed since the last build (itself, a file its compile
    // read, or an output gone), or downstream of something that did.
    // Upstream nodes come first, so one pass sees every ancestor.
    let mut dirty = vec![false; plan.nodes.len()];
    for (i, node) in plan.nodes.iter().enumerate() {
        let changed = old.checksums.get(&node.key) != Some(&node.checksum)
            || matches!(&node.kind, NodeKind::Compile { output, .. } if !output.is_file())
            || dependency_changed(content, old.dependencies.get(&node.key))
            || old.shared.get(&node.key).is_some_and(|shared| shared.iter().any(|s| !out.join(s).is_file()));
        dirty[i] = changed || node.upstream.is_some_and(|up| dirty[up]);
    }
    // Keep the dirty compile blocks and everything upstream of them: their
    // parameters come from there, even where nothing changed.
    let mut keep = vec![false; plan.nodes.len()];
    for (i, node) in plan.nodes.iter().enumerate().rev() {
        let compile = matches!(node.kind, NodeKind::Compile { .. });
        if (compile && dirty[i]) || keep[i] {
            keep[i] = true;
            if let Some(up) = node.upstream {
                keep[up] = true;
            }
        }
    }

    let outcomes = if keep.iter().any(|&k| k) {
        run(content, &plan, &keep, &mut engine, vscode.as_ref())?
    } else {
        // Nothing to do: an empty graph says so.
        if let Some(vscode) = &vscode {
            vscode.publish(engine.snapshot());
        }
        Vec::new()
    };

    // Shared outputs, claimed first by the sources that weren't rebuilt
    // (their files are already there), then by the rebuilt ones in plan
    // order. Two sources sharing a path must give the same bytes (M16).
    let mut claims: BTreeMap<String, Claim> = BTreeMap::new();
    for (i, node) in plan.nodes.iter().enumerate() {
        if !dirty[i] {
            for path in old.shared.get(&node.key).into_iter().flatten() {
                claims.entry(path.clone()).or_insert(Claim { source: node.key.clone(), bytes: None });
            }
        }
    }

    let mut manifest = Manifest::default();
    for (i, node) in plan.nodes.iter().enumerate() {
        let NodeKind::Compile { output: output_path, .. } = &node.kind else {
            manifest.checksums.insert(node.key.clone(), node.checksum.clone());
            continue;
        };
        let output = output_path.strip_prefix(out).unwrap_or(output_path).to_string_lossy().replace('\\', "/");
        if !dirty[i] {
            report.up_to_date += 1;
            carry_over(&old, &mut manifest, &node.key);
        } else {
            match outcomes.iter().find(|(n, _)| *n == i).map(|(_, o)| o) {
                Some(Outcome::Compiled { reads, shared, .. }) => {
                    if let Err(why) = claim(out, &mut claims, &node.key, shared) {
                        // Its output names a shared file that holds
                        // something else: take it away.
                        let _ = std::fs::remove_file(output_path);
                        report.failed.push((node.key.clone(), why));
                        continue;
                    }
                    report.compiled.push(node.key.clone());
                    if !reads.is_empty() {
                        manifest.dependencies.insert(node.key.clone(), reads.iter().cloned().collect());
                    }
                    if !shared.is_empty() {
                        manifest.shared.insert(node.key.clone(), shared.iter().map(|(path, _)| path.clone()).collect());
                    }
                }
                Some(Outcome::Failed(why)) => {
                    report.failed.push((node.key.clone(), why.clone()));
                    // No entry, so it's tried again next time; but its last
                    // good output is still there, and so must its shared
                    // outputs be.
                    if let Some(shared) = old.shared.get(&node.key) {
                        manifest.shared.insert(node.key.clone(), shared.clone());
                    }
                    continue;
                }
                _ => {
                    report.failed.push((node.key.clone(), "the importer crashed (see the log)".into()));
                    if let Some(shared) = old.shared.get(&node.key) {
                        manifest.shared.insert(node.key.clone(), shared.clone());
                    }
                    continue;
                }
            }
        }
        // Built under another name before (the naming rule changed): that
        // file is stale.
        if let Some(previous) = old.outputs.get(&node.key).filter(|&previous| *previous != output) {
            let path = out.join(previous);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(ContentError::Io { path, source }),
            }
        }
        manifest.checksums.insert(node.key.clone(), node.checksum.clone());
        manifest.outputs.insert(node.key.clone(), output);
    }

    // Sources that are gone: delete what was built from them.
    for (source, output) in &old.outputs {
        if !manifest.outputs.contains_key(source) && !plan.nodes.iter().any(|n| &n.key == source) {
            let path = out.join(output);
            match std::fs::remove_file(&path) {
                Ok(()) => report.removed.push(source.clone()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => report.removed.push(source.clone()),
                Err(source) => return Err(ContentError::Io { path, source }),
            }
        }
    }

    // Every compile is done: the build alone writes the shared outputs
    // (each once, and only if it changed), then deletes those nothing names.
    for (path, claim) in &claims {
        let Some(bytes) = &claim.bytes else { continue };
        let file = shared_file(out, path);
        if std::fs::read(&file).ok().as_deref() != Some(&bytes[..]) {
            write_atomically(&file, bytes)?;
            report.shared_written.push(path.clone());
        }
    }
    let named: BTreeSet<&String> = manifest.shared.values().flatten().collect();
    let stale: BTreeSet<&String> = old.shared.values().flatten().filter(|path| !named.contains(path)).collect();
    for path in stale {
        let file = shared_file(out, path);
        match std::fs::remove_file(&file) {
            Ok(()) => report.shared_removed.push(path.clone()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(ContentError::Io { path: file, source }),
        }
    }

    std::fs::create_dir_all(out).map_err(ContentError::io(out))?;
    manifest.save(out)?;
    // A short-lived program: let the snapshot reach VS Code before exiting
    // (returns at once if VS Code isn't listening).
    if let Some(vscode) = &vscode {
        vscode.flush(Duration::from_secs(2));
    }
    Ok(report)
}

/// Whether a file a compile read last time (`dependencies`: path →
/// checksum) holds something else now, or is gone.
fn dependency_changed(content: &Path, dependencies: Option<&BTreeMap<String, String>>) -> bool {
    dependencies.into_iter().flatten().any(|(path, sum)| {
        let file = path.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
        std::fs::read(file).map(|bytes| checksum(&bytes) != *sum).unwrap_or(true)
    })
}

/// A source that wasn't rebuilt keeps its manifest entries.
fn carry_over(old: &Manifest, manifest: &mut Manifest, key: &str) {
    if let Some(dependencies) = old.dependencies.get(key) {
        manifest.dependencies.insert(key.to_owned(), dependencies.clone());
    }
    if let Some(shared) = old.shared.get(key) {
        manifest.shared.insert(key.to_owned(), shared.clone());
    }
}

/// Who a shared output is for, and what it holds: `None` for a source that
/// wasn't rebuilt (its file is already written).
struct Claim {
    source: String,
    bytes: Option<Arc<[u8]>>,
}

/// Claim `source`'s shared outputs, failing (with why) if one is claimed
/// already with other bytes. Nothing is claimed if one fails.
fn claim(
    out: &Path,
    claims: &mut BTreeMap<String, Claim>,
    source: &str,
    shared: &[(String, Arc<[u8]>)],
) -> Result<(), String> {
    for (path, bytes) in shared {
        let Some(other) = claims.get(path) else { continue };
        let same = match &other.bytes {
            Some(theirs) => theirs == bytes,
            None => std::fs::read(shared_file(out, path)).is_ok_and(|theirs| theirs[..] == bytes[..]),
        };
        if !same {
            return Err(format!(
                "{path} is {}'s too, with different contents (a key collision: change either slightly)",
                other.source
            ));
        }
    }
    for (path, bytes) in shared {
        claims.entry(path.clone()).or_insert_with(|| Claim { source: source.to_owned(), bytes: Some(bytes.clone()) });
    }
    Ok(())
}

/// The file of the shared output at `path` (`@shaders/<key>.shader`).
fn shared_file(out: &Path, path: &str) -> PathBuf {
    path.split('/').fold(out.to_path_buf(), |dir, part| dir.join(part))
}

/// Build the kept part of the plan as a workstream in `engine` (the same
/// kind an app runs, so VS Code can show it), step it once (every block
/// after the ones it takes parameters from), and read each compile block's
/// outcome.
fn run(
    content: &Path,
    plan: &Plan,
    keep: &[bool],
    engine: &mut Engine,
    vscode: Option<&Inspection>,
) -> Result<Vec<(usize, Outcome)>, ContentError> {
    let root = BlockId::random();
    let id = |node: usize| root.child(Key::named(&plan.nodes[node].key));
    let graph = ContentBuild {
        content: content.to_path_buf(),
        nodes: plan
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| keep[*i])
            .map(|(i, node)| PlannedBlock {
                id: id(i),
                label: node.key.clone(),
                importer: plan.importers[node.importer].clone(),
                kind: match &node.kind {
                    NodeKind::Defaults => NodeKind::Defaults,
                    NodeKind::Override { text } => NodeKind::Override { text: text.clone() },
                    NodeKind::Compile { source, output } => {
                        NodeKind::Compile { source: source.clone(), output: output.clone() }
                    }
                },
                upstream: node.upstream.map(id),
            })
            .collect(),
    };
    let options = okami_block::BuildOptions { id: Some(root), ..Default::default() };
    let workstream = Workstream::build_with(graph, options)
        .map_err(|err| ContentError::Invalid(format!("couldn't build the content graph: {err}")))?;
    let ws = engine.add(BUILD_WORKSTREAM, workstream);
    engine.set_icon(ws, "tools").expect("just added");
    if let Some(vscode) = vscode {
        vscode.publish(engine.snapshot()); // shown while it compiles
    }
    // Only the build: the connection's workstreams are on their threads.
    engine.workstream_mut(ws).expect("the engine holds it").step();
    let workstream = engine.workstream(ws).expect("the engine holds it");

    let outcomes = plan
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, node)| keep[*i] && matches!(node.kind, NodeKind::Compile { .. }))
        .map(|(i, _)| {
            let port = InterfaceId { block: id(i), key: Key::named("outcome") };
            let outcome = workstream.read_id::<Outcome>(port).map(|o| o.clone()).unwrap_or_default();
            (i, outcome)
        })
        .collect();
    Ok(outcomes)
}

/// One block of the build graph, to be created by its importer.
struct PlannedBlock {
    id: BlockId,
    label: String,
    importer: Arc<dyn AnyImporter>,
    kind: NodeKind,
    upstream: Option<BlockId>,
}

/// The content build: one chain per importer, settings flowing down from
/// its [`Defaults`](crate::Defaults) through each settings file's
/// [`Override`](crate::Override) to a [`Compile`](crate::Compile) per
/// source file. Rebuilt from the content folder for each build.
///
/// The build graph's root: a data-defined composite (like the audio
/// patch) with a child per planned block, linked parameters-out →
/// parameters-in.
#[derive(Ports)]
struct ContentBuild {
    content: PathBuf,
    nodes: Vec<PlannedBlock>,
}

#[okami_block::block]
impl Block for ContentBuild {
    fn register(&mut self, r: &mut Registrar) {
        for node in &self.nodes {
            let (id, label) = (node.id, node.label.clone());
            match &node.kind {
                NodeKind::Defaults => node.importer.add_defaults(r, id, label),
                NodeKind::Override { text } => {
                    node.importer.add_override(r, id, label.clone(), label, text.clone());
                }
                NodeKind::Compile { source, output } => {
                    node.importer.add_compile(r, id, label, self.content.clone(), source.clone(), output.clone());
                }
            }
        }
    }

    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        for node in &self.nodes {
            if let Some(upstream) = node.upstream {
                let from = InterfaceId { block: upstream, key: Key::named("params") };
                l.connect_ids(from, InterfaceId { block: node.id, key: Key::named("input") })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_output_with_other_bytes_fails_the_later_source() {
        let out = std::env::temp_dir().join(format!("okami-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        write_atomically(&out.join("@shaders/old.shader"), b"old").unwrap();
        let mut claims = BTreeMap::new();
        // Not rebuilt: its file is already there.
        claims.insert("@shaders/old.shader".to_owned(), Claim { source: "kept.material.toml".into(), bytes: None });
        let shared = |path: &str, bytes: &[u8]| vec![(path.to_owned(), Arc::<[u8]>::from(bytes))];

        claim(&out, &mut claims, "a.material.toml", &shared("@shaders/new.shader", b"new")).unwrap();
        claim(&out, &mut claims, "b.material.toml", &shared("@shaders/new.shader", b"new")).unwrap();
        claim(&out, &mut claims, "c.material.toml", &shared("@shaders/old.shader", b"old")).unwrap();
        let why = claim(&out, &mut claims, "d.material.toml", &shared("@shaders/new.shader", b"other")).unwrap_err();
        assert!(why.contains("a.material.toml"), "names the first: {why}");
        let why = claim(&out, &mut claims, "e.material.toml", &shared("@shaders/old.shader", b"other")).unwrap_err();
        assert!(why.contains("kept.material.toml"), "{why}");
        assert_eq!(claims["@shaders/new.shader"].source, "a.material.toml");
        let _ = std::fs::remove_dir_all(&out);
    }
}
