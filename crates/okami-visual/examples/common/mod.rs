//! Shared harness for the okami-visual examples.
//!
//! Cargo builds every `examples/*.rs` and `examples/*/main.rs` as an example.
//! This directory has neither, so it is not an example itself; each example
//! includes it with `mod common;`.
//!
//! An example implements [`Example`] and gets, for free:
//! * the renderer's blocks, in a render workstream stepped once per frame
//!   ([`run`]): the example keeps its scene in a sim ECS world, as a sim
//!   workstream would; each frame, what changed in it ([`RenderDelta`]) is
//!   mailed to the render workstream, which draws it; **Esc** quits;
//! * its assets made and mailed to the renderer's `GpuUploader`, as content
//!   would ([`Setup::graph_material`], [`Setup::texture`], ...), and
//!   released when dropped;
//! * material hot reload: a saved material graph is compiled again, and
//!   its materials mailed again;
//! * a headless golden-image test ([`assert_golden`], test builds only).

// Each example uses a different subset of this module; don't warn about the rest.
#![allow(dead_code)]

#[cfg(test)]
mod golden;
mod window;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use okami_block::{Engine, MailSender, Workstream};
use okami_ecs::{Component, Ecs, Entity, World, WorldTransform};
use okami_visual::{
    Camera, DEBUG_DRAW, DebugDraw, MaterialValues, Passes, RenderDelta, RenderSceneGlobals, SceneDraw, Sky, Target, Transform,
    okami_asset::{
        Asset, Contents, ContentPort, Font, Heightmap, Loaded, Material, Mesh, ParticleSystem, Registry, Release, Resource, Shader, Skeleton,
        Texture, TextureData, TextureFormat, Weights, Density,
        import::{LoadContext, MaterialImporter, ParticlesImporter, ShaderImporter, TextureImporter, load_file},
        mesh::MeshGeometry,
    },
    glam::Vec4,
    runtime::{FRAME_DELTA, RenderRoot},
    text::FontAtlas,
};

#[cfg(test)]
#[allow(unused_imports)] // id_pass's tests use these; the others only assert_golden
pub use golden::{Headless, assert_golden, assert_golden_image};
pub use window::run;

// ---- what an example implements ---------------------------------------------

pub trait Example: 'static {
    /// Shown in the window title.
    const TITLE: &'static str;

    /// Simulation time (seconds) captured by the golden-image test, which
    /// simulates frames at a steady [`GOLDEN_FPS`] up to it.
    const GOLDEN_TIME: f64 = 1.0;
    /// The golden-image test draws every frame up to it, not just the last:
    /// for what the renderer moves itself, frame by frame (particles).
    const GOLDEN_DRAWS_ALL: bool = false;

    /// The passes its render workstream has: every one for a scene, one
    /// for an example testing a pass block on its own.
    const PASSES: Passes = Passes::ALL;

    /// The stack of passes (a project's `passes` in `config/render.toml`).
    fn stack() -> okami_visual::RenderStack {
        okami_visual::RenderStack::default()
    }
    /// The headless target's format (tests): sRGB, as windows usually are.
    const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
    /// How it draws shadows: a project's `[shadows]` in `config/render.toml`.
    const SHADOWS: okami_visual::ShadowSettings = okami_visual::ShadowSettings::DEFAULT;
    /// How fine far meshes are: a project's `[meshes]` there.
    const MESHES: okami_visual::MeshSettings = okami_visual::MeshSettings { detail: 1.0, smallest: 1.0 };
    /// How it smooths edges: a project's `[antialiasing]` there.
    const ANTIALIASING: okami_visual::AntialiasingSettings = okami_visual::AntialiasingSettings::new(okami_visual::Antialiasing::None);
    /// How ambient occlusion is worked out: a project's `[occlusion]` there.
    const OCCLUSION: okami_visual::OcclusionSettings = okami_visual::OcclusionSettings { quality: okami_visual::OcclusionQuality::Medium };
    /// The profiles its scene can ask for: a project's `config/profiles/render/`.
    fn profiles() -> okami_visual::Profiles {
        okami_visual::Profiles::default()
    }
    /// Culling, and drawing the bounds.
    const VISIBILITY: okami_visual::VisibilitySettings = okami_visual::VisibilitySettings::DEFAULT;

    /// Make the assets, and put in [`Setup::sim`] what the scene starts
    /// with. Called once.
    fn init(setup: &mut Setup<'_>) -> Self;

    /// Change the scene for `time` (seconds). Called once per frame. Only
    /// what changes needs touching: the scene keeps everything else.
    fn simulate(&mut self, time: f64, sim: &mut Sim<'_>);

    /// This frame's debug drawing (design/debug-draw.md): drawn for one
    /// frame only, so drawn again every frame. Called after `simulate`,
    /// with the example scene's drawing.
    fn debug(&mut self, _time: f64, _draw: &mut SceneDraw) {}
}

/// Handed to [`Example::init`].
pub struct Setup<'a> {
    /// The scene, to fill.
    pub sim: Sim<'a>,
    assets: &'a mut Assets,
}

