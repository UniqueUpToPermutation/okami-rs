//! [`Playhead`]: the scene as the timeline's playhead shows it.

use okami_animation::Layer;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Animator, Changed, DynamicStore, Query, Store};
use okami_protocol::scene::{SceneCommand, ShownLayer};
use okami_visual::Transform;

use super::{COMMANDS, PLAY_PHASE, PlayPhase};

/// Every animated component as its tracks make it at the timeline's
/// playhead (`time`: seconds in an animation, or every animation's), or
/// as a state machine's preview shows them (`layers`: those animations
/// blended, until the playhead is set again); nested scenes' too (their
/// animations by the same names). Applied again only when something
/// changes (the playhead, the layers, a scene's tracks come or go), so a
/// drag on an animated entity holds. A value a component refuses is
/// skipped. Nothing while playing.
#[derive(Ports, Default)]
pub struct Playhead {
    time: f32,
    animation: Option<String>,
    shown: Option<Vec<ShownLayer>>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input]
    pub animators: In<Query<(Animator,)>>,
    #[input]
    pub animators_changed: In<Changed<Animator>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[output]
    pub values: Out<DynamicStore>,
    #[output]
    pub moves: Out<Store<Transform>>,
}

impl Playhead {
    /// The playhead, in seconds.
    pub fn time(&self) -> f32 {
        self.time
    }
}

#[okami_block::block]
impl Block for Playhead {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        let mut due = false;
        for command in io.read(self.commands).iter() {
            match command {
                SceneCommand::Time { seconds, animation } => {
                    let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
                    if self.time != seconds || self.animation != *animation || self.shown.is_some() {
                        self.time = seconds;
                        self.animation = animation.clone();
                        self.shown = None;
                        due = true;
                    }
                }
                SceneCommand::Layers { layers } if self.shown.as_ref() != Some(layers) => {
                    self.shown = Some(layers.clone());
                    due = true;
                }
                _ => {}
            }
        }
        if matches!(phase, PlayPhase::Starting | PlayPhase::Handing) {
            return; // the game's from here
        }
        let changed = io.read(self.animators_changed);
        due |= !changed.set().is_empty();
        if !due {
            return;
        }
        let (animators, transforms) = (io.read(self.animators), io.read(self.transforms));
        let transforms = transforms.view();
        let (mut values, mut moves) = (io.write(self.values), io.write(self.moves));
        for (_, (animator,)) in animators.view().iter() {
            let found: Vec<_> = match &self.shown {
                Some(shown) => {
                    let layers = shown
                        .iter()
                        .filter(|l| l.time.is_finite() && l.weight.is_finite())
                        .filter_map(|l| {
                            Some(Layer { clip: animator.animation_index(&l.animation)?, time: l.time, weight: l.weight.clamp(0.0, 1.0) })
                        })
                        .collect();
                    // Kept near what's shown: a spin fading out doesn't jump.
                    animator.values_of_near(layers, |e| transforms.get(e).map(|(t,)| t.rotation)).collect()
                }
                None => animator.values_at(self.time, self.animation.as_deref()).collect(),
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
