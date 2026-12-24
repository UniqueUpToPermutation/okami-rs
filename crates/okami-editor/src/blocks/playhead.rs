//! [`Playhead`]: the scene as the timeline's playhead shows it.

use okami_animation::Layer;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Animator, Changed, DynamicStore, Parent, Query, Store};
use okami_protocol::scene::{SceneCommand, ShownLayer, TabCommand};
use okami_visual::Transform;

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play, commands_for, in_scene};

/// Each tab's playhead, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct PlayheadState {
    time: f32,
    animation: Option<String>,
    shown: Option<Vec<ShownLayer>>,
}

impl okami_ecs::Component for PlayheadState {}

impl PlayheadState {
    /// The playhead, in seconds.
    pub fn time(&self) -> f32 {
        self.time
    }
}

/// Every animated component of each tab's scene as its tracks make it at the timeline's
/// playhead (`time`: seconds in an animation, or every animation's), or
/// as a state machine's preview shows them (`layers`: those animations
/// blended, until the playhead is set again); nested scenes' too (their
/// animations by the same names). Applied again only when something
/// changes (the playhead, the layers, a scene's tracks come or go), so a
/// drag on an animated entity holds. A value a component refuses is
/// skipped. Nothing while playing. Its state a [`PlayheadState`] on the tab.
#[derive(Ports, Default)]
pub struct Playhead {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<PlayheadState>)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub animators: In<Query<(Animator,)>>,
    #[input]
    pub animators_changed: In<Changed<Animator>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[output]
    pub states: Out<Store<PlayheadState>>,
    #[output]
    pub values: Out<DynamicStore>,
    #[output]
    pub moves: Out<Store<Transform>>,
}

#[okami_block::block]
impl Block for Playhead {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, edited_all, parents) = (io.read(self.commands), io.read(self.tabs), io.read(self.edited), io.read(self.parents));
        let changed = io.read(self.animators_changed);
        let (animators, transforms) = (io.read(self.animators), io.read(self.transforms));
        let transforms = transforms.view();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            // The scene on screen, and an edit's coming one (posed before it's shown).
            let pending = edited.pending.map(|(r, _)| r);
            let ours = |e| in_scene(&parents, e, edited.root) || (pending.is_some() && in_scene(&parents, e, pending));
            let mut due = false;
            for command in commands_for(&commands, id) {
                match command {
                    SceneCommand::Time { seconds, animation } => {
                        let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
                        if state.time != seconds || state.animation != *animation || state.shown.is_some() {
                            state.time = seconds;
                            state.animation = animation.clone();
                            state.shown = None;
                            due = true;
                        }
                    }
                    SceneCommand::Layers { layers } if state.shown.as_ref() != Some(layers) => {
                        state.shown = Some(layers.clone());
                        due = true;
                    }
                    _ => {}
                }
            }
            let shown = state.clone();
            io.write(self.states).set(tab, state);
            if phase.playing() {
                continue; // the game's from here
            }
            due |= changed.set().iter().any(|&e| ours(e));
            if !due {
                continue;
            }
            let (mut values, mut moves) = (io.write(self.values), io.write(self.moves));
            for (_, (animator,)) in animators.view().iter().filter(|&(e, _)| ours(e)) {
                let found: Vec<_> = match &shown.shown {
                    Some(layers) => {
                        let layers = layers
                            .iter()
                            .filter(|l| l.time.is_finite() && l.weight.is_finite())
                            .filter_map(|l| {
                                Some(Layer { clip: animator.animation_index(&l.animation)?, time: l.time, weight: l.weight.clamp(0.0, 1.0) })
                            })
                            .collect();
                        // Kept near what's shown: a spin fading out doesn't jump.
                        animator.values_of_near(layers, |e| transforms.get(e).map(|(t,)| t.rotation)).collect()
                    }
                    None => animator.values_at(shown.time, shown.animation.as_deref()).collect(),
                };
                for (target, value) in found {
                    let Ok(value) = value else { continue };
                    // Transforms typed: `propagate transforms` takes them, no lag.
                    match value.as_any().downcast_ref::<Transform>() {
                        Some(transform) => moves.set(target, *transform),
                        None => values.set(target, value),
                    }
                }
            }
        }
    }
}
