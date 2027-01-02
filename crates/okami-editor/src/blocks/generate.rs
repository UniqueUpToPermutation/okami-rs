//! The **generate** workstream (docs/design/scene-generators.md §2.2): while
//! a scene is edited, what generators make from it follows. Content is built
//! from files, as a program starts; an edit isn't in one until it's saved.
//!
//! ```text
//!  editor: ask generators ──OpenScenes──▶ generate (Phased)
//!                                         ├ begin     AwaitScenes: the newest of them
//!                                         ├ parallel  Generate: the outputs they name that
//!                                         │           read one of them, made again
//!                                         └ end       Repeat
//!  editor: await editor ◀──MadeAgain──────┘           (apply edits: what names them, set again)
//! ```
//!
//! A workstream of its own: a big mesh takes as long as it takes, and no
//! scene waits for it.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use okami_block::{Block, Engine, In, Inbox, Io, Out, Outbox, Phased, Ports, Repeat, Tag, Waited, Workstream, WorkstreamId};
use okami_ecs::{DynamicDelta, Prefab, PrefabImporter, Query};
use okami_visual::okami_asset::{
    ContentPort, Mesh, Resource,
    graph::{GeneratorFile, Part, Split},
    import::{CompileContext, ContentError, GeneratorBuild, Importer, LoadContext, MeshImporter, Unsaved},
};

use super::{EditedSceneState, EditorTab};
use crate::scene::{SceneModel, file};

/// [`AwaitScenes`] → [`Generate`].
const SCENES: Tag<Option<OpenScenes>> = Tag::named("okami_editor::open_scenes");

/// The scenes open in the editor's tabs as they are now, by their paths in
/// the content folder.
#[derive(Debug, Clone, Default)]
pub struct OpenScenes(pub BTreeMap<String, Arc<SceneModel>>);

/// Assets made again, live at their paths already.
#[derive(Debug, Clone, Default)]
pub struct MadeAgain {
    /// Their paths, in full (`scenes/main.scene.toml#fence.posts`).
    pub names: BTreeSet<String>,
    /// The prefabs of them: their entities, for the world.
    pub prefabs: Vec<(Resource<Prefab>, Arc<DynamicDelta>)>,
}

/// Whether a text in `value` is one `is` knows.
pub(super) fn names_in(value: &toml::Value, is: &dyn Fn(&str) -> bool) -> bool {
    match value {
        toml::Value::String(text) => is(text),
        toml::Value::Array(items) => items.iter().any(|value| names_in(value, is)),
        toml::Value::Table(table) => table.values().any(|value| names_in(value, is)),
        _ => false,
    }
}

/// Mails the open scenes to the `generate` workstream when one has changed.
#[derive(Ports, Default)]
pub struct AskGenerators {
    asked: BTreeMap<String, Arc<SceneModel>>,
    #[input]
    pub tabs: In<Query<(EditorTab, EditedSceneState)>>,
    #[outbox]
    pub scenes: Outbox<OpenScenes>,
}

#[okami_block::block]
impl Block for AskGenerators {
    fn process(&mut self, io: &Io) {
        let tabs = io.read(self.tabs);
        let view = tabs.view();
        let open = || view.iter().filter_map(|(_, (_, state))| state.open());
        // (The same scenes: nothing to copy.)
        if open().all(|(path, scene)| self.asked.get(path).is_some_and(|asked| Arc::ptr_eq(asked, scene))) {
            return;
        }
        self.asked = open().map(|(path, scene)| (path.clone(), scene.clone())).collect();
        io.send(self.scenes, OpenScenes(self.asked.clone()));
    }
}

/// Keeps the `generate` workstream asleep until a scene has changed; only
/// the newest counts.
#[derive(Ports, Default)]
pub struct AwaitScenes {
    #[inbox]
    pub scenes: Inbox<OpenScenes>,
    #[output(provides = SCENES)]
    pub newest: Out<Option<OpenScenes>>,
}

#[okami_block::block]
impl Block for AwaitScenes {
    fn process(&mut self, io: &Io) {
        if io.wait(self.scenes, None) == Waited::Interrupted {
            return;
        }
        *io.write(self.newest) = io.receive(self.scenes).last();
    }
}

/// An output as it was last made.
struct Kept {
    /// The shared file holding it, named by what's in it; `None`: it
    /// couldn't be made.
    key: Option<String>,
    /// Held, so a scene opened later gets it, not the one content built.
    _assets: Vec<Box<dyn Any + Send>>,
}

/// Makes again what open scenes name that a generator makes from one of them
/// (a `scene` node reads it, or an output it's made of does): meshes and
/// prefabs, by the same code content is built with, reading the scenes as
/// they're edited. What comes out as it was is left alone; the rest is live
/// at its path from then on ([`Registry::replace`](okami_visual::okami_asset::Registry::replace)).
#[derive(Ports)]
pub struct Generate {
    content: PathBuf,
    load: LoadContext,
    kept: HashMap<String, Kept>,
    /// What was last logged, so it's said once.
    wrong: BTreeSet<String>,
    #[input(take, requests = SCENES)]
    pub scenes: In<Option<OpenScenes>>,
    #[outbox]
    pub made: Outbox<MadeAgain>,
}

