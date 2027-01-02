//! [`Playhead`]: the scene as the timeline's playhead shows it.

use okami_animation::Layer;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Animator, Changed, DynamicStore, Entity, Parent, Query, Store, World};
use okami_protocol::scene::{SceneCommand, ShownLayer, TabCommand};
use okami_sim::{KinematicBody, LAID, LaidOut, Moment, Rehearsal, TREE_VALUES, TreePlayer};
use okami_visual::{Transform, glam::Mat4};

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
    /// The animation it's in (`None`: every one).
    pub fn animation(&self) -> Option<&str> {
        self.animation.as_deref()
    }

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
/// skipped. Characters' clips are laid on them, and how each got there is worked out from the
/// animation's start ([`LAID`]), so that one that walks by its tree stands in the stride it will be
/// in. Nothing while playing. Its state a [`PlayheadState`] on the tab.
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
    /// The characters with trees.
    #[input]
    pub characters: In<Query<(TreePlayer,)>>,
    #[output]
    pub states: Out<Store<PlayheadState>>,
    /// As last worked out, until it's due again.
    #[output(provides = LAID)]
    pub laid: Out<LaidOut>,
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
        let characters = io.read(self.characters);
        let characters = characters.view();
        let mut laid = io.write(self.laid);
        laid.each.retain(|&e, _| transforms.world().is_some_and(|w| w.contains(e)));
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let ours = |e| in_scene(&parents, e, edited.root);
            let mut due = false;
            for command in commands_for(&commands, id) {
                match command {
                    SceneCommand::Time { seconds, animation, .. } => {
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
            if phase.playing() && phase != super::PlayPhase::Stopped {
                continue; // the game's from here
            }
            due |= changed.set().iter().any(|&e| ours(e));
            if !due {
                continue;
            }
            let (mut values, mut moves) = (io.write(self.values), io.write(self.moves));
            laid.each.retain(|&e, _| !ours(e));
            laid.rehearsed.retain(|&e, _| !ours(e));
            if let (None, Some(world)) = (&shown.shown, transforms.world()) {
                let view = animators.view();
                let animators: Vec<&Animator> = view.iter().filter(|&(e, _)| ours(e)).map(|(_, (a,))| a).collect();
                for (character, _) in characters.iter().filter(|&(e, _)| ours(e)) {
                    if let Some(went) = rehearse(world, &animators, character, &shown) {
                        laid.rehearsed.insert(character, went);
                    }
                }
            }
            for (_, (animator,)) in animators.view().iter().filter(|&(e, _)| ours(e)) {
                let layers = match &shown.shown {
                    Some(layers) => layers
                        .iter()
                        .filter(|l| l.time.is_finite() && l.weight.is_finite())
                        .filter_map(|l| {
                            Some(Layer { clip: animator.animation_index(&l.animation)?, time: l.time, weight: l.weight.clamp(0.0, 1.0) })
                        })
                        .collect(),
                    None => animator.layers_at(shown.time, shown.animation.as_deref()),
                };
                laid.lay(animator, &layers);
                let placed: Vec<_> = (animator.moved(&layers))
                    .filter(|&e| transforms.world().is_some_and(|w| w.get::<KinematicBody>(e).is_some()))
                    .filter_map(|e| Some((e, stands(animator, e, &layers, true)?)))
                    .collect();
                // Kept near what's shown: a spin fading out doesn't jump.
                let found: Vec<_> = match &shown.shown {
                    Some(_) => animator.values_of_near(layers, |e| transforms.get(e).map(|(t,)| t.rotation)).collect(),
                    None => animator.values_of(layers).collect(),
                };
                for (target, value) in found {
                    // Transforms typed: `propagate transforms` takes them, no lag.
                    match value.as_any().downcast_ref::<Transform>() {
                        Some(transform) => moves.set(target, *transform),
                        None => values.set(target, value),
                    }
                }
                placed.into_iter().for_each(|(body, place)| moves.set(body, place));
            }
        }
    }
}

/// How finely a character's way is gone through, in moments a second, and for how many at most.
const A_SECOND: f32 = 30.0;
const MOST: f32 = 3600.0;

/// Where `animator` has `entity` in `layers`; a `body` comes from where the file has it, as it will from
/// where the game does.
fn stands(animator: &Animator, entity: Entity, layers: &[Layer], body: bool) -> Option<Transform> {
    match body {
        true => animator.keyed(entity, layers, &animator.transform(entity, &[])?),
        false => animator.transform(entity, layers),
    }
}

/// How `character` goes from the start of what's played to the playhead. `None`: nothing moves it, nor
/// tells its tree anything.
fn rehearse(world: &World, animators: &[&Animator], character: Entity, shown: &PlayheadState) -> Option<Rehearsal> {
    let at = |time: f32| -> Vec<Vec<Layer>> { animators.iter().map(|a| a.layers_at(time, shown.animation())).collect() };
    let now = at(shown.time);
    // What it's under, each with the animator that moves it.
    let up = std::iter::successors(Some(character), |&e| world.get::<Parent>(e).map(|p| p.get()));
    let chain: Vec<(Entity, Option<usize>)> =
        up.map(|e| (e, (0..animators.len()).find(|&a| animators[a].moved(&now[a]).any(|moved| moved == e)))).collect();
    let told = |layers: &[Vec<Layer>]| -> Vec<_> {
        let fields = animators.iter().zip(layers).flat_map(|(a, layers)| a.fields(TREE_VALUES, layers));
        fields.filter(|(e, ..)| chain.iter().any(|(c, _)| c == e)).map(|(_, name, value)| (name.to_owned(), value)).collect()
    };
    if chain.iter().all(|(_, by)| by.is_none()) && told(&now).is_empty() {
        return None;
    }
    let steps = (shown.time * A_SECOND).ceil().clamp(1.0, MOST);
    let dt = shown.time / steps;
    let moments = (0..=steps as u32).map(|i| {
        let layers = at(i as f32 * dt);
        let place = chain.iter().fold(Mat4::IDENTITY, |below, &(e, by)| {
            let moved = by.and_then(|a| stands(animators[a], e, &layers[a], world.get::<KinematicBody>(e).is_some()));
            moved.or_else(|| world.get::<Transform>(e).copied()).unwrap_or_default().to_matrix() * below
        });
        let (_, facing, at) = place.to_scale_rotation_translation();
        Moment { at, facing, values: told(&layers) }
    });
    Some(Rehearsal { dt, moments: moments.collect() })
}
