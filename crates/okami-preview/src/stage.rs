//! The stand-in scene a material is previewed on, by its domain (which pass
//! draws it): a material ball on a floor (mesh), a swaying tube (skinned),
//! one sprite filling the frame (sprite), sample text (text), the sky itself (sky), or the ball again, seen
//! through it (post); a few hills (terrain). A particle
//! effect's particles rise from the floor. Lit by
//! a key and a fill light, before a soft studio backdrop. A mesh output
//! stands on the floor in clay ([`Model`]); a texture is shown on a card
//! facing the camera.

use std::f32::consts::{FRAC_PI_2, TAU};

use okami_ecs::{Entity, World};
use okami_visual::{
    Ambient, Camera, InstanceValues, Light, ParticleEmitter, PlacedCamera, PostEffect, PostProcess, RenderSceneGlobals, Pose, Sky, TextString, TextureCollection, Transform, WeightTexture,
    okami_asset::{
        ContentPort, Heightmap, Material, ParticleSystem, Resource, Tip, Weights, ShaderKind, Skeleton,
        graph::Domain,
        Mesh,
        mesh::{MeshData, MeshGeometry, SkinnedMeshData, Vertex},
    },
    glam::{EulerRot, Quat, UVec2, Vec2, Vec3, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::{Billboard, SpriteDraw},
    static_mesh::MeshDraw,
    terrain::Terrain,
    text::{TextAlign, TextDraw},
};

use crate::assets::Assets;

/// Where the camera looks from, around what it looks at: dragged in the
/// preview.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    /// Around the vertical, radians (0: from +Z).
    pub yaw: f32,
    /// Above the horizontal, radians.
    pub pitch: f32,
}

impl Orbit {
    /// Where the camera starts for a domain: a three-quarter view from
    /// above of a mesh; text nearly straight on (it lies in a plane); the
    /// sky, from the middle, looking a little up; a texture or a sprite,
    /// straight on.
    pub fn home(domain: Domain) -> Self {
        match domain {
            // (A mesh output is drawn in clay, a mesh material: as one.)
            Domain::Shader(ShaderKind::Mesh | ShaderKind::Skinned | ShaderKind::Terrain | ShaderKind::Post) | Domain::Geometry => Self { yaw: 0.6, pitch: 0.35 },
            Domain::Shader(ShaderKind::Text) => Self { yaw: 0.0, pitch: 0.08 },
            Domain::Shader(ShaderKind::Sky) => Self { yaw: 0.0, pitch: 0.25 },
            Domain::Texture | Domain::Brushes | Domain::Prefab | Domain::Particles | Domain::Shader(ShaderKind::Sprite) => Self { yaw: 0.0, pitch: 0.0 },
        }
    }

    /// Turned by `yaw` and `pitch` (radians), the pitch kept short of
    /// straight up and down.
    pub fn turn(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw).rem_euclid(TAU);
        self.pitch = (self.pitch + pitch).clamp(-1.4, 1.4);
    }

    /// The direction from what's looked at to the eye.
    pub(crate) fn back(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, cy * cp)
    }
}

/// The scene for one material: the entities made for it, and what moves.
pub(crate) struct Stage {
    pub domain: Domain,
    /// Everything spawned for it (despawned for another domain).
    entities: Vec<Entity>,
    /// What draws the material, or gives off the particles (instance values
    /// go on these).
    pub drawn: Vec<Entity>,
    /// The material as an effect over the picture, `post` only.
    effect: Option<Resource<Material>>,
    /// The tube's skeleton (it sways), skinned only.
    sway: Option<(Entity, Resource<Skeleton>)>,
    /// What the camera looks at, and from how far.
    focus: Vec3,
    distance: f32,
    /// What it stands on.
    floor: Option<Entity>,
    /// From the mesh output's middle to what of it is furthest.
    around: Option<f32>,
}

