//! Sounds through buses, rendered without a sound card.

use std::{sync::{Arc, Mutex}, time::Duration};

use glam::{Vec2, Vec3};
use okami_block::{Engine, MailSender};
use okami_core::{SoundSamples, Timestamp};

use crate::*;

const RATE: u32 = 48_000;

struct Rig {
    audio: BlockAudioEngine,
    mail: MailSender<SentFrame>,
    keeper: SoundKeeper,
    now: Timestamp,
}

impl Rig {
    fn new(buses: &str) -> Self {
        let engine = Arc::new(Mutex::new(Engine::new()));
        let config = AudioConfig { sample_rate: RATE, max_block: 128 };
        let mut audio = BlockAudioEngine::in_engine(config, engine.clone(), "audio");
        let world = build_buses(&mut audio, &toml::from_str(buses).unwrap()).unwrap();
        audio.submit(&world).unwrap();
        let mail = engine.lock().unwrap().sender_tag(SOUNDS).unwrap();
        Self { audio, mail, keeper: SoundKeeper::default(), now: Timestamp::ZERO + Duration::from_secs(1) }
    }

    /// `frames` more frames, interleaved.
    fn render(&mut self, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        self.now = self.now + Duration::from_secs_f64(frames as f64 / f64::from(RATE));
        self.audio.render(&mut out, 2, self.now);
        out
    }

    fn play(&mut self, sounds: &[PlayingSound]) {
        self.hear(SoundFrame { sounds: sounds.to_vec(), ..SoundFrame::default() });
    }

    fn hear(&mut self, frame: SoundFrame) {
        self.mail.send(self.keeper.send(frame));
    }

    /// The last frame of 100 ms: what it's settled at.
    fn settled(&mut self) -> [f32; 2] {
        let out = self.render(4800);
        [out[out.len() - 2], out[out.len() - 1]]
    }
}

fn samples(channels: Vec<Vec<f32>>) -> Arc<SoundSamples> {
    Arc::new(SoundSamples::new(RATE, channels).unwrap())
}

/// A steady 0.5, for a second.
fn steady() -> Arc<SoundSamples> {
    samples(vec![vec![0.5; RATE as usize]])
}

