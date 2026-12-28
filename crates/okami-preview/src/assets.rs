//! What content would do in an engine, for the preview: assets compiled
//! from files (the previewed material from the project's content folder,
//! the preview's own materials and font from this crate's `content/`) or
//! made in code (the preview's meshes, its skeleton), each `Loaded` mailed
//! to the render workstream's `GpuUploader`, each `Release` once dropped
//! ([`AssetMail`]: the preview block's outboxes, linked by tag).

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use okami_block::{Engine, Forwarder, MailSender, Message, WorkstreamId};
use okami_visual::{
    okami_asset::{
        Asset, ContentPort, Contents, Font, Loaded, Material, Mesh, Registry, Release, Resource, Shader, Skeleton,
        Texture, TextureData, TextureFormat,
        graph::{Constant, Field, FunctionGraph, MaterialGraph, TextureSettings},
        import::{FontImporter, LoadContext, MaterialImporter, ShaderImporter, TextureImporter, load_file, material::load_graph},
        mesh::MeshGeometry,
    },
};

use crate::viewport::RenderRoot;

/// A texture shown on a card: its name, the texture, its settings.
pub(crate) type NamedTexture = (String, Resource<Texture>, TextureSettings);

/// Where a message goes: a block's outbox (a [`Forwarder`]) or, in tests,
/// an inbox's [`MailSender`].
pub type Mail<M> = Arc<dyn Fn(M) + Send + Sync>;

/// Something mail goes through.
pub trait Post<M>: Send + Sync + 'static {
    fn post(&self, message: M);
}

impl<M: Message> Post<M> for MailSender<M> {
    fn post(&self, message: M) {
        self.send(message);
    }
}

impl<M: Message> Post<M> for Forwarder<M> {
    fn post(&self, message: M) {
        self.send(message);
    }
}

/// As a [`Mail`].
pub fn mail<M: 'static>(to: impl Post<M>) -> Mail<M> {
    Arc::new(move |message| to.post(message))
}

/// Where the preview's assets go: each kind's `Loaded` and `Release`, to
/// the renderer's uploader.
#[derive(Clone)]
pub struct AssetMail {
    pub textures: Mail<Loaded<Texture>>,
    pub fonts: Mail<Loaded<Font>>,
    pub shaders: Mail<Loaded<Shader>>,
    pub meshes: Mail<Loaded<Mesh>>,
    pub skeletons: Mail<Loaded<Skeleton>>,
    pub materials: Mail<Loaded<Material>>,
    pub texture_releases: Mail<Release<Texture>>,
    pub font_releases: Mail<Release<Font>>,
    pub shader_releases: Mail<Release<Shader>>,
    pub mesh_releases: Mail<Release<Mesh>>,
    pub skeleton_releases: Mail<Release<Skeleton>>,
    pub material_releases: Mail<Release<Material>>,
}

impl AssetMail {
    /// Straight to the uploader of the render workstream `render` in
    /// `engine` (one [`add_render`](crate::viewport::add_render) added),
    /// from outside it (tests that step the renderer by hand).
    pub fn to_uploader(engine: &Engine, render: WorkstreamId) -> Result<Self, String> {
        fn error(what: &'static str) -> impl Fn(okami_block::EngineError) -> String {
            move |err| format!("the render workstream's {what}: {err}")
        }
        let root = engine.root::<RenderRoot>(render).map_err(error("root"))?;
        let begin = engine.get(root.begin).map_err(error("begin"))?;
        let u = engine.get(begin.uploader).map_err(error("uploader"))?;
        let to = |what| error(what);
        Ok(Self {
            textures: mail(engine.sender(u.textures).map_err(to("textures"))?),
            fonts: mail(engine.sender(u.fonts).map_err(to("fonts"))?),
            shaders: mail(engine.sender(u.shaders).map_err(to("shaders"))?),
            meshes: mail(engine.sender(u.meshes).map_err(to("meshes"))?),
            skeletons: mail(engine.sender(u.skeletons).map_err(to("skeletons"))?),
            materials: mail(engine.sender(u.materials).map_err(to("materials"))?),
            texture_releases: mail(engine.sender(u.texture_releases).map_err(to("releases"))?),
            font_releases: mail(engine.sender(u.font_releases).map_err(to("releases"))?),
            shader_releases: mail(engine.sender(u.shader_releases).map_err(to("releases"))?),
            mesh_releases: mail(engine.sender(u.mesh_releases).map_err(to("releases"))?),
            skeleton_releases: mail(engine.sender(u.skeleton_releases).map_err(to("releases"))?),
            material_releases: mail(engine.sender(u.material_releases).map_err(to("releases"))?),
        })
    }
}

