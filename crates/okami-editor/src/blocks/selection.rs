//! [`SelectionBlock`]: what's selected.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Query, SceneIndex, Store};
use okami_protocol::scene::{SceneCommand, SceneEvent};

use super::{COMMANDS, EDITED, Edited, PICKED_FILE, PLAY_PHASE, PickedFile, PlayPhase, Selected};

/// What's selected: the file's entities (by place in the file), the active
/// one (the gizmo's) last. `select` says it; a click picks it (a Ctrl/Cmd
/// click adds what it picked, or takes it out; on nothing, the selection
/// stays): says `picked`. Marks the selected entities in the world
/// ([`Selected`], the active one's `active`), for the gizmo and the
/// outline, again whenever the scene is made again. Nothing is marked
/// while playing.
#[derive(Ports, Default)]
pub struct SelectionBlock {
    selected: Vec<usize>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(take, requests = PICKED_FILE)]
    pub picked: In<Option<PickedFile>>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input]
    pub entities: In<Query<(SceneIndex,)>>,
    #[input]
    pub marked: In<Query<(Selected,)>>,
    #[output]
    pub marks: Out<Store<Selected>>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

impl SelectionBlock {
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
}

impl Block for SelectionBlock {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        for command in io.read(self.commands).iter() {
            if let SceneCommand::Select { entity, entities } = command {
                self.select(*entity, entities);
            }
        }
        if let Some(PickedFile { entity, toggle }) = io.take(self.picked) {
            match (toggle, entity) {
                (true, Some(index)) if self.selected.contains(&index) => {
                    let mut selected = self.selected.clone();
                    selected.retain(|&i| i != index);
                    let active = selected.last().copied();
                    self.select(active, &selected);
                }
                (true, Some(index)) => {
                    let mut selected = self.selected.clone();
                    selected.push(index);
                    self.select(Some(index), &selected);
                }
                (true, None) => {}
                (false, entity) => self.select(entity, entity.as_slice()),
            }
            io.write(self.events).push(SceneEvent::Picked { entity: self.active(), entities: self.selected.clone() });
        }

        // The marks, as the selection says.
        let edited = *io.read(self.edited);
        let entities = io.read(self.entities);
        let wanted: Vec<(Entity, Selected)> = if phase.playing() {
            Vec::new()
        } else {
            let active = self.active();
            let found = self.selected.iter().filter_map(|&i| Some((edited.entity(&entities, i)?, Selected { active: Some(i) == active })));
            found.collect()
        };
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
