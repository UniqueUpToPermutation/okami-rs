//! [`ApplyEdits`]: the one block that changes what the edited scene is.

use okami_visual::TextureCollection;
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{
    Animator, AssetStore, Behaviour, ComponentRegistry, Despawn, Disabled, DynamicDelta, DynamicStore, DynamicValue, Editing, Entity, Name, Parent,
    Prefab, PrefabBackend, PrefabImporter, PrefabIndex, PrefabInstance, Query, Spawn, Store,
};
use okami_protocol::scene::{SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_geometry::Points;
use okami_sim::brush::{BrushMade, Ground, ID, PointBrushes, PrefabBrush};
use okami_visual::okami_asset::{ContentPort, Resource, import::LoadContext};
use okami_visual::{RenderSceneGlobals, TimeFrom, Transform, terrain::Terrain};

use super::{
    COMMANDS, EDITED, Edited, EditorTab, MADE_AGAIN, MadeAgain, PLAY_PHASE, PerTab, Play, PlayPhase, PlayheadState, SCENE_READ, SCENE_SAID, SceneRead, SceneSaid,
    SculptState, StrokeDone, ToolEditsState, commands_for, component_texts, made_entity, SHOWN, TEXTURES_SET,
};
use crate::scene::{Authored, Change, EditHistory, NewEntity, SceneDiff, SceneId, SceneModel, csg, file, points, tools, unique_name, wire};

/// The entity playing the scene's animations, which is none of the file's:
/// its place, past every [`SceneId`].
const ANIMATIONS: u32 = u32::MAX;

/// The tools' steps, past VS Code's (and whole as a JavaScript number).
const TOOL_STEPS: u64 = 1 << 52;
/// The strokes', past those.
const STROKE_STEPS: u64 = TOOL_STEPS + (1 << 50);
/// Those of the camera looked through, moved: one per gesture.
const LOOK_STEPS: u64 = TOOL_STEPS + (1 << 51);

/// A registry hands out a path's first asset: each play its own path.
static PLAYS: AtomicU64 = AtomicU64::new(0);

/// Each tab's scene, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct EditedSceneState {
    /// The scene's path in the content folder: its `#gen.out` names its
    /// own generators' outputs.
    path: Option<String>,
    /// The scene as its file would say it.
    scene: Arc<SceneModel>,
    /// The state of it the world has.
    placed: Arc<SceneModel>,
    history: Arc<EditHistory>,
    /// There's a scene (read from its file, or a text given).
    open: bool,
    /// It's edited here, and VS Code told what it is; not a text VS Code
    /// has and sends whole (`scene`).
    ours: bool,
    /// Which of the tab's roots it shows: its scene's, or the play's.
    generation: u64,
    /// The roots made: the next one's generation.
    made: u64,
    /// While the tab plays, its scene's own root's: left as it is, not
    /// drawn, until the play stops.
    aside: Option<u64>,
    /// The scene changed while the world was the play's: it's to follow.
    behind: bool,
    /// The components naming what a generator made again since: to be set again.
    stale: BTreeMap<SceneId, BTreeSet<String>>,
    edited: Edited,
    /// The tools' edits done ([`ToolEditsState::count`]).
    tools: u64,
    /// The strokes sculpted taken ([`SculptState::count`]).
    strokes: u64,
    /// The tab isn't visible: the scene's root is [`Disabled`], its view not drawn.
    hidden: bool,
}

impl okami_ecs::Component for EditedSceneState {}

impl EditedSceneState {
    /// The edited scene, as the last step left it.
    pub fn edited(&self) -> Edited {
        self.edited
    }

    /// Its path in the content folder and what it is, if it has both.
    pub(super) fn open(&self) -> Option<(&String, &Arc<SceneModel>)> {
        self.path.as_ref().filter(|_| self.open).map(|path| (path, &self.scene))
    }

    /// What it is, as its file would say it.
    pub fn scene(&self) -> &SceneModel {
        &self.scene
    }
}

/// The tabs: their scenes, what the tools did in them, their playheads.
pub type SceneTabs = Query<(EditorTab, Option<EditedSceneState>, Option<ToolEditsState>, Option<PlayheadState>, Option<SculptState>)>;

/// On a tab's scene's root: whose, and which one of the tab's (another is
/// made when a scene is opened, and for Play).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditedRoot {
    pub tab: Entity,
    pub generation: u64,
}

impl okami_ecs::Component for EditedRoot {}

