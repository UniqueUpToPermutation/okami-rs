//! Content in a running engine: the **`content` workstream** (on a thread
//! of its own, so reading files never stalls audio, the UI or the sim) and
//! the `content` engine module that adds it.
//!
//! ```text
//! content  Content                 the workstream's root (no phases); should_loop
//! ├─ pace             Every            sleeps until the next step (`rate` a second)
//! ├─ texture          Load<texture>    requests: LoadRequest<Texture> ──▶ loaded: Loaded<Texture>
//! ├─ texture release  Releases<Texture>                               ──▶ released: Release<Texture>
//! ├─ ...              a pair per importer (shader, font, material, mesh, skeleton, scene)
//! ├─ skeleton         Inserts<Skeleton>  only without the skeleton importer: inserts
//! ├─ skeleton release Releases<Skeleton> passed on, no files
//! ├─ collision mesh   Inserts<CollisionMesh>  always: made in code only
//! └─ collision mesh release
//! ```
//!
//! A file can name other assets (a material its shader): its loader loads
//! them through the workstream's [`LoadContext`](okami_asset::import::LoadContext),
//! in which every loader serves its kind (a queue beside its inbox).
//!
//! ```text
//! ```
//!
//! **Loading** goes through the [registry](okami_asset::registry): any block
//! loads a resource with a [`ContentPort`](okami_asset::ContentPort) (found
//! by the tag [`Asset::LOAD`](okami_asset::Asset::LOAD), e.g.
//! `ContentPort::<Texture>::from_engine(&engine)`); the loader fills it
//! and mails `Loaded` (tag `LOADED`), failures included. **Releasing:** when
//! a resource's last reference goes, the release block mails `Release`
//! (tag `RELEASE`). Backends (the renderer) listen to both by tag.
//!
//! **Not phased:** there's nothing to run in parallel, so it's one block
//! tree, run in order on its thread: the pacer first (it has no inputs and
//! is registered first), then the loaders. It loops for as long as its
//! `should_loop` output says (always, while paced).
//!
//! ```toml
//! [modules.content]
//! out = "target/content"   # the compiled content, relative to the project
//! build = true             # build content/ into it when the engine starts
//! # (a project in a bundle, the browser's, has its content there, built: neither applies)
//! rate = 60                # steps per second (how often requests are served); without threads, once a frame
//! ```

use std::path::{Path, PathBuf};

use okami_asset::Registry as AssetRegistry;
use okami_block::{Block, Child, Out, Ports, Registrar, SHOULD_LOOP, Spec};
use okami_engine::{Configure, Every, Files, Module, ModuleError, Registry, Schedule, Stage};
use serde::Deserialize;

use okami_asset::{Asset, Skeleton, import::LoadContext};

use crate::{BUNDLED, BuildOptions, Importer, Importers, Inserts, Load, Releases, build};

/// The label of the workstream the `content` module adds.
pub const WORKSTREAM: &str = "content";

/// Make the `content` module available to `config/engine.toml`.
pub fn register(registry: &mut Registry) {
    registry.add("content", |settings| Ok(Box::new(ContentModule::new(settings.parse()?, Importers::builtin()))));
}

/// Loads the project's compiled content while the engine runs: whenever
/// something asks for an asset by path, the matching loader reads it from
/// disk, and when nothing holds an asset any more its release goes out so
/// the GPU copy is freed. Its own workstream, because reading files can
/// take a while and must never hold up audio or drawing.
///
/// The `content` workstream's root (not phased): a pacer (if
/// [`paced`](Self::paced)), then per importer a [`Load`] and a
/// [`Releases`] child.
#[derive(Ports)]
pub struct Content {
    out: Files,
    importers: Importers,
    registry: AssetRegistry,
    pace: Option<Every>,
    looping: bool,
    /// Asks for another step while paced (or [`looping`](Self::looping)):
    /// it's stepped until the engine shuts down. Otherwise (stepped by
    /// hand), `false`.
    #[output(initial = self.looping, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

impl Content {
    /// Loads from `out` (the content output folder), one loader per
    /// importer, for the global registry. Unpaced: step it yourself (tests).
    pub fn new(out: impl Into<Files>, importers: Importers) -> Self {
        Self {
            out: out.into(),
            importers,
            registry: okami_asset::registry().clone(),
            pace: None,
            looping: false,
            should_loop: Out::default(),
        }
    }

    /// Releases another registry's resources instead of the global one's
    /// (tests).
    pub fn with_registry(mut self, registry: AssetRegistry) -> Self {
        self.registry = registry;
        self
    }