/// The preview's own assets, made once (each domain uses some).
pub(crate) struct Props {
    studio: Resource<Material>,
    floor: Resource<Material>,
    floor_mesh: Resource<Mesh>,
    ball: Resource<Mesh>,
    /// What a mesh output is drawn with: static, skinned.
    pub clay: Material,
    pub clay_skinned: Material,
    /// What an effect's particles are drawn with while a variable is seen.
    pub value: Material,
}

impl Props {
    pub fn new(assets: &Assets, own: &std::path::Path) -> Result<Self, String> {
        let compile = |part: &str| own_material(assets, own, part);
        Ok(Self {
            studio: assets.insert_material("studio", compile("studio.material")?),
            floor: assets.insert_material("floor", compile("floor.material")?),
            floor_mesh: assets.mesh("floor", disc(6.0, 64)),
            ball: assets.mesh("ball", material_ball()),
            clay: compile("clay.material")?,
            clay_skinned: compile("clay.skinned")?,
            value: compile("value.material")?,
        })
    }
}

impl Props {
    /// The floor, in `scene`.
    pub fn floor(&self, world: &mut World, scene: Entity) {
        let floor = world.spawn();
        world.insert(floor, okami_ecs::Parent::new(scene));
        world.insert(floor, Transform::IDENTITY);
        world.insert(floor, MeshDraw::new(self.floor_mesh.clone(), self.floor.clone()));
    }

    pub fn floor_material(&self) -> &Resource<Material> {
        &self.floor
    }
}

/// The backdrop and the lights, `dim` of their full brightness, in `scene`; the lights made.
pub(crate) fn studio(props: &Props, world: &mut World, scene: Entity, dim: f32) -> [Entity; 2] {
    world.insert(scene, Sky::new(props.studio.clone()));
    // A faint light from everywhere (the default `Ambient`): what a
    // material does with it shows too (a smooth metal reflects it). No
    // occlusion: a mesh here is of any size, its radius would fit few.
    let ambient = Ambient::default().with_occlusion(0.0);
    world.insert(scene, Ambient { intensity: ambient.intensity * dim, ..ambient });
    // A warm key light from above and to the left, a cool fill
    // from the right: shading reads from every side.
    let key = (-0.6, -0.9, Vec3::new(1.0, 0.95, 0.88), dim);
    let fill = (2.2, -0.35, Vec3::new(0.55, 0.65, 0.9), 0.35 * dim);
    [key, fill].map(|(yaw, pitch, color, intensity)| {
        let light = world.spawn();
        world.insert(light, okami_ecs::Parent::new(scene));
        world.insert(light, Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0)));
        world.insert(light, Light::directional(color, intensity));
        light
    })
}

/// The preview's own material `part` (`studio.material`, in its content
/// folder's `materials/studio.material.toml`), compiled.
pub(crate) fn own_material(assets: &Assets, own: &std::path::Path, part: &str) -> Result<Material, String> {
    let generator = part.split('.').next().unwrap_or(part);
    assets
        .compile(own, &format!("materials/{generator}.material.toml#{part}"))
        .map_err(|err| format!("the preview's {part}: {err}"))
}

/// A mesh output, shown: standing on the floor, in clay.
pub(crate) struct Model {
    pub mesh: Resource<Mesh>,
    /// A skinned one's skeleton: a chain of `joints` over `length` up from
    /// its foot, as its tube was made for (`Skeleton::chain`: the joints
    /// its vertices name, up to its top).
    pub chain: Option<(usize, f32)>,
    /// Its lowest and highest point, and how far it reaches from the
    /// vertical through its middle.
    pub low: f32,
    pub high: f32,
    pub reach: f32,
    /// From halfway up, how far its furthest point is.
    pub around: f32,
    /// What it's drawn in: its generator's `[preview]`, or [`CLAY`].
    pub color: Vec4,
}

/// The colour of clay.
const CLAY: Vec3 = Vec3::new(0.72, 0.70, 0.66);

