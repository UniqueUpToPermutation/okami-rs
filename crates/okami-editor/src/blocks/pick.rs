//! [`Pick`]: what's drawn at a pixel, asked of the renderer.

use std::collections::VecDeque;

use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex, Store};
use okami_ecs::{Children, WorldTransform};
use okami_sim::{Csg, CsgMade, CsgShape, object_solid, voxel::BrushMade};
use okami_visual::{
    Transform,
    glam::{Mat4, Vec3},
};
use okami_protocol::scene::{SceneEvent, TabEvent};
use okami_visual::{PICKED, PickRequest, Picked};

use super::{EDITED, EditorTab, Edited, FRAME_DUE, PICK_ASK, PICK_REQUEST, PICKED_FILE, PLAY_PHASE, PerTab, PickAsk, PickedFile, Play, target_name};

/// How far around a click (pixels) a pick looks: thin things are hard to
/// hit exactly.
const PICK_RADIUS: u32 = 3;

/// Each tab's picks, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct PickState {
    /// Asked, waiting for a frame.
    asked: Option<PickAsk>,
    /// Sent, waiting for the answer (in order).
    sent: VecDeque<PickAsk>,
}

impl okami_ecs::Component for PickState {}

/// Asks the renderer what's drawn where a tab's view says (a click, a drop):
/// the request goes with the next frame's delta (the renderer draws only
/// when one comes, and picks in that frame), in the tab's picture (its
/// target), the answer comes by mail.
/// A click's answer is the file's entity it is or is part of (an entity of
/// a nested scene: the file's entity holding it), or an entity a brush
/// made (the outermost under the file's: what an override names), for
/// the selection; a
/// drop's is said (`placed`: where it lands and what's under it). Nothing
/// is picked while playing. Its state a [`PickState`] on the tab.
#[derive(Ports, Default)]
pub struct Pick {
    #[input(requests = PICK_ASK)]
    pub ask: In<PerTab<PickAsk>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<PickState>)>>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    /// What CSG objects made, the objects and their primitives: a pick
    /// on a CSG object's mesh is the primitive whose face is there.
    #[input]
    pub csg_made: In<Query<(CsgMade,)>>,
    #[input]
    pub csg_objects: In<CsgObjects>,
    #[input]
    pub csg_shapes: In<Query<(CsgShape, Option<Transform>)>>,
    /// What the renderer picked.
    #[inbox(capacity = 8, requests = PICKED)]
    pub picked: Inbox<Picked>,
    #[output]
    pub states: Out<Store<PickState>>,
    #[output(provides = PICK_REQUEST)]
    pub request: Out<Vec<PickRequest>>,
    #[output(provides = PICKED_FILE)]
    pub picked_file: Out<PerTab<PickedFile>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for Pick {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let mut answers: Vec<Picked> = io.receive(self.picked).collect();
        let (asks, tabs, edited_all) = (io.read(self.ask), io.read(self.tabs), io.read(self.edited));
        let (entities, parents, mades) = (io.read(self.entities), io.read(self.parents), io.read(self.mades));
        let due = *io.read(self.frame_due);
        let mut requests = Vec::new();
        let mut picked_files = PerTab::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let target = target_name(id);
            let (ours, others): (Vec<Picked>, Vec<Picked>) =
                answers.drain(..).partition(|p| p.request.target.as_deref() == Some(target.as_str()));
            answers = others;
            if play.of(id).playing() {
                // The play's entities: nothing of the file's (locked).
                io.write(self.states).set(tab, PickState::default());
                continue;
            }
            if let Some(ask) = asks.get(&tab) {
                state.asked = Some(*ask);
            }
            if due && let Some(ask) = state.asked.take() {
                let (x, y, radius) = match ask {
                    PickAsk::Click { x, y, .. } => (x, y, PICK_RADIUS),
                    PickAsk::Place { x, y, .. } => (x, y, 0),
                };
                requests.push(PickRequest { x, y, radius, target: Some(target.clone()) });
                state.sent.push_back(ask);
            }
            let edited = edited_all.get(&tab).copied().unwrap_or_default();
            for picked in ours {
                let Some(ask) = state.sent.pop_front() else { continue };
                let ray = match ask {
                    PickAsk::Click { ray, .. } | PickAsk::Place { ray, .. } => ray,
                };
                let face = self.csg_face(io, picked.entity, ray);
                let entity = edited.file_index(&entities, &parents, face.as_ref().map(|(p, _)| *p).or(picked.entity));
                match ask {
                    PickAsk::Click { toggle, .. } if face.is_some() => {
                        let face = face.map(|(_, name)| name);
                        picked_files.insert(tab, PickedFile { entity, toggle, made: None, face });
                    }
                    PickAsk::Click { toggle, .. } => {
                        let made = made_under_file(&edited, &entities, &parents, &mades, picked.entity);
                        let made = made.and_then(|m| super::made_ref(&edited, &entities, mades.view().get(m)?.0));
                        picked_files.insert(tab, PickedFile { entity, toggle, made, face: None });
                    }
                    PickAsk::Place { point, .. } => {
                        let face = face.map(|(_, name)| name.to_owned());
                        let placed = SceneEvent::Placed { point: point.to_array(), entity, face };
                        io.write(self.events).push(TabEvent::new(id.clone(), placed));
                    }
                }
            }
            io.write(self.states).set(tab, state);
        }
        *io.write(self.request) = requests;
        *io.write(self.picked_file) = picked_files;
    }
}