/// The example's scene: its sim ECS world (changed directly: no sim
/// workstream here), and the entity holding what belongs to the whole
/// scene.
pub struct Sim<'a> {
    pub world: &'a mut World,
    scene: Entity,
}

impl Sim<'_> {
    /// A new object.
    pub fn spawn(&mut self) -> Entity {
        self.world.spawn()
    }

    /// Give `entity` a component (or replace it).
    pub fn set<T: Component>(&mut self, entity: Entity, value: T) {
        self.world.insert(entity, value);
    }

    /// `entity`'s component, to change in place.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> &mut T {
        self.world.get_mut::<T>(entity).expect("the example set it")
    }

    pub fn despawn(&mut self, entity: Entity) {
        self.world.despawn(entity);
    }

    /// Time, clear colour.
    pub fn globals(&mut self) -> &mut RenderSceneGlobals {
        self.get_mut(self.scene)
    }

    /// Look through `camera` from `eye` at `target` (on the scene's entity).
    pub fn set_camera(&mut self, camera: Camera, eye: okami_visual::glam::Vec3, target: okami_visual::glam::Vec3) {
        self.world.insert(self.scene, camera);
        self.world.insert(self.scene, Transform::looking_at(eye, target));
    }

    /// Draw `material` behind everything (on the scene's entity).
    pub fn set_sky(&mut self, material: Resource<Material>) {
        self.world.insert(self.scene, Sky::new(material));
    }

    /// Material parameters.
    pub fn materials(&mut self) -> &mut MaterialValues {
        self.get_mut(self.scene)
    }
}

/// The file of the examples' material `generator`, a generator with a
/// `material` output.
fn material_file(generator: &str) -> String {
    format!("materials/{generator}.material.toml")
}

