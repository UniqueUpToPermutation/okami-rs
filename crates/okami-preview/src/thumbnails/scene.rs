//! A scene drawn for its thumbnail: its entities with the engine's
//! components only (a game's are skipped: this program doesn't know
//! them), loaded from the **compiled** content as a running game would,
//! in a world of its own, seen through its own camera (or, without one,
//! from a three-quarter view taking everything in). Its prefabs' scenes
//! are expanded; a scene that draws nothing (a controller's) shows its
//! entities' `EditorIcon`s. A glTF file is drawn as its default scene placed
//! whole.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use okami_ecs::{Entity, Parent, PrefabInstance, Prefab, PrefabBackend, PrefabImporter, World, WorldTransform, propagate_transforms};
use okami_visual::{
    Ambient, Camera, EditorIcon, Light, ParticleEmitter, PlacedCamera, RenderDelta, RenderSceneGlobals, Transform,
    okami_asset::{
        ContentPort, Loaded, Registry,
        import::{
            ContentError, FontImporter, HeightmapImporter, WeightsImporter, DensityImporter, Importer, LoadContext, MaterialImporter, MeshImporter, ParticlesImporter, ShaderImporter,
            SkeletonImporter, TextureImporter,
        },
    },
    glam::{EulerRot, Mat4, Quat, Vec3, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
};

use crate::{
    assets::{AssetMail, Mail, release_dropped},
    icons::EditorIcons,
};

/// A scene in a world, ready to draw.
pub(crate) struct SceneView {
    world: World,
    globals: Entity,
    registry: Registry,
    mail: AssetMail,
    /// Holds the ports (what the scene names loads through them).
    _load: LoadContext,
}

/// A port for `I` loading from the compiled content `out`, each `Loaded`
/// handed to `mail` (`None`: kept to itself, for kinds the renderer
/// doesn't take).
fn port<I: Importer>(cx: &LoadContext, out: &Path, mail: Option<Mail<Loaded<I::Asset>>>) -> ContentPort<I::Asset> {
    let out: PathBuf = out.to_owned();
    ContentPort::loading_in(
        cx,
        move |path, cx| okami_content::load::<I>(&out, path, cx),
        move |loaded| {
            if let Some(mail) = &mail {
                mail(loaded);
            }
        },
    )
}

/// Nested scenes as their port loaded them.
type Nested = Arc<Mutex<Vec<Loaded<Prefab>>>>;

impl SceneView {
    /// The scene `path` of the compiled content `out`, its assets in
    /// `registry` and mailed through `mail`, its background `clear`.
    pub fn new(registry: &Registry, mail: &AssetMail, out: &Path, path: &str, clear: Vec4) -> Result<Self, String> {
        let (load, nested) = loading(registry, mail, out);
        let compiled = okami_content::compiled_path(out, path, PrefabImporter::OUTPUT);
        let bytes = std::fs::read(&compiled).map_err(|err| ContentError::io(&compiled)(err).to_string())?;
        // A game's components (this program doesn't know them) skipped.
        let (_, data, _skipped) =
            load.within(path, || PrefabImporter::load_known(&bytes, &load)).map_err(|err| err.to_string())?;
        let mut world = World::new();
        data.spawn_into(&mut world);
        Ok(Self::finish(world, load, &nested, registry, mail, clear))
    }

    /// The glTF file `path` of the compiled content `out`: its default
    /// scene, placed as a prefab (as a scene naming it would), with its
    /// own camera if it has one.
    pub fn model(registry: &Registry, mail: &AssetMail, out: &Path, path: &str, clear: Vec4) -> Result<Self, String> {
        let (load, nested) = loading(registry, mail, out);
        let scene = load.load::<Prefab>(path).map_err(|err| err.to_string())?;
        if let Some(Err(err)) = nested.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|l| &l.result).next() {
            return Err(err.to_string());
        }
        let mut world = World::new();
        let placed = world.spawn();
        world.insert(placed, PrefabInstance::new(scene));
        Ok(Self::finish(world, load, &nested, registry, mail, clear))
    }

    /// The prefabs' scenes expanded, every world transform, the globals,
    /// and a camera if it has none.
    fn finish(mut world: World, load: LoadContext, nested: &Nested, registry: &Registry, mail: &AssetMail, clear: Vec4) -> Self {
        // The prefabs' scenes into the world's asset section, then their
        // entities in, as a running game's database store does.
        for loaded in std::mem::take(&mut *nested.lock().unwrap_or_else(|e| e.into_inner())) {
            let backend = match loaded.result {
                Ok(contents) => PrefabBackend::Loaded(contents.data),
                Err(err) => PrefabBackend::Failed(err),
            };
            world.set_asset(loaded.key, backend);
        }
        world.expand_prefabs();
        // One scene (docs/design/scene-forest.md): everything at the top
        // under one root, as the sim places a scene; the globals on it, and
        // what's added below under it too.
        let root = world.spawn();
        let tops: Vec<_> = world.scenes().filter(|&e| e != root).collect();
        for top in tops {
            world.insert(top, Parent::new(root));
        }
        // Without lights of its own (a glTF file's scene): a warm key and a
        // cool fill, from the material preview's directions, and a faint
        // ambient (the default `Ambient`), so nothing is black.
        if world.storage::<Light>().is_none_or(|s| s.is_empty()) {
            if world.storage::<Ambient>().is_none_or(|s| s.is_empty()) {
                let ambient = world.spawn();
                world.insert(ambient, Parent::new(root));
                world.insert(ambient, Ambient::default());
            }
            let lights = [(-0.6, -0.9, Vec3::new(1.0, 0.95, 0.88), 2.5), (2.2, -0.35, Vec3::new(0.55, 0.65, 0.9), 0.8)];
            for (yaw, pitch, color, intensity) in lights {
                let light = world.spawn();
                world.insert(light, Parent::new(root));
                world.insert(light, Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0)));
                world.insert(light, Light::directional(color, intensity));
            }
        }
        propagate_transforms(&mut world);
        fn none<T: okami_ecs::Component>(world: &World) -> bool {
            world.storage::<T>().is_none_or(|s| s.is_empty())
        }
        let bare = none::<MeshDraw>(&world) && none::<SkinnedDraw>(&world) && none::<SpriteDraw>(&world) && none::<TextDraw>(&world);
        if bare
            && !none::<EditorIcon>(&world)
            && let Some(mut icons) = EditorIcons::new(&load)
        {
            icons.show(&mut world); // (the sprites keep their materials)
        }
        let globals = root;
        world.insert(globals, RenderSceneGlobals { clear_color: clear, ..Default::default() });
        // (A layer's doesn't show the scene.)
        let of_layer = |e| world.get::<okami_visual::LayerCamera>(e).is_some();
        let cameras = world.storage::<Camera>().map_or(0, |s| s.iter().filter(|&(e, _)| !of_layer(e)).count());
        if cameras == 0 {
            let (camera, framing) = (world.spawn(), framing(&world));
            world.insert(camera, Parent::new(root));
            world.insert(camera, framing.camera);
            world.insert(camera, WorldTransform(framing.transform().to_matrix()));
        }
        Self { world, globals, registry: registry.clone(), mail: mail.clone(), _load: load }
    }

    /// Everything it put in the scene taken away, into `delta`.
    pub fn clear(&mut self, delta: &mut RenderDelta) {
        crate::clear_world(&mut self.world, delta);
    }

    /// For how many seconds to play it before its picture: its emitters
    /// need a while to have given something off.
    pub fn plays_for(&self) -> f64 {
        let emitters = self.world.storage::<ParticleEmitter>().is_some_and(|s| !s.is_empty());
        if emitters { 1.5 } else { 0.0 }
    }

    /// The scene at `time` (seconds): what changed since the last frame,
    /// into `delta`; what was dropped, released.
    pub fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        if let Some(globals) = self.world.get_mut::<RenderSceneGlobals>(self.globals) {
            globals.time = time;
        }
        self.world.collect(delta);
        release_dropped(&self.registry, &self.mail);
    }
}

