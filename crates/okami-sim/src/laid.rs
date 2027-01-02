//! What the animations going on lay over what the scene does by itself
//! (docs/design/third-person.md §4): clips over characters' poses, values
//! over their trees', and where they have the bodies the solver moves.
//! [`Animate`](crate::Animate) says it each step ([`LAID`]); in the scene
//! editor, the playhead does.

use std::{collections::HashMap, sync::Arc};

use glam::{Quat, Vec3};
use okami_animation::{Layer, Value, lay_over};
use okami_block::Tag;
use okami_ecs::{Animator, Component, Entity, Parent, TimedClip, World};
use okami_visual::okami_asset::{AssetKey, ClipBinding, Resource, Skeleton, Transform};

/// A component's registered name ([`register_components`](crate::register_components)):
/// tracks of its fields set a tree's values while their animation goes on, and no longer.
pub const TREE_VALUES: &str = "TreeValues";

/// What's laid on things in this step: for the blocks that show it, after the one that says it.
pub const LAID: Tag<LaidOut> = Tag::named("okami_sim::laid");

/// By entity ([`LAID`]).
#[derive(Debug, Clone, Default)]
pub struct LaidOut {
    pub each: HashMap<Entity, Laid>,
    /// In the scene editor, where no time goes by: how each character with a tree got to where the
    /// playhead has it.
    pub rehearsed: HashMap<Entity, Rehearsal>,
}

/// What's laid on one entity.
#[derive(Debug, Clone, Default)]
pub struct Laid {
    /// For the character it is, or that's under it.
    pub clips: Vec<LaidClip>,
    /// Its tree's values, by name.
    pub values: Vec<(String, Value)>,
    /// Where it is, if the solver moves it otherwise ([`KinematicBody`](crate::KinematicBody)):
    /// its `Transform`.
    pub place: Option<Transform>,
}

/// A clip that shows.
#[derive(Debug, Clone)]
pub struct LaidClip {
    pub clip: Arc<TimedClip>,
    /// Seconds into the clip, past its end too.
    pub at: f32,
    pub weight: f32,
}

/// How a character went, a moment after another, `dt` seconds between them.
#[derive(Debug, Clone, Default)]
pub struct Rehearsal {
    pub dt: f32,
    pub moments: Vec<Moment>,
}

/// Where a character was (in the world), which way it faced, and what its tree was told.
#[derive(Debug, Clone)]
pub struct Moment {
    pub at: Vec3,
    pub facing: Quat,
    pub values: Vec<(String, Value)>,
}

impl LaidOut {
    pub fn clear(&mut self) {
        self.each.clear();
        self.rehearsed.clear();
    }

    /// The clips and the trees' values `animator` has in `layers`.
    pub fn lay(&mut self, animator: &Animator, layers: &[Layer]) {
        for (entity, clip, at, weight) in animator.laid(layers) {
            self.each.entry(entity).or_default().clips.push(LaidClip { clip: clip.clone(), at, weight });
        }
        for (entity, name, value) in animator.fields(TREE_VALUES, layers) {
            self.each.entry(entity).or_default().values.push((name.to_owned(), value));
        }
    }

    /// Where an animation has `entity`, a body the solver moves otherwise.
    pub fn place(&self, entity: Entity) -> Option<&Transform> {
        self.each.get(&entity)?.place.as_ref()
    }

    /// What's laid on the character at `entity`, which has a `P`: on itself, and on what it's under, up
    /// to another with one.
    pub(crate) fn over<'a, P: Component>(&'a self, world: &'a World, entity: Entity) -> impl Iterator<Item = &'a Laid> + 'a {
        let above = |e: &Entity| world.get::<Parent>(*e).map(|p| p.get()).filter(|&p| world.get::<P>(p).is_none());
        let first = (!self.each.is_empty()).then_some(entity);
        std::iter::successors(first, above).filter_map(|e| self.each.get(&e))
    }
}

/// Lays clips over poses, keeping what it worked out of each clip and skeleton.
#[derive(Default)]
pub(crate) struct Overlay {
    bound: HashMap<(AssetKey, AssetKey), ClipBinding>,
    /// Whether each joint is one of some named ones, or hangs from one.
    masks: HashMap<(Vec<String>, AssetKey), Vec<bool>>,
    pose: Vec<Transform>,
}

