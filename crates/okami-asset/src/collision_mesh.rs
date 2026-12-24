//! Triangle meshes for collision (`CollisionMesh`): what a
//! `Collider`'s `mesh` shape names (okami-sim), shared by every collider
//! naming it. Made in code for now (CSG objects' colliders,
//! design/csg.md); importers making them from mesh files may follow.

use std::sync::Arc;

use glam::Vec3;
use okami_block::Tag;
use okami_geometry::{MeshError, TriangleMesh};

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource};

/// A triangle mesh to collide with: its triangles in a BVH
/// ([`TriangleMesh`]), built once when it's made. The front end is all
/// there is: no backend needs more, so its data is `()`.
#[derive(Clone, Debug)]
pub struct CollisionMesh {
    pub mesh: Arc<TriangleMesh>,
}

impl CollisionMesh {
    /// `vertices` and `triangles` as the collision mesh at `path`, its BVH
    /// built now; announced through `port` (content passes it on, and
    /// says when it's released). If `path` is live, that mesh is returned.
    pub fn insert(
        registry: &Registry,
        port: &ContentPort<CollisionMesh>,
        path: &str,
        vertices: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
    ) -> Result<Resource<CollisionMesh>, MeshError> {
        if let Some(live) = registry.get(path) {
            return Ok(live);
        }
        let mesh = Arc::new(TriangleMesh::new(vertices, triangles)?);
        Ok(registry.insert(port, path, CollisionMesh { mesh }, ()))
    }
}

impl Asset for CollisionMesh {
    type Data = ();
    const KIND: &'static str = "collision mesh";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::collision_mesh::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::collision_mesh::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::collision_mesh::release");
}
