//! Keeps the trees over mesh data that entities ask for
//! ([`PointBvh`], [`FaceBvh`]: docs/design/data-and-brushes.md §2).

use std::collections::BTreeSet;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Changed, Entity, Query, Store};
use okami_geometry::{EdgeTopology, FaceBvh, FaceTopology, MeshRef, PointBvh, Points};

/// An entity's trees and the mesh data they're of.
type TreeQuery = Query<(Option<PointBvh>, Option<FaceBvh>, Option<Points>, Option<EdgeTopology>, Option<FaceTopology>)>;

/// Brings an entity's [`PointBvh`] and [`FaceBvh`] up to its mesh data when
/// either changes: in the world a step after the data. One whose data is
/// gone, or is no mesh, is of nothing.
#[derive(Ports, Default)]
pub struct BvhKeeper {
    #[input]
    pub point_trees_changed: In<Changed<PointBvh>>,
    #[input]
    pub face_trees_changed: In<Changed<FaceBvh>>,
    #[input]
    pub points_changed: In<Changed<Points>>,
    #[input]
    pub edges_changed: In<Changed<EdgeTopology>>,
    #[input]
    pub faces_changed: In<Changed<FaceTopology>>,
    #[input]
    pub trees: In<TreeQuery>,
    #[output(initial = Store::derived())]
    pub point_trees: Out<Store<PointBvh>>,
    #[output(initial = Store::derived())]
    pub face_trees: Out<Store<FaceBvh>>,
}

#[okami_block::block]
impl Block for BvhKeeper {
    /// The scene editor's tools may ask them too.
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &Io) {
        let (points, edges, faces) = (io.read(self.points_changed), io.read(self.edges_changed), io.read(self.faces_changed));
        let mut dirty: BTreeSet<Entity> = BTreeSet::new();
        dirty.extend(io.read(self.point_trees_changed).set());
        dirty.extend(io.read(self.face_trees_changed).set());
        for changed in [points.set(), points.removed(), edges.set(), edges.removed(), faces.set(), faces.removed()] {
            dirty.extend(changed);
        }
        if dirty.is_empty() {
            return;
        }
        let trees = io.read(self.trees);
        let trees = trees.view();
        let (no_points, no_edges, no_faces) = Default::default();
        for entity in dirty {
            let Some((point_tree, face_tree, points, edges, faces)) = trees.get(entity) else { continue };
            if let Some(tree) = point_tree.and_then(|tree| tree.updated(points.unwrap_or(&no_points))) {
                io.write(self.point_trees).set(entity, tree);
            }
            let Some(tree) = face_tree else { continue };
            let parts = (points.unwrap_or(&no_points), edges.unwrap_or(&no_edges), faces.unwrap_or(&no_faces));
            let updated = match MeshRef::new(parts.0, parts.1, parts.2) {
                Ok(mesh) => tree.updated(mesh),
                Err(_) => (*tree != FaceBvh::default()).then(FaceBvh::default),
            };
            if let Some(tree) = updated {
                io.write(self.face_trees).set(entity, tree);
            }
        }
    }
}
