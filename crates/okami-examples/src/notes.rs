//! A twelve-key keyboard playing a melody, each note a glow on its key
//! and a spark rising from it (`projects/notes`). The scene file holds the
//! keys (each with an [`Orbit`]: its key number); [`Play`] strikes the
//! melody, spawns each strike's [`Spark`] and despawns it when it fades;
//! a track sways the camera (docs/design/timeline.md).
//!
//! (The okami-visual example also listened to MIDI inputs; here that waits
//! for MIDI to reach the engine as a module.)

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Despawn, Parent, ParentQuery, Query, Spawn, Store};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep};
use okami_visual::{
    InstanceValues, MaterialValues, Param, Transform,
    okami_asset::{Material, Mesh, Resource},
    glam::Vec3,
    static_mesh::MeshDraw,
};

use crate::Orbit;

const KEYS: usize = 12;
/// Seconds between the melody's notes.
const STEP: f64 = 0.25;
/// Seconds a spark lives.
const SPARK_LIFE: f64 = 1.5;
/// Seconds a key glows after its last strike.
const KEY_MEMORY: f64 = 4.0;
/// Keys (0..12) of the demo melody, looped.
const MELODY: [usize; 16] = [0, 4, 7, 11, 9, 7, 4, 2, 0, 5, 9, 7, 3, 7, 10, 7];

/// A key struck: which, when (scene time), how hard (0..1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strike {
    pub key: usize,
    pub time: f64,
    pub velocity: f32,
}

/// A spark rising from a struck key (an entity [`Play`] spawns).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spark(pub Strike);

impl Component for Spark {}

/// The game: [`Play`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Orbit>("Orbit")?;
    let spark = crate::load::<Mesh>(game, "scenes/main.scene.toml#spark.mesh")?;
    let spark_material = crate::load::<Material>(game, "scenes/main.scene.toml#spark.material")?;
    let key = crate::load::<Material>(game, "scenes/main.scene.toml#key.material")?;
    game.add("play", move || Play::new(spark.clone(), spark_material.clone(), key.clone()));
    Ok(())
}

/// A game block of this example, in the sim's Parallel phase: it moves
/// things, by writing their components, from the scene's time
/// ([`SceneClock`](okami_sim::SceneClock)), so every run looks the same at
/// the same moment (the golden-image test relies on it).
///
/// Each step, at the scene's time: strikes the melody's notes that are
/// due (a spark each), lights the keys, moves and fades the sparks
/// (despawning the spent ones).
#[derive(Ports)]
pub struct Play {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub keys: In<Query<(Orbit,)>>,
    #[input]
    pub sparks: In<Query<(Spark,)>>,
    #[input]
    pub values: In<Query<(MaterialValues,)>>,
    /// The keys' scene: the sparks are made in it (docs/design/scene-forest.md).
    #[input]
    pub parents: In<ParentQuery>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub set_parents: Out<Store<Parent>>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub set_sparks: Out<Store<Spark>>,
    #[output]
    pub set_draws: Out<Store<MeshDraw>>,
    #[output]
    pub set_transforms: Out<Store<Transform>>,
    #[output]
    pub set_instances: Out<Store<InstanceValues>>,
    #[output]
    pub set_values: Out<Store<MaterialValues>>,
    spark_mesh: Resource<Mesh>,
    spark_material: Resource<Material>,
    key_material: Resource<Material>,
    /// The next melody step to strike.
    melody_step: u64,
    last_strike: [Option<Strike>; KEYS],
    // key.material's parameters (scenes/main.scene.toml) (the last two per instance).
    glow_color: Param<Vec3>,
    decay: Param<f32>,
    velocity: Param<f32>,
    age: Param<f32>,
    // spark.material's per-instance parameters.
    tint: Param<Vec3>,
    energy: Param<f32>,
}

