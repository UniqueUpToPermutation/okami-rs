//! Sounds: [`ReceiveSounds`] takes what the game says is playing;
//! each bus's [`BusSounds`] plays its own, as its listener hears them.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use okami_animation::{SoundCurves, pan_gains};
use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use okami_core::SoundSamples;

use super::{Smoothed, effects::db_to_gain};
use crate::{
    AudioBuf, AudioConfig, AudioContext, CHANNELS,
    sounds::{BusId, ListenerKind, PlayingSound, SOUNDS, SentFrame, SoundFrame, SoundId},
};

/// The newest frame, within the audio workstream.
const PLAYING: Tag<Option<SentFrame>> = Tag::named("okami_audio::playing");

/// Takes the newest list of what's playing that the game mailed, and shows
/// it to every bus. Only the newest counts: each says everything that plays,
/// so one that was skipped is no loss.
#[derive(Ports, Default)]
pub struct ReceiveSounds {
    #[inbox(provides = SOUNDS, latest)]
    pub mail: Inbox<SentFrame>,
    #[output(provides = PLAYING)]
    pub playing: Out<Option<SentFrame>>,
}

#[okami_block::block]
impl Block for ReceiveSounds {
    fn process(&mut self, io: &Io) {
        for newest in io.receive(self.mail) {
            // (What was there is only let go of here: its sender frees it.)
            *io.write(self.playing) = Some(newest);
        }
    }
}

/// How loud the ears of a listener hear a sound: left, right.
type Ears = [f32; CHANNELS];

struct Voice {
    id: SoundId,
    samples: Arc<SoundSamples>,
    /// The next frame to play of its samples; between two, both are mixed.
    at: f64,
    speed: f64,
    looping: bool,
    /// The frame of its samples it fades out at.
    end: f64,
    /// Placed by a listener: its two channels are heard as one.
    placed: bool,
    ears: Ears,
    /// How its volume and pan change as it goes on, over `ears`.
    curves: Option<Arc<SoundCurves>>,
    gains: [Smoothed; CHANNELS],
    /// Whether the newest frame has it.
    found: bool,
    /// The game has stopped it: it fades out, quickly.
    stopping: bool,
}

/// Plays one bus's sounds: every sound of the game that names this
/// bus, mixed. With a listener filter each is first placed: quieter the
/// farther it is from the listener, and more on the side it's on.
///
/// Up to 128 sounds at once; more wait until there's room. Starting is
/// immediate; stopping, moving and changing volume take a few
/// milliseconds, so nothing clicks.
#[derive(Ports)]
pub struct BusSounds {
    config: AudioConfig,
    bus: BusId,
    listener: Option<ListenerKind>,
    #[input(requests = PLAYING)]
    pub playing: In<Option<SentFrame>>,
    #[output(initial = AudioBuf::new(self.config))]
    pub out: Out<AudioBuf>,
    #[state]
    voices: Vec<Voice>,
    /// The last frame looked at.
    #[state]
    seen: u64,
}

impl BusSounds {
    /// The most sounds a bus plays at once: room for them is made up front.
    pub const VOICES: usize = 128;
    /// How quickly a gain follows, in seconds.
    const GLIDE: f32 = 0.005;

    pub fn new(config: AudioConfig, bus: BusId, listener: Option<ListenerKind>) -> Self {
        Self { config, bus, listener, playing: In::default(), out: Out::default(), voices: Vec::with_capacity(Self::VOICES), seen: 0 }
    }

