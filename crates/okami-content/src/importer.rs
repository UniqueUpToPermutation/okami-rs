//! [`Importers`]: the kinds of content a build knows. Each is an
//! [`Importer`] (okami-asset: compiling and loading) that is also
//! [`ImporterProperties`] (described for editors).

use std::{marker::PhantomData, path::PathBuf, sync::Arc};

use okami_asset::import::{Importer, LoadContext};
use okami_engine::Files;
use okami_block::{BlockId, Registrar};

use crate::{
    ImporterProperties,
    params::{Compile, Defaults, Override},
};

/// The importers a build uses. [`Importers::builtin`] has okami's; a
/// project with kinds of its own adds them and calls
/// [`build`](crate::build) itself.
#[derive(Clone)]
pub struct Importers {
    pub(crate) list: Vec<Arc<dyn AnyImporter>>,
}

impl Importers {
    pub fn new() -> Self {
        Self { list: Vec::new() }
    }

    /// okami's importers: textures (`png`, `jpg`, `jpeg`), heightmaps (`heightmap.png`), terrains' weights (`weights.ktx2`) and plants (`density.ktx2`), fonts (`ttf`,
    /// `otf`), sounds (`wav`, `ogg`, `mp3`, `flac`), shaders (no sources: the registry's, `@shaders/`), materials
    /// (`material.toml`, graphs), meshes, brush sets and particles (generators' outputs),
    /// (`mesh.toml`), skeletons (`skeleton.toml`), clips (glTF files' animations), animation trees (`animation.toml`), scenes
    /// (`scene.toml`) and glTF scenes (`glb`, `gltf`).
    pub fn builtin() -> Self {
        let mut importers = Self::new();
        importers.add::<okami_asset::import::TextureImporter>();
        importers.add::<okami_asset::import::HeightmapImporter>();
        importers.add::<okami_asset::import::WeightsImporter>();
        importers.add::<okami_asset::import::DensityImporter>();
        importers.add::<okami_asset::import::FontImporter>();
        importers.add::<okami_asset::import::SoundImporter>();
        importers.add::<okami_asset::import::ShaderImporter>();
        importers.add::<okami_asset::import::MaterialImporter>();
        importers.add::<okami_asset::import::GeneratorImporter>();
        importers.add::<okami_asset::import::MeshImporter>();
        importers.add::<okami_asset::import::BrushesImporter>();
        importers.add::<okami_asset::import::ParticlesImporter>();
        importers.add::<okami_asset::import::SkeletonImporter>();
        importers.add::<okami_asset::import::ClipImporter>();
        importers.add::<okami_asset::import::AnimationImporter>();
        importers.add::<okami_ecs::PrefabImporter>();
        importers.add::<okami_asset::import::GltfImporter>();
        importers
    }

    /// Add (or replace, by [`Importer::KIND`]) an importer.
    pub fn add<I: Importer + ImporterProperties>(&mut self) -> &mut Self {
        self.list.retain(|i| i.kind() != I::KIND);
        self.list.push(Arc::new(Erased::<I>(PhantomData)));
        self
    }

    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.list.iter().map(|i| i.kind())
    }
}

impl Default for Importers {
    fn default() -> Self {
        Self::builtin()
    }
}

/// An [`Importer`] with its types erased, so a build can hold several
/// kinds in one list and add their (generic) blocks to one graph.
pub(crate) trait AnyImporter: Send + Sync {
    fn kind(&self) -> &'static str;
    fn config(&self) -> &'static str;
    /// If a file of this name could be one of its sources: how long the
    /// extension it goes by is.
    fn handles(&self, file_name: &str) -> Option<usize>;
    /// What of a file of this name (another kind's) is one of its sources
    /// too, if anything (a scene's generators): `Importer::hosted`.
    fn hosted(&self, file_name: &str, source: &[u8]) -> Option<Vec<u8>>;
    fn output(&self) -> &'static str;
    /// Extensions of files its compiles read (not sources of their own).
    fn reads(&self) -> &'static [&'static str];
    fn describe(&self) -> okami_protocol::content::ContentKind;
    /// What the defaults are built from: version and default parameters.
    fn defaults_fingerprint(&self) -> String;
    fn add_defaults(&self, r: &mut Registrar<'_>, id: BlockId, label: String);
    fn add_override(&self, r: &mut Registrar<'_>, id: BlockId, label: String, file: String, text: String);
    fn add_compile(
        &self,
        r: &mut Registrar<'_>,
        id: BlockId,
        label: String,
        content: PathBuf,
        source: PathBuf,
        output: PathBuf,
    );
    /// The online blocks: the loader and the release block.
    fn add_online(&self, r: &mut Registrar<'_>, out: Files, cx: &LoadContext);
}

struct Erased<I>(PhantomData<fn() -> I>);

impl<I: Importer + ImporterProperties> AnyImporter for Erased<I> {
    fn kind(&self) -> &'static str {
        I::KIND
    }

    fn config(&self) -> &'static str {
        I::CONFIG
    }

    fn handles(&self, file_name: &str) -> Option<usize> {
        let handled = I::EXTENSIONS.iter().filter(|ext| okami_asset::import::has_extension(file_name, &[ext]));
        handled.map(|ext| ext.len()).max()
    }

    fn hosted(&self, file_name: &str, source: &[u8]) -> Option<Vec<u8>> {
        if !okami_asset::import::has_extension(file_name, I::HOSTED_IN) {
            return None;
        }
        I::hosted(source)
    }

    fn output(&self) -> &'static str {
        I::OUTPUT
    }

    fn reads(&self) -> &'static [&'static str] {
        I::READS
    }

    fn describe(&self) -> okami_protocol::content::ContentKind {
        crate::describe::describe::<I>()
    }

    fn defaults_fingerprint(&self) -> String {
        let defaults = toml::to_string(&I::Params::default()).unwrap_or_else(|err| format!("unserializable: {err}"));
        format!("{} v{}\n{defaults}", I::KIND, I::VERSION)
    }

    fn add_defaults(&self, r: &mut Registrar<'_>, id: BlockId, label: String) {
        let _ = r.child_with_id(id, label, Defaults::<I>::new());
    }

    fn add_override(&self, r: &mut Registrar<'_>, id: BlockId, label: String, file: String, text: String) {
        let _ = r.child_with_id(id, label, Override::<I>::new(file, &text));
    }

    fn add_compile(
        &self,
        r: &mut Registrar<'_>,
        id: BlockId,
        label: String,
        content: PathBuf,
        source: PathBuf,
        output: PathBuf,
    ) {
        let _ = r.child_with_id(id, label, Compile::<I>::new(content, source, output));
    }

    fn add_online(&self, r: &mut Registrar<'_>, out: Files, cx: &LoadContext) {
        crate::runtime::add_online::<I>(r, out, cx)
    }
}
