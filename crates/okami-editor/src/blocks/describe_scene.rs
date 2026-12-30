//! [`DescribeScene`]: VS Code told what the scene is.

use std::sync::Arc;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_protocol::scene::{SceneEvent, TabEvent};

use super::{EditorTab, PerTab, SCENE_SAID, SceneSaid};
use crate::scene::{SceneDiff, SceneModel, wire};

/// What VS Code was last told of a tab's scene, on the tab.
#[derive(Debug, Clone, Default)]
pub struct ToldState {
    scene: Arc<SceneModel>,
    step: Option<u64>,
}

impl okami_ecs::Component for ToldState {}

/// Tells VS Code each tab's scene once it's opened (`scene_opened`, all of
/// it), then only what of it changed (`scene_changed`), whoever changed it
/// (docs/design/scene-session.md §6): its panels show that, and read no file.
#[derive(Ports, Default)]
pub struct DescribeScene {
    #[input(requests = SCENE_SAID)]
    pub scenes: In<PerTab<SceneSaid>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<ToldState>)>>,
    #[output]
    pub states: Out<Store<ToldState>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for DescribeScene {
    fn process(&mut self, io: &Io) {
        let (scenes, tabs) = (io.read(self.scenes), io.read(self.tabs));
        for (tab, (EditorTab { id }, told)) in tabs.view().iter() {
            let Some(SceneSaid { scene, step, opened }) = scenes.get(&tab) else { continue };
            let told = told.filter(|_| !opened);
            if told.is_some_and(|t| Arc::ptr_eq(&t.scene, scene) && t.step == *step) {
                continue;
            }
            let order = || scene.order.iter().map(|id| id.0).collect();
            let event = match told {
                None => {
                    let (entities, parts) = wire::said(scene, &scene.order, scene.parts.keys());
                    Some(SceneEvent::SceneOpened { entities, parts, step: *step })
                }
                Some(told) => {
                    let diff = SceneDiff::between(&told.scene, scene);
                    let (entities, parts) = wire::said(scene, &wire::changed(&diff), &diff.parts);
                    let gone = diff.despawned.iter().map(|id| id.0).collect();
                    let spawned = diff.spawned.iter().map(|id| id.0).collect();
                    let changed = !diff.is_empty() || told.step != *step;
                    changed.then(|| SceneEvent::SceneChanged { entities, spawned, gone, order: diff.order.then(order), parts, step: *step })
                }
            };
            io.write(self.events).extend(event.map(|event| TabEvent::new(id.clone(), event)));
            io.write(self.states).set(tab, ToldState { scene: scene.clone(), step: *step });
        }
    }
}
