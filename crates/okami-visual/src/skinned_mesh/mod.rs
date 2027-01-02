//! Skinned meshes: geometry deformed by a skeleton of joints, posed every
//! frame (kind `skinned`).
//!
//! * Geometry ([`SkinnedMeshData`], a [`Mesh`] asset) stores, per vertex,
//!   up to four joints and weights.
//! * A skeleton ([`okami_asset::Skeleton`]) is a joint hierarchy plus its
//!   rest pose.
//! * An object's [`SkinnedDraw`] is posed by the *local* transform of every
//!   joint ([`Pose`](crate::Pose), a component, sent when it changes): its
//!   own, or that of the nearest entity above it that has one, so a
//!   character made of several meshes has one pose.
//!   [`SkinnedPrep`] walks the hierarchy and uploads one skinning matrix
//!   per joint.
//!
//! The shader side of the contract is [`PRELUDE`] (`prelude.wgsl`).

mod prep;
mod renderer;
mod skeleton;

use okami_asset::{Material, Mesh, Resource, Skeleton as SkeletonAsset};
use glam::Vec4;

pub use okami_asset::mesh::{SkinnedMeshData, SkinnedVertex};
pub(crate) use prep::VERTEX_BUFFERS;
pub use prep::SkinnedPrep;
pub use renderer::{SKINNED_COLOR, SKINNED_ID, SKINNED_OCCLUSION, SKINNED_SHADOW, SkinnedOcclusion, SkinnedColorPass, SkinnedIdPass, SkinnedRenderer, SkinnedShadow, SKINNED_TRANSPARENT, SkinnedTransparent};
pub(crate) use skeleton::Skeleton;

/// The WGSL contract prepended to every `skinned` shader (after the
/// globals and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// An object's skinned mesh (a component of the scene), drawn where its
/// transform puts it, in its [`Pose`](crate::Pose) or that of the nearest
/// entity above it with one. Not drawn until its
/// mesh, skeleton and material have backends.
///
/// In a scene file: `[entity.SkinnedDraw]` with `mesh`, `skeleton`,
/// `material` (paths) and `color` (default white).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(deny_unknown_fields)]
pub struct SkinnedDraw {
    /// Of skinned vertices.
    pub mesh: Resource<Mesh>,
    pub skeleton: Resource<SkeletonAsset>,
    /// Its shader must be of kind `skinned`.
    pub material: Resource<Material>,
    #[serde(default = "crate::scene::white")]
    pub color: Vec4,
}

impl SkinnedDraw {
    pub fn new(mesh: Resource<Mesh>, skeleton: Resource<SkeletonAsset>, material: Resource<Material>) -> Self {
        Self { mesh, skeleton, material, color: Vec4::ONE }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}