/// Keeps each tab's scene (docs/design/scene-session.md): what its file
/// would say ([`SceneModel`]), and the same in the world. Everything that
/// changes it comes here (`edit`, `undo`, `redo`, a file read by `scene
/// files`), is done to the model, checked by the game's own loader
/// ([`PrefabImporter::load_table`]: refused if the file wouldn't load), and
/// then only what differs from what the world has is put there. Opening a
/// scene is the same, from a world with nothing of it.
///
/// The scene's root is an entity of the editor's, above the file's top
/// ones: a game makes a file's only top entity the root itself, which a
/// second one added would then be under. Each entity knows which of the
/// scene's it is by its [`PrefabIndex`]: its [`SceneId`].
///
/// An entity whose `PrefabInstance`, `BrushOverride` or generating component
/// changed is made again, with what's under it: those have made entities. An
/// override losing a component of its own too: its brush gives it its own
/// again (the grid's keeper sees an override come). One set on it is put
/// there, and is the brush's no longer ([`BrushMade::written`]).
///
/// On ▶ the game gets the scene placed as it places one (a
/// [`PrefabInstance`], its own top entity the root if it has one), and the
/// edited one stands aside: in the world as it is, not drawn, left out of the
/// play as another tab's is. On ■ it's shown again, the same entities, and the
/// play's root goes. Edits while playing are refused.
#[derive(Ports)]
pub struct ApplyEdits {
    load: LoadContext,
    clear_color: glam::Vec4,
    /// Scenes played: their data in the world goes once their roots have.
    played: VecDeque<Resource<Prefab>>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    /// Scenes read from their files this step.
    #[input(requests = SCENE_READ)]
    pub read: In<PerTab<SceneRead>>,
    /// Assets made again by generators that read a scene being edited.
    #[input(requests = MADE_AGAIN)]
    pub made_again: In<Vec<MadeAgain>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<SceneTabs>,
    #[input]
    pub roots: In<Query<(EditedRoot, Option<PrefabInstance>)>>,
    /// Which of the scene's each entity is.
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    /// What brushes made: one a tool moved gets an override.
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    #[output]
    pub states: Out<Store<EditedSceneState>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub components: Out<DynamicStore>,
    /// Edited `Transform`s: typed, so their worlds are right the same step.
    #[output]
    pub moves: Out<Store<Transform>>,
    #[output]
    pub names: Out<Store<Name>>,
    #[output]
    pub parents: Out<Store<Parent>>,
    #[output]
    pub places: Out<Store<PrefabIndex>>,
    #[output]
    pub animators: Out<Store<Animator>>,
    #[output]
    pub behaviours: Out<Store<Behaviour>>,
    /// An override given a component its brush had written.
    #[output]
    pub marks: Out<Store<BrushMade>>,
    #[output]
    pub root_marks: Out<Store<EditedRoot>>,
    /// A played scene, placed.
    #[output]
    pub prefabs: Out<Store<PrefabInstance>>,
    #[output]
    pub backends: Out<AssetStore<PrefabBackend>>,
    /// The root's globals: it's the edited scene's root (docs/design/scene-forest.md).
    #[output]
    pub globals: Out<Store<RenderSceneGlobals>>,
    /// The roots the tabs show from this step on: `pane cameras` has their
    /// cameras, outside every scene, show them.
    #[output(provides = SHOWN)]
    pub shows: Out<PerTab<Entity>>,
    #[output]
    pub disabled: Out<Store<Disabled>>,
    /// The root's, unless it's to be played.
    #[output]
    pub editing: Out<Store<Editing>>,
    #[output(provides = EDITED)]
    pub edited_out: Out<PerTab<Edited>>,
    /// The scenes as they are now, for `save scene` and `describe scene`.
    #[output(provides = SCENE_SAID)]
    pub said: Out<PerTab<SceneSaid>>,
    #[output(provides = TEXTURES_SET)]
    pub textures: Out<Vec<Entity>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl ApplyEdits {
    pub fn new(load: LoadContext, clear_color: glam::Vec4) -> Self {
        Self {
            load,
            clear_color,
            played: VecDeque::new(),
            commands: In::default(),
            read: In::default(),
            made_again: In::default(),
            phase: In::default(),
            tabs: In::default(),
            roots: In::default(),
            indices: In::default(),
            mades: In::default(),
            states: Out::default(),
            spawn: Out::default(),
            despawn: Out::default(),
            components: Out::default(),
            moves: Out::default(),
            names: Out::default(),
            parents: Out::default(),
            places: Out::default(),
            animators: Out::default(),
            behaviours: Out::default(),
            marks: Out::default(),
            root_marks: Out::default(),
            prefabs: Out::default(),
            backends: Out::default(),
            globals: Out::default(),
            shows: Out::default(),
            disabled: Out::default(),
            editing: Out::default(),
            edited_out: Out::default(),
            said: Out::default(),
            textures: Out::default(),
            events: Out::default(),
        }
    }

    /// `scene` as the game would load it, or why it wouldn't: its front end
    /// and its entities' data, in the scene's order.
    fn check(&self, path: Option<&str>, scene: &SceneModel) -> Result<(Prefab, DynamicDelta), String> {
        let load = || PrefabImporter::load_table(scene.to_table(), &self.load);
        let loaded = match path {
            Some(path) => self.load.within(path, load),
            None => load(),
        };
        loaded.map_err(|err| err.to_string())
    }

    /// Do `edit` to the tab's scene, if what it makes would load.
    fn edit(
        &self,
        state: &mut EditedSceneState,
        checked: &mut Option<(Prefab, DynamicDelta)>,
        edit: impl FnOnce(&mut SceneModel, &mut EditHistory) -> Result<(), String>,
    ) -> Result<(), String> {
        let (mut scene, mut history) = ((*state.scene).clone(), (*state.history).clone());
        edit(&mut scene, &mut history)?;
        *checked = Some(self.check(state.path.as_deref(), &scene)?);
        (state.scene, state.history) = (Arc::new(scene), Arc::new(history));
        Ok(())
    }

    /// Take what the tools did last step as an edit. The world has the
    /// values they set already.
    fn take_tools(&self, io: &Io, state: &mut EditedSceneState, checked: &mut Option<(Prefab, DynamicDelta)>, events: &[SceneEvent], at: &tools::At) -> Result<(), String> {
        let (indices, mades) = (io.read(self.indices), io.read(self.mades));
        // (Of a text of VS Code's: it writes the rest there itself.)
        let (mut there, mut rest) = (Vec::new(), Vec::new());
        for event in events {
            if state.ours {
                if let Some(keyed) = tools::keys(&state.scene, event, at) {
                    rest.extend(keyed);
                    continue;
                }
                rest.extend(tools::gone(&state.scene, event));
                // What a point made: the point is moved.
                if let SceneEvent::Moved { entity, made, .. } = event {
                    let (id, now, point) = match made {
                        Some(made) => (SceneId(made.grid as u32), made_entity(&state.edited, &indices, &mades, made), made.point),
                        None => {
                            let of = points::overridden(&state.scene, SceneId(*entity as u32));
                            let own = state.scene.get(SceneId(*entity as u32)).is_ok_and(|e| e.component("Transform").is_some());
                            let (on, point) = of.filter(|_| !own).unzip();
                            (on.unwrap_or(SceneId(0)), state.edited.entity(&indices, *entity), point)
                        }
                    };
                    if let Some(point) = point {
                        let mades = mades.view();
                        let world = now.zip(mades.world());
                        rest.extend(world.and_then(|(now, world)| point_moved(world, &state.scene, id, point, now)));
                        continue;
                    }
                }
                if let SceneEvent::Moved { made: Some(made), .. } = event {
                    let entity = made_entity(&state.edited, &indices, &mades, made);
                    let mades = mades.view();
                    let Some((entity, world)) = entity.zip(mades.world()) else { continue };
                    let transform = component_texts(world, entity).into_iter().find(|c| c.name == "Transform");
                    rest.extend(override_of(&state.scene, made, transform.as_ref().map(|t| t.text.as_str()))?);
                    continue;
                }
                // An override with its brush's `Transform`: all of it is its own now.
                if let SceneEvent::Moved { entity, made: None, .. } = event
                    && let Ok(authored) = state.scene.get(SceneId(*entity as u32))
                    && authored.component("BrushOverride").is_some()
                    && authored.component("Transform").is_none()
                {
                    let mades = mades.view();
                    let Some((there_now, world)) = state.edited.entity(&indices, *entity).zip(mades.world()) else { continue };
                    if let Some(transform) = component_texts(world, there_now).into_iter().find(|c| c.name == "Transform") {
                        let value = transform.text.parse().map_err(|err: toml::de::Error| err.message().to_owned())?;
                        rest.push(Change::Set { entity: SceneId(*entity as u32), component: transform.name, value, at: None });
                    }
                    continue;
                }
            }
            there.extend(tools::values(&state.scene, event));
        }
        let mut placed = (*state.placed).clone();
        placed.apply(&there)?;
        let look = events.iter().find_map(|event| match event {
            SceneEvent::Moved { look, .. } => *look,
            _ => None,
        });
        let step = look.map_or(TOOL_STEPS + state.tools, |look| LOOK_STEPS + look);
        let changes: Vec<Change> = there.into_iter().chain(rest).collect();
        self.edit(state, checked, |scene, history| history.edit(scene, step, &changes))?;
        state.placed = Arc::new(placed);
        Ok(())
    }

    /// A root of the tab's next generation, shown by the tab. `played`: for
    /// Play, so not marked as edited.
    fn root(&self, io: &Io, tab: Entity, state: &mut EditedSceneState, played: bool) -> Entity {
        state.made += 1;
        state.generation = state.made;
        let root = io.write(self.spawn).spawn();
        io.write(self.root_marks).set(root, EditedRoot { tab, generation: state.generation });
        if !played {
            io.write(self.editing).set(root, Editing);
        }
        // Looked at: its materials and particles play by the renderer's clock.
        // Played: by its own time, which the sim keeps.
        let time_from = if played { TimeFrom::Scene } else { TimeFrom::Renderer };
        io.write(self.globals).set(root, RenderSceneGlobals { time: 0.0, time_from, clear_color: self.clear_color, preview_lights: !played });
        if state.hidden {
            io.write(self.disabled).set(root, Disabled {});
        }
        self.show(io, tab, root);
        // The tab draws from now on (`Disabled` till it had a scene).
        io.write(self.disabled).remove(tab);
        root
    }

    fn show(&self, io: &Io, tab: Entity, root: Entity) {
        io.write(self.shows).insert(tab, root);
    }

    /// Place the scene as a game would, to be played.
    fn place(&mut self, io: &Io, tab: Entity, state: &mut EditedSceneState, (front, data): (Prefab, DynamicDelta)) {
        let path = format!("editor:play/{}", PLAYS.fetch_add(1, Ordering::Relaxed));
        let scene = okami_visual::okami_asset::registry().insert(&ContentPort::made_in_code(|_| {}), &path, front, data.clone());
        io.write(self.backends).set(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
        let root = self.root(io, tab, state, true);
        io.write(self.prefabs).set(root, PrefabInstance::new(scene.clone()));
        self.played.push_back(scene);
    }

    /// Bring the world from `state.placed` to `state.scene`, whose data is
    /// `data`: only what differs. `root`: the scene's (`None`: a new one,
    /// with everything). `renumber`: its ids are places in the text from now on.
    fn sync(&self, io: &Io, tab: Entity, state: &mut EditedSceneState, data: &DynamicDelta, root: Option<Entity>, renumber: bool) -> Entity {
        let registry = ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
        let (indices, mades) = (io.read(self.indices), io.read(self.mades));
        let scene = state.scene.clone();
        let mut entities: HashMap<SceneId, Entity> = HashMap::new();
        let mut animations = None;
        let root = match root {
            Some(root) => {
                for (entity, (at,)) in indices.view().iter().filter(|(_, (at,))| at.instance == root) {
                    match at.index {
                        ANIMATIONS => animations = Some(entity),
                        id => _ = entities.insert(SceneId(id), entity),
                    }
                }
                root
            }
            None => {
                state.placed = Arc::default();
                self.root(io, tab, state, false)
            }
        };
        let placed = state.placed.clone();
        let mut diff = SceneDiff::between(&placed, &scene);
        for (id, components) in std::mem::take(&mut state.stale) {
            if placed.entities.contains_key(&id) && scene.entities.contains_key(&id) {
                diff.components.entry(id).or_default().extend(components);
            }
        }

        // Gone: the entities deleted, and those made again; each with what's
        // under it in the world. Of them, those the scene has are made anew.
        let remade = |component: &String| matches!(component.as_str(), "PrefabInstance" | "BrushOverride") || registry.generates(component);
        let own = |scene: &SceneModel, id: SceneId, component: &str| scene.entities.get(&id).is_some_and(|e| e.component(component).is_some());
        let is_override = |id: SceneId| own(&placed, id, "BrushOverride") || own(&scene, id, "BrushOverride");
        let mut gone: BTreeSet<SceneId> = BTreeSet::new();
        let mut tops: Vec<SceneId> = diff.despawned.iter().copied().collect();
        for (&id, components) in &diff.components {
            let bared = is_override(id) && components.iter().any(|component| !own(&scene, id, component));
            if bared || components.iter().any(remade) {
                tops.push(id);
            }
        }
        // An override under another grid.
        let parent = |scene: &SceneModel, id: SceneId| scene.entities.get(&id).and_then(|e| e.parent);
        tops.extend(diff.heads.iter().copied().filter(|&id| is_override(id) && parent(&placed, id) != parent(&scene, id)));
        // One missing in the world (it shouldn't be) is made, too.
        tops.extend(placed.entities.keys().filter(|id| !entities.contains_key(id)));
        for id in tops {
            if !gone.contains(&id) {
                gone.extend(placed.under(id));
            }
        }
        let mut despawn = io.write(self.despawn);
        for id in &gone {
            if let Some(entity) = entities.remove(id) {
                despawn.despawn(entity);
            }
        }
        let fresh: BTreeSet<SceneId> = scene.order.iter().copied().filter(|id| !entities.contains_key(id)).collect();
        for &id in &fresh {
            entities.insert(id, io.write(self.spawn).spawn());
        }

        // The data's own entities are the scene's, in its order.
        let local: Vec<Entity> = data.entities().collect();
        let mut map = |e: Entity| match e.generation() {
            0 => scene.order.get(e.index() as usize).and_then(|id| entities.get(id)).copied().unwrap_or(e),
            _ => e,
        };
        let mut animator = local.iter().skip(scene.order.len()).find_map(|&e| data.get::<Animator>(e)).cloned();
        if let Some(animator) = &mut animator {
            animator.map_entities_in(&mut map);
        }
        let animated: HashSet<(Entity, String)> = animator.iter().flat_map(|a| a.animated()).map(|(e, c)| (e, c.to_owned())).collect();

        let (mut components, mut moves) = (io.write(self.components), io.write(self.moves));
        let mut textures = io.write(self.textures);
        let mut set = |entity: Entity, value: Box<dyn DynamicValue>| {
            if let Some(transform) = value.as_any().downcast_ref::<Transform>() {
                moves.set(entity, *transform);
                return;
            }
            // As they're sculpted and painted, from the start.
            if let Some(collection) = value.as_any().downcast_ref::<TextureCollection>() {
                textures.push(entity);
                if let Some(shown) = crate::pictures::shown(collection, |file| scene.pictures.get(file)) {
                    components.set(entity, Box::new(shown));
                    return;
                }
            }
            components.set(entity, value);
        };
        let (mut parents, mut names, mut places) = (io.write(self.parents), io.write(self.names), io.write(self.places));
        // To the top first: two that change places would each be under the other.
        for id in diff.heads.iter().filter(|id| !fresh.contains(id)) {
            parents.set(entities[id], Parent::new(root));
        }
        let mut behaviours = io.write(self.behaviours);
        let mut removed: Vec<(Entity, okami_ecs::RemoveFn)> = Vec::new();
        for (place, id) in scene.order.iter().enumerate() {
            let (entity, authored, from) = (entities[id], &scene.entities[id], local[place]);
            if fresh.contains(id) || diff.heads.contains(id) {
                parents.set(entity, Parent::new(authored.parent.and_then(|p| entities.get(&p)).copied().unwrap_or(root)));
                match &authored.name {
                    Some(name) => names.set(entity, Name::new(name.clone())),
                    None => names.remove(entity),
                }
            }
            if fresh.contains(id) || renumber {
                places.set(entity, PrefabIndex { instance: root, index: if renumber { place as u32 } else { id.0 } });
            }
            // Behaviours know every entity's name and place: all told, whatever changed.
            match data.get::<Behaviour>(from).cloned() {
                Some(mut behaviour) => {
                    behaviour.map_entities_in(&mut map);
                    behaviour.set_instance(root);
                    behaviours.set(entity, behaviour);
                }
                None if diff.components.get(id).is_some_and(|c| c.contains("Behaviour")) => behaviours.remove(entity),
                None => {}
            }
            if fresh.contains(id) {
                let own = [TypeId::of::<Parent>(), TypeId::of::<Name>(), TypeId::of::<Behaviour>()];
                for mut value in data.values(from).filter(|v| !own.contains(&(**v).as_any().type_id())) {
                    value.map_entities_in(&mut map);
                    set(entity, value);
                }
                continue;
            }
            // Those that changed, and those a track let go of: as the file has them.
            let mut changed: BTreeSet<&str> = diff.components.get(id).into_iter().flatten().map(String::as_str).collect();
            changed.extend(released(&placed, &scene, *id));
            // Its brush wrote these: the file's now, so it won't again.
            if let Some((mark,)) = mades.view().get(entity).filter(|_| is_override(*id)) {
                let types: Vec<TypeId> = changed.iter().filter_map(|name| registry.component_type(name)).collect();
                if mark.written.iter().any(|ty| types.contains(ty)) {
                    let mut mark = mark.clone();
                    mark.written.retain(|ty| !types.contains(ty));
                    io.write(self.marks).set(entity, mark);
                }
            }
            for name in changed {
                if animated.contains(&(entity, name.to_owned())) {
                    continue; // `playhead` makes it, from the animator's
                }
                let Some(component) = registry.component_type(name) else { continue };
                match data.value(from, component) {
                    Some(mut value) => {
                        value.map_entities_in(&mut map);
                        set(entity, value);
                    }
                    None => removed.extend(registry.remover(name).map(|remove| (entity, remove))),
                }
            }
        }
        drop(moves);
        removed.into_iter().for_each(|(entity, remove)| components.remove(entity, remove));

        match (animator, animations) {
            (Some(animator), at) => {
                let entity = at.unwrap_or_else(|| {
                    let entity = io.write(self.spawn).spawn();
                    parents.set(entity, Parent::new(root));
                    names.set(entity, Name::new("animation"));
                    places.set(entity, PrefabIndex { instance: root, index: ANIMATIONS });
                    entity
                });
                io.write(self.animators).set(entity, animator);
            }
            (None, Some(entity)) => despawn.despawn(entity),
            (None, None) => {}
        }
        if renumber {
            let to: BTreeMap<SceneId, SceneId> = scene.order.iter().enumerate().map(|(place, id)| (*id, SceneId(place as u32))).collect();
            state.scene = Arc::new(scene.renumbered(&to));
        }
        state.placed = state.scene.clone();
        root
    }
}

/// The components of `scene` (at `path`) that name what was made again.
fn naming(path: &str, scene: &SceneModel, made: &[MadeAgain]) -> BTreeMap<SceneId, BTreeSet<String>> {
    let again = |name: &str| {
        let full = if name.starts_with('#') { format!("{path}{name}") } else { name.to_owned() };
        made.iter().any(|made| made.names.contains(&full))
    };
    let mut out: BTreeMap<SceneId, BTreeSet<String>> = BTreeMap::new();
    for (&id, entity) in &scene.entities {
        for (component, table) in &entity.components {
            if table.values().any(|value| super::generate::names_in(value, &again)) {
                out.entry(id).or_default().insert(component.clone());
            }
        }
    }
    out
}

/// `entity` was made at the point `point` of the scene's `id`, and moved:
/// the point, moved with it.
fn point_moved(world: &okami_ecs::World, scene: &SceneModel, id: SceneId, point: u32, entity: Entity) -> Option<Change> {
    let on = world.get::<BrushMade>(entity)?.grid;
    let ground = world.get::<Terrain>(on).zip(world.get::<TextureCollection>(on)).and_then(|(terrain, textures)| Ground::new(terrain, textures));
    let number = || {
        let channels = &world.get::<Points>(on)?.channels;
        let at = channels.get::<u32>(ID)?.iter().position(|&id| id == point)?;
        channels.get::<u32>(okami_geometry::BRUSH)?.get(at).copied().filter(|&number| number != 0)
    };
    let brushes = world.get::<PointBrushes>(on);
    let brush = brushes.and_then(|set| PrefabBrush::of(set.palette.get(number().unwrap_or(set.brush))?));
    points::moved(scene, id, point, world.get::<Transform>(entity)?, ground.as_ref(), brush.is_some_and(|brush| brush.lean))
}

/// An override of `made` under its grid, with `transform` (its component's lines).
fn override_of(scene: &SceneModel, made: &okami_protocol::scene::MadeRef, transform: Option<&str>) -> Result<Vec<Change>, String> {
    let numbers = |v: &[i32]| toml::Value::Array(v.iter().map(|&n| toml::Value::Integer(n.into())).collect());
    let place = made.cell.as_deref().or(made.chunk.as_deref()).unwrap_or_default();
    let place = place.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
    let name = match (&made.cell, made.point) {
        (_, Some(point)) => format!("{} {point}", made.name),
        (Some(_), _) => format!("{} ({place})", made.name),
        _ => format!("{} (chunk {place})", made.name),
    };
    let mut names = toml::Table::from_iter([("name".to_owned(), toml::Value::String(made.name.clone()))]);
    names.extend(made.cell.as_deref().map(|cell| ("cell".to_owned(), numbers(cell))));
    names.extend(made.chunk.as_deref().map(|chunk| ("chunk".to_owned(), numbers(chunk))));
    names.extend(made.point.map(|point| ("point".to_owned(), toml::Value::Integer(point.into()))));
    names.extend(made.generator.clone().map(|generator| ("generator".to_owned(), toml::Value::String(generator))));
    let mut components = vec![("BrushOverride".to_owned(), names)];
    if let Some(text) = transform {
        components.push(("Transform".to_owned(), text.parse().map_err(|err: toml::de::Error| err.message().to_owned())?));
    }
    let name = unique_name(&name, |n| scene.named(n).is_some());
    let entity = Authored { name: Some(name), parent: Some(SceneId(made.grid as u32)), components };
    Ok(vec![Change::Spawn(NewEntity { id: None, entity, before: None })])
}

/// The components of `id` that `old`'s tracks animate and `new`'s don't.
fn released<'a>(old: &'a SceneModel, new: &SceneModel, id: SceneId) -> Vec<&'a str> {
    fn of(scene: &SceneModel, id: SceneId) -> Vec<&str> {
        let Some(name) = scene.entities.get(&id).and_then(|e| e.name.as_deref()) else { return Vec::new() };
        let tracks = scene.parts.get("track").and_then(toml::Value::as_array).into_iter().flatten();
        let ours = tracks.filter(|t| t.get("entity").and_then(toml::Value::as_str) == Some(name));
        ours.filter_map(|t| t.get("field")?.as_str()?.split('.').next()).collect()
    }
    if old.parts.get("track") == new.parts.get("track") {
        return Vec::new();
    }
    let now = of(new, id);
    of(old, id).into_iter().filter(|c| !now.contains(c)).collect()
}

