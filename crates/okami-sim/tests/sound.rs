//! A scene's sounds, from a real sim to a real audio engine, rendered
//! without a sound card (docs/design/audio.md).

use std::{sync::{Arc, Mutex}, time::Duration};

use okami_audio::{AudioConfig, AudioEngine, BlockAudioEngine, Buses, build_buses, bus_names, scene::{self, PREVIEW, Preview, PreviewSound}};
use okami_block::{Block, Delivery, Engine, Io, MailReceiver, MailSender, Out, Ports, Workstream};
use okami_core::{SoundSamples, Timestamp};
use okami_ecs::{Disabled, Ecs, Entity, Hidden, Parent, PlayedBy, Role, Spawn, Store};
use okami_sim::{AudioProfile, GameBlock, Listener3D, SimParallel, SimSettings, Sound};
use okami_visual::{Transform, glam::{Quat, Vec3}, okami_asset::{ContentPort, Registry, Resource, SoundClip}};

struct Rig {
    ecs: Ecs,
    sim: Workstream,
    /// The audio's copy of the scene.
    scene: Workstream,
    audio: BlockAudioEngine,
    /// The profiles the scene asks for.
    asked: MailReceiver<String>,
    /// What an editor lets hear.
    preview: MailSender<Preview>,
    now: Timestamp,
}

const BUSES_USED: &str = "[world]\nfilters = [{ kind = \"listener_3d\" }]\n[music]";

impl Rig {
    fn new() -> Self {
        Self::with_game([])
    }

    fn with_game(blocks: impl IntoIterator<Item = GameBlock>) -> Self {
        let ecs = Ecs::new();
        let engine = Arc::new(Mutex::new(Engine::new()));
        let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.01), ..SimSettings::default() };
        let sim = okami_sim::workstream_with_parallel(&settings, &ecs, SimParallel::default().with_sounds(true).with_game(blocks)).unwrap();
        let sim = engine.lock().unwrap().add("sim", sim);
        let mut audio = BlockAudioEngine::in_engine(AudioConfig::new(48_000), engine.clone(), "audio");
        let buses: Buses = toml::from_str(BUSES_USED).unwrap();
        let world = build_buses(&mut audio, &buses).unwrap();
        audio.submit(&world).unwrap();
        let mut guard = engine.lock().unwrap();
        let scene = guard.add("audio scene", scene::workstream_with_profiles(bus_names(&buses), [("cave".to_owned(), bus_names(&buses))].into()).unwrap());
        let asked = guard.listen_tag(scene::PROFILE, Delivery::default()).unwrap();
        let preview = guard.sender_tag(PREVIEW).unwrap();
        let (sim, scene) = (guard.take(sim).unwrap(), guard.take(scene).unwrap());
        drop(guard);
        Self { ecs, sim, scene, audio, asked, preview, now: Timestamp::ZERO + Duration::from_secs(1) }
    }

    fn spawn(&self, sound: Sound, at: Vec3) -> Entity {
        let mut world = self.ecs.world_mut();
        let entity = world.spawn();
        world.insert(entity, Transform::from_translation(at));
        world.insert(entity, sound);
        entity
    }

    /// What's heard after a few steps, once everything has settled.
    fn heard(&mut self) -> [f32; 2] {
        self.heard_after(3)
    }

    fn heard_after(&mut self, steps: usize) -> [f32; 2] {
        for _ in 0..steps {
            self.sim.step();
            self.scene.step();
        }
        let mut out = vec![0.0; 9600];
        self.now = self.now + Duration::from_millis(100);
        self.audio.render(&mut out, 2, self.now);
        [out[9598], out[9599]].map(|s| (s * 1000.0).round() / 1000.0)
    }
}

fn clip(samples: usize) -> Resource<SoundClip> {
    let port = ContentPort::made_in_code(|_| {});
    let samples = SoundSamples::new(48_000, vec![vec![0.5; samples]]).unwrap();
    SoundClip::insert(&Registry::new(), &port, "gen:steady", samples)
}

fn looping(bus: &str) -> Sound {
    Sound { bus: bus.into(), looping: true, ..Sound::new(clip(1000)) }
}