impl Model {
    /// `geometry`, mailed as `name`, drawn in `color` (clay, if none); a skinned one swaying on a chain.
    pub fn new(assets: &Assets, name: &str, geometry: MeshGeometry, color: Option<[f32; 3]>) -> Self {
        let color = color.map_or(CLAY, Vec3::from).extend(1.0);
        let chain = match &geometry {
            MeshGeometry::Static(_) => None,
            MeshGeometry::Skinned(data) => {
                let joints = data
                    .vertices
                    .iter()
                    .flat_map(|v| v.joints.iter().zip(v.weights).filter(|(_, w)| *w > 0.0).map(|(j, _)| *j as usize + 1))
                    .max()
                    .unwrap_or(1);
                let top = data.vertices.iter().map(|v| v.position[1]).fold(0.0, f32::max);
                Some((joints, top.max(f32::EPSILON)))
            }
        };
        let points: Vec<[f32; 3]> = match &geometry {
            MeshGeometry::Static(data) => data.vertices.iter().map(|v| v.position).collect(),
            MeshGeometry::Skinned(data) => data.vertices.iter().map(|v| v.position).collect(),
        };
        let low = points.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let high = points.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        let reach = points.iter().map(|p| Vec2::new(p[0], p[2]).length()).fold(0.0, f32::max);
        let (low, high) = if low <= high { (low, high) } else { (0.0, 1.0) };
        let middle = Vec3::Y * (low + high) / 2.0;
        let around = points.iter().map(|p| Vec3::from(*p).distance(middle)).fold(0.0, f32::max);
        Self { mesh: assets.mesh(name, geometry), chain, low, high, reach, around, color }
    }
}

