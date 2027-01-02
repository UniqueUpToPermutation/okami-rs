//! Characters posed by animation trees (docs/design/third-person.md §2):
//! [`TreePlayer`] on an entity, [`TreeValues`] the game sets, [`PlayTrees`]
//! writing its [`Pose`].

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
};

use glam::{Mat4, Quat, Vec2, Vec3};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Entity, FieldError, Jump, PLACED, Parent, Placed, Query, Store, Value, World, WorldTransform, scene_of};
use okami_geometry::{QueryContext, QueryFilter, Ray};
use okami_visual::{
    Pose,
    okami_asset::{AnimationTree, AssetKey, ClipBinding, PoseClip, Resource, Skeleton, Transform},
    skinned_mesh::SkinnedDraw,
};
use serde::{Deserialize, Serialize};

use okami_animation::tree::{Measured, Node, TreeState as Place};

use crate::{COLLISION_WORLD, Collider, Collision, KinematicMotion, LAID, LaidOut, SIM_STEP, SceneCollision, SimStep, feet::{self, Down}, laid::Overlay};

/// Poses the character it's on by an animation tree: every skinned mesh of
/// this entity and under it.
///
/// ```toml
/// [[entity]]
/// name = "person"
/// [entity.PrefabInstance]
/// prefab = "models/mannequin.glb"
/// [entity.TreePlayer]
/// tree = "person.animation.toml"
/// ```
///
/// What the tree goes by is measured (how the entity moves) or set in
/// [`TreeValues`] beside it. In the scene editor the character stands as the
/// tree starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreePlayer {
    pub tree: Resource<AnimationTree>,
}

impl Component for TreePlayer {}

/// The parameters of a [`TreePlayer`]'s tree, by name, that something sets:
/// the game, a behaviour, a track (`TreeValues.tired`). Those it doesn't
/// name are measured, or what the tree's file says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TreeValues(pub BTreeMap<String, Value>);

impl TreeValues {
    pub fn with(mut self, name: &str, value: Value) -> Self {
        self.0.insert(name.to_owned(), value);
        self
    }
}

impl Component for TreeValues {
    fn field(&self, name: &str) -> Option<Value> {
        self.0.get(name).copied()
    }

    fn has_field(_name: &str) -> bool {
        true // (the tree's names, which its file knows)
    }

    fn set_field(&mut self, name: &str, value: Value) -> Result<(), FieldError> {
        match self.0.get_mut(name) {
            Some(held) => *held = value,
            None => drop(self.0.insert(name.to_owned(), value)),
        }
        Ok(())
    }
}

/// Where a [`TreePlayer`] is in its tree: made by [`PlayTrees`], and all it
/// keeps, so that a step gone back to goes on from what was then.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeState {
    tree: AssetKey,
    place: Place,
    /// The entity as it was last seen: how it moves is since then.
    seen: Option<Seen>,
    /// Where its feet are held, if the tree has `[feet]`.
    feet: Option<feet::Feet>,
    /// An animation's clips were over its pose.
    covered: bool,
}

impl Component for TreeState {}

