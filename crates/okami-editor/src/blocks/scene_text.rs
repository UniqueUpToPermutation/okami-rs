//! [`SceneText`]: the scene file's text, as a scene in the world.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use okami_block::{Block, In, Io, Out, Ports};
use okami_content::Importer;
use okami_visual::{RenderSceneGlobals, TimeFrom, View};
use okami_ecs::{
    Animator, AssetStore, ComponentRegistry, Despawn, DynamicStore, DynamicValue, Entity, Prefab, PrefabBackend, PrefabImporter, PrefabIndex,
    PrefabInstance, Query, Spawn, Store,
};
use okami_protocol::scene::{ComponentEdit, SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_sim::voxel::BrushOverride;
use okami_visual::Transform;
use okami_visual::okami_asset::{ContentPort, Resource, import::LoadContext};

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play, PlayPhase, commands_for, target_name};

/// A registry hands out a path's first asset: each text its own path.
static TEXTS: AtomicU64 = AtomicU64::new(0);

/// Each tab's scene text, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct SceneTextState {
    /// The scene's path in the content folder: its `#gen.out` names its
    /// own generators' outputs.
    path: Option<String>,
    text: Option<String>,
    /// The scene placed now, and its file's entity count.
    scene: Option<Resource<Prefab>>,
    entities: usize,
    generation: u64,
    /// The edited scene, as the last step left it.
    edited: Edited,
    /// The tab isn't visible: the edited scene's root is
    /// [`Disabled`](okami_ecs::Disabled), its view not drawn.
    hidden: bool,
    /// An edit's new scene, placed but not yet shown: `Disabled` until its
    /// entities have been in the world a step (its root has children, and
    /// had them the step before: what's made of them then, CSG meshes and
    /// the selection's marks, is there too), the view still on the old
    /// scene; then shown, and the old one goes the same step.
    showing: bool,
    /// The new scene's entities were there last step: shown this one.
    ready: bool,
    /// The scene on screen while `showing`: what the blocks are told is
    /// edited ([`Edited`]'s `pending` the new one).
    shown: Edited,
}

impl okami_ecs::Component for SceneTextState {}

impl SceneTextState {
    /// The edited scene, as the last step left it.
    pub fn edited(&self) -> Edited {
        self.edited
    }

    /// Whether an edit's new scene is being made, the old one still shown.
    pub fn swapping(&self) -> bool {
        self.showing
    }
}

