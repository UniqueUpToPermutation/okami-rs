//! Which debug visualizers are on, as chosen in VS Code's Debugging tab.

use std::{collections::BTreeSet, sync::Arc};

use okami_block::Tag;

/// The debug visualizers turned on, by name. A block that draws one asks
/// for them by tag, as for the window's input, and keeps the newest:
/// `#[inbox(requests = VISUALIZERS)] shown: Inbox<Visualizers>`.
///
/// Provided by the connection to VS Code ([`WriteVsCode`](crate::WriteVsCode)),
/// or in the scene editor's helper, which has none, by its editor. With no
/// provider nothing arrives: none are on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Visualizers(Arc<BTreeSet<String>>);

pub const VISUALIZERS: Tag<Visualizers> = Tag::named("okami::visualizers");

/// The navigation graphs: nodes and edges.
pub const NAVIGATION: &str = "navigation";
/// The colliders' shapes.
pub const COLLIDERS: &str = "colliders";
/// The collision world's trees: each scene's TLAS.
pub const COLLISION_TREES: &str = "collision_trees";
/// The box the renderer culls each entity by.
pub const BOUNDS: &str = "bounds";
/// The bounding volume tree it finds them with.
pub const BOUNDS_TREE: &str = "bounds_tree";
/// Which of its levels of detail each mesh is drawn as.
pub const MESH_LEVELS: &str = "mesh_levels";
/// How dark ambient occlusion makes each pixel, in the picture's place.
pub const OCCLUSION: &str = "occlusion";

impl Visualizers {
    pub fn has(&self, name: &str) -> bool {
        self.0.contains(name)
    }
}

impl FromIterator<String> for Visualizers {
    fn from_iter<I: IntoIterator<Item = String>>(names: I) -> Self {
        Self(Arc::new(names.into_iter().collect()))
    }
}