impl Setup<'_> {
    /// `examples/materials/<generator>.material.toml`'s material,
    /// built (its shader generated, as content would), given what code adds by `edit`
    /// (textures made in code, by parameter name; values), as material
    /// `name`. In the window the file is compiled again whenever saved, and
    /// the material mailed again (through `edit` again); a broken edit logs
    /// the error and keeps the previous version running.
    pub fn graph_material(
        &mut self,
        name: &str,
        generator: &str,
        edit: impl Fn(Material) -> Material + 'static,
    ) -> Resource<Material> {
        let file = material_file(generator);
        let path = format!("{file}#{generator}.material");
        let loaded = self.assets.compile(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
        let material = self.material(name, edit(loaded));
        let modified = modified_time(&examples_dir().join(file));
        self.assets.watched.push(WatchedGraph { path, modified, material: material.clone(), edit: Box::new(edit), current: None });
        material
    }

    /// `examples/particles/<name>.particles.toml`'s effect. In the window
    /// its settings and WGSL are read again when a file in that folder is
    /// saved (its material isn't); a broken edit logs the error and keeps
    /// the previous version running.
    pub fn particles(&mut self, name: &str) -> Resource<ParticleSystem> {
        let effect = self.assets.registry.load(&self.assets.particle_files, &format!("particles/{name}.particles.toml"));
        self.assets.effects.push(effect.clone());
        effect
    }

    /// Load `examples/textures/<file>` (an image, through the texture
    /// importer). A file that's missing or broken fails: drawn as the
    /// magenta/black checker.
    pub fn load_texture(&mut self, file: &str) -> Resource<Texture> {
        self.assets.registry.load(&self.assets.texture_files, file)
    }

    /// An sRGB RGBA8 texture of `pixels` (rows top-down), made in code.
    pub fn texture(&mut self, name: &str, width: u32, height: u32, pixels: Vec<u8>) -> Resource<Texture> {
        let texture = Texture::d2(TextureFormat::Rgba8UnormSrgb, width, height, 1);
        let path = format!("gen:{name}");
        self.assets.registry.insert(&self.assets.textures, &path, texture, TextureData { levels: vec![pixels] })
    }

    pub fn material(&mut self, name: &str, material: Material) -> Resource<Material> {
        material.insert(&self.assets.registry, &self.assets.materials, &format!("gen:{name}"))
    }

    pub fn mesh(&mut self, name: &str, geometry: impl Into<MeshGeometry>) -> Resource<Mesh> {
        Mesh::insert(&self.assets.registry, &self.assets.meshes, &format!("gen:{name}"), geometry)
    }

    pub fn heightmap(&mut self, name: &str, map: Heightmap) -> Resource<Heightmap> {
        map.insert(&self.assets.registry, &self.assets.heightmaps, &format!("gen:{name}"))
    }

    /// A terrain's paint. (Nobody is told it's loaded: its terrain reads it.)
    #[allow(dead_code)] // (Most examples have no terrain.)
    pub fn weights(&mut self, name: &str, weights: Weights) -> Resource<Weights> {
        weights.insert(&self.assets.registry, &ContentPort::made_in_code(|_| {}), &format!("gen:{name}"))
    }

    /// A terrain's plants, likewise.
    #[allow(dead_code)]
    pub fn density(&mut self, name: &str, density: Density) -> Resource<Density> {
        density.insert(&self.assets.registry, &ContentPort::made_in_code(|_| {}), &format!("gen:{name}"))
    }

    pub fn skeleton(&mut self, name: &str, skeleton: Skeleton) -> Resource<Skeleton> {
        skeleton.insert(&self.assets.registry, &self.assets.skeletons, &format!("gen:{name}")).unwrap()
    }

    pub fn font(&mut self, name: &str, atlas: FontAtlas) -> Resource<Font> {
        let (font, data) = Font::split(atlas);
        self.assets.registry.insert(&self.assets.fonts, &format!("gen:{name}"), font, data)
    }
}

// ---- assets, mailed to the renderer ----------------------------------------------

/// What content would do in an engine: assets loaded (material graphs
/// from `examples/materials/`, their shaders generated) or made in code,
/// their `Loaded` mailed to the uploader at once, and their `Release` once
/// dropped.
struct Assets {
    registry: Registry,
    /// Loads material graphs: their generated shaders, textures from
    /// `examples/textures/`.
    load: LoadContext,
    textures: ContentPort<Texture>,
    /// Textures from files, in `examples/textures/`.
    texture_files: ContentPort<Texture>,
    fonts: ContentPort<Font>,
    meshes: ContentPort<Mesh>,
    skeletons: ContentPort<Skeleton>,
    heightmaps: ContentPort<Heightmap>,
    materials: ContentPort<Material>,
    /// Effects from files, in `examples/`.
    particle_files: ContentPort<ParticleSystem>,
    /// For hot reload.
    material_mail: MailSender<Loaded<Material>>,
    particle_mail: MailSender<Loaded<ParticleSystem>>,
    releases: Releases,
    watched: Vec<WatchedGraph>,
    /// Read again once a file in `examples/particles/` is newer than this.
    effects: Vec<Resource<ParticleSystem>>,
    effects_read: SystemTime,
    last_check: Option<Instant>,
}

struct Releases {
    textures: MailSender<Release<Texture>>,
    fonts: MailSender<Release<Font>>,
    shaders: MailSender<Release<Shader>>,
    meshes: MailSender<Release<Mesh>>,
    skeletons: MailSender<Release<Skeleton>>,
    materials: MailSender<Release<Material>>,
    particles: MailSender<Release<ParticleSystem>>,
    heightmaps: MailSender<Release<Heightmap>>,
}

/// A port of kind `T` whose `Loaded`s go straight into `mail`.
fn mailing<T: Asset>(mail: MailSender<Loaded<T>>) -> impl Fn(Loaded<T>) + Send + Sync + 'static {
    move |loaded| mail.send(loaded)
}