impl Play {
    pub fn new(
        spark_mesh: Resource<Mesh>,
        spark_material: Resource<Material>,
        key_material: Resource<Material>,
    ) -> Self {
        Self {
            step: In::default(),
            keys: In::default(),
            sparks: In::default(),
            values: In::default(),
            parents: In::default(),
            spawn: Out::default(),
            set_parents: Out::default(),
            despawn: Out::default(),
            set_sparks: Out::default(),
            set_draws: Out::default(),
            set_transforms: Out::default(),
            set_instances: Out::default(),
            set_values: Out::default(),
            spark_mesh,
            spark_material,
            key_material,
            melody_step: 0,
            last_strike: [None; KEYS],
            glow_color: Param::new("glow_color"),
            decay: Param::new("decay"),
            velocity: Param::new("velocity"),
            age: Param::new("age"),
            tint: Param::new("tint"),
            energy: Param::new("energy"),
        }
    }

    /// Where a spark is, and how it glows, at `time`.
    fn spark(&self, strike: Strike, time: f64) -> (Transform, InstanceValues) {
        let age = (time - strike.time) as f32;
        let life = 1.0 - age / SPARK_LIFE as f32;
        let placement =
            Transform::from_translation(Vec3::new(key_x(strike.key), 0.5 + age * 2.2, 0.3 * (age * 5.0).sin()))
                .with_uniform_scale(0.15 + 0.3 * strike.velocity * life);
        let tint = crate::hue(strike.key as f32 / KEYS as f32).truncate();
        (placement, InstanceValues::new().with(self.tint, tint).with(self.energy, strike.velocity * life))
    }
}

#[okami_block::block]
impl Block for Play {
    fn process(&mut self, io: &Io) {
        let time = io.read(self.step).time;
        let t = time as f32;

        let mut set = io.write(self.set_values);
        for (entity, (values,)) in io.read(self.values).view().iter() {
            let mut values = values.clone();
            values.set(&self.key_material, self.glow_color, crate::hue(0.55 + t * 0.03).truncate());
            values.set(&self.key_material, self.decay, 2.5 + 1.5 * (t * 0.4).sin());
            set.set(entity, values);
        }

        // The melody's notes that are due: a strike and a new spark each.
        let (mut transforms, mut instances) = (io.write(self.set_transforms), io.write(self.set_instances));
        while self.melody_step as f64 * STEP <= time {
            let step = self.melody_step;
            let velocity = 0.45 + 0.55 * ((step * 7 % 5) as f32 / 4.0);
            let strike = Strike { key: MELODY[step as usize % MELODY.len()], time: step as f64 * STEP, velocity };
            self.last_strike[strike.key] = Some(strike);
            let spark = io.write(self.spawn).spawn();
            if let Some((key, _)) = io.read(self.keys).view().iter().next() {
                io.write(self.set_parents).set(spark, Parent::new(io.read(self.parents).view().scene_of(key)));
            }
            io.write(self.set_sparks).set(spark, Spark(strike));
            io.write(self.set_draws).set(spark, MeshDraw::new(self.spark_mesh.clone(), self.spark_material.clone()));
            let (placement, values) = self.spark(strike, time);
            transforms.set(spark, placement);
            instances.set(spark, values);
            self.melody_step += 1;
        }

        // The sparks: rising and fading, gone once spent.
        for (entity, (Spark(strike),)) in io.read(self.sparks).view().iter() {
            if strike.time < time - SPARK_LIFE {
                io.write(self.despawn).despawn(entity);
            } else {
                let (placement, values) = self.spark(*strike, time);
                transforms.set(entity, placement);
                instances.set(entity, values);
            }
        }

        // The keys: how hard and how long ago each was struck.
        for (entity, (orbit,)) in io.read(self.keys).view().iter() {
            let (velocity, age) = match self.last_strike.get(orbit.index as usize).copied().flatten() {
                Some(s) if time - s.time <= KEY_MEMORY => (s.velocity, (time - s.time) as f32),
                _ => (0.0, 10.0),
            };
            instances.set(entity, InstanceValues::new().with(self.velocity, velocity).with(self.age, age));
        }
    }
}

/// A key's x position: twelve keys centred on 0.
fn key_x(key: usize) -> f32 {
    (key as f32 - (KEYS as f32 - 1.0) / 2.0) * 0.85
}
