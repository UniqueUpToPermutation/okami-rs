//! [`ToolEdits`]: what the editor's tools did, for `apply edits`.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_protocol::scene::{SceneEvent, TabEvent};

use super::{EditorTab, TOOLS_DID};

/// What the tools did in a tab's scene in the last step they did anything,
/// on the tab.
#[derive(Debug, Clone, Default)]
pub struct ToolEditsState {
    /// How many steps they have: another number, other edits.
    pub count: u64,
    pub events: Vec<SceneEvent>,
}

impl okami_ecs::Component for ToolEditsState {}

/// Whether `event` says what a tool did to the scene.
pub(super) fn is_edit(event: &SceneEvent) -> bool {
    matches!(event, SceneEvent::Moved { .. } | SceneEvent::Resized { .. } | SceneEvent::Reshaped { .. } | SceneEvent::VoxelsPainted { .. })
}

/// Notes what the gizmo, the painting tool and the CSG tools did (`moved`,
/// `resized`, `reshaped`, `voxels_painted`), so `apply edits`, which runs
/// before them, has it at the next step.
#[derive(Ports, Default)]
pub struct ToolEdits {
    #[input(requests = TOOLS_DID)]
    pub events: In<Vec<TabEvent>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<ToolEditsState>)>>,
    #[output]
    pub states: Out<Store<ToolEditsState>>,
}

#[okami_block::block]
impl Block for ToolEdits {
    fn process(&mut self, io: &Io) {
        let events = io.read(self.events);
        for (tab, (EditorTab { id }, state)) in io.read(self.tabs).view().iter() {
            let events: Vec<SceneEvent> = events.iter().filter(|event| event.tab == *id).map(|event| event.event.clone()).collect();
            if !events.is_empty() {
                io.write(self.states).set(tab, ToolEditsState { count: state.map_or(0, |s| s.count) + 1, events });
            }
        }
    }
}
