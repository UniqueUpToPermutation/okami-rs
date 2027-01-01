//! [`MadeList`]: what brushes made, for the Scene panel.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Parent, Query, PrefabIndex, Store};
use okami_protocol::scene::{MadeItem, SceneEvent, TabEvent};
use okami_sim::brush::BrushMade;

use super::{EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play};

/// What each tab's `made` last said, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct MadeListState {
    said: Option<Vec<MadeItem>>,
}

impl okami_ecs::Component for MadeListState {}

/// Says each tab's `made { entities }`: every entity a brush or chunk generator made
/// in the edited file's grids, but overrides (the file's own entities,
/// which the panel shows from the text), each with the made entity of the
/// same maker it's under. Again whenever that changes (a stroke, the text
/// made again), not while playing (the world is the game's then). The
/// panel lists them under their grid; selecting one is `select { made }`.
#[derive(Ports, Default)]
pub struct MadeList {
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<MadeListState>)>>,
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub mades: In<Query<(BrushMade, Option<Parent>)>>,
    #[output]
    pub states: Out<Store<MadeListState>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for MadeList {
    fn process(&mut self, io: &Io) {
        if io.read(self.phase).away() {
            return;
        }
        let (tabs, edited_all) = (io.read(self.tabs), io.read(self.edited));
        let indices = io.read(self.indices);
        let mades = io.read(self.mades);
        let view = mades.view();
        let files = indices.view();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            let mut items: Vec<MadeItem> = view
                .iter()
                // An override is the file's: listed from the text.
                .filter(|&(entity, _)| files.get(entity).is_none_or(|(at,)| Some(at.instance) != edited.root))
                .filter_map(|(_, (made, parent))| {
                    let made_ref = super::made_ref(&edited, &indices, made)?;
                    // Under another of its maker's (same grid and key): by its name.
                    let parent = parent.and_then(|p| view.get(p.get())).and_then(|(above, _)| {
                        (above.grid == made.grid && above.key == made.key).then(|| above.name.clone())
                    });
                    Some(MadeItem { made: made_ref, parent })
                })
                .collect();
            items.sort_by(|a, b| {
                let key = |i: &MadeItem| (i.made.grid, i.made.cell.clone(), i.made.chunk.clone(), i.made.generator.clone(), i.made.point, i.made.name.clone());
                key(a).cmp(&key(b))
            });
            if state.and_then(|s| s.said.as_ref()) != Some(&items) {
                io.write(self.events).push(TabEvent::new(id.clone(), SceneEvent::Made { entities: items.clone() }));
                io.write(self.states).set(tab, MadeListState { said: Some(items) });
            }
        }
    }
}
