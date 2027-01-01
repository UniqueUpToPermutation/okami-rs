//! [`HearTimeline`]: the sounds at the timeline's playhead, heard.

use std::time::Duration;

use okami_audio::scene::{PREVIEW, Preview, PreviewSound};
use okami_block::{Block, In, Io, Outbox, Ports};
use okami_core::Instant;
use okami_ecs::{Animator, Entity, Parent, Query};
use okami_protocol::scene::{SceneCommand, TabCommand};

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play, commands_for, in_scene};

/// A little of a sound, heard as the playhead is dragged over it, and how
/// often at most.
const GRAIN: f32 = 0.08;
const EVERY: Duration = Duration::from_millis(50);

/// A sound playing on is let go of this long after the last word from the
/// Timeline: it goes quiet by itself if that stalls or closes.
const LEASE: f32 = 0.5;

/// How far a sound may be from where the playhead has it before it's
/// started again there, in seconds.
const DRIFT: f32 = 0.1;

/// Going from less than this before a loop's end to less than this after its
/// start is going round, not being moved there, in seconds.
const ROUND: f32 = 0.25;

/// Lets hear the sounds of a scene's animations at the Timeline's playhead
/// (`time`). Playing, each plays from when the playhead gets to it (or from
/// within, if it starts there) to its end; stopped, none. **Scrubbed** (the
/// playhead dragged), a little of each from where the playhead is.
///
/// It mails the audio all that's heard ([`Preview`]), whenever that changes. One
/// tab's at a time: the last whose playhead moved. Not while the game plays.
#[derive(Ports, Default)]
pub struct HearTimeline {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<Query<(EditorTab,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub animators: In<Query<(Animator,)>>,
    #[outbox(requests = PREVIEW)]
    pub preview: Outbox<Preview>,
    /// The playhead as it last was.
    #[state]
    last: Option<Playhead>,
    #[state]
    voices: Vec<Voice>,
    /// Whether the audio was last told of any.
    #[state]
    heard: bool,
    /// When a little was last let hear.
    #[state]
    grain: Option<Instant>,
    #[state]
    next: u64,
}

/// A tab's playhead, as it was said.
#[derive(Debug, Clone, PartialEq)]
struct Playhead {
    tab: Entity,
    animation: Option<String>,
    time: f32,
    playing: bool,
    /// Where its animation starts again, if it loops.
    cycle: Option<f32>,
    at: Instant,
}

/// A sound being heard.
struct Voice {
    /// Whose, and which of its animator's.
    of: (Entity, usize),
    began: Instant,
    /// The playhead has gone back to the loop's start since: it plays to its
    /// end, and may be started again beside itself.
    tail: bool,
    /// Its clip's length, in seconds.
    length: f32,
    sound: PreviewSound,
}

impl Voice {
    /// How far into its clip it is, in seconds.
    fn now(&self, now: Instant) -> f32 {
        self.sound.start + now.saturating_duration_since(self.began).as_secs_f32() * self.sound.speed
    }
}

/// A sound the playhead is in, and how far.
struct Under<'a> {
    of: (Entity, usize),
    sound: &'a okami_ecs::TimedSound,
    /// Seconds into its clip, and its clip's length.
    at: f32,
    length: f32,
}

impl Under<'_> {
    /// Heard from there, until `seconds` from now.
    fn voice(&self, id: u64, seconds: f32, now: Instant) -> Voice {
        let cue = &self.sound.cue;
        let sound = PreviewSound {
            id,
            clip: self.sound.clip.clone(),
            bus: cue.bus.clone(),
            volume_db: cue.volume_db,
            pan: cue.pan,
            curves: self.sound.curves.clone(),
            speed: cue.speed,
            start: self.at,
            end: self.at + seconds * cue.speed,
        };
        Voice { of: self.of, began: now, tail: false, length: self.length, sound }
    }
}