    /// Start, stop and change voices to what `frame` says.
    fn follow(&mut self, frame: &SoundFrame) {
        for voice in &mut self.voices {
            voice.found = false;
        }
        for sound in frame.sounds.iter().filter(|s| s.bus == self.bus) {
            let (ears, placed) = self.heard(frame, sound);
            let looked_for = |v: &&mut Voice| v.id == sound.id && Arc::ptr_eq(&v.samples, &sound.samples) && !v.stopping;
            if let Some(voice) = self.voices.iter_mut().find(looked_for) {
                voice.found = true;
                voice.speed = speed(sound);
                voice.looping = sound.looping;
                voice.end = end(sound);
                (voice.ears, voice.placed) = (ears, placed);
                // (The one it had is only let go of here: its sender frees it.)
                voice.curves.clone_from(&sound.curves);
            } else if self.voices.len() < Self::VOICES {
                let at = frame_at(sound, sound.start);
                // From within a sound it fades in: there's no silence before it, so it would click.
                let from = if at > 0.0 { [0.0; CHANNELS] } else { curved(ears, sound.curves.as_deref(), 0.0) };
                let gain = |i: usize| Smoothed::new(from[i], Self::GLIDE, self.config.sample_rate as f32);
                self.voices.push(Voice {
                    id: sound.id,
                    samples: sound.samples.clone(),
                    at,
                    speed: speed(sound),
                    looping: sound.looping,
                    end: end(sound),
                    placed,
                    ears,
                    curves: sound.curves.clone(),
                    gains: [gain(0), gain(1)],
                    found: true,
                    stopping: false,
                });
            }
        }
        for voice in self.voices.iter_mut().filter(|v| !v.found) {
            voice.stopping = true;
            voice.ears = [0.0; CHANNELS];
        }
    }

    /// How loud `sound` is in each ear (but for what its curves say), and whether a listener placed it.
    fn heard(&self, frame: &SoundFrame, sound: &PlayingSound) -> (Ears, bool) {
        let placed = sound.position.and_then(|at| match self.listener? {
            ListenerKind::TwoD => {
                let ears = frame.listener_2d?;
                let to = at.truncate() - ears.position;
                Some((to.length(), side_2d(to, ears.right, ears.width)))
            }
            ListenerKind::ThreeD => {
                let ears = frame.listener_3d?;
                let to = at - ears.position;
                Some((to.length(), side_3d(to, ears.right, sound.near)))
            }
        });
        let (gains, placed) = match placed {
            Some((distance, side)) => {
                let falloff = falloff(distance, sound.near, sound.far);
                (pan(side).map(|gain| gain * falloff), true)
            }
            None => ([1.0; CHANNELS], false),
        };
        // Where it has a curve, that alone counts.
        let curves = sound.curves.as_deref();
        let volume = if curves.is_some_and(|c| c.volume_db(0.0).is_some()) { 0.0 } else { sound.volume_db };
        let side = if curves.is_some_and(|c| c.pan(0.0).is_some()) { 0.0 } else { sound.pan };
        let (volume, [left, right]) = (db_to_gain(volume), pan_gains(side));
        let gains = [gains[0] * left, gains[1] * right];
        // Whatever numbers a game comes up with.
        (gains.map(|gain| Some(gain * volume).filter(|g| g.is_finite()).unwrap_or(0.0)), placed)
    }
}

/// `ears`, `t` seconds into a sound with `curves`.
fn curved(ears: Ears, curves: Option<&SoundCurves>, t: f32) -> Ears {
    let Some(curves) = curves else { return ears };
    let volume = curves.volume_db(t).filter(|db| db.is_finite()).map_or(1.0, db_to_gain);
    let [left, right] = curves.pan(t).map_or([1.0; CHANNELS], pan_gains);
    [ears[0] * volume * left, ears[1] * volume * right]
}

fn speed(sound: &PlayingSound) -> f64 {
    if sound.speed.is_finite() { f64::from(sound.speed.clamp(0.0, 16.0)) } else { 1.0 }
}

/// The frame of `sound`'s samples `seconds` into them (not a number: the first).
fn frame_at(sound: &PlayingSound, seconds: f32) -> f64 {
    f64::from(seconds.max(0.0)) * f64::from(sound.samples.rate())
}

fn end(sound: &PlayingSound) -> f64 {
    sound.end.map_or(f64::INFINITY, |end| frame_at(sound, end))
}

/// How loud a sound is `distance` away: 1 up to `near`, then as sound
/// spreads (half as loud twice as far), brought down to 0 at `far`.
fn falloff(distance: f32, near: f32, far: f32) -> f32 {
    let near = near.max(0.001);
    if distance <= near {
        1.0
    } else if distance >= far {
        0.0
    } else {
        near / distance * (1.0 - (distance - near) / (far - near))
    }
}

/// How far to the right a sound at `to` (from the listener) is: -1 to 1.
/// Nearer than `near` it's less to a side: passing through the
/// listener, it mustn't jump from one ear to the other.
fn side_3d(to: Vec3, right: Vec3, near: f32) -> f32 {
    to.dot(right) / to.length().max(near).max(0.001)
}