impl Stage {
    /// The scene for `material`, drawn as `domain` says, in `world`
    /// (`scene`: the entity with what belongs to the whole scene); a mesh
    /// output (`model`) in place of the ball, or the tube; an `effect`'s
    /// particles in place of either.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        domain: Domain,
        material: &Resource<Material>,
        model: Option<&Model>,
        effect: Option<&Resource<ParticleSystem>>,
        props: &Props,
        assets: &Assets,
        world: &mut World,
        scene: Entity,
    ) -> Result<Self, String> {
        let mut stage =
            Self { domain, entities: Vec::new(), drawn: Vec::new(), effect: None, sway: None, focus: Vec3::ZERO, distance: 3.0, floor: None, around: None };
        // The backdrop and lights (a sky material is its own backdrop).
        if domain != ShaderKind::Sky {
            // An effect in a dim room: most glow, and light added to a
            // bright backdrop hardly shows.
            let dim = if effect.is_some() { 0.06 } else { 1.0 };
            stage.entities.extend(studio(props, world, scene, dim));
            if effect.is_some() {
                world.remove::<Sky>(scene);
                if let Some(globals) = world.get_mut::<RenderSceneGlobals>(scene) {
                    globals.clear_color = Vec4::new(0.012, 0.013, 0.016, 1.0);
                }
            }
        }
        let mut spawn = |world: &mut World, transform: Transform| {
            let entity = world.spawn();
            world.insert(entity, okami_ecs::Parent::new(scene));
            world.insert(entity, transform);
            stage.entities.push(entity);
            entity
        };
        let floor = |world: &mut World, spawn: &mut dyn FnMut(&mut World, Transform) -> Entity| {
            let floor = spawn(world, Transform::IDENTITY);
            world.insert(floor, MeshDraw::new(props.floor_mesh.clone(), props.floor.clone()));
            floor
        };
        if let Some(effect) = effect {
            // From just above the floor, with room for them to rise.
            floor(world, &mut spawn);
            let emitter = spawn(world, Transform::from_translation(Vec3::Y * 0.05));
            world.insert(emitter, ParticleEmitter::new(effect.clone()));
            stage.drawn.push(emitter);
            (stage.focus, stage.distance) = (Vec3::Y * 1.1, 4.4);
            return Ok(stage);
        }
        let Domain::Shader(kind) = domain else {
            // A texture: the cards it's baked onto, facing the camera, are
            // the preview's (one per output, `Cards`). The camera just
            // far enough that they (1.5 across, as one card alone) fill
            // the frame.
            (stage.focus, stage.distance) = (Vec3::new(0.0, 0.75, 0.0), fills());
            return Ok(stage);
        };
        match kind {
            ShaderKind::Mesh => {
                let ground = floor(world, &mut spawn);
                let Some(model) = model else {
                    let ball = spawn(world, Transform::IDENTITY);
                    world.insert(ball, MeshDraw::new(props.ball.clone(), material.clone()));
                    stage.drawn.push(ball);
                    (stage.focus, stage.distance) = (Vec3::new(0.0, 0.62, 0.0), 3.0);
                    return Ok(stage);
                };
                // A mesh output: its foot on the floor, the camera far
                // enough back to see all of it.
                let shown = spawn(world, Transform::from_translation(Vec3::Y * -model.low));
                world.insert(shown, MeshDraw { color: model.color, ..MeshDraw::new(model.mesh.clone(), material.clone()) });
                stage.floor = Some(ground);
                stage.drawn.push(shown);
                let size = (model.high - model.low).max(2.0 * model.reach);
                (stage.focus, stage.distance) = (Vec3::Y * (model.high - model.low) / 2.0, size * 2.2 + size.min(0.8));
                stage.around = Some(model.around);
            }
            ShaderKind::Skinned => {
                let ground = floor(world, &mut spawn);
                let ((joints, length), mesh, lift) = match model {
                    Some(model) => (model.chain.unwrap_or((1, 1.0)), model.mesh.clone(), -model.low),
                    None => ((10, 2.4), assets.mesh("tube", SkinnedMeshData::tube(0.2, 2.4, 24, 48, 10)), 0.0),
                };
                let skeleton = assets.skeleton("chain", Skeleton::chain(joints, length))?;
                let tube = spawn(world, Transform::from_translation(Vec3::Y * lift));
                let color = model.map_or(Vec4::ONE, |model| model.color);
                world.insert(tube, SkinnedDraw { color, ..SkinnedDraw::new(mesh, skeleton.clone(), material.clone()) });
                stage.floor = Some(ground);
                stage.around = model.map(|model| model.around);
                stage.drawn.push(tube);
                stage.sway = Some((tube, skeleton));
                (stage.focus, stage.distance) = (Vec3::new(0.0, length / 2.0, 0.0), length * if model.is_some() { 2.1 } else { 1.83 });
            }
            ShaderKind::Sprite => {
                // One, filling the frame, straight on as a texture is (its
                // see-through parts show the backdrop).
                let shown = spawn(world, Transform::from_translation(Vec3::Y * 0.75));
                world.insert(shown, sprite(material, CARDS, Vec4::ONE));
                stage.drawn.push(shown);
                (stage.focus, stage.distance) = (Vec3::Y * 0.75, fills());
            }
            ShaderKind::Text => {
                let font = assets.font("NotoSans-Regular.ttf");
                for (y, size, text) in [(1.0, 0.55, "Aa Bb Cc"), (0.45, 0.32, "okami 0123 !?")] {
                    let line = spawn(world, Transform::from_translation(Vec3::new(0.0, y, 0.0)));
                    let mut draw = TextDraw::new(font.clone(), material.clone());
                    (draw.size, draw.align) = (size, TextAlign::Center);
                    world.insert(line, draw);
                    world.insert(line, TextString::new(text));
                    stage.drawn.push(line);
                }
                (stage.focus, stage.distance) = (Vec3::new(0.0, 0.72, 0.0), 4.2);
            }
            ShaderKind::Terrain => {
                // A few hills, from flat to steep.
                let hills = Heightmap::from_fn(129, 129, |at| {
                    let from_middle = (at - 0.5) * 2.0;
                    let rolling = 0.5 + 0.25 * (from_middle.x * 5.0).sin() + 0.25 * (from_middle.y * 4.0 + 1.0).cos();
                    rolling * (1.0 - from_middle.length_squared()).max(0.0)
                })?;
                let ground = spawn(world, Transform::IDENTITY);
                let hills = assets.heightmap("hills", hills);
                world.insert(ground, painted(TextureCollection::of_heights(hills), material));
                world.insert(ground, Terrain::new(material.clone(), Vec2::splat(3.0), 1.1));
                stage.drawn.push(ground);
                (stage.focus, stage.distance) = (Vec3::Y * 0.2, 3.7);
            }
            ShaderKind::Post => {
                // The clay ball on its floor, seen through it.
                floor(world, &mut spawn);
                let ball = spawn(world, Transform::IDENTITY);
                let clay = assets.insert_material("clay ball", props.clay.clone());
                world.insert(ball, MeshDraw { color: CLAY.extend(1.0), ..MeshDraw::new(props.ball.clone(), clay) });
                stage.effect = Some(material.clone());
                (stage.focus, stage.distance) = (Vec3::new(0.0, 0.62, 0.0), 3.0);
            }
            ShaderKind::Sky => {
                world.insert(scene, Sky::new(material.clone()));
                // The camera turns where it stands: `distance` is how far
                // it looks.
                (stage.focus, stage.distance) = (Vec3::ZERO, 1.0);
            }
        }
        Ok(stage)
    }

    /// A mesh output on its own, before nothing but `clear`, the camera as near as all of it is seen from: what's drawn
    /// twice, before black and before white, can be cut out. `false`: something else is shown, and stays as it is.
    pub fn stand_alone(&mut self, world: &mut World, scene: Entity, clear: Vec4) -> bool {
        let Some(around) = self.around else { return false };
        if let Some(floor) = self.floor.take() {
            self.entities.retain(|e| *e != floor);
            world.despawn(floor);
        }
        world.remove::<Sky>(scene);
        if let Some(globals) = world.get_mut::<RenderSceneGlobals>(scene) {
            globals.clear_color = clear;
        }
        self.distance = around.max(1e-3) / (MESH_FOV / 2.0).sin() * 1.02;
        true
    }

    /// Take the scene down (for another domain's).
    pub fn remove(self, world: &mut World) {
        for entity in self.entities {
            world.despawn(entity);
        }
    }

    /// Move what moves at `time` (seconds), looking from `orbit`, with
    /// `instance` values on what draws the material (`camera`: the scene's).
    pub fn update(&self, world: &mut World, camera: Entity, time: f64, orbit: Orbit, instance: &InstanceValues) {
        // (As near as it has to be: a pebble is looked at from up close.)
        let near = Camera::default().near.min(self.distance * 0.1);
        let lens = |fov_y| Camera { fov_y, near, ..Camera::default() };
        let placed = match self.domain {
            // The sky: from the middle, looking out (up as the pitch grows);
            // dragging turns the view.
            Domain::Shader(ShaderKind::Sky) => {
                let back = orbit.back();
                let look = Vec3::new(-back.x, back.y, -back.z);
                PlacedCamera::looking_at(lens(70f32.to_radians()), Vec3::ZERO, look)
            }
            // A texture or a sprite: straight on, always (turning shows
            // nothing more).
            Domain::Texture | Domain::Shader(ShaderKind::Sprite) => {
                PlacedCamera::looking_at(lens(CARDS_FOV), self.focus + Vec3::Z * self.distance, self.focus)
            }
            _ => PlacedCamera::looking_at(lens(MESH_FOV), self.focus + orbit.back() * self.distance, self.focus),
        };
        world.insert(camera, placed.camera);
        world.insert(camera, placed.transform());
        match &self.effect {
            Some(material) => {
                let effects = vec![PostEffect::new(material.clone()).with_values(instance.clone())];
                let post = PostProcess { effects };
                if world.get::<PostProcess>(camera) != Some(&post) {
                    world.insert(camera, post);
                }
            }
            None => {
                world.remove::<PostProcess>(camera);
            }
        }
        for &entity in &self.drawn {
            if world.get::<InstanceValues>(entity) != Some(instance) {
                world.insert(entity, instance.clone());
            }
        }
        if let Some((tube, skeleton)) = &self.sway
            && let Some(rest) = skeleton.get().map(|s| s.rest_pose.clone())
        {
            // A slow sway: each joint bends a little (the bends add up
            // along the chain), a wave running up it.
            let t = time as f32;
            let joints = rest
                .iter()
                .enumerate()
                .map(|(j, rest)| {
                    let phase = t * 1.3 - j as f32 * 0.35;
                    let bend = Quat::from_euler(EulerRot::XYZ, 0.035 * phase.sin(), 0.0, 0.05 * (phase * 0.8).sin());
                    Transform { rotation: rest.rotation * bend, ..*rest }
                })
                .collect();
            world.insert(*tube, Pose::new(joints));
        }
    }
}

