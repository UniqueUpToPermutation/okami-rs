//! [`SelectionBlock`]: what's selected.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex, Store};
use okami_protocol::scene::{ComponentText, CsgElement, ElementKind, ElementPart, MadeRef, SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_sim::{Csg, CsgShape, voxel::BrushMade};

use super::{COMMANDS, EDITED, ELEMENT_PICKED, EditorTab, Edited, ElementHow, ElementPick, PICKED_FILE, PLAY_PHASE, PerTab, PickedFile, Play, Selected, commands_for};

/// Each tab's selection, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default, PartialEq)]
pub struct SelectionState {
    selected: Vec<usize>,
    made: Option<MadeRef>,
    /// The active entity's face selected too (a CSG primitive's, by name).
    face: Option<String>,
    /// The CSG elements selected (geometry edit's clicks), by the
    /// file's entity of their primitive.
    elements: Vec<CsgElement>,
    /// Brush mode on (`brush`), and on a CSG object editing its geometry
    /// (`csg_edit`): the object selected, not its primitives.
    brush: bool,
    geometry: bool,
    /// Which kind of element geometry edit selects: only those are kept.
    select: ElementKind,
    /// The active override's components, as last said (`made_components`).
    said_components: Option<(usize, Vec<ComponentText>)>,
}

impl okami_ecs::Component for SelectionState {}

impl SelectionState {
    /// The file's `entities` selected, `active` (one of them: else the
    /// last) the gizmo's.
    fn select(&mut self, active: Option<usize>, entities: &[usize]) {
        let mut selected: Vec<usize> = Vec::with_capacity(entities.len() + 1);
        for &index in entities {
            if !selected.contains(&index) {
                selected.push(index);
            }
        }
        if let Some(active) = active {
            selected.retain(|&i| i != active);
            selected.push(active);
        }
        self.selected = selected;
    }

    /// Everything selected, the active one last.
    pub fn selection(&self) -> &[usize] {
        &self.selected
    }

    /// The active entity: the gizmo's.
    pub fn active(&self) -> Option<usize> {
        self.selected.last().copied()
    }

    /// The active entity's face selected too, if it's a CSG primitive's.
    pub fn face(&self) -> Option<&str> {
        self.face.as_deref()
    }

    /// The CSG elements selected (vertices, edges, faces of primitives).
    pub fn elements(&self) -> &[CsgElement] {
        &self.elements
    }

    /// `pick`: a click or a box selects just what's picked (or nothing);
    /// a Ctrl/Cmd click adds it, or takes it away if it was selected; a
    /// Ctrl/Cmd box adds, with Alt takes away.
    fn pick_element(&mut self, pick: ElementPick) {
        match pick.how {
            ElementHow::Replace => self.elements = pick.elements,
            ElementHow::Toggle => {
                for element in pick.elements {
                    if let Some(at) = self.elements.iter().position(|e| *e == element) {
                        self.elements.remove(at);
                    } else {
                        self.elements.push(element);
                    }
                }
            }
            ElementHow::Add => {
                for element in pick.elements {
                    if !self.elements.contains(&element) {
                        self.elements.push(element);
                    }
                }
            }
            ElementHow::Remove => self.elements.retain(|e| !pick.elements.contains(e)),
        }
        // One face at a time: the last.
        if let Some(last) = self.elements.iter().rposition(|e| matches!(e.part, ElementPart::Face(_))) {
            let mut at = 0;
            self.elements.retain(|e| {
                at += 1;
                at - 1 == last || !matches!(e.part, ElementPart::Face(_))
            });
        }
    }
}

/// What's selected in each tab: the file's entities (by place in the file), the active
/// one (the gizmo's) last. `select` says it; a click picks it (a Ctrl/Cmd
/// click adds what it picked, or takes it out; on nothing, the selection
/// stays): says `picked`. Marks the selected entities in the world
/// ([`Selected`], the active one's `active`), for the gizmo and the
/// outline, again whenever the scene is made again. Nothing is marked
/// while playing. Or, alone, an entity a brush made (`made`: picked, or
/// selected by name), found again by its name whenever it's made again;
/// its picking says its components too. A click on a CSG object selects
/// the primitive and the face of it hit (said with `picked`; the mark's
/// `face`). In geometry edit (brush mode on a CSG object, `csg_edit`) a click
/// picks a vertex, edge or face instead ([`ElementPick`], from `elements`): the entities stay,
/// the elements selected change, said with `picked` (its `elements`); any
/// other pick or `select` sets them anew. Its state a [`SelectionState`] on the tab.
#[derive(Ports, Default)]
pub struct SelectionBlock {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(take, requests = PICKED_FILE)]
    pub picked: In<PerTab<PickedFile>>,
    #[input(take, requests = ELEMENT_PICKED)]
    pub element_picked: In<PerTab<ElementPick>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<SelectionState>)>>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub marked: In<Query<(Selected,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    /// CSG primitives: a selected face's number, for the mark.
    #[input]
    pub shapes: In<Query<(CsgShape,)>>,
    /// CSG objects, and what's under what: geometry edit selects the object.
    #[input]
    pub csgs: In<Query<(Csg,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[output]
    pub states: Out<Store<SelectionState>>,
    #[output]
    pub marks: Out<Store<Selected>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for SelectionBlock {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, edited_all) = (io.read(self.commands), io.read(self.tabs), io.read(self.edited));
        let (entities, mades, shapes) = (io.read(self.entities), io.read(self.mades), io.read(self.shapes));
        let (csgs, parents) = (io.read(self.csgs), io.read(self.parents));
        let mut picks = io.take(self.picked);
        let mut element_picks = io.take(self.element_picked);
        // Every tab's marks, as their selections say.
        let mut wanted: Vec<(Entity, Selected)> = Vec::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let phase = play.of(id);
            let mut events = Vec::new();
            // Selected by name (the Scene panel): said back with its components, as a pick is.
            let mut announce = None;
            for command in commands_for(&commands, id) {
                match *command {
                    SceneCommand::Brush { on } => state.brush = on,
                    SceneCommand::CsgEdit { geometry, select } => (state.geometry, state.select) = (geometry, select),
                    _ => {}
                }
                if let SceneCommand::Select { entity, entities, made, face, elements } = command {
                    state.select(*entity, entities);
                    state.elements = elements.clone();
                    state.made = made.clone();
                    state.face = face.clone().filter(|_| made.is_none() && state.active().is_some());
                    announce = made.clone();
                    if state.made.is_some() {
                        state.selected.clear();
                    }
                }
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            // Geometry edit: the CSG object selected, not a primitive of it
            // (what a click picks there is its elements); out of it, no elements.
            let editing = state.brush && state.geometry && state.made.is_none() && !phase.playing();
            let mut changed = false;
            if editing
                && let Some(entity) = state.active().and_then(|i| edited.entity(&entities, i))
                && let Some(object) = csg_holding(entity, &parents, &csgs).filter(|&o| o != entity)
                && let Some(index) = edited.file_index(&entities, &parents, Some(object))
            {
                state.select(Some(index), &[index]);
                state.face = None;
                changed = true;
            }
            if !editing && !state.elements.is_empty() {
                state.elements.clear();
                changed = true;
            }
            // Another kind selected: only its elements stay.
            let kind = state.select;
            if state.elements.iter().any(|e| e.part.kind() != kind) {
                state.elements.retain(|e| e.part.kind() == kind);
                changed = true;
            }
            // Brush mode on a CSG object (object mode): primitives whole, no face.
            if state.brush && state.face.is_some() {
                state.face = None;
                changed = true;
            }
            if changed {
                events.push(SceneEvent::Picked {
                    entity: state.active(),
                    entities: state.selected.clone(),
                    made: None,
                    components: Vec::new(),
                    face: state.face.clone(),
                    elements: state.elements.clone(),
                });
            }
            let picked = picks.remove(&tab);
            let picked = picked.or_else(|| announce.map(|made| PickedFile { entity: None, toggle: false, made: Some(made), face: None }));
            if let Some(PickedFile { made: Some(made), .. }) = picked {
                // A brush's: selected alone (a Ctrl/Cmd click too), said with its components.
                state.selected.clear();
                let found = super::made_entity(&edited, &entities, &mades, &made);
                let view = mades.view();
                let components = found.zip(view.world()).map(|(e, world)| super::component_texts(world, e)).unwrap_or_default();
                state.made = Some(made.clone());
                state.face = None;
                state.elements.clear();
                let picked = SceneEvent::Picked { entity: None, entities: Vec::new(), made: Some(made), components, face: None, elements: Vec::new() };
                events.push(picked);
            } else if let Some(PickedFile { entity, toggle, face, .. }) = picked {
                state.made = None;
                // Its face only if it's what's active now (not a toggle taking it away).
                let keeps = !toggle || entity.is_some_and(|i| !state.selected.contains(&i));
                match (toggle, entity) {
                    (true, Some(index)) if state.selected.contains(&index) => {
                        let mut selected = state.selected.clone();
                        selected.retain(|&i| i != index);
                        let active = selected.last().copied();
                        state.select(active, &selected);
                    }
                    (true, Some(index)) => {
                        let mut selected = state.selected.clone();
                        selected.push(index);
                        state.select(Some(index), &selected);
                    }
                    (true, None) => {}
                    (false, entity) => state.select(entity, entity.as_slice()),
                }
                // In brush mode the primitive whole (object mode), not a face of it.
                state.face = face.filter(|_| keeps && !state.brush && entity.is_some() && entity == state.active());
                state.elements.clear();
                events.push(SceneEvent::Picked {
                    entity: state.active(),
                    entities: state.selected.clone(),
                    made: None,
                    components: Vec::new(),
                    face: state.face.clone(),
                    elements: Vec::new(),
                });
            } else if let Some(pick) = element_picks.remove(&tab) {
                state.pick_element(pick);
                events.push(SceneEvent::Picked {
                    entity: state.active(),
                    entities: state.selected.clone(),
                    made: state.made.clone(),
                    components: Vec::new(),
                    face: state.face.clone(),
                    elements: state.elements.clone(),
                });
            }

            // The active entity, if it's an override (the file's, and what a
            // brush made): its components, said when they change.
            let active = state.active().filter(|_| state.made.is_none() && !phase.playing());
            let found = active.and_then(|i| Some((i, edited.entity(&entities, i)?)));
            let view = mades.view();
            let now = found
                .filter(|&(_, e)| view.get(e).is_some())
                .and_then(|(i, e)| Some((i, super::component_texts(view.world()?, e))));
            if let Some((entity, components)) = now.clone().filter(|_| now != state.said_components) {
                events.push(SceneEvent::MadeComponents { entity, components });
            }
            state.said_components = now;

            // The marks, as the selection says.
            if !phase.playing() {
                if let Some(made) = &state.made {
                    let active = Selected { active: true, face: None };
                    wanted.extend(super::made_entity(&edited, &entities, &mades, made).map(|e| (e, active)));
                } else {
                    let active = state.active();
                    let shapes = shapes.view();
                    // In the scene on screen, and in an edit's coming one
                    // (marked before it's shown: the gizmo on it from its first frame).
                    for scene in [Some(edited), edited.pending()].into_iter().flatten() {
                        wanted.extend(state.selected.iter().filter_map(|&i| {
                            let entity = scene.entity(&entities, i)?;
                            let face = state.face.as_deref().filter(|_| Some(i) == active);
                            let face = face.and_then(|name| shapes.get(entity)?.0.face_index(name));
                            Some((entity, Selected { active: Some(i) == active, face }))
                        }));
                    }
                }
            }
            io.write(self.events).extend(events.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            io.write(self.states).set(tab, state);
        }
        let marked = io.read(self.marked);
        let mut marks = io.write(self.marks);
        for (entity, (now,)) in marked.view().iter() {
            match wanted.iter().find(|(e, _)| *e == entity) {
                Some((_, want)) if want == now => {}
                Some((_, want)) => marks.set(entity, *want),
                None => marks.remove(entity),
            }
        }
        let view = marked.view();
        for &(entity, want) in &wanted {
            if view.get(entity).is_none() {
                marks.set(entity, want);
            }
        }
    }
}

/// The CSG object `entity` is or is in, if any.
fn csg_holding(entity: Entity, parents: &Query<(Parent,)>, csgs: &Query<(Csg,)>) -> Option<Entity> {
    let (parents, csgs) = (parents.view(), csgs.view());
    let mut at = Some(entity);
    while let Some(e) = at {
        if csgs.get(e).is_some() {
            return Some(e);
        }
        at = parents.get(e).map(|(p,)| p.get());
    }
    None
}