    /// Paced by `every` (a step at a time), and looping: for a thread of
    /// its own.
    pub fn paced(mut self, every: Every) -> Self {
        self.pace = Some(every);
        self.looping()
    }

    /// Looping without a pace of its own: stepped once a round, after the
    /// sim, by an engine without threads. At a rate of its own it would
    /// miss rounds, and a mesh the sim just made would be drawn late.
    pub fn looping(mut self) -> Self {
        self.looping = true;
        self
    }
}

#[okami_block::block]
impl Block for Content {
    fn register(&mut self, r: &mut Registrar) {
        // First: with no inputs, it runs first, so each step waits for its
        // tick before serving requests.
        if let Some(every) = self.pace.take() {
            r.child("pace", every);
        }
        let cx = LoadContext::new(self.registry.clone());
        for importer in &self.importers.list {
            importer.add_online(r, self.out.clone(), &cx);
        }
        // Skeletons have an importer among the builtins; without it, they're made in code only.
        if !self.importers.list.iter().any(|i| i.kind() == Skeleton::KIND) {
            add_made_in_code::<Skeleton>(r, &cx);
        }
        // Collision meshes are only made in code (CSG objects' colliders).
        add_made_in_code::<okami_asset::CollisionMesh>(r, &cx);
    }
}

fn add_releases<T: Asset>(r: &mut Registrar<'_>, registry: AssetRegistry) {
    let release = format!("{} release", T::KIND);
    let _: Child<Releases<T>> =
        r.child(Spec::new(okami_block::Key::named(&release), release.clone()), Releases::<T>::new(registry));
}

fn add_made_in_code<T: Asset>(r: &mut Registrar<'_>, cx: &LoadContext) {
    let _: Child<Inserts<T>> = r.child(Spec::new(okami_block::Key::named(T::KIND), T::KIND), Inserts::<T>::new(cx));
    add_releases::<T>(r, cx.registry().clone());
}

pub(crate) fn add_online<I: Importer>(r: &mut Registrar<'_>, out: Files, cx: &LoadContext) {
    let _: Child<Load<I>> = r.child(Spec::new(okami_block::Key::named(I::KIND), I::KIND), Load::<I>::new(out, cx));
    add_releases::<I::Asset>(r, cx.registry().clone());
}

/// `[modules.content]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ContentSettings {
    /// The compiled content, relative to the project folder.
    pub out: PathBuf,
    /// Build `content/` into `out` when the engine starts (only what
    /// changed; quick when nothing did).
    pub build: bool,
    /// Steps per second: how often load requests are served.
    pub rate: f64,
}

impl Default for ContentSettings {
    fn default() -> Self {
        Self { out: PathBuf::from("target/content"), build: true, rate: 60.0 }
    }
}

/// The `content` module: see the [module docs](self).
pub struct ContentModule {
    settings: ContentSettings,
    importers: Importers,
}

impl ContentModule {
    pub fn new(settings: ContentSettings, importers: Importers) -> Self {
        Self { settings, importers }
    }
}

impl Module for ContentModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let files = cx.project().files();
        // A bundled project's content is built already, and has no source.
        let bundled = files.is_bundle();
        let content = files.folder(if bundled { Path::new(BUNDLED) } else { &self.settings.out });
        if self.settings.build && !bundled {
            let out = cx.project().root().join(&self.settings.out);
            // A broken file is reported, not fatal: the rest still loads.
            match build(&cx.content_dir(), &out, &self.importers, &BuildOptions::default()) {
                Ok(report) => {
                    for warning in &report.warnings {
                        log::warn!("content: {warning}");
                    }
                    for (file, why) in &report.failed {
                        log::error!("content: {file}: {why}");
                    }
                    log::info!(
                        "content: {} compiled, {} up to date, {} failed",
                        report.compiled.len(),
                        report.up_to_date,
                        report.failed.len()
                    );
                }
                Err(err) => log::error!("content: build failed: {err}"),
            }
        }
        let every = Every::new(self.settings.rate, cx.clock()).map_err(|err| format!("content: {err}"))?;
        let root = Content::new(content, self.importers.clone());
        let root = if cx.takes_turns() { root.looping() } else { root.paced(every) };
        let id = cx.add_workstream(WORKSTREAM, okami_block::Workstream::build(root)?, Schedule::Turn(Stage::Load))?;
        cx.engine().set_icon(id, "library")?;
        Ok(())
    }
}