fn on(bus: &str, samples: &Arc<SoundSamples>) -> PlayingSound {
    PlayingSound { looping: true, far: 100.0, ..PlayingSound::new(SoundId::Entity(1), samples.clone(), BusId::of(bus)) }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// Below what anyone or any sound card could tell from nothing (a gain glides towards 0).
fn silent(ears: [f32; 2]) -> bool {
    ears.iter().all(|s| s.abs() < 1e-7)
}

#[test]
fn a_sound_plays_once_and_stops_when_its_told() {
    let mut rig = Rig::new("");
    let sound = PlayingSound { looping: false, ..on("master", &samples(vec![vec![0.5; 2400]])) };
    // (The volume of a new bus glides to where it's set.)
    rig.render(4800);
    rig.play(std::slice::from_ref(&sound));
    let out = rig.render(4800);
    assert!(near(out[2 * 2000], 0.5) && near(out[2 * 2000 + 1], 0.5), "both ears hear a mono sound");
    assert_eq!(out[2 * 2500], 0.0, "over");
    rig.play(std::slice::from_ref(&sound));
    assert_eq!(rig.settled(), [0.0; 2], "it's the same one still: it doesn't start again");
    rig.play(&[]);
    rig.render(480);
    rig.play(&[sound]);
    assert!(near(rig.render(480)[400], 0.5), "stopped and played again, it does");
}

#[test]
fn stopping_fades_and_a_loop_goes_on() {
    let mut rig = Rig::new("");
    let sound = on("master", &samples(vec![vec![0.5; 100], vec![-0.5; 100]]));
    rig.play(&[sound]);
    assert_eq!(rig.settled().map(|s| (s * 100.0).round()), [50.0, -50.0], "stereo, long past its end");
    rig.play(&[]);
    let out = rig.render(4800);
    let jump = out.chunks(2).zip(out.chunks(2).skip(1)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.01, "no click: {jump}");
    assert_eq!(out[out.len() - 2], 0.0);
}

#[test]
fn speed_is_pitch() {
    let mut rig = Rig::new("");
    rig.render(4800);
    let ramp = samples(vec![(0..1000).map(|i| i as f32 / 1000.0).collect()]);
    rig.play(&[PlayingSound { speed: 0.5, looping: false, ..on("master", &ramp) }]);
    let out = rig.render(2400);
    assert!(near(out[2 * 1000], 0.5), "half way at half speed: {}", out[2 * 1000]);
    assert!((out[2 * 1001] - out[2 * 1000] - 0.0005).abs() < 1e-4, "between two samples, both");
}

#[test]
fn panned_the_other_side_is_quieter() {
    let mut rig = Rig::new("");
    let sound = on("master", &samples(vec![vec![0.5; 1000], vec![-0.5; 1000]]));
    let mut hear = |pan: f32| {
        rig.play(&[PlayingSound { pan, ..sound.clone() }]);
        rig.settled().map(|s| (s * 100.0).round())
    };
    assert_eq!([0.0, 0.5, 1.0, -1.0].map(&mut hear), [[50.0, -50.0], [25.0, -50.0], [0.0, -50.0], [50.0, 0.0]]);
    assert_eq!(hear(f32::NAN), [50.0, -50.0]);
}

/// From the middle of it for a while: what scrubbing plays.
#[test]
fn a_part_of_a_sound_fades_in_and_out() {
    let mut rig = Rig::new("");
    rig.render(4800);
    let ramp = samples(vec![(0..RATE).map(|i| i as f32 / RATE as f32).collect()]);
    let part = PlayingSound { looping: false, start: 0.5, end: Some(0.6), ..on("master", &ramp) };
    rig.play(std::slice::from_ref(&part));
    let out = rig.render(7200);
    let at = |frame: usize| out[2 * frame];
    assert!(at(0) < 0.01, "no click where it starts: {}", at(0));
    assert!(near(at(2400), 0.55), "from its middle: {}", at(2400));
    assert!(at(4700) > 0.5 && at(7199).abs() < 1e-4, "up to its end: {} {}", at(4700), at(7199));
    // Put off while it's known: it goes on from where it is (0.65 s in).
    rig.play(&[PlayingSound { end: Some(0.9), ..part.clone() }]);
    assert!(near(rig.render(2400)[2 * 2399], 0.7));
    // Started past its end, it's silent; not a number: from its start.
    rig.play(&[PlayingSound { id: SoundId::OneOff(1), start: 5.0, end: None, ..part.clone() }]);
    assert!(silent(rig.settled()));
    rig.play(&[PlayingSound { id: SoundId::OneOff(2), start: f32::NAN, end: None, ..part }]);
    assert!(near(rig.settled()[0], 0.1));
}

#[test]
fn buses_go_through_their_filters_into_their_outputs() {
    let mut rig = Rig::new(
        r#"
        [master]
        volume_db = -6.0206
        [effects]
        filters = [{ kind = "gain", db = -6.0206 }]
        [steps]
        output = "effects"
        volume_db = -6.0206
        "#,
    );
    let sound = steady();
    for (bus, heard) in [("master", 0.25), ("effects", 0.125), ("steps", 0.0625)] {
        rig.play(&[on(bus, &sound)]);
        assert!(near(rig.settled()[0], heard), "{bus}");
    }
    rig.play(&[on("nowhere", &sound)]);
    assert_eq!(rig.settled(), [0.0; 2]);
}

#[test]
fn a_3d_listener_places_its_buss_sounds() {
    let mut rig = Rig::new("[world]\nfilters = [{ kind = \"listener_3d\" }]\n[music]");
    let sound = steady();
    let listener = |right| Some(Listener3d { position: Vec3::new(10.0, 0.0, 0.0), right });
    let mut hear = |bus: &str, at: Option<Vec3>, listener_3d| {
        rig.hear(SoundFrame { sounds: vec![PlayingSound { position: at, ..on(bus, &sound) }], listener_3d, listener_2d: None });
        rig.settled()
    };
    let at = |x: f32| Some(Vec3::new(10.0 + x, 0.0, 0.0));
    let [left, right] = hear("world", at(2.0), listener(Vec3::X));
    assert!(right > 4.0 * left && left > 0.0, "to the right: {left} {right}");
    let farther = hear("world", at(4.0), listener(Vec3::X));
    assert!(farther[1] < right * 0.55 && farther[1] > 0.0);
    assert!(silent(hear("world", at(200.0), listener(Vec3::X))), "out of earshot");
    let back = hear("world", at(2.0), listener(Vec3::X));
    assert!(near(back[1], right), "and back in it");
    let [left, right] = hear("world", at(2.0), listener(Vec3::NEG_X));
    assert!(left > 4.0 * right, "the listener turned round");
    // Heard as recorded: no place, no listener, or a bus without the filter.
    for (bus, place, ears) in [("world", None, listener(Vec3::X)), ("world", at(2.0), None), ("music", at(2.0), listener(Vec3::X))] {
        assert!(hear(bus, place, ears).iter().all(|&s| near(s, 0.5)), "{bus} {place:?}");
    }
}

/// Out of earshot, a sound goes on: it doesn't start again when it's back.
#[test]
fn a_sound_out_of_earshot_goes_on() {
    let mut rig = Rig::new("[world]\nfilters = [{ kind = \"listener_2d\" }]");
    let ramp = samples(vec![(0..RATE).map(|i| i as f32 / RATE as f32).collect()]);
    let mut hear = |x: f32| {
        let listener_2d = Some(Listener2d { position: Vec2::ZERO, right: Vec2::X, width: 10.0 });
        let sounds = vec![PlayingSound { position: Some(Vec3::new(x, 0.0, 5.0)), ..on("world", &ramp) }];
        rig.hear(SoundFrame { sounds, listener_2d, listener_3d: None });
        rig.settled()
    };
    hear(0.0);
    assert!(silent(hear(500.0)));
    assert!(silent(hear(500.0)));
    let [left, right] = hear(0.0);
    // 0.4 s in; ahead, each ear hears 0.707 of it. (How far off in z doesn't count in 2D.)
    assert!(near(left, 0.4 * 0.707) && near(right, left), "{left} {right}");
}

#[test]
fn mistakes_in_buses_are_told() {
    let wrong = |buses: &str| {
        let mut audio = BlockAudioEngine::new(AudioConfig::new(RATE));
        build_buses(&mut audio, &toml::from_str(buses).unwrap()).unwrap_err().to_string()
    };
    assert!(wrong("[a]\noutput = \"b\"").contains("isn't a bus (there are: a, master)"));
    assert!(wrong("[a]\noutput = \"b\"\n[b]\noutput = \"a\"").contains("ends up in itself"));
    assert!(wrong("[master]\noutput = \"a\"\n[a]").contains("speakers"));
    assert!(wrong("[a]\nfilters = [{ kind = \"gain\" }, { kind = \"listener_3d\" }]").contains("first of its filters"));
    assert!(wrong("[a]\nfilters = [{ kind = \"low_pass\", cutoff = 5.0 }]").contains("`cutoff` is 5, not from 20 to 20000"));
    assert!(toml::from_str::<Buses>("[a]\nfilters = [{ kind = \"low_pass\", cut = 5.0 }]").is_err());
    assert!(toml::from_str::<Buses>("[a]\nfilters = [{ kind = \"fuzz\" }]").is_err());
}

/// Another profile's buses, while a sound plays: it plays on, and what both
/// have glides to what it becomes.
#[test]
fn other_buses_take_over_while_sounds_play() {
    let engine = Arc::new(Mutex::new(Engine::new()));
    let config = AudioConfig { sample_rate: RATE, max_block: 128 };
    let mut audio = BlockAudioEngine::in_engine(config, engine.clone(), "audio");
    let buses = |text: &str| toml::from_str::<Buses>(text).unwrap();
    let mut nodes = BusNodes::default();
    let plain = buses("[world]\nvolume_db = -6.0206\n");
    let world = nodes.world(&mut audio, &plain).unwrap();
    audio.submit(&world).unwrap();
    let mail = engine.lock().unwrap().sender_tag(SOUNDS).unwrap();
    let mut rig = Rig { audio, mail, keeper: SoundKeeper::default(), now: Timestamp::ZERO + Duration::from_secs(1) };
    // Louder the longer it has played.
    let ramp = samples(vec![(0..RATE).map(|i| i as f32 / RATE as f32).collect()]);
    rig.play(&[PlayingSound { looping: false, ..on("world", &ramp) }]);
    let [before, _] = rig.settled();
    assert!(near(before, 0.05), "{before}");

    let cave = buses("[world]\nfilters = [{ kind = \"gain\", db = -6.0206 }, { kind = \"gain\", db = -6.0206 }]\n[more]\n");
    let world = nodes.world(&mut rig.audio, &cave).unwrap();
    rig.audio.submit(&world).unwrap();
    let out = rig.render(4800);
    assert!(near(out[out.len() - 2], 0.05), "0.2 s in, at a quarter: {}", out[out.len() - 2]);
    let jump = out.chunks(2).zip(out.chunks(2).skip(1)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.06, "never louder than either: {jump}");

    // And back: the volume left out by the other is its own again.
    let world = nodes.world(&mut rig.audio, &plain).unwrap();
    rig.audio.submit(&world).unwrap();
    let [after, _] = rig.settled();
    assert!(near(after, 0.15), "0.3 s in, at half: {after}");
}

/// Muted, a bus is silent with all that goes into it, and nothing else is;
/// heard again at its own volume, by another profile's buses.
#[test]
fn a_muted_bus_is_silent_till_it_isnt() {
    let engine = Arc::new(Mutex::new(Engine::new()));
    let config = AudioConfig { sample_rate: RATE, max_block: 128 };
    let mut audio = BlockAudioEngine::in_engine(config, engine.clone(), "audio");
    let buses = |muted: bool| toml::from_str::<Buses>(&format!("[world]\nmuted = {muted}\nvolume_db = -6.0206\n[steps]\noutput = \"world\"\n")).unwrap();
    let mut nodes = BusNodes::default();
    let world = nodes.world(&mut audio, &buses(true)).unwrap();
    audio.submit(&world).unwrap();
    let mail = engine.lock().unwrap().sender_tag(SOUNDS).unwrap();
    let mut rig = Rig { audio, mail, keeper: SoundKeeper::default(), now: Timestamp::ZERO + Duration::from_secs(1) };
    let steady = steady();
    rig.play(&[on("world", &steady), PlayingSound { id: SoundId::Entity(2), ..on("steps", &steady) }]);
    rig.settled();
    assert!(silent(rig.settled()));
    let world = nodes.world(&mut rig.audio, &buses(false)).unwrap();
    rig.audio.submit(&world).unwrap();
    rig.settled();
    let [heard, _] = rig.settled();
    assert!(near(heard, 0.5), "both, at half: {heard}");
}

#[test]
fn volume_and_pan_follow_their_keys() {
    use okami_animation::{Interpolation, Key, SoundCue, Value};
    let key = |time, value| Key::new(time, Value::number(value), Interpolation::Linear);
    let keyed = |volume_keys, pan_keys| {
        let cue = SoundCue { volume_keys, pan_keys, ..SoundCue::new("main", 0.0, "a.wav") };
        cue.curves().map(Arc::new)
    };
    let mut rig = Rig::new("");
    rig.settled();
    // Silent until it fades in, from left to right; the numbers it has don't count.
    let curves = keyed(vec![key(0.1, -60.0), key(0.15, 0.0)], vec![key(0.2, -1.0), key(0.35, 1.0)]);
    let sound = PlayingSound { volume_db: -20.0, pan: 0.3, curves, ..on("master", &steady()) };
    rig.play(std::slice::from_ref(&sound));
    assert!(silent(rig.settled()));
    let [left, right] = rig.settled();
    assert!(near(left, 0.5) && silent([right, 0.0]), "{left} {right}");
    let [left, right] = rig.settled();
    // (The gains are a few milliseconds behind.)
    assert!((left - 0.333).abs() < 0.06 && near(right, 0.5), "{left} {right}");
    let [left, right] = rig.settled();
    assert!(near(left, 0.0) && near(right, 0.5), "{left} {right}");

    // Changed as it plays, it plays on with the new ones; those it has none for are its numbers.
    rig.play(&[PlayingSound { volume_db: 0.0, curves: keyed(Vec::new(), vec![key(0.0, -1.0)]), ..sound.clone() }]);
    let [left, right] = rig.settled();
    assert!(near(left, 0.5) && silent([right, 0.0]), "{left} {right}");

    // Twice as fast, from a second in, it has been heard for half a one.
    let curves = keyed(vec![key(0.49, -60.0), key(0.5, 0.0)], Vec::new());
    let long = samples(vec![vec![0.5; 3 * RATE as usize]]);
    rig.play(&[PlayingSound { id: SoundId::OneOff(1), speed: 2.0, start: 0.9, curves: curves.clone(), ..on("master", &long) }]);
    assert!(silent([rig.render(960)[1919], 0.0]));
    assert!(near(rig.settled()[0], 0.5));
}
