//! The audio's own copy of the scene (docs/design/audio.md): entities that play
//! a sound ([`Sound`]), who hears them ([`Listener2D`], [`Listener3D`]), and the
//! **`audio scene`** workstream, which tells the audio thread what plays.
//!
//! ```text
//!   the sim ── SceneChanges, SCENE_CHANGES ──▶ AwaitScene (Begin): waits for a step's changes
//!           ◀── the delta, emptied, APPLIED ──    │ applied to its world (an ECS)
//!                                              PlaySounds: all that plays now, and who listens
//!                                                 └── SoundFrame, SOUNDS ──▶ the audio thread
//! ```
//!
//! As the renderer has a world of its own, so has the audio: the sim sends only
//! what changed, at the end of the step that changed it, and never waits. The
//! audio thread can't have one itself: it may neither allocate nor miss a
//! delta. So it's still told in whole what plays, by this workstream.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use glam::Vec3;
use okami_asset::{Resource, SoundClip};
use okami_block::{Block, BuildError, In, Inbox, Io, Out, Outbox, Phase, Ports, Repeat, Tag, Waited, Workstream};
use okami_ecs::{Component, DatabaseDelta, Ecs, Entity, EvenDisabled, Query, QueryData, QueryView, Role, WorldTransform};
use serde::{Deserialize, Serialize};

use crate::{BusId, Listener2d, Listener3d, MASTER, PlayingSound, SOUNDS, SentFrame, SoundFrame, SoundKeeper};

/// Plays a sound, as long as its entity is there, and from where it is if
/// its bus has a listener filter.
///
/// It starts from the beginning when it appears with `playing`, when `playing`
/// turns true, and when `clip` changes. Everything else can change
/// while it plays.
///
/// ```toml
/// [entity.Sound]
/// clip = "sounds/fire.ogg"
/// bus = "effects"             # one of config/audio.toml's [buses]
/// looping = true
/// near = 2.0
/// far = 30.0
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub clip: Resource<SoundClip>,
    /// The bus it's sent to.
    #[serde(default = "master")]
    pub bus: String,
    /// 0: as recorded; -6: about half as loud; -60 or less: silent.
    #[serde(default)]
    pub volume_db: f32,
    /// 1: as recorded; 2: twice as fast, and an octave higher.
    #[serde(default = "one")]
    pub speed: f32,
    #[serde(default)]
    pub looping: bool,
    #[serde(default = "yes")]
    pub playing: bool,
    /// With a listener: at full volume up to this far from it, then
    /// quieter the farther it is ...
    #[serde(default = "one")]
    pub near: f32,
    /// ... and silent from here on.
    #[serde(default = "far")]
    pub far: f32,
}

fn master() -> String {
    MASTER.into()
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

fn far() -> f32 {
    50.0
}

impl Sound {
    /// `clip`, once, on the master bus.
    pub fn new(clip: Resource<SoundClip>) -> Self {
        Self { clip, bus: master(), volume_db: 0.0, speed: 1.0, looping: false, playing: true, near: 1.0, far: far() }
    }
}

impl Component for Sound {}

/// [`Sound`]'s defaults, but for the clip it names.
pub const SOUND_DEFAULTS: &str =
    "bus = \"master\"\nvolume_db = 0.0\nspeed = 1.0\nlooping = false\nplaying = true\nnear = 1.0\nfar = 50.0";

/// Hears, from where its entity is, the sounds of the buses with a
/// `listener_2d` filter: by how far they are in x and y (not z), and how far to
/// its right or left. Usually on the player's camera.
///
/// With several, the first that isn't another player's hears.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Listener2D {
    /// How far to a side a sound is heard only on that side, in world
    /// units: half of what the camera shows is a good start.
    pub width: f32,
}

impl Default for Listener2D {
    fn default() -> Self {
        Self { width: 10.0 }
    }
}

impl Component for Listener2D {}

/// Hears, from where its entity is and as it's turned, the sounds of the
/// buses with a `listener_3d` filter. Usually on the player's camera.
///
/// With several, the first that isn't another player's hears.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listener3D {}

impl Component for Listener3D {}

/// Which of the project's audio profiles (`config/profiles/audio/<name>.toml`) the
/// scene is heard with: what each changes of `config/audio.toml`'s buses, a cave's
/// echoes or music turned down.
///
/// On any entity of the scene (its first one counts); without one, or with an
/// empty name, its sounds play on the project's buses as they are. It can
/// change while the game runs: sounds play on. A profile the project hasn't
/// got is as none (the log says so).
///
/// In a scene file: `[entity.AudioProfile]` with `name = "cave"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioProfile {
    /// Empty: the project's settings as they are.
    pub name: String,
}