/// A load context reading the compiled content `out`, what it loads in
/// `registry` and mailed through `mail`; the nested scenes (`PrefabInstance`s: a
/// glTF file's scene, another scene file) kept as they load (loads block:
/// all are in by the time what names them is), to be spawned as the
/// prefabs' children.
fn loading(registry: &Registry, mail: &AssetMail, out: &Path) -> (LoadContext, Nested) {
    let load = LoadContext::new(registry.clone());
    load.set_port(port::<TextureImporter>(&load, out, Some(mail.textures.clone())));
    load.set_port(port::<FontImporter>(&load, out, Some(mail.fonts.clone())));
    load.set_port(port::<okami_visual::okami_asset::import::SoundImporter>(&load, out, None));
    load.set_port(port::<ShaderImporter>(&load, out, Some(mail.shaders.clone())));
    load.set_port(port::<MeshImporter>(&load, out, Some(mail.meshes.clone())));
    load.set_port(port::<SkeletonImporter>(&load, out, Some(mail.skeletons.clone())));
    load.set_port(port::<MaterialImporter>(&load, out, Some(mail.materials.clone())));
    load.set_port(port::<ParticlesImporter>(&load, out, Some(mail.particles.clone())));
    load.set_port(port::<HeightmapImporter>(&load, out, Some(mail.heightmaps.clone())));
    load.set_port(port::<WeightsImporter>(&load, out, None));
    load.set_port(port::<DensityImporter>(&load, out, None));
    let nested: Nested = Arc::new(Mutex::new(Vec::new()));
    let keep = nested.clone();
    load.set_port(port::<PrefabImporter>(
        &load,
        out,
        Some(Arc::new(move |loaded| keep.lock().unwrap_or_else(|e| e.into_inner()).push(loaded))),
    ));
    (load, nested)
}

