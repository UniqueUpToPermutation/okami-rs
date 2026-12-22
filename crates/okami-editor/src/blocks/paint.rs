//! [`Paint`]: the voxel painting tool.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, SceneIndex, Store, WorldTransform};
use okami_protocol::scene::{GizmoMode, Pointer, PointerKind, SceneCommand, SceneEvent};
use okami_sim::voxel::VoxelGrid;
use okami_visual::{
    CameraQuery, DebugDraw, PlacedCamera,
    glam::{IVec3, Mat4, Vec2, Vec3, Vec4},
};

use super::{COMMANDS, EDITED, Edited, PAINT_CLICK, PLAY_PHASE, POINTER_LEFT, PaintClick, PlayPhase, SIZE, Selected};

/// The grids: their cells, their place in a file, where they are.
type Grids = Query<(VoxelGrid, Option<SceneIndex>, Option<WorldTransform>)>;

/// How far a ray looks through a grid, in cells crossed.
const REACH: u32 = 1024;

/// The colours of the cell the pointer is on: one to be added, repainted
/// or erased.
const ADD: Vec4 = Vec4::new(1.0, 1.0, 1.0, 1.0);
const REPLACE: Vec4 = Vec4::new(1.0, 0.8, 0.2, 1.0);
const ERASE: Vec4 = Vec4::new(1.0, 0.25, 0.2, 1.0);

/// What a click would do where the pointer is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stroke {
    /// Paint the cell (empty now) against the face under the pointer, or
    /// on the grid's floor.
    Add(IVec3),
    /// Paint over the painted cell under the pointer.
    Replace(IVec3),
    /// Erase the painted cell under the pointer.
    Erase(IVec3),
}

impl Stroke {
    fn cell(self) -> IVec3 {
        match self {
            Stroke::Add(cell) | Stroke::Replace(cell) | Stroke::Erase(cell) => cell,
        }
    }

    fn color(self) -> Vec4 {
        match self {
            Stroke::Add(_) => ADD,
            Stroke::Replace(_) => REPLACE,
            Stroke::Erase(_) => ERASE,
        }
    }
}

