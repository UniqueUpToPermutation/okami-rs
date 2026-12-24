//! [`HideMade`]: brush mode on a CSG object hides what its face brushes made.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Hidden, Parent, Query, Store};
use okami_protocol::scene::{SceneCommand, TabCommand};
use okami_sim::{Csg, CsgMade};

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play, Selected, commands_for};

/// Each tab's brush mode as this block knows it, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct HideMadeState {
    brush: bool,
}

impl okami_ecs::Component for HideMadeState {}

/// The CSG object brush mode works on in the scene rooted at `root`: the
/// selected one, or the one the selected primitive is in (docs/design/csg.md
/// §9). None: nothing selected, or no CSG object.
pub(super) fn brush_csg(root: Option<Entity>, selected: &Query<(Selected,)>, parents: &Query<(Parent,)>, csgs: &Query<(Csg,)>) -> Option<Entity> {
    let root = root?;
    let (parents, csgs) = (parents.view(), csgs.view());
    let active = selected.view().iter().find(|&(e, (s,))| s.active && parents.scene_of(e) == root).map(|(e, _)| e)?;
    let mut at = Some(active);
    while let Some(entity) = at {
        if csgs.get(entity).is_some() {
            return Some(entity);
        }
        at = parents.get(entity).map(|(p,)| p.get());
    }
    None
}

/// While a tab's brush mode is on (`brush { on }`) and a CSG object is
/// selected ([`brush_csg`]), what its face brushes made (`CsgMade { by_brush }`:
/// a lamp's light, grass tufts) gets [`Hidden`], leaving the bare geometry,
/// its meshes, to edit; it loses it when brush mode goes off or the
/// selection leaves the object. Worked out again every step from the world
/// (an object's made entities are made anew with each rebuild), so only
/// the marks differ from what's wanted change. Not while playing: the
/// world is the game's then, and made again from the text after.
#[derive(Ports, Default)]
pub struct HideMade {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<HideMadeState>)>>,
    #[input]
    pub selected: In<Query<(Selected,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub csgs: In<Query<(Csg,)>>,
    #[input]
    pub made: In<Query<(CsgMade, Option<Hidden>)>>,
    #[output]
    pub states: Out<Store<HideMadeState>>,
    #[output]
    pub hidden: Out<Store<Hidden>>,
}

#[okami_block::block]
impl Block for HideMade {
    fn process(&mut self, io: &Io) {
        let (commands, edited, play) = (io.read(self.commands), io.read(self.edited), io.read(self.phase));
        let (selected, parents, csgs) = (io.read(self.selected), io.read(self.parents), io.read(self.csgs));
        // The objects whose face brushes' entities are hidden now.
        let mut objects = Vec::new();
        for (tab, (EditorTab { id }, state)) in io.read(self.tabs).view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            for command in commands_for(&commands, id) {
                if let SceneCommand::Brush { on } = *command {
                    state.brush = on;
                }
            }
            let root = edited.get(&tab).and_then(|e| e.root);
            if state.brush
                && !play.of(id).playing()
                && let Some(object) = brush_csg(root, &selected, &parents, &csgs)
            {
                objects.push(object);
            }
            io.write(self.states).set(tab, state);
        }
        let mut hidden = io.write(self.hidden);
        for (entity, (made, now)) in io.read(self.made).view().iter() {
            let wanted = made.by_brush && objects.contains(&made.object);
            match (wanted, now.is_some()) {
                (true, false) => hidden.set(entity, Hidden),
                (false, true) => hidden.remove(entity),
                _ => {}
            }
        }
    }
}