impl Assets {
    /// Mailing to the uploader of the render workstream in `engine`.
    fn new(engine: &Engine, render: okami_block::WorkstreamId) -> Self {
        let root = engine.root::<RenderRoot>(render).unwrap();
        let begin = engine.get(root.begin).unwrap();
        let uploader = engine.get(begin.uploader).unwrap();
        let shader_mail = engine.sender(uploader.shaders).unwrap();
        let texture_mail = engine.sender(uploader.textures).unwrap();
        let material_mail = engine.sender(uploader.materials).unwrap();
        let textures_dir = examples_dir().join("textures");
        let registry = Registry::new();
        let load = LoadContext::new(registry.clone());
        load.set_port(ContentPort::direct_in::<ShaderImporter>(examples_dir(), &load, mailing(shader_mail)));
        let texture_files = ContentPort::direct_in::<TextureImporter>(&textures_dir, &load, mailing(texture_mail.clone()));
        load.set_port(texture_files.clone());
        load.set_port(ContentPort::direct_in::<MaterialImporter>(examples_dir(), &load, mailing(material_mail.clone())));
        let particle_mail = engine.sender(uploader.particles).unwrap();
        let particle_files = ContentPort::direct_in::<ParticlesImporter>(examples_dir(), &load, mailing(particle_mail.clone()));
        Self {
            registry,
            load,
            textures: ContentPort::made_in_code(mailing(texture_mail)),
            texture_files,
            fonts: ContentPort::made_in_code(mailing(engine.sender(uploader.fonts).unwrap())),
            meshes: ContentPort::made_in_code(mailing(engine.sender(uploader.meshes).unwrap())),
            skeletons: ContentPort::made_in_code(mailing(engine.sender(uploader.skeletons).unwrap())),
            heightmaps: ContentPort::made_in_code(mailing(engine.sender(uploader.heightmaps).unwrap())),
            materials: ContentPort::made_in_code(mailing(material_mail.clone())),
            material_mail,
            particle_files,
            particle_mail,
            releases: Releases {
                textures: engine.sender(uploader.texture_releases).unwrap(),
                fonts: engine.sender(uploader.font_releases).unwrap(),
                shaders: engine.sender(uploader.shader_releases).unwrap(),
                meshes: engine.sender(uploader.mesh_releases).unwrap(),
                skeletons: engine.sender(uploader.skeleton_releases).unwrap(),
                materials: engine.sender(uploader.material_releases).unwrap(),
                particles: engine.sender(uploader.particle_releases).unwrap(),
                heightmaps: engine.sender(uploader.heightmap_releases).unwrap(),
            },
            watched: Vec::new(),
            effects: Vec::new(),
            effects_read: SystemTime::now(),
            last_check: None,
        }
    }

    /// Announce what was dropped since the last call.
    fn release_dropped(&self) {
        fn mail<T: Asset>(registry: &Registry, sender: &MailSender<Release<T>>) {
            for release in registry.take_released::<T>() {
                sender.send(release);
            }
        }
        let (r, s) = (&self.registry, &self.releases);
        mail(r, &s.particles);
        mail(r, &s.heightmaps);
        mail(r, &s.materials);
        mail(r, &s.textures);
        mail(r, &s.fonts);
        mail(r, &s.shaders);
        mail(r, &s.meshes);
        mail(r, &s.skeletons);
    }

    /// `examples/<path>`, a material graph, compiled and loaded (each call
    /// compiles it again).
    fn compile(&self, path: &str) -> Result<Material, String> {
        load_file::<MaterialImporter>(&examples_dir(), path, &self.load).map(|(m, _)| m).map_err(|e| e.to_string())
    }

    fn reload_effects(&mut self) {
        let files = std::fs::read_dir(examples_dir().join("particles")).into_iter().flatten().flatten();
        let newest = files.filter_map(|f| modified_time(&f.path())).max();
        let Some(newest) = newest.filter(|&t| t > self.effects_read && !self.effects.is_empty()) else { return };
        self.effects_read = newest;
        for effect in &self.effects {
            match load_file::<ParticlesImporter>(&examples_dir(), effect.path(), &self.load) {
                Ok((front, data)) => {
                    let result = Ok(Contents { data: Arc::new(data), front: Arc::new(front) });
                    self.particle_mail.send(Loaded { key: effect.key(), path: effect.path().into(), result });
                    log::info!("reloading {}", effect.path());
                }
                Err(err) => log::error!("{}: {err}", effect.path()),
            }
        }
    }

