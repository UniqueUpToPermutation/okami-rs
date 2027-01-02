//! Characters posed by clips (docs/design/third-person.md, step 1):
//! [`ClipPlayer`] on an entity, [`PlayClips`] writing its [`Pose`].

use std::collections::HashMap;

use bumpalo::collections::CollectIn;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Component, Entity, Query, QueryView, Store, World};
use okami_visual::{
    Pose,
    okami_asset::{AssetKey, ClipBinding, PoseClip, Resource, Skeleton},
    skinned_mesh::SkinnedDraw,
};
use serde::{Deserialize, Serialize};

use crate::{LAID, LaidOut, SIM_STEP, SimStep, laid::Overlay};

/// Plays one clip on the character it's on: every skinned mesh of this
/// entity and under it is posed as the clip says, by the scene's time.
///
/// ```toml
/// [[entity]]
/// name = "walker"
/// [entity.PrefabInstance]
/// prefab = "models/mannequin.glb"
/// [entity.ClipPlayer]
/// clip = "models/mannequin.glb#anim.Walk_Loop"
/// ```
///
/// The clip can be another file's, if its joints have the same names. In the scene
/// editor the character stands in the clip's pose at `start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipPlayer {
    pub clip: Resource<PoseClip>,
    /// 1: as recorded; 0: still; -1: backwards.
    #[serde(default = "one")]
    pub speed: f32,
    /// How far into the clip it is when the scene starts, in seconds: so a
    /// crowd isn't all in step.
    #[serde(default)]
    pub start: f32,
    /// Over and over; else it stays as it ends.
    #[serde(default = "yes")]
    pub looping: bool,
}

/// [`ClipPlayer`]'s defaults, but for the clip it names.
pub(crate) const DEFAULTS: &str = "speed = 1.0\nstart = 0.0\nlooping = true";

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl ClipPlayer {
    /// `clip`, over and over, as recorded.
    pub fn new(clip: Resource<PoseClip>) -> Self {
        Self { clip, speed: 1.0, start: 0.0, looping: true }
    }

    /// How far into its clip it is, `time` seconds after the scene started.
    fn at(&self, clip: &PoseClip, time: f64) -> f32 {
        clip.wrap(time * f64::from(self.speed) + f64::from(self.start), self.looping)
    }
}

impl Component for ClipPlayer {}

/// What an entity was last posed by.
struct Posed {
    clip: AssetKey,
    skeleton: AssetKey,
    /// Which joints the clip's are.
    binding: ClipBinding,
    time: f32,
    /// Seen this step.
    seen: bool,
}

/// Each entity with a `P` that has skinned meshes (its own or under it, but for those with a `P`
/// nearer to them), and their skeleton.
pub(crate) fn worn<'a, P: Component>(
    world: &World,
    meshes: &'a QueryView<'_, (SkinnedDraw,)>,
    scratch: &'a bumpalo::Bump,
) -> bumpalo::collections::Vec<'a, (Entity, &'a Resource<Skeleton>)> {
    let worn = meshes.iter().filter_map(|(mesh, (draw,))| Some((world.marked_by::<P>(mesh)?, &draw.skeleton)));
    let mut worn: bumpalo::collections::Vec<(Entity, &Resource<Skeleton>)> = worn.collect_in(scratch);
    worn.sort_unstable_by_key(|(player, skeleton)| (*player, skeleton.key()));
    worn.dedup_by_key(|(player, _)| *player);
    worn
}

/// Poses the characters that play a clip: writes the [`Pose`] beside each
/// [`ClipPlayer`], where its clip is at the scene's time.
///
/// What animations lay on it ([`LAID`]) goes over that. Nothing but the time decides the pose, so a step gone back to has the
/// pose it had. The skeleton is that of the skinned meshes under the
/// player (a glTF file's all have the same joints). Writes only what
/// moved.
#[derive(Ports, Default)]
pub struct PlayClips {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub players: In<Query<(ClipPlayer, Option<Pose>)>>,
    #[input(requests = LAID)]
    pub laid: In<LaidOut>,
    /// The skinned meshes, each the nearest player's above it.
    #[input]
    pub meshes: In<Query<(SkinnedDraw,)>>,
    #[output]
    pub poses: Out<Store<Pose>>,
    #[state]
    posed: HashMap<Entity, Posed>,
    #[state]
    overlay: Overlay,
}

#[okami_block::block]
impl Block for PlayClips {
    /// There without a step: at the clip's start.
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &Io) {
        let (players, meshes) = (io.read(self.players), io.read(self.meshes));
        let (players, meshes) = (players.view(), meshes.view());
        let Some(world) = meshes.world() else { return };
        let time = io.read(self.step).time;
        let laid = io.read(self.laid);
        let worn = worn::<ClipPlayer>(world, &meshes, io.scratch());

        let mut poses = io.write(self.poses);
        self.posed.values_mut().for_each(|p| p.seen = false);
        for (entity, skeleton_file) in worn {
            if world.get::<crate::TreePlayer>(entity).is_some() {
                continue; // its tree poses it
            }
            let Some((player, pose)) = players.get(entity) else { continue };
            let (Some(clip), Some(skeleton)) = (player.clip.get(), skeleton_file.get()) else { continue };
            let (clip_key, skeleton_key) = (player.clip.key(), skeleton_file.key());
            let at = player.at(clip, time);
            let posed = self.posed.entry(entity).or_insert_with(|| Posed {
                clip: clip_key,
                skeleton: skeleton_key,
                binding: clip.bind(skeleton),
                time: f32::NAN, // like no other: to be posed
                seen: true,
            });
            posed.seen = true;
            if (posed.clip, posed.skeleton) != (clip_key, skeleton_key) {
                (posed.clip, posed.skeleton, posed.binding, posed.time) = (clip_key, skeleton_key, clip.bind(skeleton), f32::NAN);
            }
            let mut over = laid.over::<ClipPlayer>(world, entity).flat_map(|l| &l.clips).peekable();
            let covered = over.peek().is_some();
            if posed.time == at && pose.is_some() && !covered {
                continue;
            }
            // (After a clip over it, it's posed again.)
            posed.time = if covered { f32::NAN } else { at };
            let mut joints = Vec::with_capacity(skeleton.joint_count());
            clip.pose(at, skeleton, &posed.binding, &mut joints);
            self.overlay.lay(over, skeleton_file, &mut joints, None);
            let made = Pose::new(joints);
            if pose != Some(&made) {
                poses.set(entity, made);
            }
        }
        self.posed.retain(|_, p| p.seen);
    }
}