/// How wide a texture's cards are, together (a card alone, or the grid).
pub(crate) const CARDS: f32 = 1.5;
/// The camera's field of view on them, and on a sprite (radians, vertical).
/// The same, on a mesh or a material.
pub(crate) const MESH_FOV: f32 = 40.0 * std::f32::consts::PI / 180.0;
const CARDS_FOV: f32 = 40.0 * std::f32::consts::PI / 180.0;

/// How far off the camera is for [`CARDS`] to fill the frame.
fn fills() -> f32 {
    CARDS / 2.0 / (CARDS_FOV / 2.0).tan()
}

/// The card of a texture `width` × `height`: the size it's drawn at, its
/// longer side as the square card's.
pub(crate) fn card_size(width: u32, height: u32) -> Vec2 {
    Vec2::new(width as f32, height as f32) / width.max(height).max(1) as f32 * CARDS
}

pub(crate) fn sprite(material: &Resource<Material>, size: f32, color: Vec4) -> SpriteDraw {
    let mut draw = SpriteDraw::new(material.clone());
    (draw.size, draw.color, draw.billboard) = (Vec2::splat(size), color, Billboard::Camera);
    draw
}

// ---- geometry -------------------------------------------------------------------

/// A flat round floor of `radius`, facing up, centred on the origin, its
/// UVs its x and z (in metres).
fn disc(radius: f32, around: u32) -> MeshData {
    let mut mesh = MeshData::default();
    mesh.vertices.push(Vertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO));
    for k in 0..around {
        let a = k as f32 / around as f32 * TAU;
        let at = Vec3::new(a.cos(), 0.0, -a.sin()) * radius;
        mesh.vertices.push(Vertex::new(at, Vec3::Y, Vec2::new(at.x, at.z)));
    }
    for k in 0..around {
        // Counter-clockwise seen from above.
        mesh.indices.extend([0, 1 + k, 1 + (k + 1) % around]);
    }
    mesh.compute_tangents();
    mesh
}