#[test]
fn a_sound_is_heard_while_its_playing() {
    let mut rig = Rig::new();
    let entity = rig.spawn(looping("music"), Vec3::ZERO);
    // (In a scene: `Disabled` says less on a scene's root.)
    let root = rig.ecs.world_mut().spawn();
    rig.ecs.world_mut().insert(entity, Parent::new(root));
    assert_eq!(rig.heard(), [0.5; 2]);
    let set = |rig: &Rig, change: &dyn Fn(&mut Sound)| {
        let mut world = rig.ecs.world_mut();
        let mut sound = world.get::<Sound>(entity).unwrap().clone();
        change(&mut sound);
        world.insert(entity, sound);
    };
    set(&rig, &|s| s.volume_db = -6.0206);
    assert_eq!(rig.heard(), [0.25; 2]);
    set(&rig, &|s| s.playing = false);
    assert_eq!(rig.heard(), [0.0; 2]);
    set(&rig, &|s| (s.playing, s.bus) = (true, "nowhere".into()));
    assert_eq!(rig.heard(), [0.25; 2], "a bus that isn't there: on the master");
    rig.ecs.world_mut().insert(entity, Disabled {});
    assert_eq!(rig.heard(), [0.25; 2], "disabled: not simulated, but still heard");
    rig.ecs.world_mut().insert(entity, Hidden {});
    assert_eq!(rig.heard(), [0.0; 2], "hidden: silent");
    rig.ecs.world_mut().remove::<Hidden>(entity);
    assert_eq!(rig.heard(), [0.25; 2]);
    rig.ecs.world_mut().despawn(entity);
    assert_eq!(rig.heard(), [0.0; 2]);
}

#[test]
fn the_listener_is_where_its_entity_is() {
    let mut rig = Rig::new();
    rig.spawn(looping("world"), Vec3::new(3.0, 0.0, 0.0));
    let camera = {
        let mut world = rig.ecs.world_mut();
        let camera = world.spawn();
        world.insert(camera, Transform::default());
        world.insert(camera, Listener3D {});
        camera
    };
    let [left, right] = rig.heard();
    assert!(right > 4.0 * left && left > 0.0, "{left} {right}");
    // Turned to look at it: straight ahead.
    let turned = Transform { rotation: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2), ..Transform::default() };
    rig.ecs.world_mut().insert(camera, turned);
    let [left, right] = rig.heard();
    assert!((left - right).abs() < 0.002 && left > 0.0, "{left} {right}");
}

/// Two players' cameras in one scene: this program hears by its own.
#[test]
fn another_players_listener_doesnt_hear_here() {
    let mut rig = Rig::new();
    rig.spawn(looping("world"), Vec3::ZERO);
    let mut world = rig.ecs.world_mut();
    for (player, x) in [(1, -2.0), (2, 2.0)] {
        let camera = world.spawn();
        world.insert(camera, Transform::from_translation(Vec3::X * x));
        world.insert(camera, Listener3D {});
        world.insert(camera, PlayedBy { player });
    }
    world.set_role(Role::Host { player: 2 });
    drop(world);
    let [left, right] = rig.heard();
    assert!(left > right, "from the second's, it's to the left: {left} {right}");
}

/// A player nobody plays yet is silent, and its listener hears nothing.
#[test]
fn a_player_nobody_plays_is_neither_heard_nor_hears() {
    let mut rig = Rig::new();
    let player = rig.spawn(looping("world"), Vec3::new(2.0, 0.0, 0.0));
    let mine = {
        let mut world = rig.ecs.world_mut();
        let [scene, mine] = [(); 2].map(|_| world.spawn());
        world.insert(player, Parent::new(scene));
        world.insert(player, PlayedBy { player: 2 });
        world.insert(player, Listener3D {});
        world.insert(player, Disabled {});
        world.insert(mine, Parent::new(scene));
        world.insert(mine, Transform::default());
        world.insert(mine, Listener3D {});
        mine
    };
    assert_eq!(rig.heard(), [0.0; 2]);
    // Heard by mine, not by the player's own (which comes first).
    let radio = rig.spawn(looping("world"), Vec3::new(1.0, 0.0, 0.0));
    let [left, right] = rig.heard();
    assert!(right > 4.0 * left, "to my right: {left} {right}");
    rig.ecs.world_mut().despawn(radio);
    // Somebody joins.
    rig.ecs.world_mut().remove::<Disabled>(player);
    rig.ecs.world_mut().remove::<Listener3D>(player);
    let [left, right] = rig.heard();
    assert!(right > 4.0 * left, "heard now: {left} {right}");
    rig.ecs.world_mut().insert(player, Disabled {});
    assert_eq!(rig.heard(), [0.0; 2], "and left");
    assert!(rig.ecs.world().contains(mine));
}

