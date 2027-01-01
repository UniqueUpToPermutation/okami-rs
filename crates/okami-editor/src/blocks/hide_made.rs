//! [`HideMade`]: brush mode on a CSG object hides what its face brushes made.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Hidden, Parent, PrefabIndex, Query, Store, Without};
use okami_geometry::{EdgeTopology, FaceTopology, Points};
use okami_protocol::scene::{CsgMode, SceneCommand, TabCommand};
use okami_sim::{
    Csg, HIDE_BRUSH_MADE,
    brush::{BrushMade, MadeKey},
};
use okami_visual::terrain::Terrain;

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play, Selected, SelectionState, commands_for};

/// Each tab's brush mode as this block knows it, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct HideMadeState {
    brush: bool,
}

impl okami_ecs::Component for HideMadeState {}

/// The tabs: each one's brush mode here, and what's selected in it.
pub type HideTabs = Query<(EditorTab, Option<HideMadeState>, Option<SelectionState>)>;

/// The CSG object brush mode works on in the scene rooted at `root`: the
/// selected one, or the one the selected primitive is in (docs/design/csg.md
/// §9). None: nothing selected, or no CSG object.
pub(super) fn brush_csg(root: Option<Entity>, selected: &Query<(Selected,)>, parents: &Query<(Parent,)>, csgs: &Query<(Csg,)>) -> Option<Entity> {
    csg_object(active_in(root?, selected, parents)?, parents, csgs)
}

/// The CSG object `entity` is or is in.
pub(super) fn csg_object(entity: Entity, parents: &Query<(Parent,)>, csgs: &Query<(Csg,)>) -> Option<Entity> {
    let (parents, csgs) = (parents.view(), csgs.view());
    okami_sim::csg::object_of(entity, |e| parents.get(e).map(|(p,)| p.get()), |e| csgs.get(e).is_some())
}

/// Entities with mesh data: points at least. (Not a terrain: its points are
/// what's placed on it, [`Sculpt`](super::Sculpt)'s.)
pub type Pointed = Query<(Points, Option<EdgeTopology>, Option<FaceTopology>, Without<Terrain>)>;

/// The modes the mesh of `entity`, its own, can be edited in: the entity
/// whole, its points, and its edges and faces if it has any.
pub(super) fn mesh_modes(entity: Entity, pointed: &Pointed) -> Vec<CsgMode> {
    let view = pointed.view();
    let Some((_, edges, faces, ())) = view.get(entity) else { return Vec::new() };
    let mut modes = vec![CsgMode::Object, CsgMode::Point];
    modes.extend(edges.filter(|e| !e.is_empty()).map(|_| CsgMode::Edge));
    modes.extend(faces.filter(|f| !f.is_empty()).map(|_| CsgMode::Face));
    modes
}

/// What geometry edit works on in the scene rooted at `root`: the CSG
/// object brush mode does ([`brush_csg`]), else the active entity, if it
/// has mesh data of its own, and any points.
pub(super) fn edited_mesh(
    root: Option<Entity>,
    selected: &Query<(Selected,)>,
    parents: &Query<(Parent,)>,
    csgs: &Query<(Csg,)>,
    pointed: &Pointed,
) -> Option<Entity> {
    brush_csg(root, selected, parents, csgs).or_else(|| {
        let active = active_in(root?, selected, parents)?;
        pointed.view().get(active).filter(|(points, ..)| !points.positions.is_empty()).map(|_| active)
    })
}

/// The active entity of the scene rooted at `root`.
pub(super) fn active_in(root: Entity, selected: &Query<(Selected,)>, parents: &Query<(Parent,)>) -> Option<Entity> {
    let parents = parents.view();
    selected.view().iter().find(|&(e, (s,))| s.active && parents.scene_of(e) == root).map(|(e, _)| e)
}

/// The CSG object the file's entity `index` is or is in, in the scene
/// rooted at `root`: found by its place in the file, so as soon as a scene
/// placed again exists (its selection marks come a step later).
fn csg_of_index(root: Entity, index: usize, indices: &Query<(PrefabIndex,)>, parents: &Query<(Parent,)>, csgs: &Query<(Csg,)>) -> Option<Entity> {
    let entity = indices.view().iter().find(|(_, (i,))| i.instance == root && i.index as usize == index).map(|(e, _)| e)?;
    csg_object(entity, parents, csgs)
}

/// While a tab's brush mode is on (`brush { on }`) and a CSG object is
/// selected ([`brush_csg`]), what its face, edge and point brushes made (a
/// lamp's light, grass tufts) gets [`Hidden`], leaving the bare geometry,
/// its meshes, to edit; it loses it when brush mode goes off or the
/// selection leaves the object. Worked out again every step from the world
/// (a face's are made anew when it changes), so only
/// the marks differ from what's wanted change; and the objects are given
/// to the sim's `face brushes` ([`HIDE_BRUSH_MADE`]), which hides what it makes for
/// them as it makes it, so a rebuild (a gizmo drag, an edit) never shows
/// them for a frame. The object is found by the selection's place in the
/// file ([`SelectionState`]). Not while playing: the world is the game's then.
#[derive(Ports, Default)]
pub struct HideMade {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<HideTabs>,
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub csgs: In<Query<(Csg,)>>,
    #[input]
    pub made: In<Query<(BrushMade, Option<Hidden>)>>,
    #[output]
    pub states: Out<Store<HideMadeState>>,
    #[output]
    pub hidden: Out<Store<Hidden>>,
    #[output(provides = HIDE_BRUSH_MADE)]
    pub objects: Out<Vec<Entity>>,
}

#[okami_block::block]
impl Block for HideMade {
    fn process(&mut self, io: &Io) {
        let (commands, edited, play) = (io.read(self.commands), io.read(self.edited), io.read(self.phase));
        let (indices, parents, csgs) = (io.read(self.indices), io.read(self.parents), io.read(self.csgs));
        // The objects whose face brushes' entities are hidden now.
        let mut objects = Vec::new();
        // The tabs' scenes now: only what's in them is shown again.
        let mut roots = Vec::new();
        for (tab, (EditorTab { id }, state, selection)) in io.read(self.tabs).view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            for command in commands_for(&commands, id) {
                if let SceneCommand::Brush { on } = *command {
                    state.brush = on;
                }
            }
            let edited = edited.get(&tab).copied().unwrap_or_default();
            roots.extend(edited.root);
            if state.brush
                && !play.of(id).playing()
                && let Some(index) = selection.and_then(SelectionState::active)
            {
                objects.extend(edited.root.and_then(|root| csg_of_index(root, index, &indices, &parents, &csgs)));
            }
            io.write(self.states).set(tab, state);
        }
        io.write(self.objects).clone_from(&objects);
        let mut hidden = io.write(self.hidden);
        for (entity, (made, now)) in io.read(self.made).view().iter() {
            if !matches!(made.key, MadeKey::Face { .. } | MadeKey::Point { .. } | MadeKey::Edge { .. }) {
                continue;
            }
            let wanted = objects.contains(&made.grid);
            match (wanted, now.is_some()) {
                (true, false) => hidden.set(entity, Hidden {}),
                (false, true) if roots.contains(&parents.view().scene_of(entity)) => hidden.remove(entity),
                _ => {}
            }
        }
    }
}
