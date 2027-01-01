//! What's playing, as the game says it: a [`SoundFrame`], mailed to the
//! audio thread ([`SOUNDS`]).
//!
//! Each frame is **the whole truth**: every sound that plays now and where the
//! listeners are. The audio thread works out what started, stopped or
//! moved, so a frame that's skipped (only the newest is kept) loses nothing.
//!
//! **Freeing memory** takes a lock, which the audio thread mustn't. So the
//! [`SoundKeeper`] that sends frames keeps each, and each sound in them,
//! until nobody else holds it: it's always the last to let go.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use glam::{Vec2, Vec3};
use okami_animation::SoundCurves;
use okami_block::Tag;
use okami_core::SoundSamples;

/// A bus, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BusId(okami_block::Key);

impl BusId {
    pub fn of(name: &str) -> Self {
        Self(okami_block::Key::named(name))
    }
}

/// Which sound it is, from frame to frame: what plays it, and its number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundId {
    /// An entity's ([`Sound`](crate::scene::Sound)): its bits.
    Entity(u64),
    /// One started and let go ([`OneOff`](crate::scene::OneOff)).
    OneOff(u64),
    /// An editor's ([`Preview`](crate::scene::Preview)).
    Preview(u64),
}

/// A sound that plays, and how, now.
#[derive(Debug, Clone)]
pub struct PlayingSound {
    /// Which one it is, from frame to frame. The first frame with a new ID (or
    /// other samples under the same one) starts it; the first without it
    /// stops it.
    pub id: SoundId,
    pub samples: Arc<SoundSamples>,
    pub bus: BusId,
    pub volume_db: f32,
    /// -1: only its left side; 0: as it's recorded; 1: only its right.
    pub pan: f32,
    /// What it has of these counts instead of `volume_db` and `pan`, by the
    /// seconds it has been playing at its speed (had it been played from
    /// its samples' beginning).
    pub curves: Option<Arc<SoundCurves>>,
    /// 1: as recorded; 2: twice as fast, an octave up.
    pub speed: f32,
    /// Starts again at its end. Otherwise it's silent from there on.
    pub looping: bool,
    /// Where in it to start, in seconds: only its first frame's counts.
    pub start: f32,
    /// Where in it to fade out, in seconds (`None`: it plays to its end).
    /// Put off while it plays, it plays on.
    pub end: Option<f32>,
    /// Where it is, for the bus's listener. `None`: nowhere, heard as it's
    /// recorded.
    pub position: Option<Vec3>,
    /// Up to this far from the listener it's at its full volume; beyond, it's
    /// quieter the farther it is ...
    pub near: f32,
    /// ... and silent from here on.
    pub far: f32,
}

impl PlayingSound {
    /// `samples` on `bus`, once, whole and as they're recorded.
    pub fn new(id: SoundId, samples: Arc<SoundSamples>, bus: BusId) -> Self {
        Self {
            id,
            samples,
            bus,
            volume_db: 0.0,
            pan: 0.0,
            curves: None,
            speed: 1.0,
            looping: false,
            start: 0.0,
            end: None,
            position: None,
            near: 1.0,
            far: 50.0,
        }
    }
}

/// Who hears the buses with a [`ListenerKind::TwoD`] filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener2d {
    pub position: Vec2,
    /// Where its right is (a unit vector).
    pub right: Vec2,
    /// How far to a side a sound is heard only on that side.
    pub width: f32,
}

/// Who hears the buses with a [`ListenerKind::ThreeD`] filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener3d {
    pub position: Vec3,
    /// Where its right is (a unit vector).
    pub right: Vec3,
}

/// A bus's listener filter: which listener places its sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerKind {
    TwoD,
    ThreeD,
}

/// Every sound that plays, and who listens. See the [module docs](self).
#[derive(Debug, Clone, Default)]
pub struct SoundFrame {
    pub sounds: Vec<PlayingSound>,
    /// Without one, its buses' sounds are heard as they're recorded.
    pub listener_2d: Option<Listener2d>,
    pub listener_3d: Option<Listener3d>,
}