/// Makes a sound, in its first step.
#[derive(Ports, Default)]
struct Shoot {
    #[output]
    spawn: Out<Spawn>,
    #[output]
    sounds: Out<Store<Sound>>,
    shot: Option<Resource<SoundClip>>,
}

#[okami_block::block]
impl Block for Shoot {
    fn process(&mut self, io: &Io) {
        let Some(clip) = self.shot.take() else { return };
        let entity = io.write(self.spawn).spawn();
        io.write(self.sounds).set(entity, Sound { looping: true, ..Sound::new(clip) });
    }
}

/// Not a step later: that would be a frame's delay.
#[test]
fn a_sound_is_heard_the_step_that_makes_it() {
    let shoot = Shoot { shot: Some(clip(1000)), ..Shoot::default() };
    let mut rig = Rig::with_game([GameBlock::new("shoot", shoot)]);
    assert_eq!(rig.heard_after(1), [0.5; 2]);
}

/// The scene editor's, while a copy of it plays in the same world.
#[test]
fn a_scene_left_out_is_silent() {
    let mut rig = Rig::new();
    let edited = rig.spawn(looping("music"), Vec3::ZERO);
    assert_eq!(rig.heard(), [0.5; 2]);
    rig.ecs.world_mut().exclude_scenes([edited]);
    assert_eq!(rig.heard(), [0.0; 2]);
    rig.spawn(Sound { volume_db: -6.0206, ..looping("music") }, Vec3::ZERO);
    assert_eq!(rig.heard(), [0.25; 2], "only the copy");
    rig.ecs.world_mut().exclude_scenes([]);
    assert_eq!(rig.heard(), [0.75; 2]);
}

/// The audio behind by several steps (its thread was busy) misses nothing.
#[test]
fn every_change_reaches_the_audio() {
    let mut rig = Rig::new();
    let gone = rig.spawn(looping("music"), Vec3::ZERO);
    rig.sim.step();
    rig.spawn(Sound { volume_db: -6.0206, ..looping("music") }, Vec3::ZERO);
    rig.sim.step();
    rig.ecs.world_mut().despawn(gone);
    rig.sim.step();
    assert_eq!(rig.heard_after(1), [0.25; 2]);
}

#[test]
fn a_sound_reads_with_its_defaults() {
    let cx = okami_visual::okami_asset::import::LoadContext::new(Registry::new());
    cx.set_port(ContentPort::<SoundClip>::made_in_code(|_| {}));
    okami_sim::register_components();
    let registry = okami_ecs::ComponentRegistry::global().read().unwrap();
    cx.enter(|| {
        let bare: Sound = toml::from_str("clip = \"a.wav\"").unwrap();
        assert_eq!(bare, Sound::new(bare.clip.clone()));
        let mut shown: toml::Table = registry.defaults("Sound").into_iter().collect();
        shown.insert("clip".into(), "a.wav".into());
        assert_eq!(toml::Value::Table(shown).try_into::<Sound>().unwrap(), bare, "what editors show");
    });
}

/// The scene's `AudioProfile`, said whenever it's another.
#[test]
fn a_scene_asks_for_an_audio_profile() {
    let mut rig = Rig::new();
    let asker = rig.ecs.world_mut().spawn();
    let bystander = rig.ecs.world_mut().spawn();
    let mut ask = |profile: Option<&str>| {
        match profile {
            Some(name) => _ = rig.ecs.world_mut().insert(asker, AudioProfile::new(name)),
            None => _ = rig.ecs.world_mut().remove::<AudioProfile>(asker),
        }
        rig.ecs.world_mut().insert(bystander, Transform::default());
        rig.heard();
        rig.asked.drain().collect::<Vec<_>>()
    };
    assert_eq!(ask(Some("cave")), ["cave"]);
    assert!(ask(Some("cave")).is_empty(), "it still does");
    assert_eq!(ask(Some("cavern")), [""], "none the project has: its own settings");
    assert_eq!(ask(Some("cave")), ["cave"]);
    assert_eq!(ask(None), [""]);
}

