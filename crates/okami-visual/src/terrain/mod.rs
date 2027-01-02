//! Terrain: ground standing on a heightmap, drawn in patches, finer near the
//! camera (kind `terrain`; docs/design/terrain.md).
//!
//! The scene components are [`TextureCollection`](crate::TextureCollection) (the
//! heights) and beside it [`Terrain`] (a material
//! whose shader is of kind `terrain`, how big it is). [`TerrainBrush`] keeps the
//! heights on the GPU, as they're changed; [`TerrainPrep`] picks
//! each camera's patches (and each shadow map's) and lists them for the passes. The shader side of the contract is
//! [`PRELUDE`] (`prelude.wgsl`).

mod brush;
mod cover;
mod layers;
mod patches;
mod prep;
mod renderer;
mod sculpt;

use glam::Vec2;
use okami_asset::{Material, Resource};
use okami_ecs::Component;

pub use brush::{Grounds, TerrainBrush};
pub use cover::{COVER_COLOR, CoverColorPass, CoverKind, CoverPrep, GroundCover};
pub use sculpt::{Dab, SCULPTED, SculptTool, Sculpted, Stroke};
pub(crate) use brush::GroundTextures;
pub(crate) use layers::{LayerArrays, Paint};
pub(crate) use patches::Ground;
pub use prep::TerrainPrep;
pub(crate) use prep::VERTEX_BUFFERS;
pub use renderer::{
    TERRAIN_COLOR, TERRAIN_ID, TERRAIN_OCCLUSION, TERRAIN_SHADOW, TerrainOcclusion, TerrainColorPass, TerrainIdPass, TerrainRenderer, TerrainShadow,
};

/// The WGSL contract prepended to every `terrain` shader (after the globals
/// and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`.
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// Ground standing on the heights of the
/// [`TextureCollection`](crate::TextureCollection) beside it: its middle at the entity's place, its
/// lowest possible height there, `size` across. Moved, turned and scaled
/// by the entity's transform. Not drawn until its heights and material
/// have backends.
///
/// In a scene file: `[entity.Terrain]` with `material` (a path),
/// `size = [1000.0, 1000.0]`, `height = 100.0` and `detail` (default 1).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Terrain {
    /// Its shader must be of kind `terrain`; a blended one isn't drawn.
    pub material: Resource<Material>,
    /// How far it goes, across (x) and down (z).
    #[serde(default = "default_size")]
    pub size: Vec2,
    /// How high the heights' white is over its black.
    #[serde(default = "default_height")]
    pub height: f32,
    /// How far each level of detail reaches, 1 the least: at 2, twice as
    /// far (up to four times the patches).
    #[serde(default = "default_detail")]
    pub detail: f32,
}

fn default_size() -> Vec2 {
    Vec2::splat(1000.0)
}

fn default_height() -> f32 {
    100.0
}

fn default_detail() -> f32 {
    1.0
}

impl Component for Terrain {}

impl Terrain {
    /// `size` across (x, z), `height` from black to white.
    pub fn new(material: Resource<Material>, size: Vec2, height: f32) -> Self {
        Self { material, size, height, detail: 1.0 }
    }

    pub fn with_detail(mut self, detail: f32) -> Self {
        self.detail = detail;
        self
    }

    /// It, placed by `world`.
    pub(crate) fn ground(&self, world: glam::Mat4) -> Ground {
        Ground { world, size: glam::Vec3::new(self.size.x, self.height, self.size.y) }
    }
}