pub(crate) struct Assets {
    pub registry: Registry,
    /// Loads material graphs: their generated shaders, their textures
    /// (from the project's content folder).
    load: LoadContext,
    fonts: ContentPort<Font>,
    /// Built textures, and nodes' textures baked.
    textures: ContentPort<Texture>,
    meshes: ContentPort<Mesh>,
    skeletons: ContentPort<Skeleton>,
    materials: ContentPort<Material>,
    mail: AssetMail,
    /// How many meshes and skeletons were made: each made gets a path of
    /// its own (the registry hands back the live asset at a path in use).
    made: AtomicU32,
}

/// `value` (1 to 4 numbers set in the inspector) as a constant (`None`:
/// none or too many). A parameter of another type ignores it.
fn constant(value: &[f32]) -> Option<Constant> {
    use okami_visual::glam::{Vec2, Vec3, Vec4};
    Some(match *value {
        [x] => Constant::F32(x),
        [x, y] => Constant::Vec2(Vec2::new(x, y)),
        [x, y, z] => Constant::Vec3(Vec3::new(x, y, z)),
        [x, y, z, w] => Constant::Vec4(Vec4::new(x, y, z, w)),
        _ => return None,
    })
}

/// A port's callback handing each `Loaded` to `mail`.
fn mailing<T: Asset>(mail: &Mail<Loaded<T>>) -> impl Fn(Loaded<T>) + Send + Sync + 'static {
    let mail = mail.clone();
    move |loaded| mail(loaded)
}

impl Assets {
    /// Mailing through `mail`; textures (and source shaders) from
    /// `content`, fonts from `own` (the preview's content).
    /// Its assets in `registry` (asset keys are a registry's: whatever
    /// mails one renderer shares one).
    pub fn new_in(registry: Registry, mail: AssetMail, content: &Path, own: &Path) -> Self {
        let load = LoadContext::new(registry.clone());
        load.set_port(ContentPort::direct_in::<ShaderImporter>(content, &load, mailing(&mail.shaders)));
        load.set_port(ContentPort::direct_in::<TextureImporter>(content, &load, mailing(&mail.textures)));
        Self {
            fonts: ContentPort::direct_in::<FontImporter>(own, &load, mailing(&mail.fonts)),
            textures: ContentPort::made_in_code(mailing(&mail.textures)),
            meshes: ContentPort::made_in_code(mailing(&mail.meshes)),
            skeletons: ContentPort::made_in_code(mailing(&mail.skeletons)),
            materials: ContentPort::made_in_code(mailing(&mail.materials)),
            mail,
            registry,
            load,
            made: AtomicU32::new(0),
        }
    }

    /// The material `root/<path>` (a generator's output:
    /// `preview.gen.toml#studio.material`), compiled.
    pub fn compile(&self, root: &Path, path: &str) -> Result<Material, String> {
        load_file::<MaterialImporter>(root, path, &self.load).map(|(m, _)| m).map_err(|e| e.to_string())
    }

    /// `graph` (a generator's material, or a node of it viewed) compiled
    /// with `root`'s functions; what it names of what was shared
    /// ([`add_shared`](Self::add_shared)) found there. `variable`: the
    /// function giving the variable viewed, if one is.
    pub fn material(
        &self,
        root: &Path,
        graph: &MaterialGraph,
        variable: Option<std::rc::Rc<FunctionGraph>>,
    ) -> Result<Material, String> {
        load_graph(root, graph, variable, &self.load).map_err(|e| e.to_string())
    }

    /// Files a generator build shared (`@textures/<key>.ktx2`), for what's
    /// loaded next to find.
    pub fn add_shared(&self, shared: Vec<(String, Vec<u8>)>) {
        for (path, bytes) in shared {
            self.load.add_generated(&path, bytes);
        }
    }