    /// Check (at most 4 times a second) for edited material graphs, and
    /// mail each material again: its shader may be another (loaded through
    /// `load`), its slots too; the uploader rebuilds it.
    fn reload_changed(&mut self) {
        if self.last_check.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        self.last_check = Some(Instant::now());
        self.reload_effects();
        for i in 0..self.watched.len() {
            let path = self.watched[i].path.clone();
            let modified = modified_time(&examples_dir().join(okami_visual::okami_asset::import::split_part(&path).0));
            if modified == self.watched[i].modified {
                continue;
            }
            self.watched[i].modified = modified;
            match self.compile(&path) {
                Ok(loaded) => {
                    let watched = &mut self.watched[i];
                    let material = (watched.edit)(loaded);
                    self.material_mail.send(Loaded {
                        key: watched.material.key(),
                        path: watched.material.path().into(),
                        result: Ok(Contents { data: Arc::new(material.data()), front: Arc::new(material.clone()) }),
                    });
                    // Holds its (new) shader and textures while it's drawn.
                    watched.current = Some(material);
                    log::info!("reloading {path}");
                }
                Err(err) => log::error!("{path}: {err}"),
            }
        }
    }
}

/// A material made from a graph file, compiled again when the file changes.
struct WatchedGraph {
    path: String,
    modified: Option<SystemTime>,
    material: Resource<Material>,
    /// What code adds to it.
    edit: Box<dyn Fn(Material) -> Material>,
    /// The material as last reloaded (the resource keeps the first).
    current: Option<Material>,
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
}

fn modified_time(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

// ---- one sim step per frame (shared by window and golden test) ------------

/// Frames per second the golden-image test simulates at.
pub const GOLDEN_FPS: f64 = 60.0;

/// An example, its scene (the sim ECS), and a render workstream drawing
/// what the sim's deltas describe (as in an engine, but stepped by hand).
struct Simulation<E> {
    example: E,
    sim: Ecs,
    /// The sim's entity with `RenderSceneGlobals` and `MaterialValues`.
    scene: Entity,
    engine: Engine,
    /// The render workstream, in `engine`.
    render: okami_block::WorkstreamId,
    frames: MailSender<RenderDelta>,
    /// The debug drawing's inbox (a sim's `CollectDebugDraw` mails it).
    debug: MailSender<DebugDraw>,
    assets: Assets,
}

impl<E: Example> Simulation<E> {
    /// The example, set up by `init`, drawing into `target`.
    fn new(target: Target) -> Self {
        let mut engine = Engine::new();
        let settings =
            okami_visual::runtime::RenderSettings { shadows: E::SHADOWS, meshes: E::MESHES, antialiasing: E::ANTIALIASING, occlusion: E::OCCLUSION, profiles: E::profiles(), visibility: E::VISIBILITY, stack: E::stack(), ..Default::default() };
        let root = okami_visual::runtime::root(&Ecs::new(), target, E::PASSES, &settings);
        let render = engine.add("render", Workstream::build(root).expect("the render workstream builds"));
        let frames = engine.sender_tag(FRAME_DELTA).unwrap();
        let debug = engine.sender_tag(DEBUG_DRAW).unwrap();
        let mut assets = Assets::new(&engine, render);

        let sim = Ecs::new();
        let (example, scene) = {
            let mut world = sim.world_mut();
            let scene = world.spawn();
            world.insert(scene, RenderSceneGlobals::default());
            world.insert(scene, MaterialValues::default());
            let setup = &mut Setup { sim: Sim { world: &mut world, scene }, assets: &mut assets };
            (E::init(setup), scene)
        };
        Self { example, sim, scene, engine, render, frames, debug, assets }
    }

    /// Step to `time` (seconds): the example changes its scene, and what
    /// changed is mailed to the render workstream (a sim's database store
    /// does this in an engine). The first delta holds the whole scene.
    fn step(&mut self, time: f64) {
        let mut world = self.sim.world_mut();
        let mut sim = Sim { world: &mut world, scene: self.scene };
        self.example.simulate(time, &mut sim);
        sim.globals().time = time;
        world_transforms(&mut world);
        let mut delta = RenderDelta::default();
        world.collect(&mut delta);
        // As a sim does: the drawing first, so it's there when the delta
        // wakes the renderer.
        let mut draw = DebugDraw::default();
        self.example.debug(time, draw.scene(self.scene));
        self.debug.send(draw);
        self.frames.send(delta);
        self.assets.release_dropped();
    }

    /// Draw the scene as the deltas so far left it: one step of the render
    /// workstream (every delta mailed since the last one is applied).
    fn draw(&mut self) {
        self.engine.step_all();
    }
}

/// What a sim's `PropagateTransforms` does: each `Transform`, under its
/// parents', as a `WorldTransform`, written only when it changed, so deltas
/// carry only what moved.
fn world_transforms(world: &mut World) {
    let Some(transforms) = world.storage::<Transform>() else { return };
    let moved: Vec<_> = transforms
        .iter()
        .map(|(e, t)| {
            let above = |&e: &Entity| world.get::<okami_ecs::Parent>(e).map(|p| p.get());
            let parents = std::iter::successors(above(&e), above).filter_map(|p| world.get::<Transform>(p));
            (e, parents.fold(t.to_matrix(), |m, parent| parent.to_matrix() * m))
        })
        .filter(|&(e, m)| world.get::<WorldTransform>(e).map(|w| w.matrix()) != Some(m))
        .collect();
    for (entity, matrix) in moved {
        world.insert(entity, WorldTransform(matrix));
    }
}

// ---- small helpers for scenes ---------------------------------------------------

/// RGBA pixels of a procedural checkerboard.
pub fn checkerboard(size: u32, cells: u32) -> Vec<u8> {
    let cell = size / cells;
    (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let v = if (x / cell + y / cell).is_multiple_of(2) { 255 } else { 60 };
            [v, v, v, 255]
        })
        .collect()
}