/// The painting tool (the gizmo's `paint` mode, B): paints a voxel grid's
/// cells with the kind chosen (`paint { kind, replace }`) where the
/// pointer clicks: against the face of the painted cell under it (or on
/// the grid's floor, layer 0, where there's none), or over that cell
/// with `replace`; Ctrl/Cmd-click erases it. The cell a click would
/// change is drawn under the pointer, white to add, amber to repaint,
/// red to erase.
///
/// The grid painted is the selected one, or the grid holding what's
/// selected (what one of its brushes made, an override), else the file's
/// only grid. A new kind gets the palette's next number. The grid is
/// written in the world at once (its brushes make what it now holds) and
/// said as `voxels_painted` (its palette and cells), for the extension to
/// write into the file. Nothing while playing.
#[derive(Ports, Default)]
pub struct Paint {
    painting: bool,
    kind: Option<String>,
    replace: bool,
    /// Where the pointer is over the viewport, and whether Ctrl/Cmd is held.
    hover: Option<(Vec2, bool)>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer: In<Vec<Pointer>>,
    #[input(requests = PAINT_CLICK)]
    pub click: In<Option<PaintClick>>,
    #[input(requests = SIZE)]
    pub size: In<(u32, u32)>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    #[input]
    pub grids: In<Grids>,
    #[input]
    pub selected: In<Query<(Selected,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[output]
    pub write: Out<Store<VoxelGrid>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

impl Paint {
    /// Whether it's the tool in use.
    pub fn painting(&self) -> bool {
        self.painting
    }

    /// The grid painted: the selected one or the one holding what's
    /// selected, else the file's only one. Its world entity and place in
    /// the file.
    fn target(edited: &Edited, grids: &Grids, selected: &Query<(Selected,)>, parents: &Query<(Parent,)>) -> Option<(Entity, usize)> {
        let root = edited.root?;
        let grids = grids.view();
        let in_file = |entity: Entity| match grids.get(entity) {
            Some((_, Some(index), _)) if index.instance == root && (index.index as usize) < edited.entities => {
                Some((entity, index.index as usize))
            }
            _ => None,
        };
        let (selected, parents) = (selected.view(), parents.view());
        let active = selected.iter().find(|(_, (s,))| s.active).map(|(e, _)| e);
        let mut at = active;
        while let Some(entity) = at {
            if let Some(found) = in_file(entity) {
                return Some(found);
            }
            at = parents.get(entity).map(|(p,)| p.get());
        }
        let mut all = grids.iter().filter_map(|(entity, _)| in_file(entity));
        match (all.next(), all.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }

    /// What a click at `pointer` (`erase`: Ctrl/Cmd held) would do to
    /// `grid` (placed by `world`), seen through `view` on a viewport of
    /// `size`.
    fn stroke(&self, grid: &VoxelGrid, world: Mat4, view: &PlacedCamera, size: Vec2, pointer: Vec2, erase: bool) -> Option<Stroke> {
        let (origin, direction) = local_ray(world, view, size, pointer)?;
        let hit = grid.raycast(origin, direction, REACH);
        match hit {
            Some(hit) if erase => Some(Stroke::Erase(hit.cell)),
            Some(hit) if self.replace => Some(Stroke::Replace(hit.cell)),
            // Started inside a painted cell: no face to add against.
            Some(hit) => (hit.normal != IVec3::ZERO).then_some(Stroke::Add(hit.cell + hit.normal)),
            None if erase || self.replace => None,
            None => grid.floor_cell(origin, direction).map(|(cell, _)| Stroke::Add(cell)),
        }
    }
}

/// The ray through pixel `pointer` of a viewport of `size` seen through
/// `view`, in the space of an entity placed by `world`: its origin (the
/// near plane) and direction (not of unit length there).
fn local_ray(world: Mat4, view: &PlacedCamera, size: Vec2, pointer: Vec2) -> Option<(Vec3, Vec3)> {
    let inverse = view.view_proj(size.x / size.y.max(1.0)).inverse();
    let ndc = Vec2::new(pointer.x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - pointer.y / size.y.max(1.0) * 2.0);
    let near = inverse.project_point3(ndc.extend(0.0));
    let far = inverse.project_point3(ndc.extend(1.0));
    let to_local = world.inverse();
    let (origin, direction) = (to_local.transform_point3(near), to_local.transform_vector3(far - near));
    (origin.is_finite() && direction.is_finite() && direction != Vec3::ZERO).then_some((origin, direction))
}

impl Block for Paint {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        for command in io.read(self.commands).iter() {
            match command {
                SceneCommand::Gizmo { mode } => self.painting = *mode == GizmoMode::Paint,
                SceneCommand::Paint { kind, replace } => {
                    self.kind = Some(kind.clone());
                    self.replace = *replace;
                }
                _ => {}
            }
        }
        for pointer in io.read(self.pointer).iter() {
            self.hover = match pointer.kind {
                PointerKind::Leave => None,
                PointerKind::Wheel => self.hover,
                _ => Some((Vec2::new(pointer.x, pointer.y), pointer.ctrl)),
            };
        }
        let click = *io.read(self.click);
        if !self.painting || phase.playing() {
            return;
        }

        let edited = *io.read(self.edited);
        let (grids, selected, parents) = (io.read(self.grids), io.read(self.selected), io.read(self.parents));
        let Some((entity, index)) = Self::target(&edited, &grids, &selected, &parents) else { return };
        let Some((grid, _, world)) = grids.view().get(entity).map(|(g, i, w)| (g.clone(), i.copied(), w.copied())) else { return };
        let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
        let (width, height) = *io.read(self.size);
        let size = Vec2::new(width as f32, height as f32);
        let view = okami_visual::looked_through(&io.read(self.cameras)).unwrap_or_default();

        // The cell under the pointer.
        if let Some((pointer, erase)) = self.hover
            && let Some(stroke) = self.stroke(&grid, world, &view, size, pointer, erase)
        {
            let cell = stroke.cell();
            let place = world * Mat4::from_translation(grid.centre(cell)) * Mat4::from_scale(grid.cell * 1.02);
            io.write(self.draw).on_top.box_lines(place, stroke.color());
        }

        let Some(click) = click else { return };
        let Some(stroke) = self.stroke(&grid, world, &view, size, Vec2::new(click.x, click.y), click.erase) else { return };
        let mut painted = grid.clone();
        let id = match stroke {
            Stroke::Erase(_) => 0,
            Stroke::Add(_) | Stroke::Replace(_) => match &self.kind {
                Some(kind) => painted.id_for(kind),
                None => return,
            },
        };
        if painted.cells.get(stroke.cell()) == id {
            return;
        }
        painted.paint(stroke.cell(), id);
        io.write(self.events).push(SceneEvent::VoxelsPainted {
            grid: index,
            palette: painted.palette_text(),
            cells: painted.cells_text(),
        });
        // In the world at once: its brushes make what it holds now, before
        // the file's text comes back with it.
        io.write(self.write).set(entity, painted);
    }
}