impl TreeState {
    /// Where it is: the stride, the states that show, the values.
    pub fn place(&self) -> &Place {
        &self.place
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    at: Vec3,
    facing: Quat,
    /// How long the step since then was.
    dt: f32,
    jump: Option<Jump>,
}

impl Seen {
    /// How it moved from here to `now`, as its own axes say: m/s to its right and ahead, degrees a
    /// second to its right. (Ahead is +Z, as glTF files' models look.)
    fn motion(&self, now: &Seen) -> Motion {
        if self.dt <= 0.0 || self.jump != now.jump {
            return Motion::default();
        }
        let went = now.facing.inverse() * (now.at - self.at) / self.dt;
        let ahead = self.facing.inverse() * now.facing * Vec3::Z;
        Motion { velocity: Vec2::new(-went.x, went.z), turning: (-ahead.x).atan2(ahead.z).to_degrees() / self.dt }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Motion {
    velocity: Vec2,
    turning: f32,
}

impl Motion {
    fn measured(&self, what: Measured) -> Value {
        match what {
            Measured::Velocity => Value::vector(&self.velocity.to_array()).unwrap_or(Value::number(0.0)),
            Measured::Speed => Value::number(self.velocity.length()),
            Measured::Turning => Value::number(self.turning),
        }
    }
}

/// A tree on a skeleton: what's worked out once of the two.
struct Bound {
    clips: Vec<ClipBinding>,
    /// Where in each clip, as it's played, the stride is at 0 (the left foot furthest ahead), 0 to 1.
    starts: Vec<f32>,
    /// For each node, if it's a layer: whether it's laid on each joint.
    masks: Vec<Vec<bool>>,
    /// For each node, if it looks somewhere: the joints it turns, the lowest first.
    chains: Vec<Vec<usize>>,
    legs: Option<feet::Legs>,
    /// Used this step.
    used: bool,
}

impl Bound {
    fn new(asset: &AnimationTree, skeleton: &Skeleton) -> Option<Self> {
        let clips: Option<Vec<&PoseClip>> = asset.clips.iter().map(|c| c.get()).collect();
        let clips = clips?;
        let bindings: Vec<ClipBinding> = clips.iter().map(|c| c.bind(skeleton)).collect();
        let joint = |name: &String| {
            let found = skeleton.names.iter().position(|n| n == name);
            if found.is_none() {
                log::warn!("an animation tree names the joint `{name}`, which its character hasn't");
            }
            found
        };
        let feet = asset.tree.stride.as_ref().and_then(|s| Some((joint(&s.feet[0])?, joint(&s.feet[1])?)));
        let starts = asset.tree.clips.iter().zip(&clips).zip(&bindings).map(|((used, clip), binding)| match (used.moves, feet) {
            (Some(moves), Some(feet)) => {
                let start = stride_start(clip, binding, skeleton, feet, moves);
                if used.speed < 0.0 { 1.0 - start } else { start }
            }
            _ => 0.0,
        });
        let starts = starts.collect();
        let masks = asset.tree.nodes.iter().map(|node| {
            let Node::Layer { joints, .. } = node else { return Vec::new() };
            let roots: Vec<usize> = joints.iter().filter_map(joint).collect();
            let mut on = vec![false; skeleton.joint_count()];
            for i in 0..on.len() {
                on[i] = roots.contains(&i) || skeleton.parents[i].is_some_and(|p| on[p]); // parents come first
            }
            on
        });
        let masks = masks.collect();
        let chains = asset.tree.nodes.iter().map(|node| match node {
            Node::Look { joints, .. } => joints.iter().filter_map(joint).collect(),
            _ => Vec::new(),
        });
        let chains = chains.collect();
        let legs = asset.tree.feet.as_ref().and_then(|names| {
            let parts = asset.tree.clips.iter().zip(&clips).zip(&bindings);
            feet::Legs::new(names, skeleton, joint, parts.map(|((used, clip), binding)| (*clip, binding, used.moves, used.speed)))
        });
        Some(Self { clips: bindings, starts, masks, chains, legs, used: true })
    }
}

/// Where in `clip` (0 to 1) the left foot is furthest ahead of the right, the
/// way it `moves`. Found by its swing as a whole (the clip's first harmonic), not by the one
/// furthest frame, which a little noise moves.
fn stride_start(clip: &PoseClip, binding: &ClipBinding, skeleton: &Skeleton, feet: (usize, usize), moves: Vec2) -> f32 {
    const LOOKS: usize = 32;
    let way = Vec3::new(-moves.x, 0.0, moves.y).normalize_or_zero();
    let (mut pose, mut places) = (Vec::new(), Vec::new());
    let mut swing = Vec2::ZERO;
    for look in 0..LOOKS {
        let at = look as f32 / LOOKS as f32;
        clip.pose(at * clip.length, skeleton, binding, &mut pose);
        skeleton.model_space(&pose, &mut places);
        let ahead = (places[feet.0].w_axis - places[feet.1].w_axis).truncate().dot(way);
        swing += Vec2::from_angle(at * std::f32::consts::TAU) * ahead;
    }
    if swing.length() < 1e-3 { 0.0 } else { (swing.to_angle() / std::f32::consts::TAU).rem_euclid(1.0) }
}

/// Turns the joints of `chain` about the vertical, each by as much, so that the last looks `to`
/// degrees to the right of where it does at rest; `weight`: how much of the way there.
fn look(pose: &mut [Transform], skeleton: &Skeleton, chain: &[usize], to: f32, weight: f32, places: &mut Vec<glam::Mat4>) {
    let Some(&last) = chain.last() else { return };
    let turned = |m: &glam::Mat4| m.to_scale_rotation_translation().1;
    skeleton.model_space(&skeleton.rest_pose, places);
    let rest = turned(&places[last]);
    skeleton.model_space(pose, places);
    let ahead = turned(&places[last]) * rest.inverse() * Vec3::Z;
    // (About +Y is to its left: it looks along +Z.)
    let by = -to.to_radians() - ahead.x.atan2(ahead.z);
    let by = (by + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    let each = Quat::from_rotation_y(by * weight / chain.len() as f32);
    // Each turn is about the model's vertical, and turning what's below it about that too changes
    // nothing in this: turns about one axis go in any order.
    for &joint in chain {
        let above = skeleton.parents[joint].map_or(Quat::IDENTITY, |p| turned(&places[p]));
        let local = &mut pose[joint].rotation;
        *local = (above.inverse() * each * above * *local).normalize();
    }
}

/// Works out a pose from where a character is in its tree.
struct Posing<'a> {
    asset: &'a AnimationTree,
    bound: &'a Bound,
    skeleton: &'a Skeleton,
    place: &'a Place,
    /// Poses not in use, to work in.
    spare: &'a mut Vec<Vec<Transform>>,
    /// To work joints' places out in.
    places: &'a mut Vec<glam::Mat4>,
}

impl Posing<'_> {
    /// Node `node`'s pose into `out`; `time`: seconds since what it's in began. Gives how much each
    /// foot is down in it.
    fn pose(&mut self, node: usize, time: f64, out: &mut Vec<Transform>) -> Down {
        let asset = self.asset; // (a copy of the reference: `self` stays free to change)
        let tree = &asset.tree;
        match &tree.nodes[node] {
            Node::Clip(at) => {
                let used = &tree.clips[*at];
                let Some(clip) = asset.clips[*at].get() else { 
                    out.clone_from(&self.skeleton.rest_pose);
                    return Down::default();
                };
                let when = match used.moves {
                    Some(_) => {
                        let part = (self.place.stride + self.bound.starts[*at]).fract();
                        (if used.speed < 0.0 { 1.0 - part } else { part }) * clip.length
                    }
                    None => clip.wrap(time * f64::from(used.speed), used.looping),
                };
                clip.pose(when, self.skeleton, &self.bound.clips[*at], out);
                self.bound.legs.as_ref().map_or(Down::default(), |legs| legs.down(*at, when / clip.length.max(1e-6)))
            }
            Node::Line { .. } | Node::Plane { .. } => {
                let (mut so_far, mut down) = (0.0, Down::default());
                for (part, share) in tree.shares(node, self.place) {
                    if share <= 0.0 {
                        continue;
                    }
                    so_far += share;
                    self.over(part, time, (out, &mut down), so_far == share, |_| share / so_far);
                }
                down
            }
            Node::States(machine) => {
                let place = self.place;
                let states = &tree.machines[*machine].states;
                let shown = place.active.iter().filter(|a| a.machine == *machine);
                let mut down = Down::default();
                for (i, active) in shown.enumerate() {
                    self.over(states[active.state].1, active.time, (out, &mut down), i == 0, |_| active.covers());
                }
                down
            }
            Node::Layer { base, over, weight, .. } => {
                let mut down = self.pose(*base, time, out);
                let weight = tree.amount(*weight, self.place);
                let on = &self.bound.masks[node];
                if weight > 0.0 {
                    self.over(*over, time, (out, &mut down), false, |joint| if on.get(joint) == Some(&true) { weight } else { 0.0 });
                }
                down
            }
            Node::Look { base, by, weight, .. } => {
                let down = self.pose(*base, time, out);
                let weight = tree.amount(*weight, self.place);
                let to = self.place.values.get(*by).map_or(0.0, |v| v.as_slice()[0]);
                if weight > 0.0 && to.is_finite() {
                    look(out, self.skeleton, &self.bound.chains[node], to, weight, self.places);
                }
                down
            }
        }
    }

    /// Node `node`'s pose laid over `out`, by `share` of each joint; the `first`, in its place.
    fn over(&mut self, node: usize, time: f64, (out, down): (&mut Vec<Transform>, &mut Down), first: bool, share: impl Fn(usize) -> f32) {
        if first {
            *down = self.pose(node, time, out);
            return;
        }
        let mut pose = self.spare.pop().unwrap_or_default();
        let over = self.pose(node, time, &mut pose);
        if let Some(legs) = &self.bound.legs {
            down.blend(over, share(legs.feet()[0]));
        }
        for (joint, (under, over)) in out.iter_mut().zip(&pose).enumerate() {
            let t = share(joint);
            if t > 0.0 {
                under.translation = under.translation.lerp(over.translation, t);
                under.rotation = under.rotation.lerp(over.rotation, t); // (the short way; even, and together 1)
                under.scale = under.scale.lerp(over.scale, t);
            }
        }
        self.spare.push(pose);
    }
}

/// A tree on a skeleton, for what poses a character without a sim (the editor's preview of a tree):
/// the pose [`PlayTrees`] would give it, but for its feet, which nothing holds.
pub struct TreePoser {
    bound: Bound,
    spare: Vec<Vec<Transform>>,
    places: Vec<glam::Mat4>,
}

impl TreePoser {
    /// `None`: a clip of it isn't loaded (yet).
    pub fn new(asset: &AnimationTree, skeleton: &Skeleton) -> Option<Self> {
        Some(Self { bound: Bound::new(asset, skeleton)?, spare: Vec::new(), places: Vec::new() })
    }