/// The generator files read while making the outputs of one change.
struct Files {
    content: PathBuf,
    unsaved: Unsaved,
    builds: HashMap<String, Result<GeneratorBuild, String>>,
}

impl Files {
    /// As `texts` has them, the others as saved.
    fn new(content: &std::path::Path, texts: BTreeMap<String, String>) -> Self {
        let unsaved = Unsaved::default();
        unsaved.set(content, texts);
        Self { content: content.to_owned(), unsaved, builds: HashMap::new() }
    }

    fn get(&mut self, path: &str) -> Result<&mut GeneratorBuild, String> {
        let Self { content, unsaved, builds } = self;
        let build = builds.entry(path.to_owned()).or_insert_with(|| {
            let bytes = unsaved.read(content, path).map_err(|err| err.to_string())?;
            let text = String::from_utf8(bytes).map_err(|_| format!("{path}: not UTF-8"))?;
            let cx = CompileContext::new(&*content).with_unsaved(unsaved.clone());
            GeneratorBuild::new(&text, cx, Vec::new()).map_err(|err| format!("{path}: {err}"))
        });
        build.as_mut().map_err(|err| err.clone())
    }

    /// The output `part` made: the name of its shared file, and that.
    fn make(&mut self, part: &Part) -> Result<(String, Vec<u8>), String> {
        let build = self.get(part.file.as_deref().unwrap_or_default())?;
        let built = build.build(&Part::here(&part.generator, &part.output)).map_err(|err| format!("{part}: {err}"))?;
        let bytes = build.shared().into_iter().find(|(path, _)| *path == built.path).map(|(_, bytes)| bytes);
        Ok((built.path, bytes.ok_or("nothing was made")?))
    }

    /// `name` (an output, or a file with a main one) in full.
    fn part(&mut self, name: &str) -> Option<Part> {
        if name.contains('#') {
            return Part::parse(name).ok().filter(|part| part.file.is_some());
        }
        if !GeneratorFile::is_library(name) {
            return None;
        }
        let text = String::from_utf8(self.unsaved.read(&self.content, name).ok()?).ok()?;
        let main = GeneratorFile::parse(&text).ok()?.main_output()?;
        Some(Part { file: Some(name.to_owned()), ..main })
    }
}

/// What one change asks for: the outputs to make, each after those it reads.
#[derive(Default)]
struct Asked {
    /// Whether each output looked at is made from an open scene.
    follows: HashMap<String, bool>,
    order: Vec<(Part, Vec<String>)>,
    errors: BTreeSet<String>,
}

impl Asked {
    /// Whether `part` is made from one of `open`; if so it's in the order,
    /// after what it reads that is, too.
    fn follow(&mut self, files: &mut Files, part: &Part, open: &BTreeMap<String, Arc<SceneModel>>) -> bool {
        let name = part.to_string();
        if let Some(&known) = self.follows.get(&name) {
            return known;
        }
        self.follows.insert(name.clone(), false); // (should they go round)
        let here = part.file.clone().unwrap_or_default();
        let build = match files.get(&here) {
            Ok(build) => build,
            Err(err) => {
                // (A scene without generators of its own says so when it's loaded.)
                self.errors.insert(err);
                return false;
            }
        };
        let Some(output) = build.output(part) else { return false };
        let (Split::Mesh(graph) | Split::Prefab(graph)) = &output.made else { return false };
        let reads_open = graph.graph.nodes.iter().filter(|node| node.op == "scene").any(|node| {
            let path = node.settings.get("path").and_then(|path| path.as_str());
            open.contains_key(path.unwrap_or(&here))
        });
        let reads: Vec<Part> = output.reads.iter().map(|read| Part { file: read.file.clone().or(Some(here.clone())), ..read.clone() }).collect();
        let followed: Vec<String> = reads.iter().filter(|read| self.follow(files, read, open)).map(Part::to_string).collect();
        let follows = reads_open || !followed.is_empty();
        if follows {
            self.order.push((part.clone(), followed));
        }
        self.follows.insert(name, follows);
        follows
    }
}

impl Generate {
    fn new(content: PathBuf, load: LoadContext) -> Self {
        Self { content, load, kept: HashMap::new(), wrong: BTreeSet::new(), scenes: In::default(), made: Outbox::default() }
    }

    /// Every asset `scene` (at `path`) names, in full, if it may be a generator's.
    fn named(path: &str, scene: &SceneModel, names: &mut BTreeSet<String>) {
        let found = std::cell::RefCell::new(names);
        let keep = |text: &str| {
            if text.starts_with('#') {
                found.borrow_mut().insert(format!("{path}{text}"));
            } else if text.contains('#') || GeneratorFile::is_library(text) {
                found.borrow_mut().insert(text.to_owned());
            }
            false // look at them all
        };
        for table in scene.entities.values().flat_map(|entity| entity.components.iter().map(|(_, table)| table)) {
            table.values().for_each(|value| _ = names_in(value, &keep));
        }
    }