/// A CSG object, its primitives (in order) and where it is.
type CsgObjects = Query<(Csg, Option<Children>, Option<WorldTransform>)>;

impl Pick {
    /// If `picked` is a mesh a CSG object made: the primitive whose face
    /// `ray` (world) enters first, and the face's name. The object's solid
    /// is built again for it (a click is rare; the keeper keeps no solid).
    fn csg_face(&self, io: &Io, picked: Option<Entity>, ray: Option<(Vec3, Vec3)>) -> Option<(Entity, String)> {
        let (made, objects, shapes) = (io.read(self.csg_made), io.read(self.csg_objects), io.read(self.csg_shapes));
        let (shapes, objects) = (shapes.view(), objects.view());
        let object = made.view().get(picked?)?.0.object;
        let (csg, children, world) = objects.get(object)?;
        let (origin, direction) = ray?;
        let to_local = world.map_or(Mat4::IDENTITY, |w| w.matrix()).inverse();
        let children = children.map(|c| c.as_slice()).unwrap_or_default();
        let solid = object_solid(csg, children, |e| shapes.get(e));
        let (face, _) = solid.raycast(to_local.transform_point3(origin), to_local.transform_vector3(direction))?;
        let primitive = Entity::from_bits(face.primitive);
        let (shape, _) = shapes.get(primitive)?;
        Some((primitive, shape.face_name(face.face).to_owned()))
    }
}

/// The outermost entity a brush made that `entity` is or is part of, below
/// the file's entity holding it (none: it's the file's own, or no brush's).
fn made_under_file(
    edited: &Edited,
    entities: &Query<(PrefabIndex,)>,
    parents: &Query<(Parent,)>,
    mades: &Query<(BrushMade,)>,
    entity: Option<Entity>,
) -> Option<Entity> {
    let root = edited.root?;
    let (entities, parents, mades) = (entities.view(), parents.view(), mades.view());
    let (mut at, mut made) = (entity, None);
    while let Some(entity) = at {
        if entities.get(entity).is_some_and(|(i,)| i.instance == root && (i.index as usize) < edited.entities) {
            break; // the file's own (an override is too)
        }
        if mades.get(entity).is_some() {
            made = Some(entity);
        }
        at = parents.get(entity).map(|(p,)| p.get());
    }
    made
}