    /// The pose at `place` of `asset`'s tree: the same tree, clips and skeleton it was made with.
    pub fn pose(&mut self, asset: &AnimationTree, skeleton: &Skeleton, place: &Place) -> Pose {
        let mut joints = Vec::with_capacity(skeleton.joint_count());
        let mut posing = Posing { asset, bound: &self.bound, skeleton, place, spare: &mut self.spare, places: &mut self.places };
        let down = posing.pose(asset.tree.root, place.time, &mut joints);
        if let Some(legs) = &self.bound.legs {
            legs.stride(skeleton, &mut joints, &mut self.places, down);
        }
        Pose::new(joints)
    }
}

/// What a character's feet meet: what its body does, and not itself.
fn body_of(world: &World, entity: Entity) -> QueryFilter {
    let mut up = std::iter::successors(Some(entity), |&e| world.get::<Parent>(e).map(|p| p.get()));
    let body = up.find_map(|e| Some((e, world.get::<Collider>(e).filter(|c| !c.trigger)?)));
    body.map_or(QueryFilter::default(), |(e, c)| QueryFilter { layers: c.layers.bits(), mask: c.hits().bits(), exclude: Some(e.to_bits()) })
}

/// How far what a character's body stands on (an elevator, a ferry) has carried it in this step:
/// as [`MoveKinematicBodies`](crate::MoveKinematicBodies) does, by where that goes, not how it turns.
fn carried(world: &World, entity: Entity, place_of: impl Fn(Entity) -> Option<Mat4>) -> Vec3 {
    let mut up = std::iter::successors(Some(entity), |&e| world.get::<Parent>(e).map(|p| p.get()));
    let by = up.find_map(|e| world.get::<KinematicMotion>(e)).and_then(|motion| {
        let ground = motion.ground?;
        let was = world.get::<WorldTransform>(ground)?.matrix();
        Some((place_of(ground)?.w_axis - was.w_axis).truncate())
    });
    by.unwrap_or_default()
}

/// The ground in a character's scene.
struct Under<'a, P> {
    scene: SceneCollision<'a>,
    /// Whose character asks, and the block's stacks for it.
    asking: RefCell<&'a mut QueryContext>,
    place_of: P,
}

impl<P: Fn(Entity) -> Option<Mat4>> feet::Footing for Under<'_, P> {
    fn under(&self, from: Vec3, reach: f32) -> Option<feet::Ground> {
        let hit = self.scene.within().raycast(Ray::new(from, Vec3::NEG_Y), reach, &mut self.asking.borrow_mut())?;
        // (Starting inside something, there's no telling.)
        (hit.t > 0.0).then(|| Some(feet::Ground { on: Entity::from_bits(hit.part.last()?), height: hit.point.y, normal: hit.normal }))?
    }