/// The material ball: a sphere (radius 0.5) on a short stand on a round
/// base, all turned from one profile. The sphere has the UVs a sphere has
/// (u around, v up), so textures wrap it as they would a sphere.
fn material_ball() -> MeshData {
    // The profile, bottom to top: (radius, height) points in runs; a run is
    // smooth, and a new run starts at a hard edge.
    let sphere_at = |a: f32| (0.5 * a.cos(), 0.62 + 0.5 * a.sin());
    let base = vec![(0.0, 0.0), (0.42, 0.0)];
    let rim = vec![(0.42, 0.0), (0.42, 0.05)];
    let shoulder: Vec<(f32, f32)> = (0..=6)
        .map(|k| {
            // A quarter round from the base's side in to its top.
            let a = k as f32 / 6.0 * FRAC_PI_2;
            (0.34 + 0.08 * a.cos(), 0.05 + 0.06 * a.sin())
        })
        .collect();
    let top = vec![(0.34, 0.11), (0.13, 0.11)];
    let stem = vec![(0.13, 0.11), (0.09, 0.17)];
    // From where the stem meets it to the pole.
    let meet = (0.09f32 / 0.5).acos();
    let sphere: Vec<(f32, f32)> = (0..=40)
        .map(|k| sphere_at(-meet + (FRAC_PI_2 + meet) * k as f32 / 40.0))
        .map(|(r, y)| (r.max(0.0), y))
        .collect();
    let sphere_v = |y: f32| ((y - 0.12) / 1.0).clamp(0.0, 1.0);
    let mut mesh = MeshData::default();
    for run in [base, rim, shoulder, top, stem] {
        lathe(&mut mesh, &run, 48, |_, y| y);
    }
    lathe(&mut mesh, &sphere, 48, |_, y| sphere_v(y));
    mesh.compute_tangents();
    mesh
}