/// Fully saturated colour from a hue in 0..1 (wraps).
pub fn hue(h: f32) -> Vec4 {
    let h = h.rem_euclid(1.0) * 6.0;
    let channel = |offset: f32| (((h + offset) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    Vec4::new(channel(0.0), channel(4.0), channel(2.0), 1.0)
}

// ---- procedural textures (RGBA8, sRGB) ------------------------------------------

pub fn pixels(w: u32, h: u32, f: impl Fn(f32, f32) -> [u8; 4]) -> (u32, u32, Vec<u8>) {
    let data = (0..w * h)
        .flat_map(|i| {
            // Normalised coordinates of the pixel centre: x 0..1 left to right,
            // y 0..1 bottom to top.
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            f(x / w as f32, 1.0 - y / h as f32)
        })
        .collect();
    (w, h, data)
}

/// White with a soft round alpha falloff: a glow.
pub fn soft_dot_pixels(size: u32) -> (u32, u32, Vec<u8>) {
    pixels(size, size, |x, y| {
        let r = ((x - 0.5).hypot(y - 0.5) * 2.0).min(1.0);
        [255, 255, 255, ((1.0 - r).powi(2) * 255.0) as u8]
    })
}

/// A stylised tree: two stacked green triangles on a brown trunk.
pub fn tree_pixels(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    pixels(w, h, |x, y| {
        let dx = (x - 0.5).abs();
        let trunk = dx < 0.07 && y < 0.25;
        // Triangle with its base at `base` (width 2 * half) and apex at `top`.
        let tri = |base: f32, top: f32, half: f32| y > base && y < top && dx < half * (top - y) / (top - base);
        if tri(0.15, 0.7, 0.46) || tri(0.45, 0.97, 0.36) {
            let shade = (110.0 + 60.0 * y) as u8;
            [30, shade, 55, 255]
        } else if trunk {
            [90, 60, 35, 255]
        } else {
            [0, 0, 0, 0]
        }
    })
}

/// A thin white ring with soft edges.
pub fn ring_pixels(size: u32) -> (u32, u32, Vec<u8>) {
    pixels(size, size, |x, y| {
        let r = (x - 0.5).hypot(y - 0.5) * 2.0;
        let band = (1.0 - ((r - 0.85).abs() / 0.06)).clamp(0.0, 1.0);
        let inner = (1.0 - ((r - 0.6).abs() / 0.02)).clamp(0.0, 1.0) * 0.5;
        [255, 255, 255, ((band + inner).min(1.0) * 255.0) as u8]
    })
}