    fn place_of(&self, on: Entity) -> Option<Mat4> {
        (self.place_of)(on)
    }
}

/// A character with a tree, as [`PlayTrees`] reads it.
type Player = (TreePlayer, Option<TreeValues>, Option<TreeState>, Option<WorldTransform>);

/// Poses the characters that have a tree: moves each [`TreeState`] on by the
/// step, and writes the [`Pose`] it says beside it.
///
/// How a character moves is what its `WorldTransform` does:
/// a track, the game or the collision solver may move it, the tree needn't know which. What carries
/// it (the kinematic body it stands on) doesn't count: on a platform that goes, it stands.
/// What animations lay on it ([`LAID`]) goes over the tree's pose, before its feet are held:
/// not held while a clip has the legs. The tree goes on under it.
///
/// It runs once everything is where it ends the step ([`PLACED`]), so that feet
/// are held where they'll be seen.
#[derive(Ports, Default)]
pub struct PlayTrees {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub players: In<Query<Player>>,
    /// The skinned meshes, each the nearest player's above it.
    #[input]
    pub meshes: In<Query<(SkinnedDraw,)>>,
    #[input(requests = PLACED)]
    pub placed: In<Placed>,
    #[input(requests = LAID)]
    pub laid: In<LaidOut>,
    /// What feet stand on.
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[output]
    pub states: Out<Store<TreeState>>,
    #[output]
    pub poses: Out<Store<Pose>>,
    /// By tree and skeleton. Worked out from them alone: nothing to go back to.
    #[state]
    bound: HashMap<(AssetKey, AssetKey), Bound>,
    #[state]
    spare: Vec<Vec<Transform>>,
    #[state]
    places: Vec<glam::Mat4>,
    #[state]
    values: Vec<Value>,
    #[state]
    overlay: Overlay,
    /// The stacks of the rays under feet, kept: nothing allocates once they've grown.
    #[state]
    asking: QueryContext,
    /// What moves in this step.
    #[state]
    moved: HashMap<Entity, Mat4>,
}