/// A scene whose animation starts 0.2 s of sound at 0.02 s:
/// placed in the rig's world.
fn place_animated(rig: &Rig, sound: &str) -> Entity {
    use okami_visual::okami_asset::import::{Importer, LoadContext};
    let registry = Registry::new();
    let cx = LoadContext::new(registry.clone());
    let port = ContentPort::<SoundClip>::made_in_code(|_| {});
    cx.set_port(port.clone());
    let text = format!("[[sound]]\ntime = 0.02\nclip = \"steady.wav\"\n{sound}\n");
    let samples = SoundSamples::new(48_000, vec![vec![0.5; 9600]]).unwrap();
    // (Kept: what the scene names is the same one.)
    let _clip = SoundClip::insert(&registry, &port, "steady.wav", samples);
    let compiled = okami_ecs::PrefabImporter::compile(text.as_bytes(), &Default::default()).unwrap();
    let (_, data) = okami_ecs::PrefabImporter::load(&compiled, &cx).unwrap();
    let animator = data.entities().find_map(|e| data.get::<okami_ecs::Animator>(e).cloned()).unwrap();
    let mut world = rig.ecs.world_mut();
    // (A scene's animator is always under its instance.)
    let [instance, entity] = [(); 2].map(|_| world.spawn());
    world.insert(entity, Parent::new(instance));
    world.insert(entity, animator);
    instance
}

#[test]
fn an_animation_starts_its_sounds_once() {
    let mut rig = Rig::new();
    place_animated(&rig, "bus = \"music\"\nvolume_db = -6.0206\npan = 1.0");
    assert_eq!(rig.heard_after(1), [0.0; 2], "not there yet");
    assert_eq!(rig.heard_after(3), [0.0, 0.25], "on its bus, as loud and as far right as it says");
    // It's 0.2 s long: over, and not again.
    assert_eq!(rig.heard_after(3), [0.0, 0.25]);
    assert_eq!(rig.heard_after(3), [0.0; 2]);
    assert_eq!(rig.heard_after(100), [0.0; 2]);
}

#[test]
fn an_animations_sound_follows_its_keys() {
    let mut rig = Rig::new();
    let ends = "interpolation = \"constant\" }, { time = 0.1, value";
    place_animated(&rig, &format!("volume_keys = [{{ time = 0, value = 0, {ends} = -6.0206 }}]\npan_keys = [{{ time = 0, value = -1, {ends} = 1 }}]"));
    assert_eq!(rig.heard_after(4), [0.5, 0.0]);
    assert_eq!(rig.heard_after(3), [0.0, 0.25]);
}

/// Its scene gone, a sound is too: another scene isn't to hear the last one's.
#[test]
fn a_sound_stops_with_what_started_it() {
    let mut rig = Rig::new();
    let instance = place_animated(&rig, "");
    assert_eq!(rig.heard_after(5), [0.5; 2]);
    rig.ecs.world_mut().despawn(instance);
    assert_eq!(rig.heard_after(2), [0.0; 2]);
}

/// What an editor lets hear is heard without a step of the sim, until it says less.
#[test]
fn an_editor_lets_hear_a_part_of_a_sound() {
    let mut rig = Rig::new();
    // 50 ms of it, from 20 ms on: over before the 100 ms looked at are.
    let sound = |end| PreviewSound { id: 7, clip: clip(48_000), bus: "music".into(), volume_db: 0.0, pan: -1.0, curves: None, speed: 1.0, start: 0.02, end };
    let mut hear = |sounds: Vec<PreviewSound>| {
        rig.preview.send(Preview(sounds));
        rig.scene.step();
        rig.heard_after(0)
    };
    assert_eq!(hear(vec![sound(0.07)]), [0.0; 2], "quiet by itself");
    let long = sound(0.5);
    assert_eq!(hear(vec![long.clone()]), [0.5, 0.0]);
    assert_eq!(hear(vec![long]), [0.5, 0.0], "playing on");
    assert_eq!(hear(Vec::new()), [0.0; 2]);
}