fn side_2d(to: Vec2, right: Vec2, width: f32) -> f32 {
    to.dot(right) / width.max(0.001)
}

/// The ears' gains for a sound `side` (-1 left, 1 right), as loud
/// altogether wherever it is. The far ear always hears a little, as ears do.
fn pan(side: f32) -> Ears {
    let angle = (side.clamp(-1.0, 1.0) * 0.9 + 1.0) * std::f32::consts::FRAC_PI_4;
    [angle.cos(), angle.sin()]
}

impl Voice {
    /// Add this voice to `left` and `right`. `false`: it's faded out, and done.
    fn play(&mut self, left: &mut [f32], right: &mut [f32], sample_rate: f32) -> bool {
        let frames = self.samples.frames();
        let step = self.speed * f64::from(self.samples.rate()) / f64::from(sample_rate);
        // Once a buffer (a few milliseconds): the gains glide from one to the next.
        let heard = if self.speed > 0.0 { self.at / f64::from(self.samples.rate()) / self.speed } else { 0.0 };
        let wanted = curved(self.ears, self.curves.as_deref(), heard as f32);
        for (left, right) in left.iter_mut().zip(right) {
            if self.at >= frames as f64 {
                if !self.looping || frames == 0 {
                    // Over, but known until the game stops saying it plays: it mustn't start again.
                    return !self.stopping;
                }
                self.at %= frames as f64;
            }
            let i = self.at as usize;
            let next = if i + 1 == frames && self.looping { 0 } else { i + 1 };
            let (a, b, t) = (self.samples.frame(i), self.samples.frame(next), self.at.fract() as f32);
            let mut sample = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            if self.placed {
                sample = [(sample[0] + sample[1]) * 0.5; CHANNELS];
            }
            let ears = if self.at < self.end { wanted } else { [0.0; CHANNELS] };
            *left += sample[0] * self.gains[0].next(ears[0]);
            *right += sample[1] * self.gains[1].next(ears[1]);
            self.at += step;
        }
        !(self.stopping && self.gains.iter().all(|gain| gain.value() < 1e-4))
    }
}

#[okami_block::block]
impl Block for BusSounds {
    fn process(&mut self, io: &Io) {
        let Some(ctx) = io.context::<AudioContext>() else { return };
        let playing = io.read(self.playing);
        if let Some(sent) = playing.as_ref().filter(|sent| sent.number != self.seen) {
            self.seen = sent.number;
            self.follow(&sent.frame);
        }
        let mut out = io.write(self.out);
        let [left, right] = out.write(ctx.frames);
        left.fill(0.0);
        right.fill(0.0);
        // (A voice's samples are only let go of here: their sender frees them.)
        self.voices.retain_mut(|voice| voice.play(left, right, ctx.sample_rate));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn farther_is_quieter() {
        assert_eq!((falloff(0.0, 1.0, 10.0), falloff(1.0, 1.0, 10.0), falloff(10.0, 1.0, 10.0)), (1.0, 1.0, 0.0));
        let mut last = 1.0;
        for i in 11..100 {
            let now = falloff(i as f32 * 0.1, 1.0, 10.0);
            assert!(now < last && now > 0.0);
            last = now;
        }
        // `far` nearer than `near`: at full volume up to there, then none.
        assert_eq!((falloff(4.0, 5.0, 2.0), falloff(6.0, 5.0, 2.0)), (1.0, 0.0));
    }

    #[test]
    fn a_side_is_heard_there() {
        let [left, right] = pan(side_3d(Vec3::X * 5.0, Vec3::X, 1.0));
        assert!(right > 0.9 && left > 0.0 && left < 0.2);
        let [left, right] = pan(side_3d(Vec3::NEG_Z * 5.0, Vec3::X, 1.0));
        assert!((left - right).abs() < 1e-6);
        // Turned round, right is left.
        assert!(side_3d(Vec3::X * 5.0, Vec3::NEG_X, 1.0) < -0.99);
        assert_eq!((side_2d(Vec2::X * 5.0, Vec2::X, 10.0), side_3d(Vec3::ZERO, Vec3::X, 0.0)), (0.5, 0.0));
    }
}
