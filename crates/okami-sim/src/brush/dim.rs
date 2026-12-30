//! The two dimensions grids come in (docs/design/2d.md §1): [`Voxels`]
//! (3D cells, `IVec3`) and [`Pixels`] (2D cells, `IVec2`). The keeper, the
//! collector, brush types and chunk generators are generic over [`Dim`];
//! underneath, cells are kept the same way (a pixel grid's chunks are one
//! cell deep, its cells at z = 0).

use std::{collections::{BTreeSet, HashSet}, fmt::Debug, hash::Hash, sync::Arc};

use glam::{IVec2, IVec3, UVec2, UVec3, Vec2, Vec3};
use okami_block::Tag;

use super::{BrushEvents, BrushSet, Data, DataChanges, ItemChange, MadeKey, Painted};
use crate::csg::FaceBrush;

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
    const CHANGES: Tag<DataChanges<Self>>;
    /// The collector's output, for brush types' blocks.
    const EVENTS: Tag<BrushEvents<Self>>;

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
    /// Whether `key` is one of the two.
    fn is_key(key: &MadeKey) -> bool;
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
    const CHANGES: Tag<DataChanges<Self>> = Tag::named("okami_sim::voxel_changes");
    const EVENTS: Tag<BrushEvents<Self>> = Tag::named("okami_sim::voxel_events");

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
    fn is_key(key: &MadeKey) -> bool {
        matches!(key, MadeKey::Cell(_) | MadeKey::Chunk { .. })
    }
}

impl Dim for Pixels {
    type Cell = IVec2;
    type Size = Vec2;
    const COMPONENT: &'static str = "PixelGrid";
    const AXES: usize = 2;
    const CHANGES: Tag<DataChanges<Self>> = Tag::named("okami_sim::pixel_changes");
    const EVENTS: Tag<BrushEvents<Self>> = Tag::named("okami_sim::pixel_events");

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
    fn is_key(key: &MadeKey) -> bool {
        matches!(key, MadeKey::Pixel(_) | MadeKey::PixelChunk { .. })
    }
}

/// Both dimensions' grids are data: their items the cells, as kept, their
/// brush set the palette of the entity's [`BrushSets`](super::BrushSets).
impl<D: Dim> Data for D {
    type View = Painted<D>;
    type Item = IVec3;
    type Properties = FaceBrush;
    const CHANGES: Tag<DataChanges<Self>> = <D as Dim>::CHANGES;

    fn brushes(grid: &Painted<D>) -> &BrushSet {
        &grid.brushes.palette
    }

    fn number(grid: &Painted<D>, cell: IVec3) -> u32 {
        grid.cells.get(cell)
    }

    fn numbered(grid: &Painted<D>) -> Vec<(IVec3, u32)> {
        grid.cells.painted().collect()
    }

    fn diff(before: &Painted<D>, now: &Painted<D>) -> Vec<ItemChange<IVec3>> {
        let change = |(item, was, now)| ItemChange { item, was, now };
        if before.cell != now.cell || !before.brushes.content_sets().eq(now.brushes.content_sets()) {
            // Every brush is placed again; or a content set came or went,
            // and with it what the names in the palette are.
            let gone = before.cells.painted().map(|(c, id)| (c, id, 0));
            return gone.chain(now.cells.painted().map(|(c, id)| (c, 0, id))).map(change).collect();
        }
        // Another value in a channel: changed too, with the number it had.
        let values = now.values_changed_from(before);
        if before.brushes.palette == now.brushes.palette {
            let mut changes: Vec<_> = now.cells.changes_from(&before.cells);
            if !values.is_empty() {
                let numbers: HashSet<IVec3> = changes.iter().map(|&(c, ..)| c).collect();
                let kept = values.into_iter().map(IVec3::from_array).filter(|c| !numbers.contains(c));
                changes.extend(kept.map(|c| (c, now.cells.get(c), now.cells.get(c))));
                changes.sort_by_key(|(c, ..)| c.to_array());
            }
            return changes.into_iter().map(change).collect();
        }
        let cells: BTreeSet<[i32; 3]> =
            before.cells.painted().chain(now.cells.painted()).map(|(c, _)| c.to_array()).chain(values.iter().copied()).collect();
        cells
            .into_iter()
            .map(IVec3::from_array)
            .map(|c| (c, before.cells.get(c), now.cells.get(c)))
            .filter(|&(c, was, id)| before.brushes.palette.brush(was) != now.brushes.palette.brush(id) || values.contains(&c.to_array()))
            .map(change)
            .collect()
    }

    /// A square (a cube, in 3D) of cells around it.
    fn near(_: &Painted<D>, cell: IVec3, reach: u32, visit: &mut dyn FnMut(IVec3, u32)) {
        let reach = reach as i32;
        let depth = D::depth(reach);
        for dz in -depth..=depth {
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let d = IVec3::new(dx, dy, dz);
                    if d != IVec3::ZERO {
                        visit(cell + d, d.abs().max_element() as u32);
                    }
                }
            }
        }
    }

    fn key(cell: IVec3) -> MadeKey {
        D::cell_key(cell)
    }

    fn item(key: &MadeKey) -> Option<IVec3> {
        key.cell().filter(|&cell| D::cell_key(cell) == *key)
    }

    fn made(key: &MadeKey) -> bool {
        D::is_key(key)
    }
}