/// `run` (a smooth profile: (radius, height) points, bottom to top) turned
/// around the vertical in `around` steps, added to `mesh`; `v` gives a
/// point's texture v.
fn lathe(mesh: &mut MeshData, run: &[(f32, f32)], around: u32, v: impl Fn(f32, f32) -> f32) {
    let first = mesh.vertices.len() as u32;
    let normal_2d = |k: usize| {
        // Across the run at point k: perpendicular to its neighbours' line,
        // outwards.
        let (a, b) = (run[k.saturating_sub(1)], run[(k + 1).min(run.len() - 1)]);
        let (dr, dy) = (b.0 - a.0, b.1 - a.1);
        Vec2::new(dy, -dr).normalize_or(Vec2::X)
    };
    for (k, &(r, y)) in run.iter().enumerate() {
        let n = normal_2d(k);
        for step in 0..=around {
            let a = step as f32 / around as f32 * TAU;
            let (s, c) = a.sin_cos();
            let position = Vec3::new(r * s, y, r * c);
            let normal = Vec3::new(n.x * s, n.y, n.x * c);
            mesh.vertices.push(Vertex::new(position, normal, Vec2::new(step as f32 / around as f32, 1.0 - v(r, y))));
        }
    }
    let ring = around + 1;
    for k in 0..run.len() as u32 - 1 {
        for step in 0..around {
            let (a, b) = (first + k * ring + step, first + k * ring + step + 1);
            let (c, d) = (a + ring, b + ring);
            // Counter-clockwise seen from outside.
            mesh.indices.extend([a, b, d, a, d, c]);
        }
    }
}

/// The hills' ground, with a strip of each of the material's layers, if it has any.
fn painted(ground: TextureCollection, material: &Resource<Material>) -> TextureCollection {
    let layers: Vec<String> = material.get().into_iter().flat_map(|m| &m.layers).map(|l| l.name.clone()).collect();
    let Some(mut weights) = Weights::new(UVec2::splat(129)).filter(|_| layers.len() > 1) else { return ground };
    let strip = 128.0 / layers.len() as f32;
    for i in 1..layers.len() {
        for step in 0..=128 {
            let middle = Vec2::new((i as f32 + 0.5) * strip, step as f32);
            weights.paint(&Tip { middle, radius: Vec2::splat(strip * 0.55), softness: 0.3 }, i as u8 + 1, 0.6);
        }
    }
    let file = weights.insert(okami_visual::okami_asset::registry(), &ContentPort::made_in_code(|_| {}), &format!("preview:paint/{}", layers.len()));
    ground.with_weights(WeightTexture::new(file, layers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ball_sits_on_the_floor_and_faces_out() {
        let ball = material_ball();
        let low = ball.vertices.iter().map(|v| v.position[1]).fold(f32::MAX, f32::min);
        let high = ball.vertices.iter().map(|v| v.position[1]).fold(f32::MIN, f32::max);
        assert!(low.abs() < 1e-6 && (high - 1.12).abs() < 1e-3, "{low} {high}");
        // Every triangle faces away from the axis (or down, at the base).
        for t in ball.indices.chunks(3) {
            let p = |i: u32| Vec3::from(ball.vertices[i as usize].position);
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            let face = (b - a).cross(c - a);
            if face.length() < 1e-9 {
                continue;
            }
            let centre = (a + b + c) / 3.0;
            let normal = Vec3::from(ball.vertices[t[0] as usize].normal);
            assert!(face.dot(normal) > 0.0, "a triangle at {centre} winds against its normal");
        }
        let floor = disc(1.0, 8);
        let t = &floor.indices[..3];
        let p = |i: u32| Vec3::from(floor.vertices[i as usize].position);
        assert!((p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).y > 0.0, "the floor faces up");
    }
}