    /// Put `bytes`, an output's shared file, in the registry as `name`.
    fn replace(&self, name: &str, shared: &str, bytes: &[u8], made: &mut MadeAgain) -> Result<Box<dyn Any + Send>, ContentError> {
        let registry = self.load.registry();
        made.names.insert(name.to_owned());
        if shared.ends_with(".mesh") {
            let (front, data) = MeshImporter::load(bytes, &self.load)?;
            let port = self.load.port::<Mesh>().ok_or_else(|| ContentError::Invalid("nothing loads meshes".into()))?;
            return Ok(Box::new(registry.replace(&port, name, front, data)));
        }
        let (front, data) = self.load.within(name, || PrefabImporter::load(bytes, &self.load))?;
        // (`apply edits` gives the world its entities, in the step that places them.)
        let prefab = registry.replace(&ContentPort::made_in_code(|_| {}), name, front, data.clone());
        made.prefabs.push((prefab.clone(), Arc::new(data)));
        Ok(Box::new(prefab))
    }

    fn generate(&mut self, OpenScenes(open): &OpenScenes) -> (MadeAgain, BTreeSet<String>) {
        let (mut texts, mut names) = (BTreeMap::new(), BTreeSet::new());
        let mut asked = Asked::default();
        for (path, scene) in open {
            match file::write("", &[], scene) {
                Ok(text) => _ = texts.insert(path.clone(), text),
                Err(err) => _ = asked.errors.insert(format!("{path}: {err}")),
            }
            Self::named(path, scene, &mut names);
        }
        let (mut edited, mut saved) = (Files::new(&self.content, texts), Files::new(&self.content, BTreeMap::new()));
        // By output, the files' paths naming them too.
        let mut whole: HashMap<String, String> = HashMap::new();
        for name in &names {
            let Some(part) = edited.part(name) else { continue };
            if !name.contains('#') {
                whole.insert(part.to_string(), name.clone());
            }
            asked.follow(&mut edited, &part, open);
        }
        let mut made = MadeAgain::default();
        for (part, reads) in std::mem::take(&mut asked.order) {
            let name = part.to_string();
            // What content built it as: from the files.
            let kept = self.kept.entry(name.clone()).or_insert_with(|| Kept { key: saved.make(&part).ok().map(|(key, _)| key), _assets: Vec::new() });
            let (key, bytes) = match edited.make(&part) {
                Ok(made) => made,
                Err(err) => {
                    asked.errors.insert(err);
                    continue; // as it was last made
                }
            };
            if kept.key.as_ref() == Some(&key) && !reads.iter().any(|read| made.names.contains(read)) {
                continue;
            }
            let mut assets = Vec::new();
            for name in std::iter::once(&name).chain(whole.get(&name)) {
                match self.replace(name, &key, &bytes, &mut made) {
                    Ok(asset) => assets.push(asset),
                    Err(err) => _ = asked.errors.insert(format!("{name}: {err}")),
                }
            }
            self.kept.insert(name, Kept { key: Some(key), _assets: assets });
        }
        (made, asked.errors)
    }
}

#[okami_block::block]
impl Block for Generate {
    fn process(&mut self, io: &Io) {
        let Some(scenes) = io.take(self.scenes) else { return };
        let (made, wrong) = self.generate(&scenes);
        for message in wrong.difference(&self.wrong) {
            log::error!("{message}");
        }
        self.wrong = wrong;
        if !made.names.is_empty() {
            io.send(self.made, made);
        }
    }
}

/// The `generate` workstream, added to an engine: how to reach it.
pub struct GenerateHandles {
    pub id: WorkstreamId,
    pub scenes: Inbox<OpenScenes>,
    pub made: Outbox<MadeAgain>,
}

/// Add the `generate` workstream to `engine`: generators of the content folder
/// `content`, their outputs loading what they name through `load`.
pub fn add_generators(engine: &mut Engine, content: PathBuf, load: LoadContext) -> Result<GenerateHandles, String> {
    type Root = Phased<AwaitScenes, Generate, Repeat>;
    let root: Root = Phased::new(AwaitScenes::default(), Generate::new(content, load), Repeat::default());
    let id = engine.add("generate", Workstream::build(root).map_err(|err| err.to_string())?);
    let err = |err: okami_block::EngineError| err.to_string();
    engine.set_icon(id, "symbol-structure").map_err(err)?;
    let root = engine.root::<Root>(id).map_err(err)?;
    let scenes = engine.get(root.begin).map_err(err)?.scenes;
    let made = engine.get(root.parallel).map_err(err)?.made;
    Ok(GenerateHandles { id, scenes, made })
}
