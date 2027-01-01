//! [`Waveforms`]: how the scene's sounds look, for the Timeline.

use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use base64::Engine as _;
use okami_block::{Block, In, Io, Out, Ports};
use okami_core::SoundSamples;
use okami_ecs::{Animator, Query, Store};
use okami_protocol::scene::{SceneEvent, TabEvent, Waveform};

use super::{EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play};

/// What each tab's `waveforms` last said, on the tab ([`EditorTab`]'s
/// entity): the sounds by path, each with the samples it was drawn from.
#[derive(Clone, Default)]
pub struct WaveformsState {
    said: BTreeMap<String, (Weak<SoundSamples>, Waveform)>,
}

impl okami_ecs::Component for WaveformsState {}

/// Says each tab's `waveforms { clips }`: how every sound its scene's
/// animations start looks (the lowest and highest it gets, 200 times a
/// second), once it has loaded. Again whenever one comes or changes, all of
/// them: one no animation has now stays, for when it's put back. Each is
/// looked through only once. Not while playing (the world is the game's then).
#[derive(Ports, Default)]
pub struct Waveforms {
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<WaveformsState>)>>,
    #[input]
    pub animators: In<Query<(Animator,)>>,
    #[output]
    pub states: Out<Store<WaveformsState>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for Waveforms {
    fn process(&mut self, io: &Io) {
        if io.read(self.phase).away() {
            return;
        }
        let (tabs, edited_all, animators) = (io.read(self.tabs), io.read(self.edited), io.read(self.animators));
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let Some(root) = edited_all.get(&tab).and_then(|edited| edited.root) else { continue };
            let mut now: Option<WaveformsState> = None;
            for (_, (animator,)) in animators.view().in_scene(root) {
                for sound in animator.sounds() {
                    let Some(clip) = sound.clip.get() else { continue };
                    let said = &now.as_ref().or(state).map(|s| &s.said);
                    let known = said.and_then(|said| said.get(&sound.cue.clip));
                    if known.is_some_and(|(samples, _)| std::ptr::eq(samples.as_ptr(), Arc::as_ptr(&clip.samples))) {
                        continue;
                    }
                    let drawn = (Arc::downgrade(&clip.samples), waveform(&clip.samples));
                    now.get_or_insert_with(|| state.cloned().unwrap_or_default()).said.insert(sound.cue.clip.clone(), drawn);
                }
            }
            if let Some(now) = now {
                let clips = now.said.iter().map(|(path, (_, waveform))| (path.clone(), waveform.clone())).collect();
                io.write(self.events).push(TabEvent::new(id.clone(), SceneEvent::Waveforms { clips }));
                io.write(self.states).set(tab, now);
            }
        }
    }
}

/// How often a second a waveform says how high and low its sound gets, but
/// for a long one: never more than [`MOST`] times in all.
const PER_SECOND: f64 = 200.0;
const MOST: f64 = 30_000.0;

/// How `samples` look.
fn waveform(samples: &SoundSamples) -> Waveform {
    let frames = samples.frames();
    let parts = ((samples.seconds() * PER_SECOND).ceil().clamp(1.0, MOST) as usize).min(frames);
    let mut peaks = Vec::with_capacity(parts * 2);
    for part in 0..parts {
        let within = part * frames / parts..(part + 1) * frames / parts;
        let all = samples.channels().iter().flat_map(|channel| &channel[within.clone()]);
        let (low, high) = all.fold((f32::MAX, f32::MIN), |(low, high), &x| (low.min(x), high.max(x)));
        for x in [low, high] {
            // (Not a number: 0.)
            peaks.push((x.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8);
        }
    }
    Waveform { seconds: samples.seconds() as f32, peaks: base64::engine::general_purpose::STANDARD.encode(peaks) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waveform_is_the_lowest_and_highest_of_each_part() {
        // A second at 1000 Hz: 200 parts of 5 frames. One side is quiet.
        let mut loud = vec![0.0; 1000];
        (loud[0], loud[4], loud[5], loud[999]) = (1.0, -0.5, 2.0, -1.0);
        let drawn = waveform(&SoundSamples::new(1000, vec![loud, vec![0.0; 1000]]).unwrap());
        let peaks = base64::engine::general_purpose::STANDARD.decode(&drawn.peaks).unwrap();
        let peaks: Vec<i8> = peaks.into_iter().map(|b| b as i8).collect();
        assert_eq!((drawn.seconds, peaks.len()), (1.0, 400));
        assert_eq!((&peaks[..4], &peaks[398..]), (&[-64, 127, 0, 127][..], &[-127, 0][..]));
        // Shorter than a part, and an hour long.
        let parts = |frames| waveform(&SoundSamples::new(1000, vec![vec![0.0; frames]]).unwrap()).peaks.len() * 3 / 8;
        assert!(parts(2) <= 3 && parts(3_600_000) <= 30_001);
    }
}
