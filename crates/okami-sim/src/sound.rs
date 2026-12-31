//! Sounds in a scene (docs/design/audio.md): entities that play one
//! ([`Sound`]), who hears them ([`Listener2D`], [`Listener3D`]), and the
//! block that tells the audio thread ([`PlaySounds`]).

use std::{collections::HashSet, sync::Arc};

use glam::Vec3;
use okami_audio::{BUSES, BusId, Listener2d, Listener3d, MASTER, PlayingSound, SOUNDS, SentFrame, SoundFrame, SoundKeeper};
use okami_block::{Block, In, Inbox, Io, Outbox, Ports};
use okami_ecs::{Component, EvenDisabled, Query, QueryData, QueryView, WorldTransform};
use okami_visual::{glam, okami_asset::{Resource, SoundClip}};
use serde::{Deserialize, Serialize};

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
/// bus = "effects"             # one of config/engine.toml's [modules.audio.buses]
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
pub(crate) const SOUND_DEFAULTS: &str =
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

type ListenerQuery<L> = Query<EvenDisabled<(L, Option<WorldTransform>)>>;
type SoundQuery = Query<EvenDisabled<(Sound, Option<WorldTransform>)>>;

/// Tells the audio thread each step what plays, how and where, and who
/// listens (all of it, each time: it works out what's new). Reads the scene as
/// the step began.
///
/// What's `Hidden` is silent; what's `Disabled` is heard as ever (it's only not
/// simulated: it stays where it is). What hasn't loaded yet starts once it has.
/// A step stepped again (playing over the network) tells nothing: what plays goes
/// on, and doesn't start again.
#[derive(Ports, Default)]
pub struct PlaySounds {
    #[input]
    pub sounds: In<SoundQuery>,
    #[input]
    pub listeners_2d: In<ListenerQuery<Listener2D>>,
    #[input]
    pub listeners_3d: In<ListenerQuery<Listener3D>>,
    /// Which buses the project has, by name.
    #[inbox(provides = BUSES)]
    pub buses: Inbox<Arc<[String]>>,
    #[outbox(requests = SOUNDS)]
    pub mail: Outbox<SentFrame>,
    #[state]
    keeper: SoundKeeper,
    /// `None`: not told (yet).
    #[state]
    known: Option<Arc<[String]>>,
    /// Buses that aren't there, warned about already.
    #[state]
    missing: HashSet<String>,
}

impl PlaySounds {
    /// The bus called `name`; `master` if there's none, said once.
    fn bus(&mut self, name: &str) -> BusId {
        let Some(known) = &self.known else { return BusId::of(name) };
        if known.iter().any(|bus| bus == name) {
            return BusId::of(name);
        }
        if self.missing.insert(name.to_owned()) {
            log::warn!("a Sound's bus `{name}` isn't in config/engine.toml ([modules.audio.buses]: {}); played on `{MASTER}`", known.join(", "));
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
        if let Some(names) = io.receive(self.buses).last() {
            self.known = Some(names);
        }
        let sounds = io.read(self.sounds);
        let sounds = sounds.view();
        if sounds.world().is_some_and(|world| world.is_again()) {
            return;
        }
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