#[okami_block::block]
impl Block for ApplyEdits {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, roots, read) = (io.read(self.commands), io.read(self.tabs), io.read(self.roots), io.read(self.read));
        let roots = roots.view();
        let made_again = io.read(self.made_again);
        for (prefab, data) in made_again.iter().flat_map(|made| &made.prefabs) {
            io.write(self.backends).set(prefab.key(), PrefabBackend::Loaded(data.clone()));
        }
        let mut edited_out = PerTab::new();
        io.write(self.shows).clear();
        io.write(self.textures).clear();
        let mut said = PerTab::new();
        let mut events = Vec::new();
        for (tab, (EditorTab { id }, state, tool_edits, playhead, sculpted)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let root_of = |state: &EditedSceneState| {
                let ours = EditedRoot { tab, generation: state.generation };
                roots.iter().find(|(_, (root, _))| **root == ours).map(|(e, _)| e)
            };
            // The world is the editor's in the steps ▶ and ■ come in: edits
            // of those are the scene's.
            let playing = matches!(phase, PlayPhase::Handing | PlayPhase::On | PlayPhase::StopAsked | PlayPhase::Stopping);
            if phase == PlayPhase::Stopped && let Some(aside) = state.aside.take() {
                state.generation = aside;
                if let Some(root) = root_of(&state) {
                    self.show(io, tab, root);
                    if !state.hidden {
                        io.write(self.disabled).remove(root);
                    }
                }
            }
            let mut checked: Option<(Prefab, DynamicDelta)> = None;
            let (mut closed, mut anew, mut renumber, mut opened) = (false, false, false, false);
            let mut errors: Vec<SceneEvent> = Vec::new();

            // The tools', of the last step.
            if let Some(ToolEditsState { count, events: did }) = tool_edits.filter(|t| t.count != state.tools) {
                state.tools = *count;
                if state.open && !playing {
                    let at = playhead.map(|p| tools::At { animation: p.animation().map(str::to_owned), time: p.time() }).unwrap_or_default();
                    let refused = self.take_tools(io, &mut state, &mut checked, did, &at).err();
                    errors.extend(refused.map(|message| SceneEvent::Refused { message }));
                }
            }

            // A stroke sculpted, over since: an edit too.
            if let Some(sculpted) = sculpted.filter(|s| s.count != state.strokes) {
                state.strokes = sculpted.count;
                if let Some(StrokeDone { file, before, after, entity, textures }) = sculpted.done.as_ref().filter(|_| state.open && !playing) {
                    let step = STROKE_STEPS + state.strokes;
                    let refused = self.edit(&mut state, &mut checked, |scene, history| {
                        // (Undone, it's what it was, whatever's been saved meanwhile.)
                        scene.pictures.entry(file.clone()).or_insert_with(|| before.clone());
                        let mut changes = vec![Change::Picture { file: file.clone(), picture: Some(after.clone()) }];
                        if let Some((path, value)) = textures {
                            let index = io.read(self.indices).view().get(*entity).map(|(at,)| SceneId(at.index));
                            let entity = index.ok_or("the terrain is gone")?;
                            changes.push(Change::SetField { entity, component: "TextureCollection".into(), path: path.clone(), value: Some(value.clone()) });
                        }
                        history.edit(scene, step, &changes)
                    });
                    errors.extend(refused.err().map(|message| SceneEvent::Refused { message }));
                }
            }

            // Its file, read: opened, or (changed on disk) as one edit.
            if let Some(SceneRead { path, scene, unsaved, reload }) = read.get(&tab) {
                let refused = if *reload && state.open {
                    self.edit(&mut state, &mut checked, |now, history| {
                        let scene = now.recognize(scene);
                        history.edit(now, u64::MAX, &[Change::Replace(Box::new(scene))])?;
                        history.close(); // the next reload is another step
                        Ok(())
                    })
                } else {
                    self.check(path.as_deref(), scene).map(|loaded| {
                        checked = Some(loaded);
                        (state.path, state.scene, state.history) = (path.clone(), Arc::new(scene.clone()), Arc::default());
                        (state.open, state.ours, anew, opened) = (true, true, true, true);
                    })
                };
                match refused {
                    Err(message) => errors.push(SceneEvent::Error { message }),
                    Ok(()) => {
                        if let Some(unsaved) = unsaved {
                            let restored = self.edit(&mut state, &mut checked, |now, history| {
                                let scene = now.recognize(unsaved);
                                history.edit(now, u64::MAX, &[Change::Replace(Box::new(scene))])?;
                                history.close();
                                Ok(())
                            });
                            errors.extend(restored.err().map(|message| SceneEvent::Refused { message }));
                        }
                    }
                }
            }

            for command in commands_for(&commands, id) {
                let done = match command {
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
                        if let Some(root) = root_of(&state) {
                            match on {
                                true => io.write(self.disabled).remove(root),
                                false => io.write(self.disabled).set(root, Disabled {}),
                            }
                        }
                        continue;
                    }
                    SceneCommand::Scene { text, path } => {
                        // Given as text: the scene is it, its entities
                        // named by their places in it.
                        if let Some(path) = path
                            && state.path.as_ref() != Some(path)
                        {
                            state.path = Some(path.clone());
                            anew = true; // another file
                        }
                        let given = file::read(text).and_then(|scene| {
                            let scene = if anew || !state.open { scene } else { state.scene.recognize(&scene) };
                            Ok((self.check(state.path.as_deref(), &scene)?, scene))
                        });
                        events.push(TabEvent::new(id.clone(), match given {
                            Ok((loaded, scene)) => {
                                let entities = scene.order.len();
                                (state.scene, state.open, state.ours) = (Arc::new(scene), true, false);
                                (checked, renumber) = (Some(loaded), true);
                                SceneEvent::Loaded { entities }
                            }
                            Err(message) => SceneEvent::Error { message },
                        }));
                        continue;
                    }
                    SceneCommand::Edit { .. } | SceneCommand::Paste { .. } | SceneCommand::Undo | SceneCommand::Redo if playing => {
                        Err("the scene is playing: stop it to edit".into())
                    }
                    SceneCommand::Edit { step, changes } => wire::changes(changes)
                        .and_then(|changes| self.edit(&mut state, &mut checked, |scene, history| {
                            let changes = csg::carrying(scene, changes)?;
                            history.edit(scene, *step, &changes)
                        })),
                    SceneCommand::Paste { step, text, parent } => self.edit(&mut state, &mut checked, |scene, history| {
                        let changes = wire::paste(scene, text, parent.map(SceneId))?;
                        history.edit(scene, *step, &changes)
                    }),
                    SceneCommand::Undo => self.edit(&mut state, &mut checked, |scene, history| history.undo(scene).unwrap_or(Ok(()))),
                    SceneCommand::Redo => self.edit(&mut state, &mut checked, |scene, history| history.redo(scene).unwrap_or(Ok(()))),
                    SceneCommand::Copy { entities } => {
                        let ids: Vec<SceneId> = entities.iter().copied().map(SceneId).collect();
                        wire::copy(&state.scene, &ids).map(|text| events.push(TabEvent::new(id.clone(), SceneEvent::Copied { text })))
                    }
                    _ => continue,
                };
                errors.extend(done.err().map(|message| SceneEvent::Refused { message }));
            }
            events.extend(errors.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            if closed {
                // Its scene goes with it (its entity: `tabs`').
                let ours = roots.iter().filter(|(_, (root, _))| root.tab == tab);
                ours.for_each(|(root, _)| io.write(self.despawn).despawn(root));
                continue;
            }

            state.behind |= checked.is_some();
            if let Some((path, scene)) = state.open().filter(|_| !made_again.is_empty()) {
                let stale = naming(path, scene, &made_again);
                state.behind |= !stale.is_empty();
                for (id, components) in stale {
                    state.stale.entry(id).or_default().extend(components);
                }
            }
            let start = phase == PlayPhase::Starting && state.open;
            if !playing && (state.behind || start) {
                let loaded = checked.take().map_or_else(|| self.check(state.path.as_deref(), &state.scene), Ok);
                match loaded {
                    Ok((front, data)) => {
                        let mut root = root_of(&state);
                        if state.behind {
                            let old = root.filter(|_| !anew);
                            // (A text's entities are always numbered by their places.)
                            let renumber = renumber || !state.ours;
                            root = Some(self.sync(io, tab, &mut state, &data, old, renumber));
                        }
                        // To be played: a copy, the edited one aside.
                        if start && let Some(root) = root {
                            io.write(self.disabled).set(root, Disabled {});
                            state.aside = Some(state.generation);
                            self.place(io, tab, &mut state, (front, data));
                        }
                    }
                    Err(message) => events.push(TabEvent::new(id.clone(), SceneEvent::Error { message })),
                }
                state.behind = false;
            }
            // The tab's roots before this one: a scene opened before, the play's.
            let shown = |root: &EditedRoot| root.generation == state.generation || Some(root.generation) == state.aside;
            let past = roots.iter().filter(|(_, (root, _))| root.tab == tab && !shown(root));
            past.for_each(|(root, _)| io.write(self.despawn).despawn(root));

            state.edited = Edited { root: root_of(&state), entities: state.scene.next as usize, generation: state.generation };
            edited_out.insert(tab, state.edited);
            if state.ours {
                said.insert(tab, SceneSaid { scene: state.scene.clone(), step: state.history.at(), opened });
            }
            io.write(self.states).set(tab, state);
        }
        io.write(self.events).extend(events);
        *io.write(self.edited_out) = edited_out;
        *io.write(self.said) = said;

        // Played scenes' data, once nothing in the world is of it.
        let mut backends = io.write(self.backends);
        let newest = self.played.back().cloned();
        self.played.retain(|scene| {
            let used = newest.as_ref() == Some(scene) || roots.iter().any(|(_, (_, placed))| placed.is_some_and(|p| p.prefab == *scene));
            if !used {
                backends.remove(scene.key());
            }
            used
        });
    }
}