impl Overlay {
    /// `clips` over `pose`: those of the whole body first, then those of some joints; of those of the same
    /// joints, the latest over the others. Gives how much of joint `of` is the clips'.
    pub fn lay<'a>(&mut self, clips: impl Iterator<Item = &'a LaidClip>, file: &Resource<Skeleton>, pose: &mut [Transform], of: Option<usize>) -> f32 {
        let Some(skeleton) = file.get() else { return 0.0 };
        let mut clips: Vec<&LaidClip> = clips.filter(|c| c.clip.clip.get().is_some()).collect();
        clips.sort_by(|a, b| {
            let (a, b) = (&a.clip.cue, &b.clip.cue);
            a.joints.cmp(&b.joints).then(a.time.total_cmp(&b.time)) // (none come first)
        });
        let mut left = 1.0;
        for same in clips.chunk_by(|a, b| a.clip.cue.joints == b.clip.cue.joints) {
            let mut weights: Vec<f32> = same.iter().map(|c| c.weight).collect();
            lay_over(&mut weights);
            let joints = &same[0].clip.cue.joints;
            if !joints.is_empty() && !self.masks.contains_key(&(joints.clone(), file.key())) {
                self.masks.insert((joints.clone(), file.key()), mask(joints, skeleton));
            }
            let mask = (!joints.is_empty()).then(|| &self.masks[&(joints.clone(), file.key())]);
            let on = |joint: usize| mask.is_none_or(|m| m.get(joint) == Some(&true));
            for (laid, weight) in same.iter().zip(weights) {
                let Some(clip) = laid.clip.clip.get() else { continue };
                let binding = self.bound.entry((laid.clip.clip.key(), file.key())).or_insert_with(|| clip.bind(skeleton));
                clip.pose(clip.wrap(f64::from(laid.at), laid.clip.cue.looping), skeleton, binding, &mut self.pose);
                for (joint, (under, over)) in pose.iter_mut().zip(&self.pose).enumerate() {
                    if on(joint) {
                        under.translation = under.translation.lerp(over.translation, weight);
                        under.rotation = under.rotation.lerp(over.rotation, weight); // (the short way)
                        under.scale = under.scale.lerp(over.scale, weight);
                    }
                }
                if of.is_some_and(on) {
                    left *= 1.0 - weight;
                }
            }
        }
        1.0 - left
    }
}

fn mask(joints: &[String], skeleton: &Skeleton) -> Vec<bool> {
    for name in joints.iter().filter(|name| !skeleton.names.contains(name)) {
        log::warn!("a clip names the joint `{name}`, which its character hasn't");
    }
    let mut on = vec![false; skeleton.joint_count()];
    for i in 0..on.len() {
        let named = skeleton.names.get(i).is_some_and(|name| joints.contains(name));
        on[i] = named || skeleton.parents[i].is_some_and(|p| on[p]); // parents come first
    }
    on
}

#[cfg(test)]
mod tests {
    use okami_animation::ClipCue;
    use okami_visual::okami_asset::{ContentPort, JointKeys, Keys, PoseClip, Registry, SkeletonData, import::ClipImporter};

    use super::*;

    #[test]
    fn clips_are_laid_over_a_pose_those_of_some_joints_last() {
        let names = ["hips", "chest", "arm", "leg"].map(String::from);
        let skeleton = Skeleton {
            parents: vec![None, Some(0), Some(1), Some(0)],
            rest_pose: vec![Transform::default(); 4],
            names: names.to_vec(),
            ..Default::default()
        };
        let registry = Registry::new();
        let file = registry.insert(&ContentPort::made_in_code(|_| {}), "gen:skeleton", skeleton, SkeletonData { inverse_bind: Vec::new() });
        let port = ContentPort::direct::<ClipImporter>("nowhere", |_| {});
        // A clip that puts every joint at `to`, and how it's laid.
        let laid = |to: f32, time: f32, weight: f32, joints: &[&str]| {
            let joint = |joint: &String| JointKeys { joint: joint.clone(), translation: Keys::new(vec![0.0], vec![Vec3::splat(to)]).unwrap(), ..Default::default() };
            let clip = PoseClip { length: 1.0, joints: names.iter().map(joint).collect() }.insert(&registry, &port, &format!("clip {to}")).unwrap();
            let cue = ClipCue { joints: joints.iter().map(|j| (*j).to_owned()).collect(), ..ClipCue::new("main", "a", "clip", time, 1.0) };
            LaidClip { clip: Arc::new(TimedClip { cue, clip, target: 0 }), at: 0.0, weight }
        };
        let shown = |clips: &[LaidClip], of: Option<usize>| {
            let mut pose = vec![Transform::default(); 4];
            let covered = Overlay::default().lay(clips.iter(), &file, &mut pose, of);
            (pose.iter().map(|j| j.translation.x).collect::<Vec<_>>(), covered)
        };
        let (whole, chest) = (laid(4.0, 1.0, 0.5, &[]), laid(8.0, 0.0, 0.5, &["chest"]));
        assert_eq!(shown(&[], Some(3)), (vec![0.0; 4], 0.0));
        assert_eq!(shown(&[chest.clone(), whole.clone()], Some(3)), (vec![2.0, 5.0, 5.0, 2.0], 0.5));
        assert_eq!(shown(&[chest], Some(3)), (vec![0.0, 4.0, 4.0, 0.0], 0.0), "the leg is the tree's");
        // One fading into another: nothing of what's under both.
        assert_eq!(shown(&[whole, laid(10.0, 2.0, 0.5, &[])], None).0, [7.0; 4]);
    }
}