/// Makes each tab's text (`scene`) a scene asset of its own, read
/// as the content importer reads the file, and places it in the world with
/// a [`PrefabInstance`] on a root entity of its own: database store expands it, as
/// the game's scenes are (nested scenes too, once content has loaded
/// them), each entity knowing its place in the file (`PrefabIndex`). A new
/// text makes a new root (the old one despawned the same step); a text that
/// doesn't load isn't placed (the last good one stays): says `loaded`, or
/// the error. The same text again changes nothing. The root gets the
/// scene's globals, and the tab's camera shows it; while the tab is
/// hidden (`visible`) the root is `Disabled`. `close` takes it away.
///
/// An edit of components only (`components`: Properties, a gizmo's drag,
/// undo) makes no new scene: each is put on the entity it's of, and what's
/// drawn of it changes as a game's would (`emplace`). What can't be done
/// so is the text placed anew, as above.
///
/// On ▶, and when the play stops, it makes the played tab's scene again
/// from the text (the play's world is thrown away); texts that come while
/// playing wait until then.
#[derive(Ports)]
pub struct SceneText {
    load: LoadContext,
    clear_color: glam::Vec4,
    /// Scenes placed before, their roots despawned (or about to be): their
    /// data in the world goes once the roots have. One an edit replaced
    /// waits until its tab shows the new one (the tab: `Some`).
    retired: VecDeque<(Resource<Prefab>, Option<Entity>)>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<SceneTextState>)>>,
    /// The roots: entities placing a scene.
    #[input]
    pub roots: In<Query<(PrefabInstance,)>>,
    /// Whose roots have their entities (an edit's scene is shown then).
    #[input]
    pub children: In<Query<(okami_ecs::Children,)>>,
    /// Where each entity is in the file (an edited component's).
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub animators: In<Query<(Animator,)>>,
    #[input]
    pub overrides: In<Query<(BrushOverride,)>>,
    #[output]
    pub states: Out<Store<SceneTextState>>,
    /// Components edited.
    #[output]
    pub components: Out<DynamicStore>,
    /// Edited `Transform`s: typed, so their worlds are right the same step.
    #[output]
    pub moves: Out<Store<Transform>>,
    /// Animators, with an edited component as what isn't animated of it.
    #[output]
    pub rebased: Out<Store<Animator>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub prefabs: Out<Store<PrefabInstance>>,
    /// The root's globals: it's the edited scene's root (docs/design/scene-forest.md).
    #[output]
    pub globals: Out<Store<RenderSceneGlobals>>,
    /// The tab's camera, outside every scene: shown the edited one.
    #[output]
    pub shows: Out<Store<View>>,
    #[output]
    pub disabled: Out<Store<okami_ecs::Disabled>>,
    /// The root's, unless it's to be played.
    #[output]
    pub editing: Out<Store<okami_ecs::Editing>>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub backends: Out<AssetStore<PrefabBackend>>,
    #[output(provides = EDITED)]
    pub edited_out: Out<PerTab<Edited>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl SceneText {
    pub fn new(load: LoadContext, clear_color: glam::Vec4) -> Self {
        Self {
            load,
            clear_color,
            retired: VecDeque::new(),
            commands: In::default(),
            phase: In::default(),
            tabs: In::default(),
            roots: In::default(),
            children: In::default(),
            indices: In::default(),
            animators: In::default(),
            overrides: In::default(),
            states: Out::default(),
            components: Out::default(),
            moves: Out::default(),
            rebased: Out::default(),
            spawn: Out::default(),
            prefabs: Out::default(),
            globals: Out::default(),
            shows: Out::default(),
            disabled: Out::default(),
            editing: Out::default(),
            despawn: Out::default(),
            backends: Out::default(),
            edited_out: Out::default(),
            events: Out::default(),
        }
    }

    /// `text` read as the content importer reads a scene file (at `path`):
    /// its front end and its entities' data.
    fn read(&self, path: Option<&str>, text: &str) -> Result<(Prefab, okami_ecs::DynamicDelta), String> {
        let load = || PrefabImporter::load(text.as_bytes(), &self.load);
        let loaded = match path {
            Some(path) => self.load.within(path, load),
            None => load(),
        };
        loaded.map_err(|err| err.to_string())
    }

    /// Put `edits` on the entities they're of, in the scene on screen.
    /// `false`, and nothing done, if that isn't the same as the text placed
    /// anew: one taken away; a prefab placed (its entities are there
    /// already); a grid or a brush's override (brushes made them); a value
    /// that doesn't load (placing the text says what's wrong).
    fn emplace(&self, io: &Io, state: &SceneTextState, edits: &[ComponentEdit]) -> bool {
        if state.showing || state.edited.root.is_none() {
            return false; // its entities aren't there yet
        }
        let (indices, animators, overrides) = (io.read(self.indices), io.read(self.animators), io.read(self.overrides));
        let (animators, overrides) = (animators.view(), overrides.view());
        let registry = ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
        let mut values: Vec<(Entity, Box<dyn DynamicValue>)> = Vec::new();
        let mut rebased: Vec<(Entity, Animator)> = Vec::new();
        for ComponentEdit { entity, component, value } in edits {
            let (Some(value), Some(make)) = (value, registry.maker(component)) else { return false };
            let Some(entity) = state.edited.entity(&indices, *entity) else { return false };
            if matches!(component.as_str(), "PrefabInstance" | "BrushOverride")
                || registry.generates(component)
                || overrides.get(entity).is_some()
            {
                return false;
            }
            let Ok(table) = toml::from_str::<toml::Table>(value) else { return false };
            let made = self.load.reenter(state.path.as_deref(), || make(toml::Value::Table(table.clone())));
            let Ok(mut made) = made else { return false };
            made.map_entities_in(&mut |e| match e.generation() {
                0 => state.edited.entity(&indices, e.index() as usize).unwrap_or(e),
                _ => e,
            });
            // Animated: `playhead` makes it, from what the file has.
            let Some((at, (animator,))) = animators.iter().find(|(_, (a,))| a.animates(entity, component)) else {
                values.push((entity, made));
                continue;
            };
            if indices.view().get(at).map(|(i,)| i.instance) != state.edited.root {
                return false; // a placed prefab's own, from where it's placed
            }
            let known = rebased.iter().position(|(e, _)| *e == at);
            let from = known.map_or(animator, |i| &rebased[i].1);
            let Some(new) = from.with_base(entity, component, table) else { return false };
            match known {
                Some(i) => rebased[i].1 = new,
                None => rebased.push((at, new)),
            }
        }
        let (mut components, mut moves, mut animators) = (io.write(self.components), io.write(self.moves), io.write(self.rebased));
        for (entity, value) in values {
            match value.as_any().downcast_ref::<Transform>() {
                Some(transform) => moves.set(entity, *transform),
                None => components.set(entity, value),
            }
        }
        rebased.into_iter().for_each(|(entity, animator)| animators.set(entity, animator));
        true
    }

    /// Place `text`'s scene for the tab `(tab, id)`: a new root, the old one
    /// away. `played`: for Play, so not marked as edited. `edit`: an edit's, swapped in without a frame of neither (see
    /// [`SceneTextState::showing`]) when there's an old one shown.
    fn place(&mut self, io: &Io, (tab, id): (Entity, &str), state: &mut SceneTextState, text: &str, played: bool, edit: bool) -> Result<usize, String> {
        let (front, data) = self.read(state.path.as_deref(), text)?;
        let n = TEXTS.fetch_add(1, Ordering::Relaxed);
        let path = format!("editor:scene/{n}");
        let entities = front.entities.len();
        let scene = okami_visual::okami_asset::registry().insert(&ContentPort::made_in_code(|_| {}), &path, front, data.clone());
        io.write(self.backends).set(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
        let root = io.write(self.spawn).spawn();
        io.write(self.prefabs).set(root, PrefabInstance::new(scene.clone()));
        if !played {
            io.write(self.editing).set(root, okami_ecs::Editing);
        }
        // Looked at: its materials and particles play by the renderer's clock.
        // Played: by its own time, which the sim keeps.
        let time_from = if played { TimeFrom::Scene } else { TimeFrom::Renderer };
        io.write(self.globals).set(root, RenderSceneGlobals { time: 0.0, time_from, clear_color: self.clear_color });
        // An edit's, over one shown: hidden a step, the old shown meanwhile.
        let swap = edit && !state.hidden && (state.edited.root.is_some() || state.showing);
        if swap && !state.showing {
            state.shown = state.edited; // the one on screen, till the new one is
        }
        state.showing = swap;
        state.ready = false;
        if swap {
            io.write(self.disabled).set(root, okami_ecs::Disabled {});
        } else {
            io.write(self.shows).set(tab, View { target: target_name(id), shows: Some(root) });
        }
        // The tab draws from now on (`Disabled` till it had a scene).
        io.write(self.disabled).remove(tab);
        if state.hidden {
            io.write(self.disabled).set(root, okami_ecs::Disabled {});
        }
        if let Some(old) = state.scene.replace(scene) {
            self.retired.push_back((old, swap.then_some(tab)));
        }
        state.entities = entities;
        state.generation += 1;
        Ok(entities)
    }
}

#[okami_block::block]
impl Block for SceneText {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, roots) = (io.read(self.commands), io.read(self.tabs), io.read(self.roots));
        let roots = roots.view();
        let mut edited_out = PerTab::new();
        let mut events = Vec::new();
        // Tabs whose edit's scene isn't shown yet: their old ones stay.
        let mut showing: Vec<Entity> = Vec::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let event = |event| TabEvent::new(id.clone(), event);
            let (mut closed, mut placed) = (false, false);
            for command in commands_for(&commands, id) {
                let (text, path, edits) = match command {
                    SceneCommand::Scene { text, path } => (text, path.as_ref(), None),
                    SceneCommand::Components { text, components } => (text, None, Some(components)),
                    SceneCommand::Open { path } => {
                        state.path = path.clone();
                        continue;
                    }
                    SceneCommand::Close => {
                        closed = true;
                        continue;
                    }
                    SceneCommand::Visible { on } => {
                        state.hidden = !on;
                        if let Some(root) = state.edited.root {
                            match on {
                                true => io.write(self.disabled).remove(root),
                                false => io.write(self.disabled).set(root, okami_ecs::Disabled {}),
                            }
                        }
                        continue;
                    }
                    _ => continue,
                };
                // Another file: its own generators' outputs, and made anew.
                if let Some(path) = path
                    && state.path.as_ref() != Some(path)
                {
                    state.path = Some(path.clone());
                    state.text = None;
                }
                if state.text.as_deref() == Some(text.as_str()) {
                    events.push(event(SceneEvent::Loaded { entities: state.entities }));
                    continue;
                }
                if phase.playing() {
                    // Kept for when the play stops (edits are locked meanwhile).
                    match self.read(state.path.as_deref(), text) {
                        Ok((front, _)) => {
                            state.text = Some(text.clone());
                            events.push(event(SceneEvent::Loaded { entities: front.entities.len() }));
                        }
                        Err(message) => events.push(event(SceneEvent::Error { message })),
                    }
                    continue;
                }
                if let Some(edits) = edits
                    && !placed
                    && self.emplace(io, &state, edits)
                {
                    state.text = Some(text.clone());
                    events.push(event(SceneEvent::Loaded { entities: state.entities }));
                    continue;
                }
                match self.place(io, (tab, id), &mut state, text, false, true) {
                    Ok(entities) => {
                        placed = true;
                        state.text = Some(text.clone());
                        events.push(event(SceneEvent::Loaded { entities }));
                    }
                    Err(message) => events.push(event(SceneEvent::Error { message })),
                }
            }
            if closed {
                // Its scene goes with it (its entity: `tabs`').
                if let Some(old) = state.scene.take() {
                    self.retired.push_back((old, None));
                }
                continue;
            }
            // Made again: on ▶ (what plays is the file's), and once the play stops.
            if matches!(phase, PlayPhase::Starting | PlayPhase::Stopped)
                && let Some(text) = state.text.clone()
                && let Err(message) = self.place(io, (tab, id), &mut state, &text, phase == PlayPhase::Starting, false)
            {
                events.push(event(SceneEvent::Error { message }));
            }
            let root = state.scene.as_ref().and_then(|scene| roots.iter().find(|(_, (p,))| &p.prefab == scene).map(|(e, _)| e));
            // An edit's scene, a step on: shown, and the old ones go (below).
            let expanded = |root: Entity| state.entities == 0 || io.read(self.children).view().get(root).is_some();
            let built = root.filter(|&r| expanded(r));
            if state.showing && built.is_some() && !state.ready {
                state.ready = true; // shown next step, its marks and meshes made
            } else if state.showing
                && let Some(root) = built
            {
                state.showing = false;
                io.write(self.shows).set(tab, View { target: target_name(id), shows: Some(root) });
                if !state.hidden {
                    io.write(self.disabled).remove(root);
                }
            }
            if state.showing {
                showing.push(tab);
            }
            state.edited = Edited { root, entities: state.entities, generation: state.generation, pending: None };
            // The blocks are told the scene on screen (and the one coming).
            let told = match state.showing {
                true => Edited { pending: root.map(|r| (r, state.entities)), ..state.shown },
                false => state.edited,
            };
            edited_out.insert(tab, told);
            io.write(self.states).set(tab, state);
        }
        io.write(self.events).extend(events);
        *io.write(self.edited_out) = edited_out;

        // The roots of scenes placed before: despawned, then their data.
        let mut despawn = io.write(self.despawn);
        let mut backends = io.write(self.backends);
        let mut kept = VecDeque::new();
        for (old, tab) in self.retired.drain(..) {
            if tab.is_some_and(|tab| showing.contains(&tab)) {
                kept.push_back((old, tab)); // still drawn: its tab's new scene isn't
                continue;
            }
            let placed: Vec<_> = roots.iter().filter(|(_, (p,))| p.prefab == old).map(|(e, _)| e).collect();
            if placed.is_empty() {
                backends.remove(old.key());
            } else {
                placed.into_iter().for_each(|e| despawn.despawn(e));
                kept.push_back((old, None));
            }
        }
        self.retired = kept;
    }
}