/// A camera from above and in front, with everything in view: the
/// meshes' world boxes (the prefabs' too), else the entities' places.
fn framing(world: &World) -> PlacedCamera {
    let mut points = Vec::new();
    let world_of = |e: Entity| world.get::<WorldTransform>(e).map_or(Mat4::IDENTITY, |w| w.matrix());
    let meshes = world.storage::<MeshDraw>().into_iter().flat_map(|s| s.iter().map(|(e, d)| (e, d.mesh.clone())));
    let skinned = world.storage::<SkinnedDraw>().into_iter().flat_map(|s| s.iter().map(|(e, d)| (e, d.mesh.clone())));
    for (entity, mesh) in meshes.chain(skinned) {
        let (Some(mesh), matrix) = (mesh.get(), world_of(entity)) else { continue };
        // Its box's corners, placed.
        for i in 0..8 {
            let pick = |bit: usize, lo: f32, hi: f32| if i & bit == 0 { lo } else { hi };
            let corner = Vec3::new(pick(1, mesh.min.x, mesh.max.x), pick(2, mesh.min.y, mesh.max.y), pick(4, mesh.min.z, mesh.max.z));
            points.push(matrix.transform_point3(corner));
        }
    }
    // A scene of icons alone: close up.
    if points.is_empty() {
        for (entity, icon) in world.storage::<EditorIcon>().into_iter().flat_map(|s| s.iter()) {
            let at = world_of(entity).w_axis.truncate();
            points.extend([at - icon.size * 0.5, at + icon.size * 0.5]);
        }
    }
    if points.is_empty() {
        // No mesh: a unit of room around every entity's place.
        for w in world.storage::<WorldTransform>().into_iter().flat_map(|s| s.iter().map(|(_, w)| w.matrix())) {
            points.extend([w.w_axis.truncate() - 1.0, w.w_axis.truncate() + 1.0]);
        }
    }
    let min = points.iter().fold(Vec3::INFINITY, |m, p| m.min(*p));
    let max = points.iter().fold(Vec3::NEG_INFINITY, |m, p| m.max(*p));
    let (centre, radius) =
        if min.x <= max.x && (min + max).is_finite() { ((min + max) / 2.0, ((max - min) / 2.0).length().max(0.01)) } else { (Vec3::ZERO, 1.0) };
    let camera = Camera::default();
    // The sphere around the box is loose: a little inside it still shows all.
    let distance = radius * 0.9 / (camera.fov_y * 0.5).tan();
    let camera = Camera { near: distance * 0.02, far: (distance + radius) * 4.0, ..camera };
    PlacedCamera::looking_at(camera, centre + Vec3::new(0.6, 0.45, 1.0).normalize() * distance, centre)
}
