//! [`HoverBlock`]: what the pointer is over in the Scene panel.

use std::collections::HashSet;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, PrefabIndex, Query, Store};
use okami_protocol::scene::{MadeRef, SceneCommand, TabCommand};
use okami_sim::brush::BrushMade;

use super::{COMMANDS, EDITED, Edited, EditorTab, Hovered, PLAY_PHASE, PerTab, Play, commands_for};

/// What each tab's last `hover` said, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default, PartialEq)]
pub struct HoverState {
    entity: Option<usize>,
    made: Option<MadeRef>,
    group: bool,
}

impl okami_ecs::Component for HoverState {}

/// Marks what the pointer is over in the Scene panel (`hover`) with
/// [`Hovered`], for the outline: the file's entity, or what a brush made,
/// by name (one, or all its cell or chunk has: the outermost), found again
/// whenever it's made again. Nothing is marked while playing.
#[derive(Ports, Default)]
pub struct HoverBlock {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<HoverState>)>>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub marked: In<Query<(Hovered,)>>,
    #[output]
    pub states: Out<Store<HoverState>>,
    #[output]
    pub marks: Out<Store<Hovered>>,
}

impl HoverBlock {
    /// Everything the maker of `like` made there (its cell's brush, its
    /// chunk's generator), but what's under another of it.
    fn group(&self, io: &Io, edited: &Edited, like: &MadeRef) -> Vec<Entity> {
        let (entities, mades, parents) = (io.read(self.entities), io.read(self.mades), io.read(self.parents));
        let Some(grid) = edited.entity(&entities, like.grid) else { return Vec::new() };
        let same = |made: &BrushMade| {
            made.grid == grid
                && super::made_ref(edited, &entities, made)
                    .is_some_and(|m| (&m.cell, &m.chunk, &m.generator) == (&like.cell, &like.chunk, &like.generator))
        };
        let found: HashSet<Entity> = mades.view().iter().filter(|(_, (made,))| same(made)).map(|(e, _)| e).collect();
        let parents = parents.view();
        let under = |e: Entity| parents.get(e).is_some_and(|(parent,)| found.contains(&parent.get()));
        found.iter().copied().filter(|&e| !under(e)).collect()
    }
}

#[okami_block::block]
impl Block for HoverBlock {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let (commands, tabs, edited_all) = (io.read(self.commands), io.read(self.tabs), io.read(self.edited));
        let (entities, mades) = (io.read(self.entities), io.read(self.mades));
        let mut wanted: Vec<Entity> = Vec::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let before = state.cloned().unwrap_or_default();
            let mut state = before.clone();
            for command in commands_for(&commands, id) {
                if let SceneCommand::Hover { entity, made, group } = command {
                    state = HoverState { entity: *entity, made: made.clone(), group: *group };
                }
            }
            if !play.of(id).playing() {
                let edited = edited_all.get(&tab).copied().unwrap_or_default();
                wanted.extend(state.entity.and_then(|index| edited.entity(&entities, index)));
                match &state.made {
                    Some(made) if state.group => wanted.extend(self.group(io, &edited, made)),
                    Some(made) => wanted.extend(super::made_entity(&edited, &entities, &mades, made)),
                    None => {}
                }
            }
            if state != before {
                io.write(self.states).set(tab, state);
            }
        }
        let marked = io.read(self.marked);
        let marked = marked.view();
        let mut marks = io.write(self.marks);
        for (entity, _) in marked.iter().filter(|(e, _)| !wanted.contains(e)) {
            marks.remove(entity);
        }
        for &entity in wanted.iter().filter(|&&e| marked.get(e).is_none()) {
            marks.set(entity, Hovered);
        }
    }
}
