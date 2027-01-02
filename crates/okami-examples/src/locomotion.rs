//! `projects/locomotion`: a character posed by an animation tree
//! (docs/design/third-person.md §2) goes round a course, every direction and
//! speed. [`Run`] moves it and says whether it's on the ground; that it walks,
//! runs or strafes is the tree's (`person.animation.toml`), which measures how it goes.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Name, Query, Store, Value};
use okami_engine::ModuleError;
use okami_sim::{Game, SIM_STEP, SimStep, TreePlayer, TreeValues};
use okami_visual::{
    TextString,
    glam::{Quat, Vec2, Vec3},
    okami_asset::Transform,
};
use serde::{Deserialize, Serialize};

/// The game: [`Run`].
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    crate::register_component::<Runner>("Runner", "run-all")?;
    game.add("run", Run::default);
    Ok(())
}

/// A stretch of the course.
pub struct Leg {
    pub name: &'static str,
    pub seconds: f32,
    /// m/s, to the character's right and ahead.
    pub velocity: [f32; 2],
    /// Degrees a second, to its right.
    pub turning: f32,
    pub jumps: bool,
}

const fn leg(name: &'static str, seconds: f32, velocity: [f32; 2]) -> Leg {
    Leg { name, seconds, velocity, turning: 0.0, jumps: false }
}

/// The course, over and over.
pub const COURSE: &[Leg] = &[
    leg("standing", 0.7, [0.0, 0.0]),
    leg("walking", 3.0, [0.0, 1.0]),
    leg("running", 2.5, [0.0, 5.5]),
    Leg { turning: 90.0, ..leg("turning right", 2.0, [0.0, 5.0]) },
    Leg { turning: -90.0, ..leg("turning left", 4.0, [0.0, 5.0]) },
    Leg { turning: 90.0, ..leg("turning right", 2.0, [0.0, 5.0]) },
    Leg { jumps: true, ..leg("jumping", 1.2, [0.0, 5.0]) },
    leg("sprinting", 2.0, [0.0, 8.0]),
    leg("running ahead and to the left", 2.0, [-3.5, 3.5]),
    leg("strafing left", 2.5, [-2.3, 0.0]),
    leg("backing up", 2.0, [0.0, -4.0]),
    leg("strafing right", 2.5, [2.3, 0.0]),
    leg("standing", 1.0, [0.0, 0.0]),
    leg("walking left", 2.5, [-1.3, 0.0]),
    leg("walking backwards", 2.5, [0.0, -1.3]),
    leg("walking right", 2.5, [1.3, 0.0]),
];

/// How fast it gets to a leg's velocity, m/s².
const SPEEDING_UP: f32 = 14.0;
const GRAVITY: f32 = 9.81;
/// How fast it leaves the ground, m/s.
const JUMP: f32 = 4.0;

/// How what it's on goes now, and where it faces: the course's own state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Runner {
    /// The leg it's on, and seconds since that began.
    pub leg: usize,
    pub time: f32,
    /// m/s, to its right and ahead.
    pub velocity: Vec2,
    /// Radians about Y.
    pub facing: f32,
    /// m/s upwards.
    pub rising: f32,
}

impl Component for Runner {}

/// Takes the [`Runner`] round the [`COURSE`]: moves it, turns the character
/// on it, and tells the character's tree when it's in the air.
#[derive(Ports, Default)]
pub struct Run {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub runners: In<Query<(Runner, Transform)>>,
    #[input]
    pub people: In<Query<(TreePlayer, TreeValues, Transform)>>,
    #[input]
    pub texts: In<Query<(Name, TextString)>>,
    #[output]
    pub set_runners: Out<Store<Runner>>,
    #[output]
    pub set_places: Out<Store<Transform>>,
    #[output]
    pub set_values: Out<Store<TreeValues>>,
    #[output]
    pub set_texts: Out<Store<TextString>>,
}

#[okami_block::block]
impl Block for Run {
    fn process(&mut self, io: &Io) {
        let dt = io.read(self.step).dt;
        let (mut runners, mut places) = (io.write(self.set_runners), io.write(self.set_places));
        let (mut values, mut texts) = (io.write(self.set_values), io.write(self.set_texts));
        for (entity, (runner, place)) in io.read(self.runners).view().iter() {
            let mut runner = runner.clone();
            runner.time += dt;
            let mut leg = &COURSE[runner.leg % COURSE.len()];
            if runner.time >= leg.seconds {
                (runner.leg, runner.time) = ((runner.leg + 1) % COURSE.len(), runner.time - leg.seconds);
                leg = &COURSE[runner.leg];
                if leg.jumps {
                    runner.rising = JUMP;
                }
            }
            runner.velocity = runner.velocity.move_towards(Vec2::from_array(leg.velocity), SPEEDING_UP * dt);
            runner.facing -= leg.turning.to_radians() * dt;
            let facing = Quat::from_rotation_y(runner.facing);

            let mut at = *place;
            // (It looks along its +Z: its right is -X.)
            at.translation += facing * Vec3::new(-runner.velocity.x, 0.0, runner.velocity.y) * dt;
            runner.rising -= GRAVITY * dt;
            at.translation.y += runner.rising * dt;
            let grounded = at.translation.y <= 0.0;
            if grounded {
                (at.translation.y, runner.rising) = (0.0, 0.0);
            }
            places.set(entity, at);
            runners.set(entity, runner);

            for (person, (_, set, place)) in io.read(self.people).view().iter() {
                places.set(person, place.with_rotation(facing));
                let grounded = Value::bool(grounded);
                if set.0.get("grounded") != Some(&grounded) {
                    values.set(person, set.clone().with("grounded", grounded));
                }
            }
            for (caption, (name, text)) in io.read(self.texts).view().iter() {
                if name.as_str() == "caption" && text.as_str() != leg.name {
                    texts.set(caption, TextString::new(leg.name));
                }
            }
        }
    }
}
