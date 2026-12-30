//! [`EditHistory`]: undo and redo.

use std::sync::Arc;

use super::{Change, SceneModel};

/// What undoes each edit made to a scene, on its root: an entry holds what
/// was there before, as changes, like the ECS's histories do, but by edit
/// rather than by frame, and kept as long as the scene is open.
#[derive(Debug, Clone, Default)]
pub struct EditHistory {
    // Shared: a history is copied with its tab's state.
    done: Vec<Arc<Step>>,
    undone: Vec<Arc<Step>>,
    /// The last step takes no more edits ([`close`](Self::close)).
    closed: bool,
}

impl okami_ecs::Component for EditHistory {}

#[derive(Debug, Clone)]
struct Step {
    id: u64,
    changes: Vec<Change>,
}

impl EditHistory {
    /// Do `changes` to `scene`, to be undone in one step with every edit
    /// before it of the same `step` (a value dragged). Nothing's left to
    /// redo then.
    pub fn edit(&mut self, scene: &mut SceneModel, step: u64, changes: &[Change]) -> Result<(), String> {
        let mut before = scene.apply(changes)?;
        self.undone.clear();
        match self.done.last_mut().filter(|last| last.id == step && !self.closed) {
            Some(last) => {
                let last = Arc::make_mut(last);
                // What a component was before the step is known already.
                before.retain(|change| match change {
                    Change::Set { entity, component, at: None, .. } => !last.changes.iter().any(
                        |c| matches!(c, Change::Set { entity: e, component: n, .. } | Change::Remove { entity: e, component: n } if e == entity && n == component),
                    ),
                    _ => true,
                });
                before.append(&mut last.changes);
                last.changes = before;
            }
            None => self.done.push(Arc::new(Step { id: step, changes: before })),
        }
        self.closed = false;
        Ok(())
    }

    /// No more edits join the last step, whatever theirs.
    pub fn close(&mut self) {
        self.closed = true;
    }

    /// Undo the last step. `None`: there's none.
    pub fn undo(&mut self, scene: &mut SceneModel) -> Option<Result<(), String>> {
        self.closed = true; // a drag that goes on is a step of its own
        Self::back(&mut self.done, &mut self.undone, scene)
    }

    /// Do again the last step undone. `None`: there's none.
    pub fn redo(&mut self, scene: &mut SceneModel) -> Option<Result<(), String>> {
        self.closed = true; // a drag that goes on is a step of its own
        Self::back(&mut self.undone, &mut self.done, scene)
    }

    fn back(from: &mut Vec<Arc<Step>>, to: &mut Vec<Arc<Step>>, scene: &mut SceneModel) -> Option<Result<(), String>> {
        let step = from.pop()?;
        Some(match scene.apply(&step.changes) {
            Ok(changes) => {
                to.push(Arc::new(Step { id: step.id, changes }));
                Ok(())
            }
            Err(err) => {
                from.push(step); // the scene's as it was: so is the list
                Err(err)
            }
        })
    }

    /// The step the scene is at (`None`: as it was opened, or undone to there).
    pub fn at(&self) -> Option<u64> {
        self.done.last().map(|step| step.id)
    }
}