#[okami_block::block]
impl Block for HearTimeline {
    fn process(&mut self, io: &Io) {
        let now = Instant::now();
        let (commands, play, tabs) = (io.read(self.commands), io.read(self.phase), io.read(self.tabs));
        if tabs.view().iter().any(|(_, (tab,))| play.of(&tab.id).playing()) {
            self.last = None;
            return self.hear(Vec::new(), io);
        }
        // Where a tab's playhead is now, the last said (in order: one not
        // moving after one that did stops it).
        for (tab, (EditorTab { id },)) in tabs.view().iter() {
            for command in commands_for(&commands, id) {
                let SceneCommand::Time { seconds, animation, playing } = command else { continue };
                let time = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
                let root = io.read(self.edited).get(&tab).and_then(|edited| edited.root);
                let (animators, parents) = (io.read(self.animators), io.read(self.parents));
                let view = animators.view();
                let ours = view.iter().filter(|&(e, _)| in_scene(&parents, e, root));
                let ours: Vec<(Entity, &Animator)> = ours.map(|(e, (animator,))| (e, animator)).collect();
                let cycle = ours.iter().find_map(|(_, a)| in_animation(a, animation).find_map(|c| c.cycle()));
                let to = Playhead { tab, animation: animation.clone(), time, playing: *playing, cycle, at: now };
                let under: Vec<Under<'_>> = ours.iter().flat_map(|&(e, animator)| under(e, animator, &to)).collect();
                if let Some(voices) = self.moved(&to, &under) {
                    self.hear(voices, io);
                }
            }
        }
    }
}

/// The clips of `animator` that `animation` is (`None`: all).
fn in_animation<'a>(animator: &'a Animator, animation: &'a Option<String>) -> impl Iterator<Item = &'a okami_animation::Clip> {
    animator.animations().iter().filter(move |c| animation.as_ref().is_none_or(|name| c.animation.name == *name))
}

/// The sounds of `animator` the playhead is in.
fn under<'a>(entity: Entity, animator: &'a Animator, playhead: &'a Playhead) -> Vec<Under<'a>> {
    let sounds = in_animation(animator, &playhead.animation).flat_map(|clip| {
        let time = clip.local_time(playhead.time);
        clip.sounds.iter().map(move |&i| (i, time))
    });
    sounds
        .filter_map(|(i, time)| {
            let sound = animator.sounds().get(i)?;
            let length = sound.clip.get()?.samples.seconds() as f32;
            let at = (time - sound.cue.time) * sound.cue.speed;
            (at >= 0.0 && at < length).then_some(Under { of: (entity, i), sound, at, length })
        })
        .collect()
}

