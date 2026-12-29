//! [`EditHistory`]: undo and redo.

use super::{Change, SceneModel, model::Applied};

/// What undoes each edit made to a scene, on its root: an entry holds what
/// was there before, as changes, like the ECS's histories do, but by edit
/// rather than by frame, and kept as long as the scene is open.
#[derive(Debug, Clone, Default)]
pub struct EditHistory {
    done: Vec<Step>,
    undone: Vec<Step>,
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
    pub fn edit(&mut self, scene: &mut SceneModel, step: u64, changes: &[Change]) -> Result<Applied, String> {
        let applied = scene.apply(changes)?;
        self.undone.clear();
        match self.done.last_mut().filter(|last| last.id == step) {
            Some(last) => {
                let mut before = applied.undo.clone();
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
            None => self.done.push(Step { id: step, changes: applied.undo.clone() }),
        }
        Ok(applied)
    }

    /// Undo the last step. `None`: there's none.
    pub fn undo(&mut self, scene: &mut SceneModel) -> Option<Result<Applied, String>> {
        Self::back(&mut self.done, &mut self.undone, scene)
    }

    /// Do again the last step undone. `None`: there's none.
    pub fn redo(&mut self, scene: &mut SceneModel) -> Option<Result<Applied, String>> {
        Self::back(&mut self.undone, &mut self.done, scene)
    }

    fn back(from: &mut Vec<Step>, to: &mut Vec<Step>, scene: &mut SceneModel) -> Option<Result<Applied, String>> {
        let step = from.pop()?;
        let applied = scene.apply(&step.changes);
        match &applied {
            Ok(applied) => to.push(Step { id: step.id, changes: applied.undo.clone() }),
            Err(_) => from.push(step), // the scene's as it was: so is the list
        }
        Some(applied)
    }

    /// The step the scene is at (`None`: as it was opened, or undone to there).
    pub fn at(&self) -> Option<u64> {
        self.done.last().map(|step| step.id)
    }
}
