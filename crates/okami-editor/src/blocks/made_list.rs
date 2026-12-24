//! [`MadeList`]: what brushes made, for the Scene panel.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Parent, Query, PrefabIndex};
use okami_protocol::scene::{MadeItem, SceneEvent};
use okami_sim::voxel::BrushMade;

use super::{EDITED, Edited, PLAY_PHASE, PlayPhase};

/// Says `made { entities }`: every entity a brush or chunk generator made
/// in the edited file's grids, but overrides (the file's own entities,
/// which the panel shows from the text), each with the made entity of the
/// same maker it's under. Again whenever that changes (a stroke, the text
/// made again), not while playing (the world is the game's then). The
/// panel lists them under their grid; selecting one is `select { made }`.
#[derive(Ports, Default)]
pub struct MadeList {
    /// As last said (`None`: nothing yet).
    said: Option<Vec<MadeItem>>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub mades: In<Query<(BrushMade, Option<Parent>)>>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

#[okami_block::block]
impl Block for MadeList {
    fn process(&mut self, io: &Io) {
        if io.read(self.phase).away() {
            return;
        }
        let edited = *io.read(self.edited);
        let indices = io.read(self.indices);
        let mades = io.read(self.mades);
        let view = mades.view();
        let files = indices.view();
        let mut items: Vec<MadeItem> = view
            .iter()
            // An override is the file's: listed from the text.
            .filter(|&(entity, _)| files.get(entity).is_none())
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
            let key = |i: &MadeItem| (i.made.grid, i.made.cell.clone(), i.made.chunk.clone(), i.made.generator.clone(), i.made.name.clone());
            key(a).cmp(&key(b))
        });
        if self.said.as_ref() != Some(&items) {
            io.write(self.events).push(SceneEvent::Made { entities: items.clone() });
            self.said = Some(items);
        }
    }
}
