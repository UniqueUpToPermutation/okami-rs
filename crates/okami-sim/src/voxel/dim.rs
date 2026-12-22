//! The two dimensions grids come in (docs/design/2d.md §1): [`Voxels`]
//! (3D cells, `IVec3`) and [`Pixels`] (2D cells, `IVec2`). The keeper, the
//! collector, brush types and chunk generators are generic over [`Dim`];
//! underneath, cells are kept the same way (a pixel grid's chunks are one
//! cell deep, its cells at z = 0).

use std::{fmt::Debug, hash::Hash, sync::Arc};

use glam::{IVec2, IVec3, UVec2, UVec3, Vec2, Vec3};
use okami_block::Tag;

use super::{BrushEvents, GridChanges, MadeKey, SetCells};

/// A grid's dimension: its cell type, how a cell is kept (as an `IVec3`),
/// its tags and its made entities' keys. Implemented by [`Voxels`] and
/// [`Pixels`] only.
pub trait Dim: Copy + Eq + Debug + Default + Send + Sync + 'static {
    /// A cell's coordinate as games see it.
    type Cell: Copy + Eq + Hash + Debug + Send + Sync + 'static;
    /// A size or offset as games see it (a cell's size: `Vec3` or `Vec2`).
    type Size: Copy + Debug + PartialEq + Send + Sync + 'static;
    /// Its component's name in scene files (`VoxelGrid`, `PixelGrid`).
    const COMPONENT: &'static str;
    /// The number of axes (3 or 2).
    const AXES: usize;
    /// The keeper's output.
    const CHANGES: Tag<GridChanges<Self>>;
    /// The collector's output, for brush types' blocks.
    const EVENTS: Tag<BrushEvents<Self>>;
    /// The keeper's inbox, for run-time edits.
    const EDITS: Tag<SetCells<Self>>;

    /// `cell` as it's kept.
    fn to3(cell: Self::Cell) -> IVec3;
    /// A kept cell as games see it.
    fn from3(cell: IVec3) -> Self::Cell;
    /// A cell's size as kept (a pixel's depth is 1).
    fn size3(size: Self::Size) -> Vec3;
    /// A kept cell size as games see it.
    fn size_from3(size: Vec3) -> Self::Size;
    /// A chunk's size as kept (a pixel grid's chunks are one cell deep).
    fn chunk3(chunk: [u32; 3]) -> UVec3;
    /// How far along z a brush of `reach` looks (0 for pixels).
    fn depth(reach: i32) -> i32;
    /// The key of what the brush of `cell` makes.
    fn cell_key(cell: IVec3) -> MadeKey;
    /// The key of what `generator` makes of `chunk`.
    fn chunk_key(generator: Arc<str>, chunk: IVec3) -> MadeKey;
}

/// 3D grids: [`VoxelGrid`](super::VoxelGrid), cells `IVec3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Voxels;

/// 2D grids: [`PixelGrid`](super::PixelGrid), cells `IVec2` in the grid
/// entity's XY plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pixels;

impl Dim for Voxels {
    type Cell = IVec3;
    type Size = Vec3;
    const COMPONENT: &'static str = "VoxelGrid";
    const AXES: usize = 3;
    const CHANGES: Tag<GridChanges<Self>> = Tag::named("okami_sim::voxel_changes");
    const EVENTS: Tag<BrushEvents<Self>> = Tag::named("okami_sim::voxel_events");
    const EDITS: Tag<SetCells<Self>> = Tag::named("okami_sim::voxel_edits");

    fn to3(cell: IVec3) -> IVec3 {
        cell
    }
    fn from3(cell: IVec3) -> IVec3 {
        cell
    }
    fn size3(size: Vec3) -> Vec3 {
        size
    }
    fn size_from3(size: Vec3) -> Vec3 {
        size
    }
    fn chunk3(chunk: [u32; 3]) -> UVec3 {
        UVec3::from_array(chunk)
    }
    fn depth(reach: i32) -> i32 {
        reach
    }
    fn cell_key(cell: IVec3) -> MadeKey {
        MadeKey::Cell(cell)
    }
    fn chunk_key(generator: Arc<str>, chunk: IVec3) -> MadeKey {
        MadeKey::Chunk { generator, chunk }
    }
}

impl Dim for Pixels {
    type Cell = IVec2;
    type Size = Vec2;
    const COMPONENT: &'static str = "PixelGrid";
    const AXES: usize = 2;
    const CHANGES: Tag<GridChanges<Self>> = Tag::named("okami_sim::pixel_changes");
    const EVENTS: Tag<BrushEvents<Self>> = Tag::named("okami_sim::pixel_events");
    const EDITS: Tag<SetCells<Self>> = Tag::named("okami_sim::pixel_edits");

    fn to3(cell: IVec2) -> IVec3 {
        cell.extend(0)
    }
    fn from3(cell: IVec3) -> IVec2 {
        cell.truncate()
    }
    fn size3(size: Vec2) -> Vec3 {
        size.extend(1.0)
    }
    fn size_from3(size: Vec3) -> Vec2 {
        size.truncate()
    }
    fn chunk3(chunk: [u32; 3]) -> UVec3 {
        UVec2::new(chunk[0], chunk[1]).extend(1)
    }
    fn depth(_reach: i32) -> i32 {
        0
    }
    fn cell_key(cell: IVec3) -> MadeKey {
        MadeKey::Pixel(cell.truncate())
    }
    fn chunk_key(generator: Arc<str>, chunk: IVec3) -> MadeKey {
        MadeKey::PixelChunk { generator, chunk: chunk.truncate() }
    }
}