#[okami_block::block]
impl Block for PlayTrees {
    /// There without a step: as the tree starts.
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &Io) {
        let (players, meshes) = (io.read(self.players), io.read(self.meshes));
        let (players, meshes) = (players.view(), meshes.view());
        let Some(world) = meshes.world() else { return };
        let step = *io.read(self.step);
        let worn = crate::clips::worn::<TreePlayer>(world, &meshes, io.scratch());
        self.moved.clear();
        if !worn.is_empty() {
            self.moved.extend(io.read(self.placed).0.iter().copied());
        }
        let moved = &self.moved;
        let place_of = |entity: Entity| moved.get(&entity).copied().or_else(|| Some(world.get::<WorldTransform>(entity)?.matrix()));
        let collision = io.read(self.collision);
        let laid = io.read(self.laid);
        let (mut states, mut poses) = (io.write(self.states), io.write(self.poses));
        self.bound.values_mut().for_each(|b| b.used = false);
        for (entity, skeleton_file) in worn {
            let Some((player, set, state, _)) = players.get(entity) else { continue };
            // A step stepped again moves only what went back for it.
            if world.is_left_alone(entity) || (world.is_again() && world.is_followed(entity)) {
                continue;
            }
            let (Some(asset), Some(skeleton)) = (player.tree.get(), skeleton_file.get()) else { continue };
            let key = player.tree.key();
            let bound = match self.bound.entry((key, skeleton_file.key())) {
                std::collections::hash_map::Entry::Occupied(found) => found.into_mut(),
                std::collections::hash_map::Entry::Vacant(free) => match Bound::new(asset, skeleton) {
                    Some(bound) => {
                        let known = |name: &String| asset.tree.parameters.iter().any(|p| p.name == *name);
                        if let Some(name) = set.and_then(|s| s.0.keys().find(|name| !known(name))) {
                            log::warn!("TreeValues: {} has no parameter `{name}`", player.tree.path());
                        }
                        free.insert(bound)
                    }
                    None => continue, // (a clip isn't there yet)
                },
            };
            bound.used = true;

            let state = state.filter(|s| s.tree == key);
            let stands = place_of(entity).unwrap_or(Mat4::IDENTITY);
            let (_, facing, at) = stands.to_scale_rotation_translation();
            let now = Seen { at, facing, dt: step.dt, jump: world.marked_by::<Jump>(entity).and_then(|e| world.get::<Jump>(e)).copied() };
            // (What it stands on may carry it: that isn't walking.)
            let walked = Seen { at: at - carried(world, entity, place_of), ..now };
            let motion = state.and_then(|s| s.seen).map(|seen| seen.motion(&walked)).unwrap_or_default();
            // An animation's values win over the game's, and those over what's measured.
            let values_of = |values: &mut Vec<Value>, motion: Motion, keyed: &mut dyn FnMut(&str) -> Option<Value>| {
                values.clear();
                values.extend(asset.tree.parameters.iter().map(|p| {
                    let set = keyed(&p.name).or_else(|| set?.0.get(&p.name).copied()).filter(|v| v.same_shape(&p.value));
                    set.or(p.from.map(|from| motion.measured(from))).unwrap_or(p.value)
                }));
            };
            let keyed = |name: &str| laid.over::<TreePlayer>(world, entity).flat_map(|l| &l.values).find(|(n, _)| n == name).map(|(_, v)| *v);
            values_of(&mut self.values, motion, &mut { keyed });
            // (Before the scene's time goes on, as in the editor, it's as it starts with what's set now.)
            let length = |clip: usize| asset.clips[clip].get().map_or(0.0, |c: &PoseClip| c.length);
            let rehearsed = laid.rehearsed.get(&entity).filter(|_| step.time <= 0.0);
            let place = match state.filter(|_| step.time > 0.0) {
                Some(state) => {
                    let mut place = state.place.clone();
                    asset.tree.advance(&mut place, step.dt, &self.values, length);
                    place
                }
                None => match rehearsed {
                    None => asset.tree.start(&self.values),
                    // As it would be, had it gone on from the start to here.
                    Some(rehearsed) => {
                        let mut place: Option<Place> = None;
                        let mut last: Option<Seen> = None;
                        for m in &rehearsed.moments {
                            let now = Seen { at: m.at, facing: m.facing, dt: rehearsed.dt, jump: None };
                            let motion = last.map(|last| last.motion(&now)).unwrap_or_default();
                            values_of(&mut self.values, motion, &mut |name| m.values.iter().find(|(n, _)| n == name).map(|(_, v)| *v));
                            match &mut place {
                                None => place = Some(asset.tree.start(&self.values)),
                                Some(place) => asset.tree.advance(place, rehearsed.dt, &self.values, length),
                            }
                            last = Some(now);
                        }
                        place.unwrap_or_else(|| asset.tree.start(&self.values))
                    }
                },
            };
            let jumped = state.and_then(|s| s.seen).is_some_and(|s| s.jump != now.jump);
            let was = state.filter(|_| !jumped).and_then(|s| s.feet);
            let mut over = laid.over::<TreePlayer>(world, entity).flat_map(|l| &l.clips).peekable();
            let covered = over.peek().is_some();
            let mut new = TreeState { tree: key, place, seen: Some(now), feet: was, covered };
            // (Feet that are held stay while the body moves, even if nothing else of the pose does.)
            let holds = bound.legs.as_ref().filter(|_| step.dt > 0.0 && (was != Some(feet::Feet::default()) || asset.tree.holds_feet(&new.place)));
            if holds.is_none() && !covered && state.is_some_and(|s| s.place == new.place && !s.covered) {
                if state != Some(&new) {
                    states.set(entity, new);
                }
                continue; // the same pose
            }
            let mut joints = Vec::with_capacity(skeleton.joint_count());
            let mut posing = Posing { asset, bound, skeleton, place: &new.place, spare: &mut self.spare, places: &mut self.places };
            let down = posing.pose(asset.tree.root, new.place.time, &mut joints);
            if let Some(legs) = &bound.legs {
                legs.stride(skeleton, &mut joints, &mut self.places, down);
                let taken = self.overlay.lay(over, skeleton_file, &mut joints, Some(legs.feet()[0]));
                let holds = asset.tree.holds_feet(&new.place) && taken < 0.5;
                self.asking.filter = body_of(world, entity);
                let footing = Under { scene: collision.in_scene(scene_of(entity, |e| world.get::<Parent>(e).map(|p| p.get()))), asking: RefCell::new(&mut self.asking), place_of };
                let held = feet::stand(legs, skeleton, &mut joints, &mut self.places, stands, was, (down, holds), step.dt, &footing);
                new.feet = Some(held);
            } else {
                self.overlay.lay(over, skeleton_file, &mut joints, None);
            }
            // (In the editor, where no time goes by, all this runs again and again.)
            let made = Pose::new(joints);
            if step.dt > 0.0 || world.get::<Pose>(entity) != Some(&made) {
                poses.set(entity, made);
            }
            if state != Some(&new) {
                states.set(entity, new);
            }
        }
        self.bound.retain(|_, b| b.used);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_is_as_the_character_sees_it() {
        // It looks along +X: its right is +Z.
        let facing = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let then = Seen { at: Vec3::ZERO, facing, dt: 0.5, jump: None };
        let now = Seen { at: Vec3::new(1.0, 0.0, 0.5), facing, ..then };
        let motion = then.motion(&now);
        assert!(motion.velocity.distance(Vec2::new(1.0, 2.0)) < 1e-5, "{motion:?}");
        assert_eq!(then.motion(&Seen { jump: Some(Jump(3)), ..now }), Motion::default(), "put there, not moved");
        // Turned towards its right: about -Y.
        let turned = Seen { facing: Quat::from_rotation_y(-0.1) * facing, at: Vec3::ZERO, ..then };
        assert!((then.motion(&turned).turning - 0.2f32.to_degrees()).abs() < 1e-2);
    }

    #[test]
    fn a_head_looks_where_its_told_whichever_way_it_was() {
        let joint = |rotation| Transform { rotation, ..Default::default() };
        // A chest leaning forwards, and a neck and head lying on their sides in the file.
        let skeleton = Skeleton {
            parents: vec![None, Some(0), Some(1)],
            rest_pose: vec![joint(Quat::from_rotation_x(0.3)), joint(Quat::from_rotation_z(1.2)), joint(Quat::from_rotation_z(-0.7))],
            names: ["chest", "neck", "head"].map(String::from).to_vec(),
            ..Default::default()
        };
        let mut places = Vec::new();
        skeleton.model_space(&skeleton.rest_pose, &mut places);
        let rest = places[2].to_scale_rotation_translation().1;
        let mut pose = skeleton.rest_pose.clone();
        pose[0].rotation = Quat::from_rotation_y(0.4) * pose[0].rotation; // the clip turns it left
        look(&mut pose, &skeleton, &[0, 1, 2], 60.0, 1.0, &mut places);
        skeleton.model_space(&pose, &mut places);
        let ahead = places[2].to_scale_rotation_translation().1 * rest.inverse() * Vec3::Z;
        assert!((-ahead.x.atan2(ahead.z).to_degrees() - 60.0).abs() < 0.1, "to its right: {ahead}");
        assert!(ahead.y.abs() < 1e-4, "as level as it was");
    }

    #[test]
    fn a_layer_is_only_on_its_joints() {
        use okami_animation::tree::TreeFile;
        use okami_visual::okami_asset::{ContentPort, JointKeys, Keys, Registry};
        let skeleton = Skeleton {
            parents: vec![None, Some(0), Some(1), Some(0)],
            rest_pose: vec![Transform::default(); 4],
            names: ["hips", "chest", "arm", "leg"].map(String::from).to_vec(),
            ..Default::default()
        };
        // Each clip puts every joint somewhere of its own.
        let (registry, port) = (Registry::new(), ContentPort::direct::<okami_visual::okami_asset::import::ClipImporter>("nowhere", |_| {}));
        let clip = |path: &str, at: f32| {
            let joint = |joint: &String| JointKeys { joint: joint.clone(), translation: Keys::new(vec![0.0], vec![Vec3::splat(at)]).unwrap(), ..Default::default() };
            PoseClip { length: 1.0, joints: skeleton.names.iter().map(joint).collect() }.insert(&registry, &port, path).unwrap()
        };
        let file: TreeFile = toml::from_str(
            r#"
            root = "both"
            [parameters]
            waving = 0.25
            [nodes]
            stand = { op = "clip", clip = "a/stand" }
            wave = { op = "clip", clip = "a/wave" }
            both = { op = "layer", base = "stand", over = "wave", joints = ["chest"], weight = "waving" }
            "#,
        )
        .unwrap();
        let tree = file.build().unwrap();
        let clips = tree.clips.iter().map(|used| clip(&used.path, if used.path == "a/wave" { 4.0 } else { 0.0 })).collect();
        let asset = AnimationTree { tree, clips };
        let bound = Bound::new(&asset, &skeleton).unwrap();
        let place = asset.tree.start(&[Value::number(0.25)]);
        let (mut spare, mut pose) = (Vec::new(), Vec::new());
        Posing { asset: &asset, bound: &bound, skeleton: &skeleton, place: &place, spare: &mut spare, places: &mut Vec::new() }.pose(asset.tree.root, 0.0, &mut pose);
        assert_eq!(pose.iter().map(|j| j.translation.x).collect::<Vec<_>>(), [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn a_stride_starts_with_the_left_foot_ahead() {
        use okami_visual::okami_asset::{JointKeys, Keys};
        // Hips with two feet, the left furthest ahead three tenths into the clip.
        let skeleton = Skeleton {
            parents: vec![None, Some(0), Some(0)],
            rest_pose: vec![Transform::default(); 3],
            names: ["hips", "l", "r"].map(String::from).to_vec(),
            ..Default::default()
        };
        let swing = |side: f32| {
            let times: Vec<f32> = (0..=20).map(|i| i as f32 * 0.1).collect();
            let values = times.iter().map(|t| Vec3::new(0.1, 0.0, side * ((t / 2.0 - 0.3) * std::f32::consts::TAU).cos())).collect();
            Keys::new(times, values).unwrap()
        };
        let foot = |joint: &str, side| JointKeys { joint: joint.into(), translation: swing(side), ..Default::default() };
        let clip = PoseClip { length: 2.0, joints: vec![foot("l", 1.0), foot("r", -1.0)] };
        let start = |moves| stride_start(&clip, &clip.bind(&skeleton), &skeleton, (1, 2), moves);
        assert!((start(Vec2::Y) - 0.3).abs() < 0.01);
        assert!((start(-Vec2::Y) - 0.8).abs() < 0.01, "walking backwards, ahead is behind");
    }
}
