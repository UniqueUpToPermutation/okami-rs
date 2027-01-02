//! Static meshes: indexed triangle geometry drawn with per-instance
//! transforms and user-written shaders (kind `mesh`).
//!
//! The scene component is [`MeshDraw`] (a [`Mesh`] asset, a material whose
//! shader is of kind `mesh`, a colour); [`MeshPrep`] draws them. The shader
//! side of the contract is [`PRELUDE`] (`prelude.wgsl`).

mod prep;
mod renderer;

use okami_asset::{Material, Mesh, Resource};
use glam::Vec4;

pub use okami_asset::mesh::{MeshData, Vertex};
pub use prep::MeshPrep;
pub use renderer::{MESH_COLOR, MESH_ID, MESH_OCCLUSION, MESH_SHADOW, MeshOcclusion, MeshColorPass, MeshIdPass, MeshRenderer, MeshShadow, MESH_TRANSPARENT, MeshTransparent};
pub(crate) use prep::{INSTANCE_SIZE, VERTEX_BUFFERS};

/// The WGSL contract prepended to every `mesh` shader (after the globals
/// and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// An object's static mesh (a component of the scene), drawn where its
/// [`Transform`](crate::Transform) puts it. Its fields reach the shader as
/// `InstanceIn` (see [`PRELUDE`]); its shader's `struct Instance` values
/// are the object's [`InstanceValues`](crate::InstanceValues). Not drawn
/// until its mesh and material have backends.
///
/// In a scene file: `[entity.MeshDraw]` with `mesh`, `material` (paths;
/// no material: the engine's default, a purple and orange checker,
/// [`DEFAULT_MATERIAL`](okami_asset::import::engine::DEFAULT_MATERIAL)) and
/// `color` (default white).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(try_from = "MeshDrawFile")]
pub struct MeshDraw {
    pub mesh: Resource<Mesh>,
    /// Its shader must be of kind `mesh`.
    pub material: Resource<Material>,
    #[serde(default = "crate::scene::white")]
    pub color: Vec4,
}

/// [`MeshDraw`] as a file writes it: its material may be left out.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshDrawFile {
    mesh: Resource<Mesh>,
    #[serde(default)]
    material: Option<Resource<Material>>,
    #[serde(default = "crate::scene::white")]
    color: Vec4,
}

impl TryFrom<MeshDrawFile> for MeshDraw {
    type Error = String;

    /// No material: the engine's default, loaded through the file's
    /// context as any path it names is.
    fn try_from(file: MeshDrawFile) -> Result<Self, String> {
        let material = match file.material {
            Some(material) => material,
            None => okami_asset::import::LoadContext::current()
                .ok_or("the default material, read with no LoadContext entered")?
                .load::<Material>(okami_asset::import::engine::DEFAULT_MATERIAL)
                .map_err(|err| err.to_string())?,
        };
        Ok(Self { mesh: file.mesh, material, color: file.color })
    }
}

impl MeshDraw {
    pub fn new(mesh: Resource<Mesh>, material: Resource<Material>) -> Self {
        Self { mesh, material, color: Vec4::ONE }
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
}
