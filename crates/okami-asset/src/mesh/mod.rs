//! [`Mesh`]: a mesh's front end, and its geometry ([`MeshGeometry`]).
//!
//! A generator's mesh output (`.gen.toml`: a primitive, built into a binary
//! `.mesh`, loaded by [`MeshImporter`](crate::import::MeshImporter)), or
//! made in code: build the
//! geometry ([`MeshData::cube`], [`SkinnedMeshData::tube`], or your own),
//! then [`Mesh::insert`] it at a path such as `gen:cube`.

mod geometry;
mod levels;
mod skinned;
mod tangents;

use std::ops::Range;

use okami_block::Tag;
use glam::Vec3;

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource};

pub use geometry::{MeshData, Vertex};
pub use levels::{Coarser, MAX_LEVELS};
pub use skinned::{SkinnedMeshData, SkinnedVertex};
pub use tangents::tangents;

/// A mesh as everyone sees it: how big it is and whether it bends with a
/// skeleton; no vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    pub vertices: u32,
    /// As it is, its finest level.
    pub indices: u32,
    /// Its vertices follow a skeleton's joints ([`SkinnedVertex`]).
    pub skinned: bool,
    /// The smallest box holding every vertex (in the rest pose, if
    /// skinned). Both zero for an empty mesh.
    pub min: Vec3,
    pub max: Vec3,
    /// Its levels of detail, finest first: itself, then the coarser ones.
    /// Never empty.
    pub levels: Vec<MeshLevel>,
}

/// One of a mesh's levels of detail (docs/design/lod.md).
#[derive(Debug, Clone, PartialEq)]
pub struct MeshLevel {
    /// Its indices, all levels' one after another.
    pub indices: Range<u32>,
    /// About how far it is from the mesh as it is, in the mesh's own units
    /// ([`Coarser::error`]; 0 for the finest). Never less than the level before's.
    pub error: f32,
}

/// A mesh's vertices and indices, mailed once in
/// [`Loaded<Mesh>`](crate::Loaded).
#[derive(Debug, Clone)]
pub enum MeshGeometry {
    Static(MeshData),
    Skinned(SkinnedMeshData),
}

impl MeshGeometry {
    /// The front end for this geometry.
    pub fn front(&self) -> Mesh {
        let (positions, vertices, indices, skinned): (Vec<[f32; 3]>, usize, usize, bool) = match self {
            Self::Static(m) => {
                (m.vertices.iter().map(|v| v.position).collect(), m.vertices.len(), m.indices.len(), false)
            }
            Self::Skinned(m) => {
                (m.vertices.iter().map(|v| v.position).collect(), m.vertices.len(), m.indices.len(), true)
            }
        };
        let (min, max) = match positions.first() {
            None => (Vec3::ZERO, Vec3::ZERO),
            Some(&first) => positions.iter().fold((Vec3::from(first), Vec3::from(first)), |(min, max), &p| {
                (min.min(Vec3::from(p)), max.max(Vec3::from(p)))
            }),
        };
        let mut levels = vec![MeshLevel { indices: 0..indices as u32, error: 0.0 }];
        for coarser in self.coarser() {
            let start = levels.last().map_or(0, |l| l.indices.end);
            levels.push(MeshLevel { indices: start..start + coarser.indices.len() as u32, error: coarser.error });
        }
        Mesh { vertices: vertices as u32, indices: indices as u32, skinned, min, max, levels }
    }

    /// Its levels of detail after the finest.
    pub fn coarser(&self) -> &[Coarser] {
        match self {
            Self::Static(m) => &m.coarser,
            Self::Skinned(m) => &m.coarser,
        }
    }

    /// Why it can't be drawn, if it can't: an index past the last vertex,
    /// or a count of indices that isn't whole triangles (in any level).
    pub fn check(&self) -> Result<(), String> {
        let (vertices, indices) = match self {
            Self::Static(m) => (m.vertices.len(), &m.indices),
            Self::Skinned(m) => (m.vertices.len(), &m.indices),
        };
        for indices in std::iter::once(indices).chain(self.coarser().iter().map(|l| &l.indices)) {
            if indices.len() % 3 != 0 {
                return Err(format!("{} indices: not whole triangles", indices.len()));
            }
            if let Some(bad) = indices.iter().find(|&&i| i as usize >= vertices) {
                return Err(format!("index {bad} with {vertices} vertices"));
            }
        }
        Ok(())
    }
}

impl From<MeshData> for MeshGeometry {
    fn from(mesh: MeshData) -> Self {
        Self::Static(mesh)
    }
}

impl From<SkinnedMeshData> for MeshGeometry {
    fn from(mesh: SkinnedMeshData) -> Self {
        Self::Skinned(mesh)
    }
}

impl Mesh {
    /// `geometry` as the mesh at `path` (`gen:cube`): its front end now,
    /// its data to the backends through `port`. If `path` is live, that
    /// mesh is returned (the first wins).
    pub fn insert(
        registry: &Registry,
        port: &ContentPort<Mesh>,
        path: &str,
        geometry: impl Into<MeshGeometry>,
    ) -> Resource<Mesh> {
        let geometry = geometry.into();
        registry.insert(port, path, geometry.front(), geometry)
    }
}

impl Asset for Mesh {
    type Data = MeshGeometry;
    const KIND: &'static str = "mesh";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::mesh::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::mesh::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::mesh::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_s_front_end() {
        let mesh = MeshGeometry::from(MeshData::cube(2.0)).front();
        assert_eq!((mesh.vertices, mesh.indices, mesh.skinned), (24, 36, false));
        assert_eq!((mesh.min, mesh.max), (Vec3::splat(-1.0), Vec3::splat(1.0)));
    }

    #[test]
    fn a_tube_is_skinned_and_checks() {
        let geometry = MeshGeometry::from(SkinnedMeshData::tube(0.5, 2.0, 8, 4, 3));
        assert!(geometry.front().skinned);
        assert_eq!(geometry.check(), Ok(()));
    }

    #[test]
    fn bad_indices_fail_the_check() {
        let mut mesh = MeshData::quad(1.0);
        mesh.indices[0] = 99;
        assert!(MeshGeometry::from(mesh.clone()).check().unwrap_err().contains("index 99"));
        mesh.indices.pop();
        assert!(MeshGeometry::from(mesh).check().unwrap_err().contains("whole triangles"));
    }
}