impl HearTimeline {
    /// The playhead is at `to`, in the sounds `under` it: what's heard now
    /// (`None`: what was, going on).
    fn moved(&mut self, to: &Playhead, under: &[Under<'_>]) -> Option<Vec<Voice>> {
        let now = to.at;
        let last = self.last.replace(to.clone());
        let same = last.as_ref().filter(|last| last.tab == to.tab && last.animation == to.animation);
        // What went quiet by itself is forgotten.
        let mut voices = std::mem::take(&mut self.voices);
        voices.retain(|v| v.now(now) < v.sound.end.min(v.length));
        if to.playing {
            match same.filter(|last| last.playing) {
                // Back to the loop's start.
                Some(last) if to.time < ROUND && to.cycle.is_some_and(|end| last.time > end - ROUND && last.time > to.time) => voices.iter_mut().for_each(|v| v.tail = true),
                Some(_) => {}
                None => voices.clear(),
            }
            let placed = |v: &Voice| under.iter().find(|u| u.of == v.of);
            // One somewhere else than it should be (the playhead was moved,
            // or the sound was), or no longer there.
            voices.retain(|v| {
                let near = |u: &Under<'_>| (u.at - v.now(now)).abs() <= DRIFT * v.sound.speed.max(1.0);
                v.tail || placed(v).is_some_and(near)
            });
            for u in under {
                if !voices.iter().any(|v| !v.tail && v.of == u.of) {
                    voices.push(u.voice(self.id(), LEASE, now));
                }
            }
            for voice in &mut voices {
                voice.sound.end = voice.now(now) + LEASE * voice.sound.speed;
                if let Some(u) = under.iter().find(|u| u.of == voice.of) {
                    let cue = &u.sound.cue;
                    (voice.sound.volume_db, voice.sound.pan) = (cue.volume_db, cue.pan);
                    voice.sound.curves.clone_from(&u.sound.curves);
                    voice.sound.bus.clone_from(&cue.bus);
                }
            }
            return Some(voices);
        }
        // Only said again, in another animation, or for the first time: quiet.
        if same.is_none_or(|last| last.playing || last.time == to.time) {
            return Some(Vec::new());
        }
        // Dragged.
        if self.grain.is_some_and(|at| now.saturating_duration_since(at) < EVERY) {
            self.voices = voices;
            return None;
        }
        self.grain = Some(now);
        Some(under.iter().map(|u| u.voice(self.id(), GRAIN, now)).collect())
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// `voices` are what's heard now.
    fn hear(&mut self, voices: Vec<Voice>, io: &Io) {
        if std::mem::replace(&mut self.heard, !voices.is_empty()) || self.heard {
            io.send(self.preview, Preview(voices.iter().map(|v| v.sound.clone()).collect()));
        }
        self.voices = voices;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_animation::SoundCue;
    use okami_ecs::TimedSound;
    use okami_visual::okami_asset::{ContentPort, Registry, SoundClip};

    /// The playhead over one sound, 1 s long, started at 1 s.
    struct Rig {
        block: HearTimeline,
        sound: TimedSound,
        began: Instant,
        cycle: Option<f32>,
    }

    impl Rig {
        fn new(speed: f32, cycle: Option<f32>) -> Self {
            let port = ContentPort::made_in_code(|_| {});
            let samples = okami_core::SoundSamples::new(1000, vec![vec![0.5; 1000]]).unwrap();
            let clip = SoundClip::insert(&Registry::new(), &port, "gen:steady", samples);
            let sound = TimedSound::new(SoundCue { speed, ..SoundCue::new("main", 1.0, "gen:steady") }, clip);
            Self { block: HearTimeline::default(), sound, began: Instant::now(), cycle }
        }

        /// The playhead said to be at `time`, `at` seconds in: what's heard
        /// then, each its number and where it starts and ends.
        fn at(&mut self, at: f32, time: f32, playing: bool) -> Vec<(u64, f32, f32)> {
            let tab = okami_ecs::World::default().spawn();
            let tab = self.block.last.as_ref().map_or(tab, |last| last.tab);
            let to = Playhead { tab, animation: None, time, playing, cycle: self.cycle, at: self.began + Duration::from_secs_f32(at) };
            let into = (time - 1.0) * self.sound.cue.speed;
            let under = Under { of: (tab, 0), sound: &self.sound, at: into, length: 1.0 };
            let under: Vec<_> = (0.0..1.0).contains(&into).then_some(under).into_iter().collect();
            if let Some(voices) = self.block.moved(&to, &under) {
                self.block.voices = voices;
            }
            let round = |x: f32| (x * 1000.0).round() / 1000.0;
            self.block.voices.iter().map(|v| (v.sound.id, round(v.sound.start), round(v.sound.end))).collect()
        }
    }

    #[test]
    fn a_sound_played_over_goes_on_until_its_stopped() {
        let mut rig = Rig::new(1.0, None);
        assert_eq!(rig.at(0.0, 0.9, true), []);
        assert_eq!(rig.at(0.1, 1.0, true), [(1, 0.0, 0.5)], "for half a second");
        assert_eq!(rig.at(0.2, 1.1, true), [(1, 0.0, 0.6)], "said again: for longer");
        // A late frame: the same one. Moved elsewhere: from there.
        assert_eq!(rig.at(0.35, 1.2, true), [(1, 0.0, 0.75)]);
        assert_eq!(rig.at(0.4, 1.7, true), [(2, 0.7, 1.2)]);
        assert_eq!(rig.at(0.5, 1.8, false), []);
        // Started within it; the Timeline silent for long: it went quiet, and starts again.
        assert_eq!(rig.at(0.6, 1.5, true), [(3, 0.5, 1.0)]);
        assert_eq!(rig.at(1.3, 1.6, true), [(4, 0.6, 1.1)]);
    }

    #[test]
    fn a_sound_goes_on_as_the_animation_starts_again() {
        let mut rig = Rig::new(1.0, Some(1.3));
        rig.at(0.0, 1.0, true);
        rig.at(0.25, 1.25, true);
        // Round at 1.3: what started goes on, and once it's gotten to again, both.
        assert_eq!(rig.at(0.35, 0.05, true), [(1, 0.0, 0.85)]);
        rig.at(0.7, 0.4, true);
        // Moved back by hand: gone.
        let mut rig = Rig::new(1.0, Some(10.0));
        rig.at(0.0, 1.0, true);
        assert_eq!(rig.at(0.1, 0.05, true), []);
    }

    #[test]
    fn dragged_over_a_little_is_heard_from_there() {
        let mut rig = Rig::new(2.0, None);
        assert_eq!(rig.at(0.0, 1.2, false), [], "where it was to begin with: quiet");
        assert_eq!(rig.at(1.0, 1.1, false), [(1, 0.2, 0.36)]);
        assert_eq!(rig.at(1.02, 1.2, false), [(1, 0.2, 0.36)], "not more often than one can tell them apart");
        assert_eq!(rig.at(1.06, 1.3, false), [(2, 0.6, 0.76)]);
        assert_eq!(rig.at(1.2, 1.3, false), [], "held still");
        assert_eq!(rig.at(1.3, 0.5, false), []);
    }
}
