//! [`Pick`]: what's drawn at a pixel, asked of the renderer.

use std::collections::VecDeque;

use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex};
use okami_sim::voxel::BrushMade;
use okami_protocol::scene::SceneEvent;
use okami_visual::{PICKED, PickRequest, Picked};

use super::{EDITED, Edited, FRAME_DUE, PICK_ASK, PICK_REQUEST, PICKED_FILE, PLAY_PHASE, PickAsk, PickedFile, PlayPhase};

/// How far around a click (pixels) a pick looks: thin things are hard to
/// hit exactly.
const PICK_RADIUS: u32 = 3;

/// Asks the renderer what's drawn where the view says (a click, a drop):
/// the request goes with the next frame's delta (the renderer draws only
/// when one comes, and picks in that frame), the answer comes by mail.
/// A click's answer is the file's entity it is or is part of (an entity of
/// a nested scene: the file's entity holding it), or an entity a brush
/// made (the outermost under the file's: what an override names), for
/// the selection; a
/// drop's is said (`placed`: where it lands and what's under it). Nothing
/// is picked while playing.
#[derive(Ports, Default)]
pub struct Pick {
    /// Asked, waiting for a frame.
    asked: Option<PickAsk>,
    /// Sent, waiting for the answer (in order).
    sent: VecDeque<PickAsk>,
    #[input(requests = PICK_ASK)]
    pub ask: In<Option<PickAsk>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    /// What the renderer picked.
    #[inbox(capacity = 8, requests = PICKED)]
    pub picked: Inbox<Picked>,
    #[output(provides = PICK_REQUEST)]
    pub request: Out<Option<PickRequest>>,
    #[output(provides = PICKED_FILE)]
    pub picked_file: Out<Option<PickedFile>>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

#[okami_block::block]
impl Block for Pick {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        let answers: Vec<Picked> = io.receive(self.picked).collect();
        if phase.playing() {
            // The play's entities: nothing of the file's (locked).
            self.asked = None;
            self.sent.clear();
            return;
        }
        if let Some(ask) = *io.read(self.ask) {
            self.asked = Some(ask);
        }
        if *io.read(self.frame_due)
            && let Some(ask) = self.asked.take()
        {
            let request = match ask {
                PickAsk::Click { x, y, .. } => PickRequest { x, y, radius: PICK_RADIUS },
                PickAsk::Place { x, y, .. } => PickRequest { x, y, radius: 0 },
            };
            *io.write(self.request) = Some(request);
            self.sent.push_back(ask);
        }
        let edited = *io.read(self.edited);
        let (entities, parents, mades) = (io.read(self.entities), io.read(self.parents), io.read(self.mades));
        for picked in answers {
            let Some(ask) = self.sent.pop_front() else { continue };
            let entity = edited.file_index(&entities, &parents, picked.entity);
            match ask {
                PickAsk::Click { toggle, .. } => {
                    let made = made_under_file(&edited, &entities, &parents, &mades, picked.entity);
                    let made = made.and_then(|m| super::made_ref(&edited, &entities, mades.view().get(m)?.0));
                    *io.write(self.picked_file) = Some(PickedFile { entity, toggle, made });
                }
                PickAsk::Place { point, .. } => {
                    io.write(self.events).push(SceneEvent::Placed { point: point.to_array(), entity });
                }
            }
        }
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