impl AudioProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Component for AudioProfile {}

/// Every component the audio reads: what a sim watches and sends
/// ([`SceneDelta`]).
pub type AudioSet = (
    // First: the hierarchy (what's hidden, whose player it is) before the rest.
    okami_ecs::Parent,
    WorldTransform,
    okami_ecs::Hidden,
    // A player nobody plays is silent.
    okami_ecs::Disabled,
    okami_ecs::PlayedBy,
    Sound,
    Listener2D,
    Listener3D,
    AudioProfile,
);

/// What changed in what's heard of the scene. None may be skipped.
pub type SceneDelta = DatabaseDelta<AudioSet>;

/// What a step of the sim changed, for the audio.
#[derive(Debug, Clone, Default)]
pub struct SceneChanges {
    pub delta: SceneDelta,
    /// Who's playing here: another player's listener doesn't hear.
    pub role: Role,
    /// Scenes that aren't heard, by root ([`okami_ecs::World::exclude_scenes`]:
    /// the scene editor's, while a copy of one plays).
    pub excluded: Vec<Entity>,
}

/// Where the sim mails each step's changes, in order.
pub const SCENE_CHANGES: Tag<SceneChanges> = Tag::named("okami_audio::scene_changes");

/// Where the deltas go back to, emptied, for the sim to fill again.
pub const APPLIED: Tag<SceneDelta> = Tag::named("okami_audio::applied");

/// Says which profile the scene asks for, whenever it's another (empty: none).
/// The `audio` module listens, and goes over to its buses.
pub const PROFILE: Tag<String> = Tag::named("okami_audio::profile");

/// The label of the audio's scene workstream.
pub const WORKSTREAM: &str = "audio scene";

/// The `audio scene` workstream, for a project with these buses.
pub fn workstream(buses: impl Into<Arc<[String]>>) -> Result<Workstream, BuildError> {
    workstream_with_profiles(buses, BTreeMap::new())
}

/// With these profiles, by name: the buses each has.
pub fn workstream_with_profiles(buses: impl Into<Arc<[String]>>, profiles: BTreeMap<String, Vec<String>>) -> Result<Workstream, BuildError> {
    let ecs = Ecs::new();
    let root = okami_ecs::phased(&ecs, AwaitScene::new(&ecs), PlaySounds::new(buses.into(), profiles), Repeat::default());
    Workstream::build(root.named(Phase::Begin, "await scene").named(Phase::Parallel, "hear scene"))
}

/// Sleeps until the sim has changed the scene, and brings the audio's copy of
/// it up to date: every change that came, in order.
///
/// It wakes as soon as they come, and never by a clock of its own: that would
/// be heard as a delay. The sim doesn't wait for the emptied deltas to come back.
#[derive(Ports)]
pub struct AwaitScene {
    ecs: Ecs,
    #[inbox(provides = SCENE_CHANGES)]
    pub changes: Inbox<SceneChanges>,
    #[outbox(requests = APPLIED)]
    pub applied: Outbox<SceneDelta>,
    /// Unlinked: database load applies (and empties) it.
    #[output]
    pub delta: Out<SceneDelta>,
}

impl AwaitScene {
    pub fn new(ecs: &Ecs) -> Self {
        Self { ecs: ecs.clone(), changes: Inbox::default(), applied: Outbox::default(), delta: Out::default() }
    }
}

#[okami_block::block]
impl Block for AwaitScene {
    fn process(&mut self, io: &Io) {
        if io.wait(self.changes, None) == Waited::Interrupted && io.is_interrupted() {
            return; // shutting down
        }
        for mut changes in io.receive(self.changes) {
            let mut world = self.ecs.world_mut();
            if world.role() != changes.role {
                world.set_role(changes.role);
            }
            world.exclude_scenes(changes.excluded);
            io.write(self.delta).append(&mut changes.delta);
            io.send(self.applied, changes.delta);
        }
    }
}

type ListenerQuery<L> = Query<EvenDisabled<(L, Option<WorldTransform>)>>;
type SoundQuery = Query<EvenDisabled<(Sound, Option<WorldTransform>)>>;

