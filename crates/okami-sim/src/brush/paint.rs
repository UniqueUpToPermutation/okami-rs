//! Grids changed while they're played: by a signal ([`GridSignal::Paint`]) whose
//! whole effect is to write the grid's component (docs/design/multiplayer.md §3, Brushes).
//! Its brushes hear of it in the next step, as of any other change of it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::{IVec3, Vec4};
use okami_behaviour::BehaviourEnum;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Entity, Query, QueryView, Role, Store};

use super::{Dim, Grid, PixelGrid, VoxelGrid};
use crate::signals::{Delivered, SignalMail};
use crate::BehaviourValue;

/// The engine's own signals, beside the game's: what a grid is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
pub enum GridSignal {
    /// To a grid: paint a cell. A vec4: the cell (z 0 on a pixel grid) and its brush's number, 0 to erase.
    Paint,
}

impl SignalMail {
    /// To the grid on `grid`: paint `cell` (z 0 on a pixel grid) with the brush numbered `id` in its [`BrushSets`](super::BrushSets), 0 to erase.
    /// The brushes hear of it in the next step. Several cells: one each, in order.
    ///
    /// On a client nobody hears it: grids aren't predicted. Its player does the same at the host, and
    /// the cells come with the host's state.
    pub fn paint(grid: Entity, cell: IVec3, id: u32, from: Entity) -> Self {
        Self::to(grid, GridSignal::Paint, BehaviourValue::Vec4(cell.as_vec3().extend(id as f32)), from)
    }
}

/// The step's signals to grids ([`RunBehaviours`](crate::RunBehaviours)'s).
pub(crate) const GRID_SIGNALS: Tag<GridSignals> = Tag::named("okami_sim::brush::grid_signals");

/// In the order they were heard.
#[derive(Debug, Default)]
pub(crate) struct GridSignals(Vec<(Entity, BehaviourValue<Entity>)>);

impl GridSignals {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Take note of `signal`, if it's for a grid.
    pub fn hear(&mut self, signal: &Delivered) {
        if signal.signal.as_str() == GridSignal::Paint.name() {
            self.0.push((signal.to, signal.value.clone()));
        }
    }
}

/// Paints the grids told to ([`GridSignal::Paint`]).
///
/// Played with others, one that isn't shared ([`Server`](okami_ecs::Server)) stays as it is: it would be
/// another in each program.
#[derive(Ports, Default)]
pub struct PaintGrids {
    #[input(requests = GRID_SIGNALS)]
    pub(crate) signals: In<GridSignals>,
    #[input]
    pub voxels: In<Query<(VoxelGrid,)>>,
    #[input]
    pub pixels: In<Query<(PixelGrid,)>>,
    #[output(name = "voxels")]
    pub set_voxels: Out<Store<VoxelGrid>>,
    #[output(name = "pixels")]
    pub set_pixels: Out<Store<PixelGrid>>,
    /// Those it said of that they can't be painted, once each.
    #[state]
    refused: HashSet<Entity>,
}

/// The cell and the number a [`GridSignal::Paint`] has.
fn cell_and_id(value: &BehaviourValue<Entity>) -> Option<(IVec3, u32)> {
    let BehaviourValue::Vec4(v) = value else { return None };
    let whole: Vec4 = v.round();
    (whole.is_finite() && whole.w >= 0.0).then(|| (whole.truncate().as_ivec3(), whole.w as u32))
}

/// Paint `cell` of the grid on `entity`, if it's one of these. `painted`: those painted this step.
fn paint<D: Dim>(
    grids: &QueryView<'_, (Grid<D>,)>,
    painted: &mut HashMap<Entity, Grid<D>>,
    entity: Entity,
    (cell, id): (IVec3, u32),
) -> bool {
    let Some((grid,)) = grids.get(entity) else { return false };
    if painted.get(&entity).unwrap_or(grid).cells.get(cell) != id {
        let grid = painted.entry(entity).or_insert_with(|| grid.clone());
        Arc::make_mut(&mut grid.cells).set(cell, id);
    }
    true
}

#[okami_block::block]
impl Block for PaintGrids {
    fn process(&mut self, io: &Io) {
        let signals = io.read(self.signals);
        if signals.0.is_empty() {
            return;
        }
        let (voxels, pixels) = (io.read(self.voxels), io.read(self.pixels));
        let (voxels, pixels) = (voxels.view(), pixels.view());
        let Some(world) = voxels.world() else { return };
        let (mut painted_voxels, mut painted_pixels) = (HashMap::new(), HashMap::new());
        for (grid, value) in &signals.0 {
            let mut refuse = |why: &str| {
                if self.refused.insert(*grid) {
                    log::warn!("sim: {grid:?} can't be painted: {why}");
                }
            };
            if world.role() != Role::Alone && world.is_local(*grid) {
                refuse("it isn't shared, so it would be another for each who plays. Mark it `Server`");
                continue;
            }
            let Some(at) = cell_and_id(value) else {
                refuse("`paint` takes a vec4, a cell and its brush's number");
                continue;
            };
            if !paint(&voxels, &mut painted_voxels, *grid, at) && !paint(&pixels, &mut painted_pixels, *grid, at) {
                refuse("it has no grid");
            }
        }
        let mut store = io.write(self.set_voxels);
        painted_voxels.into_iter().for_each(|(e, grid)| store.set(e, grid));
        let mut store = io.write(self.set_pixels);
        painted_pixels.into_iter().for_each(|(e, grid)| store.set(e, grid));
    }
}