/// A frame on its way, from a [`SoundKeeper`].
#[derive(Debug, Clone)]
pub struct SentFrame {
    pub(crate) frame: Arc<SoundFrame>,
    /// Never the same twice, so the audio thread knows a new one.
    pub(crate) number: u64,
}

/// Where the audio workstream takes the newest frame.
pub const SOUNDS: Tag<SentFrame> = Tag::named("okami_audio::sounds");

/// What's been sent and may still be in use.
#[derive(Default)]
struct Kept {
    frames: Vec<Arc<SoundFrame>>,
    /// By address.
    samples: HashMap<usize, Arc<SoundSamples>>,
    curves: HashMap<usize, Arc<SoundCurves>>,
}

impl Kept {
    /// Let go of what nobody else holds. (Nobody can get hold of it again:
    /// that takes a frame or a voice that has it, and there's none.)
    fn sweep(&mut self) {
        self.frames.retain(|frame| Arc::strong_count(frame) > 1);
        self.samples.retain(|_, samples| Arc::strong_count(samples) > 1);
        self.curves.retain(|_, curves| Arc::strong_count(curves) > 1);
    }

    fn is_empty(&self) -> bool {
        self.frames.is_empty() && self.samples.is_empty() && self.curves.is_empty()
    }
}

/// What keepers that are gone had still to let go of.
static LEFT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// Let go of what keepers that are gone left, once the audio thread has.
pub(crate) fn sweep_left() {
    let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    left.retain_mut(|kept| {
        kept.sweep();
        !kept.is_empty()
    });
}

/// Makes frames ready to send, and frees them once the audio thread is done
/// with them ([module docs](self)). Not for the audio thread.
#[derive(Default)]
pub struct SoundKeeper(Kept);

impl SoundKeeper {
    pub fn send(&mut self, frame: SoundFrame) -> SentFrame {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.0.sweep();
        for sound in &frame.sounds {
            self.0.samples.entry(Arc::as_ptr(&sound.samples) as usize).or_insert_with(|| sound.samples.clone());
            if let Some(curves) = &sound.curves {
                self.0.curves.entry(Arc::as_ptr(curves) as usize).or_insert_with(|| curves.clone());
            }
        }
        let frame = Arc::new(frame);
        self.0.frames.push(frame.clone());
        SentFrame { frame, number: NEXT.fetch_add(1, Ordering::Relaxed) }
    }
}

impl Drop for SoundKeeper {
    fn drop(&mut self) {
        let mut kept = std::mem::take(&mut self.0);
        kept.sweep();
        if !kept.is_empty() {
            LEFT.lock().unwrap_or_else(PoisonError::into_inner).push(kept);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(samples: &Arc<SoundSamples>) -> SoundFrame {
        let sound = PlayingSound::new(SoundId::Entity(1), samples.clone(), BusId::of("master"));
        SoundFrame { sounds: vec![sound], ..SoundFrame::default() }
    }

    #[test]
    fn the_keeper_is_the_last_to_let_go() {
        let samples = Arc::new(SoundSamples::new(48_000, vec![vec![0.0; 4]]).unwrap());
        let watched = Arc::downgrade(&samples);
        let mut keeper = SoundKeeper::default();
        let sent = keeper.send(frame(&samples));
        let voice = samples.clone();
        drop(samples);
        drop(sent);
        // (The next frame says nothing plays.)
        drop(keeper.send(SoundFrame::default()));
        assert_eq!(voice.frames(), 4);
        drop(voice);
        assert!(watched.upgrade().is_some(), "dropping the voice's didn't free it");
        drop(keeper.send(SoundFrame::default()));
        assert!(watched.upgrade().is_none());
    }

    #[test]
    fn a_keeper_thats_gone_still_keeps() {
        let samples = Arc::new(SoundSamples::new(48_000, vec![vec![0.0; 4]]).unwrap());
        let watched = Arc::downgrade(&samples);
        let mut keeper = SoundKeeper::default();
        let sent = keeper.send(frame(&samples));
        drop((samples, keeper));
        drop(sent);
        assert!(watched.upgrade().is_some());
        // Its frame first, then the sound that was in it.
        sweep_left();
        assert!(watched.upgrade().is_none());
    }
}