/// Tells the audio thread what plays, how and where, and who listens: all
/// of it each time, and it works out what's new.
///
/// What's `Hidden` is silent; what's `Disabled` is heard as ever (it's only not
/// simulated: it stays where it is). What hasn't loaded yet starts once it has.
#[derive(Ports)]
pub struct PlaySounds {
    /// The project's, by name.
    buses: Arc<[String]>,
    /// Each profile's.
    profiles: BTreeMap<String, Vec<String>>,
    #[input]
    pub sounds: In<SoundQuery>,
    #[input]
    pub listeners_2d: In<ListenerQuery<Listener2D>>,
    #[input]
    pub listeners_3d: In<ListenerQuery<Listener3D>>,
    #[input]
    pub asked: In<Query<EvenDisabled<(AudioProfile,)>>>,
    #[outbox(requests = SOUNDS)]
    pub mail: Outbox<SentFrame>,
    #[outbox(provides = PROFILE)]
    pub profile: Outbox<String>,
    /// The profile last said.
    #[state]
    said: String,
    #[state]
    keeper: SoundKeeper,
    /// Buses and profiles that aren't there, warned about already.
    #[state]
    missing: HashSet<String>,
}

impl PlaySounds {
    pub fn new(buses: Arc<[String]>, profiles: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            buses,
            profiles,
            asked: In::default(),
            profile: Outbox::default(),
            said: String::new(),
            sounds: In::default(),
            listeners_2d: In::default(),
            listeners_3d: In::default(),
            mail: Outbox::default(),
            keeper: SoundKeeper::default(),
            missing: HashSet::new(),
        }
    }

    /// The bus called `name`; `master` if there's none, said once.
    fn bus(&mut self, name: &str) -> BusId {
        let buses = self.profiles.get(&self.said).map_or(&self.buses[..], |buses| buses);
        if buses.iter().any(|bus| bus == name) {
            return BusId::of(name);
        }
        if self.missing.insert(name.to_owned()) {
            log::warn!("a Sound's bus `{name}` isn't one of the project's ({}); played on `{MASTER}`", buses.join(", "));
        }
        BusId::of(MASTER)
    }
}

/// The first listener that isn't another player's, or one's nobody plays.
fn own<'a, Q: QueryData>(listeners: &'a QueryView<'_, Q>) -> Option<Q::Item<'a>> {
    let world = listeners.world()?;
    listeners.iter().find(|&(entity, _)| !world.is_another_players(entity) && !world.is_unplayed(entity)).map(|(_, parts)| parts)
}

#[okami_block::block]
impl Block for PlaySounds {
    fn process(&mut self, io: &Io) {
        {
            let asked = io.read(self.asked);
            let asked = asked.view();
            let mut name = asked.iter().next().map_or("", |(_, (profile,))| profile.name.as_str());
            if !name.is_empty() && !self.profiles.contains_key(name) {
                if self.missing.insert(format!("profile {name}")) {
                    log::warn!("audio: no profile \"{name}\" (config/profiles/audio/{name}.toml): the project's own settings are used");
                }
                name = "";
            }
            if name != self.said {
                self.said = name.to_owned();
                io.send(self.profile, self.said.clone());
            }
        }
        let sounds = io.read(self.sounds);
        let sounds = sounds.view();
        let mut frame = SoundFrame::default();
        for (entity, (sound, placed)) in sounds.iter() {
            if sounds.world().is_some_and(|world| world.is_hidden(entity)) {
                continue;
            }
            let Some(clip) = sound.clip.get().filter(|_| sound.playing) else { continue };
            frame.sounds.push(PlayingSound {
                id: entity.to_bits(),
                samples: clip.samples.clone(),
                bus: self.bus(&sound.bus),
                volume_db: sound.volume_db,
                speed: sound.speed,
                looping: sound.looping,
                position: placed.map(|w| w.matrix().w_axis.truncate()),
                near: sound.near,
                far: sound.far,
            });
        }
        // Its place, and where its right is.
        let ears = |placed: Option<&WorldTransform>| {
            let matrix = placed.map_or(glam::Mat4::IDENTITY, |w| w.matrix());
            (matrix.w_axis.truncate(), matrix.x_axis.truncate())
        };
        let listeners = io.read(self.listeners_2d);
        frame.listener_2d = own(&listeners.view()).map(|(listener, placed)| {
            let (position, right) = ears(placed);
            Listener2d { position: position.truncate(), right: right.truncate().normalize_or(glam::Vec2::X), width: listener.width }
        });
        let listeners = io.read(self.listeners_3d);
        frame.listener_3d = own(&listeners.view()).map(|(_, placed)| {
            let (position, right) = ears(placed);
            Listener3d { position, right: right.normalize_or(Vec3::X) }
        });
        io.send(self.mail, self.keeper.send(frame));
    }
}
