//! The scene's sounds, to the audio (docs/design/audio.md): it keeps a copy of
//! what's heard of the scene ([`okami_audio::scene`]), brought up to date
//! at the end of each step ([`PublishSounds`]).

use okami_audio::scene::{APPLIED, SCENE_CHANGES, OneOff, SceneChanges, SceneDelta, Sound};
use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Tag};
use okami_ecs::{Entity, EvenDisabled, Query, Role};

use crate::animate::STARTED_SOUNDS;

/// Who hears the world ([`Hearing`]), from [`SayWhoHears`] to [`PublishSounds`].
const HEARING: Tag<Hearing> = Tag::named("okami_sim::hearing");

/// What the audio must know of the world that isn't in its components.
#[derive(Debug, Clone, Default)]
pub struct Hearing {
    role: Role,
    /// The scenes left out.
    excluded: Vec<Entity>,
}

/// Looks up what this program is to the others playing, and which scenes are
/// left out: the audio leaves out the same.
///
/// Apart from [`PublishSounds`], which runs after the step's changes are applied:
/// too late to look into the world.
#[derive(Ports, Default)]
pub struct SayWhoHears {
    /// For the world.
    #[input]
    pub world: In<Query<EvenDisabled<(Sound,)>>>,
    #[output(provides = HEARING)]
    pub hearing: Out<Hearing>,
}

#[okami_block::block]
impl Block for SayWhoHears {
    fn process(&mut self, io: &Io) {
        let query = io.read(self.world);
        let view = query.view();
        let Some(world) = view.world() else { return };
        let mut hearing = io.write(self.hearing);
        hearing.role = world.role();
        hearing.excluded.clear();
        hearing.excluded.extend(world.excluded_scenes());
    }
}

/// Mails the audio what this step changed in what's heard ([`SCENE_CHANGES`]).
///
/// After database store has applied the step's writes, so a sound the step
/// starts is heard at once, not a step later. Every step, changes or not: a sound
/// that has loaded meanwhile starts then.
///
/// Never waits for the audio. Deltas come back emptied ([`APPLIED`]) to be filled
/// again; if none has, database store makes one more.
#[derive(Ports, Default)]
pub struct PublishSounds {
    /// Unlinked: database store fills it.
    #[input(take)]
    pub changes: In<SceneDelta>,
    #[input(requests = HEARING)]
    pub hearing: In<Hearing>,
    /// What animations started.
    #[input(requests = STARTED_SOUNDS)]
    pub started: In<Vec<OneOff>>,
    #[inbox(provides = APPLIED)]
    pub applied: Inbox<SceneDelta>,
    #[outbox(requests = SCENE_CHANGES)]
    pub mail: Outbox<SceneChanges>,
    #[state]
    spare: Option<SceneDelta>,
}

#[okami_block::block]
impl Block for PublishSounds {
    fn process(&mut self, io: &Io) {
        // (One is enough: more only came back after a stall.)
        if let Some(applied) = io.receive(self.applied).last() {
            self.spare = Some(applied);
        }
        let delta = match self.spare.take() {
            Some(empty) => io.replace(self.changes, empty),
            None => io.take(self.changes),
        };
        let Hearing { role, excluded } = io.read(self.hearing).clone();
        // (Mostly none: an empty list takes no memory.)
        let started = io.read(self.started).clone();
        io.send(self.mail, SceneChanges { delta, role, excluded, started });
    }
}