    /// The built texture `path` (`@textures/<key>.ktx2`, shared first),
    /// mailed to the renderer as `name`.
    pub fn built_texture(&self, path: &str, name: &str) -> Result<(Resource<Texture>, TextureSettings), String> {
        let stem = path.strip_suffix(".ktx2").unwrap_or(path);
        let (texture, data) = load_file::<TextureImporter>(Path::new("."), stem, &self.load).map_err(|e| e.to_string())?;
        let settings = TextureSettings {
            width: texture.width,
            height: texture.height,
            srgb: texture.format == TextureFormat::Rgba8UnormSrgb,
            mips: texture.mips > 1,
        };
        Ok((self.registry.insert(&self.textures, &format!("gen:preview/{name}"), texture, data), settings))
    }

    /// A texture a texture output's node made, mailed to the renderer as
    /// `name`: a colour (vec3, vec4) sRGB, a number or a vec2 as stored.
    pub fn node_texture(&self, name: &str, field: &Field) -> (Resource<Texture>, TextureSettings) {
        let srgb = field.channels() >= 3;
        let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
        let texture = Texture::d2(format, field.width, field.height, 1);
        let data = TextureData { levels: vec![field.rgba8(srgb)] };
        let resource = self.registry.insert(&self.textures, &format!("gen:preview/{name}"), texture, data);
        (resource, TextureSettings { width: field.width, height: field.height, srgb, mips: false })
    }
}

/// `values` (set in the inspector) as constants for a bake: each 1 to 4
/// numbers.
pub(crate) fn constants(values: &BTreeMap<String, Vec<f32>>) -> Vec<(String, Constant)> {
    values.iter().filter_map(|(name, v)| Some((name.clone(), constant(v)?))).collect()
}

impl Assets {

    /// `material`, mailed to the renderer as material `name` (`gen:preview/<name>`).
    pub fn insert_material(&self, name: &str, material: Material) -> Resource<Material> {
        material.insert(&self.registry, &self.materials, &format!("gen:preview/{name}"))
    }

    /// `material` mailed again as `resource` (compiled again: its shader
    /// may be another, its slots too; the uploader rebuilds it).
    pub fn replace_material(&self, resource: &Resource<Material>, material: &Material) {
        (self.mail.materials)(Loaded {
            key: resource.key(),
            path: resource.path().into(),
            result: Ok(Contents { data: Arc::new(material.data()), front: Arc::new(material.clone()) }),
        });
    }

    /// `geometry` mailed as a mesh named `name` (and a number: each one
    /// made is new).
    pub fn mesh(&self, name: &str, geometry: impl Into<MeshGeometry>) -> Resource<Mesh> {
        Mesh::insert(&self.registry, &self.meshes, &self.unique(name), geometry)
    }

    pub fn skeleton(&self, name: &str, skeleton: Skeleton) -> Result<Resource<Skeleton>, String> {
        skeleton.insert(&self.registry, &self.skeletons, &self.unique(name)).map_err(|e| e.to_string())
    }

    fn unique(&self, name: &str) -> String {
        format!("gen:preview/{name}-{}", self.made.fetch_add(1, Ordering::Relaxed))
    }

    /// A font of the preview's own content (`fonts/<file>`).
    pub fn font(&self, file: &str) -> Resource<Font> {
        self.registry.load(&self.fonts, &format!("fonts/{file}"))
    }

    /// Announce what was dropped since the last call.
    pub fn release_dropped(&self) {
        release_dropped(&self.registry, &self.mail);
    }
}

/// Announce what `registry` dropped since the last call, through `mail`.
pub(crate) fn release_dropped(registry: &Registry, mail: &AssetMail) {
    fn release<T: Asset>(registry: &Registry, mail: &Mail<Release<T>>) {
        for release in registry.take_released::<T>() {
            mail(release);
        }
    }
    let (r, m) = (registry, mail);
    release(r, &m.material_releases);
    release(r, &m.texture_releases);
    release(r, &m.font_releases);
    release(r, &m.shader_releases);
    release(r, &m.mesh_releases);
    release(r, &m.skeleton_releases);
}
