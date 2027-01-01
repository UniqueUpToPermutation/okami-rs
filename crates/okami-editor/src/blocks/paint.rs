//! [`Paint`]: the voxel painting tool.

use okami_protocol::scene::{GroundLayer, PlacedBrush};
use std::collections::HashSet;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex, Store, WorldTransform};
use okami_protocol::scene::{
    BrushBase, CsgMode, PaintShape, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, TabCommand, TabEvent, VoxelIcon, VoxelSet,
};
use okami_sim::brush::{BrushOverride, BrushSets, PaintedVoxels, PixelGrid, VoxelGrid, VoxelHit};
use okami_visual::okami_asset::{Resource, import::{BrushLibrary, LoadContext}};
use okami_visual::{
    CameraQuery, DebugDraw, DebugLayer, PlacedCamera, SceneDraw,
    glam::{IVec3, Mat4, Vec2, Vec3, Vec4},
};

use super::{COMMANDS, EDITED, EditorTab, Edited, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SIZE, Selected, commands_for};

/// The grids: their cells, their place in a file, where they are.
pub(super) type Grids = Query<(VoxelGrid, Option<PrefabIndex>, Option<WorldTransform>)>;
/// The pixel grids, the same.
pub(super) type PixelGrids = Query<(PixelGrid, Option<PrefabIndex>, Option<WorldTransform>)>;

/// The tabs: each one's painting tool, and what's selected in it.
pub type PaintTabs = Query<(EditorTab, Option<PaintState>, Option<super::SelectionState>)>;

/// The grid brush mode works on (voxel or pixel; docs/design/csg.md §9):
/// the selected one, or the one holding what's selected (what one of its
/// brushes made, an override). Of what a brush made, `selection` names the
/// grid: the entity itself is made again as cells change (a chunk's all at
/// once), gone for a step or for good. Nothing else: no grid selected, nothing to
/// paint. Its world entity and place in the edited file. The painting
/// tool, the view and the gizmo all ask it, of the same start-of-step
/// world, so they agree.
pub(super) fn brush_grid(
    edited: &Edited,
    grids: &Grids,
    pixel_grids: &PixelGrids,
    selected: &Query<(Selected,)>,
    parents: &Query<(Parent,)>,
    selection: Option<&super::SelectionState>,
) -> Option<(Entity, usize)> {
    let root = edited.root?;
    let (grids, pixel_grids) = (grids.view(), pixel_grids.view());
    if let Some(made_in) = selection.and_then(super::SelectionState::made_in).filter(|&i| i < edited.entities) {
        let is = |index: Option<&PrefabIndex>| index.is_some_and(|i| i.instance == root && i.index as usize == made_in);
        let voxels = grids.iter().find(|(_, (_, index, _))| is(*index)).map(|(e, _)| e);
        let found = voxels.or_else(|| pixel_grids.iter().find(|(_, (_, index, _))| is(*index)).map(|(e, _)| e));
        // (Else a CSG object's face brush made it.)
        if let Some(grid) = found {
            return Some((grid, made_in));
        }
    }
    let in_file = |entity: Entity| {
        let index = match grids.get(entity) {
            Some((_, index, _)) => index,
            None => pixel_grids.get(entity)?.1,
        };
        match index {
            Some(index) if index.instance == root && (index.index as usize) < edited.entities => Some((entity, index.index as usize)),
            _ => None,
        }
    };
    let (selected, parents) = (selected.view(), parents.view());
    // The active marks (an edit's coming scene is marked too): the one in
    // the scene on screen.
    selected.iter().filter(|(_, (s,))| s.active).find_map(|(active, _)| {
        let mut at = Some(active);
        while let Some(entity) = at {
            if let Some(found) = in_file(entity) {
                return Some(found);
            }
            at = parents.get(entity).map(|(p,)| p.get());
        }
        None
    })
}

/// A pixel grid as the tool paints it: a voxel grid one layer deep (its
/// cells at z = 0, as it keeps them).
fn as_voxels(grid: &PixelGrid) -> VoxelGrid {
    VoxelGrid {
        cell: grid.cell,
        cells: grid.cells.clone(),
        channels: grid.channels.clone(),
        _dim: std::marker::PhantomData,
    }
}

/// The voxel grid the tool painted, as the pixel grid it is.
fn as_pixels(grid: &VoxelGrid) -> PixelGrid {
    PixelGrid {
        cell: grid.cell,
        cells: grid.cells.clone(),
        channels: grid.channels.clone(),
        _dim: std::marker::PhantomData,
    }
}

/// The grid painted, found in the world: its entity, its place in the
/// file, its cells (a pixel grid's as one layer of voxels) and brushes, whether it's
/// a pixel grid, and where it is.
struct Target {
    entity: Entity,
    index: usize,
    grid: PaintedVoxels,
    flat: bool,
    world: Mat4,
}
/// The file's overrides of what brushes made: under their grid's entity.
type Overrides = Query<(BrushOverride, Parent, PrefabIndex)>;

/// An override of what a cell's brush made, in the edited file.
struct FileOverride {
    grid: Entity,
    cell: IVec3,
    index: usize,
}

/// How far a ray looks through a grid, in cells crossed.
const REACH: u32 = 1024;

/// The colours of the cell the pointer is on: one to be added, repainted
/// or erased.
const ADD: Vec4 = Vec4::new(0.25, 0.8, 1.0, 1.0);
const REPLACE: Vec4 = Vec4::new(1.0, 0.8, 0.2, 1.0);
const ERASE: Vec4 = Vec4::new(1.0, 0.25, 0.2, 1.0);

/// How far round the cell its layer's grid is drawn, in cells.
const LAYER_GRID: i32 = 4;

/// The most cells a rectangle's side takes (a slip of the pointer towards
/// the horizon mustn't paint thousands).
const MAX_SIDE: i32 = 256;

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
    /// The same, at `cell`.
    fn at(self, cell: IVec3) -> Stroke {
        match self {
            Stroke::Add(_) => Stroke::Add(cell),
            Stroke::Replace(_) => Stroke::Replace(cell),
            Stroke::Erase(_) => Stroke::Erase(cell),
        }
    }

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

/// A press being dragged: one stroke, one edit.
#[derive(Debug, Clone)]
struct Drag {
    /// The grid painted (its world entity, its place in the file), as the
    /// stroke has left it so far.
    entity: Entity,
    index: usize,
    grid: PaintedVoxels,
    /// A pixel grid (one layer: its plane, z = 0; no boxes).
    flat: bool,
    /// What it does where it goes (the first cell's).
    stroke: Stroke,
    /// The number it paints (0: erases).
    id: u32,
    /// The plane it stays on: the axis across it, where it is (in cells),
    /// and the layer of cells painted (their coordinate on that axis).
    axis: usize,
    plane: f32,
    layer: i32,
    /// The last cell it reached.
    last: IVec3,
    /// Whether it has changed a cell yet.
    changed: bool,
    /// What it paints: the cells crossed, or a rectangle from `start`.
    shape: PaintShape,
    start: IVec3,
    /// The grid before it began (a rectangle is painted again from it as
    /// its corner moves).
    base: PaintedVoxels,
    /// A rectangle raised into a box (Shift): how many cells it goes on
    /// across its plane, from its layer (negative: the other way).
    height: i32,
}

impl Drag {
    /// Do the stroke at `cell`: add where it's empty, repaint or erase
    /// where it's painted; on a pixel grid replace paints empty cells too
    /// (nothing hides a cell there, so it's simply "paint over"). Whether
    /// it changed.
    fn apply(&mut self, cell: IVec3) -> bool {
        let now = self.grid.cells.get(cell);
        let paints = match self.stroke {
            Stroke::Add(_) => now == 0,
            Stroke::Replace(_) if self.flat => now != self.id,
            Stroke::Replace(_) => now != 0 && now != self.id,
            Stroke::Erase(_) => now != 0,
        };
        if paints {
            self.grid.paint(cell, self.id);
            self.changed = true;
        }
        paints
    }

    /// The cell of its layer the ray from `origin` along `direction` (the
    /// grid's space) meets its plane in, if it meets it ahead.
    fn cell_on_plane(&self, origin: Vec3, direction: Vec3) -> Option<IVec3> {
        let (p, d) = (origin / self.grid.cell, direction / self.grid.cell);
        let t = (self.plane - p[self.axis]) / d[self.axis];
        let at = p + d * t;
        if !(t > 0.0 && at.is_finite()) {
            return None;
        }
        let mut cell = at.floor().as_ivec3();
        cell[self.axis] = self.layer;
        Some(cell)
    }

    /// To `to`: freehand, every cell from the last one; a rectangle, the
    /// one from where it began, painted again over the grid as it was.
    /// Whether the grid changed.
    fn drag_to(&mut self, to: IVec3) -> bool {
        match self.shape {
            PaintShape::Free => self.stroke_to(to),
            PaintShape::Rect => self.rect_to(to),
        }
    }

    /// The rectangle's (or box's) corners, low and high: from where it
    /// began to the last cell reached on its plane, and across the plane
    /// from its layer by its height; no side longer than [`MAX_SIDE`].
    fn rect(&self) -> (IVec3, IVec3) {
        let to = self.start + (self.last - self.start).clamp(IVec3::splat(1 - MAX_SIDE), IVec3::splat(MAX_SIDE - 1));
        let (mut low, mut high) = (self.start.min(to), self.start.max(to));
        let height = self.height.clamp(1 - MAX_SIDE, MAX_SIDE - 1);
        low[self.axis] = self.layer.min(self.layer + height);
        high[self.axis] = self.layer.max(self.layer + height);
        (low, high)
    }

    fn rect_to(&mut self, to: IVec3) -> bool {
        if to == self.last {
            return false;
        }
        self.last = to;
        self.repaint()
    }

    /// Raise the rectangle (Shift held): its height where the ray from
    /// `origin` along `direction` meets the upright plane through its far
    /// corner, facing the camera. Whether the grid changed.
    fn height_to(&mut self, origin: Vec3, direction: Vec3) -> bool {
        let (p, d) = (origin / self.grid.cell, direction / self.grid.cell);
        // The plane holds the axis across the rectangle; it faces the ray.
        let mut normal = d;
        normal[self.axis] = 0.0;
        let corner = self.last.as_vec3() + 0.5;
        let facing = d.dot(normal);
        if normal.length_squared() < 1e-12 || facing.abs() < 1e-12 {
            return false; // looking straight along the axis: no height to read
        }
        let t = (corner - p).dot(normal) / facing;
        let at = (p + d * t)[self.axis];
        if !(t > 0.0 && at.is_finite()) {
            return false;
        }
        let height = at.floor() as i32 - self.layer;
        if height == self.height {
            return false;
        }
        self.height = height;
        self.repaint()
    }

    /// The rectangle (or box) painted again over the grid as it was.
    fn repaint(&mut self) -> bool {
        let (low, high) = self.rect();
        self.grid = self.base.clone();
        self.changed = false;
        for x in low.x..=high.x {
            for y in low.y..=high.y {
                for z in low.z..=high.z {
                    self.apply(IVec3::new(x, y, z));
                }
            }
        }
        true
    }

    /// From the last cell to `to`, every cell between (a fast drag skips
    /// none). Whether any changed.
    fn stroke_to(&mut self, to: IVec3) -> bool {
        let (from, steps) = (self.last, (to - self.last).abs().max_element());
        let mut changed = false;
        for k in 1..=steps {
            let along = (to - from).as_vec3() * (k as f32 / steps as f32);
            changed |= self.apply(from + along.round().as_ivec3());
        }
        self.last = to;
        changed
    }
}

/// The painting tool (brush mode, B, with a grid selected): paints a voxel grid's
/// cells with the kind chosen (`paint { kind, replace }`) where the
/// pointer clicks: against the face of the painted cell under it (or on
/// the grid's floor, layer 0, where there's none), or over that cell
/// with `replace`; Ctrl/Cmd-click erases it. **A drag paints a stroke** on
/// the plane it started on (the face's, or the floor's): a row along the
/// floor, a layer on a wall, never up what it has just painted; every
/// cell it crosses, adding only where empty, repainting or erasing only
/// where painted. The cell a click would change is drawn under the
/// pointer, cyan to add, amber to repaint, red to erase.
///
/// The grid painted is the selected one, or the grid holding what's
/// selected (what one of its brushes made, an override): [`brush_grid`].
/// Nothing selected, or no grid: brush mode paints nothing (clicks select),
/// and `paint_sets` says there's no brush base. A new kind gets the palette's next number. The grid is
/// written in the world as the stroke goes (its brushes make what it now
/// holds) and said once it's let go as `voxels_painted` (its palette and
/// cells), for the extension to write into the file: one edit a stroke.
/// Nothing while playing.
///
/// A grid naming brush sets ([`BrushSets::sets`]) is painted only with
/// theirs (erasing is always allowed); the painted grid's sets are said as
/// `paint_sets` when they change, for the palette.
///
/// Each tab its own tool, stroke and hover (a [`PaintState`] on the tab);
/// the brush sets loaded are every tab's.
#[derive(Ports, Default)]
pub struct Paint {
    /// The game's brush sets, and the content sets loaded.
    sets: Vec<VoxelSet>,
    /// What loads content brush sets (a grid's set naming a part:
    /// `platformer.gen.toml#tiles.brushes`).
    load: Option<LoadContext>,
    /// Content sets named by the painted grids, as loaded or loading, and
    /// what was last said of each (`brush_sets`, to every tab).
    content: Vec<(String, Resource<BrushLibrary>, Option<VoxelSet>)>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer: In<PerTab<Vec<Pointer>>>,
    #[input(requests = SIZE)]
    pub size: In<std::collections::HashMap<String, (u32, u32)>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<PaintTabs>,
    #[input]
    pub grids: In<Grids>,
    #[input]
    pub pixel_grids: In<PixelGrids>,
    /// `sculpt`'s: only said that brush mode works on one.
    #[input]
    pub terrains: In<super::sculpt::Terrains>,
    #[input]
    pub covers: In<super::sculpt::Covers>,
    #[input]
    pub point_brushes: In<super::sculpt::Brushes>,
    #[input]
    pub brushes: In<Query<(BrushSets,)>>,
    /// CSG objects: brush mode's other base (no painting; `paint_sets` says it).
    #[input]
    pub csgs: In<Query<(okami_sim::Csg,)>>,
    /// What has mesh data of its own: geometry edit's too.
    #[input]
    pub pointed: In<super::hide_made::Pointed>,
    #[input]
    pub selected: In<Query<(Selected,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub cameras: In<CameraQuery>,
    /// Overrides, so a stroke that erases or repaints a cell deletes its
    /// overrides with it (they would name nothing).
    #[input]
    pub overrides: In<Overrides>,
    #[output]
    pub states: Out<Store<PaintState>>,
    #[output]
    pub write: Out<Store<VoxelGrid>>,
    #[output]
    pub write_pixels: Out<Store<PixelGrid>>,
    /// A painted grid's, when a stroke gives its palette another brush.
    #[output]
    pub write_brushes: Out<Store<BrushSets>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

/// What was last said of what's painted: the base, its sets, a terrain's layers and plants.
type SaidSets = (Option<BrushBase>, Vec<String>, [Vec<GroundLayer>; 2], Vec<PlacedBrush>);

/// Each tab's painting tool, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct PaintState {
    /// What brush mode works on, and its sets, as last said.
    said_sets: Option<(SaidSets, Vec<CsgMode>)>,
    /// Brush mode is on (B): the tool paints whenever a grid is selected.
    brush: bool,
    kind: Option<String>,
    replace: bool,
    shape: PaintShape,
    /// Where the pointer is over the viewport, and whether Ctrl/Cmd is held.
    hover: Option<(Vec2, bool)>,
    /// The stroke being dragged.
    drag: Option<Drag>,
}

impl okami_ecs::Component for PaintState {}

impl PaintState {
    /// Whether brush mode is on (painting only with a grid selected).
    pub fn brush(&self) -> bool {
        self.brush
    }

    /// Whether the kind painted may be painted into a grid with `brushes`:
    /// they name no sets, or one the kind is in (of `sets`).
    fn allowed(&self, sets: &[VoxelSet], brushes: &BrushSets) -> bool {
        let Some(kind) = self.kind.as_deref() else { return false };
        let kind_sets: Vec<String> = sets.iter().filter(|s| s.kinds.iter().any(|k| k == kind)).map(|s| s.name.clone()).collect();
        brushes.allows(&kind_sets)
    }
}

impl Paint {
    /// With the game's brush sets, loading content ones through `load`.
    pub fn new(sets: Vec<VoxelSet>, load: Option<LoadContext>) -> Self {
        Self { sets, load, ..Self::default() }
    }

    /// The content sets of `brushes` requested, and
    /// those loaded since last said (or changed) said: their brushes as
    /// kinds, their tiles as icons; kept with the game's for `allowed`.
    fn say_content_sets(&mut self, brushes: &BrushSets, events: &mut Vec<SceneEvent>) {
        for name in brushes.content_sets() {
            if self.content.iter().any(|(n, ..)| n == name) {
                continue;
            }
            let Some(load) = &self.load else { continue };
            match load.load::<BrushLibrary>(name) {
                Ok(set) => self.content.push((name.clone(), set, None)),
                Err(err) => log::warn!("brush set `{name}`: {err}"),
            }
        }
        let mut said = Vec::new();
        let mut icons = Vec::new();
        for (name, resource, last) in &mut self.content {
            let Some(set) = resource.get() else { continue };
            let now = VoxelSet { name: name.clone(), kinds: set.brushes.iter().map(|b| b.name.to_string()).collect(), grids: Vec::new() };
            if last.as_ref() == Some(&now) {
                continue;
            }
            let (columns, rows) = (set.columns.max(1), set.rows.max(1));
            let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
            icons.extend(set.brushes.iter().map(|b| VoxelIcon {
                kind: b.name.to_string(),
                image: set.texture.clone(),
                part: Some([(b.tile % columns) as f32 * w, (b.tile / columns) as f32 * h, w, h]),
            }));
            *last = Some(now.clone());
            said.push(now);
        }
        if said.is_empty() {
            return;
        }
        for set in &said {
            self.sets.retain(|s| s.name != set.name);
            self.sets.push(set.clone());
        }
        events.push(SceneEvent::BrushSets { sets: said, icons });
    }
}

impl PaintState {
    /// What a click at `pointer` (`erase`: Ctrl/Cmd held) would do to
    /// `grid` (placed by `world`), seen through `view` on a viewport of
    /// `size`; and the painted cell the pointer is on, if any.
    #[allow(clippy::too_many_arguments)]
    fn stroke(
        &self,
        grid: &VoxelGrid,
        flat: bool,
        world: Mat4,
        view: &PlacedCamera,
        size: Vec2,
        pointer: Vec2,
        erase: bool,
    ) -> Option<(Stroke, Option<VoxelHit>)> {
        let (origin, direction) = local_ray(world, view, size, pointer)?;
        if flat {
            // A pixel grid: the cell where the ray meets its plane.
            let cell = as_pixels(grid).plane_cell(origin, direction)?.0.extend(0);
            let stroke = if erase {
                Stroke::Erase(cell)
            } else if self.replace {
                Stroke::Replace(cell)
            } else {
                Stroke::Add(cell)
            };
            return Some((stroke, None));
        }
        let hit = grid.raycast(origin, direction, REACH);
        let stroke = match hit {
            Some(hit) if erase => Stroke::Erase(hit.cell),
            Some(hit) if self.replace => Stroke::Replace(hit.cell),
            // Started inside a painted cell: no face to add against.
            Some(hit) if hit.normal == IVec3::ZERO => return None,
            Some(hit) => Stroke::Add(hit.cell + hit.normal),
            // Nothing under the pointer: the floor's cell (a stroke may
            // begin beside what it erases or repaints).
            None if erase => Stroke::Erase(grid.floor_cell(origin, direction)?.0),
            None if self.replace => Stroke::Replace(grid.floor_cell(origin, direction)?.0),
            None => Stroke::Add(grid.floor_cell(origin, direction)?.0),
        };
        Some((stroke, hit))
    }
}

/// The corners of `cell`'s face towards `normal` (a unit axis), in the
/// world, grown by `grow` (a fraction of a cell) all round.
fn face(grid: &VoxelGrid, world: Mat4, cell: IVec3, normal: IVec3, grow: f32) -> [Vec3; 4] {
    let axis = (0..3).find(|&a| normal[a] != 0).unwrap_or(1);
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let centre = cell.as_vec3() + 0.5 + normal.as_vec3() * (0.5 + grow);
    let half = 0.5 + grow;
    let at = |su: f32, sv: f32| {
        let mut p = centre;
        p[u] += su * half;
        p[v] += sv * half;
        world.transform_point3(p * grid.cell)
    };
    [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)]
}

fn quad(layer: &mut DebugLayer, [a, b, c, d]: [Vec3; 4], color: Vec4) {
    layer.triangle(a, b, c, color).triangle(a, c, d, color);
}

const FACES: [IVec3; 6] = [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z];

/// Where a click would paint, drawn so it reads in depth: the cell as a
/// see-through ghost (in the scene, and fainter through what hides it)
/// outlined on top; the face it grows from filled; its layer's grid round
/// it, fading out; and a line down to the grid's floor with its footprint
/// there, when it's above or below layer 0.
fn preview(draw: &mut SceneDraw, grid: &VoxelGrid, world: Mat4, stroke: Stroke, hit: Option<VoxelHit>) {
    let (cell, color) = (stroke.cell(), stroke.color());
    let tint = |alpha: f32| color.truncate().extend(alpha);
    for normal in FACES {
        quad(&mut draw.depth_tested, face(grid, world, cell, normal, 0.01), tint(0.35));
        quad(&mut draw.on_top, face(grid, world, cell, normal, 0.01), tint(0.08));
    }
    let place = world * Mat4::from_translation(grid.centre(cell)) * Mat4::from_scale(grid.cell * 1.02);
    draw.on_top.box_lines_width(place, 2.5, color);
    // The face painted against (adding), or the hit cell's face (replace, erase).
    if let Some(hit) = hit.filter(|h| h.normal != IVec3::ZERO) {
        quad(&mut draw.on_top, face(grid, world, hit.cell, hit.normal, 0.005), tint(0.45));
    }
    // Its layer's grid: the cells' bottom edges round it, fading with distance.
    let point = |x: f32, z: f32| world.transform_point3(Vec3::new(x, cell.y as f32, z) * grid.cell);
    let middle = Vec2::new(cell.x as f32 + 0.5, cell.z as f32 + 0.5);
    let fade = |at: Vec2| tint(0.5 * (1.0 - at.distance(middle) / (LAYER_GRID as f32 + 1.0)).max(0.0));
    for i in -LAYER_GRID..=LAYER_GRID + 1 {
        for j in -LAYER_GRID..=LAYER_GRID {
            let (a, b) = ((cell.x + i) as f32, (cell.z + j) as f32);
            // Along Z at x = a, and along X at z = (cell.z + i).
            draw.depth_tested.line(point(a, b), point(a, b + 1.0), fade(Vec2::new(a, b + 0.5)));
            let (x, z) = ((cell.x + j) as f32, (cell.z + i) as f32);
            draw.depth_tested.line(point(x, z), point(x + 1.0, z), fade(Vec2::new(x + 0.5, z)));
        }
    }
    // Down (or up) to the floor, and the footprint there.
    if cell.y != 0 {
        let foot = IVec3::new(cell.x, 0, cell.z);
        // From the cell's face towards the floor to the floor (y = 0).
        let from = grid.centre(cell) - Vec3::Y * grid.cell.y * 0.5 * cell.y.signum() as f32;
        let to = grid.corner(foot) + Vec3::new(grid.cell.x, 0.0, grid.cell.z) * 0.5;
        draw.on_top.line_width(world.transform_point3(from), world.transform_point3(to), 1.5, tint(0.6));
        let corners = face(grid, world, foot, IVec3::NEG_Y, 0.0);
        for k in 0..4 {
            draw.on_top.line(corners[k], corners[(k + 1) % 4], tint(0.6));
        }
    }
}

/// Where a click would paint a pixel grid: the cell's square on the grid's
/// plane, see-through and outlined on top, and the plane's grid round it,
/// fading out.
fn pixel_preview(draw: &mut SceneDraw, grid: &VoxelGrid, world: Mat4, stroke: Stroke) {
    let (cell, color) = (stroke.cell(), stroke.color());
    let tint = |alpha: f32| color.truncate().extend(alpha);
    let point = |x: f32, y: f32| world.transform_point3(Vec3::new(x * grid.cell.x, y * grid.cell.y, 0.0));
    let (x, y) = (cell.x as f32, cell.y as f32);
    let square = [point(x, y), point(x + 1.0, y), point(x + 1.0, y + 1.0), point(x, y + 1.0)];
    quad(&mut draw.depth_tested, square, tint(0.35));
    quad(&mut draw.on_top, square, tint(0.12));
    for k in 0..4 {
        draw.on_top.line_width(square[k], square[(k + 1) % 4], 2.5, color);
    }
    let middle = Vec2::new(x + 0.5, y + 0.5);
    let fade = |at: Vec2| tint(0.5 * (1.0 - at.distance(middle) / (LAYER_GRID as f32 + 1.0)).max(0.0));
    for i in -LAYER_GRID..=LAYER_GRID + 1 {
        for j in -LAYER_GRID..=LAYER_GRID {
            let (a, b) = ((cell.x + i) as f32, (cell.y + j) as f32);
            draw.on_top.line(point(a, b), point(a, b + 1.0), fade(Vec2::new(a, b + 0.5)));
            let (c, d) = ((cell.x + j) as f32, (cell.y + i) as f32);
            draw.on_top.line(point(c, d), point(c + 1.0, d), fade(Vec2::new(c + 0.5, d)));
        }
    }
}

/// A rectangle being dragged, from cell `low` to `high`: a see-through
/// slab over its cells, outlined on top (a pixel grid's flat, on its plane).
fn rect_preview(draw: &mut SceneDraw, grid: &VoxelGrid, flat: bool, world: Mat4, low: IVec3, high: IVec3, color: Vec4) {
    let tint = |alpha: f32| color.truncate().extend(alpha);
    let (from, mut to) = (grid.corner(low), grid.corner(high + IVec3::ONE));
    if flat {
        to.z = from.z;
    }
    let grow = grid.cell * 0.01;
    let place = world * Mat4::from_translation((from + to) * 0.5) * Mat4::from_scale(to - from + grow * 2.0);
    let corner = |i: usize| place.transform_point3(Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32) - 0.5);
    // The box's six faces, by their corners' indices.
    for [a, b, c, d] in [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]] {
        let face = [corner(a), corner(b), corner(c), corner(d)];
        quad(&mut draw.depth_tested, face, tint(0.3));
        quad(&mut draw.on_top, face, tint(0.06));
    }
    draw.on_top.box_lines_width(place, 2.5, color);
}

/// The ray through pixel `pointer` of a viewport of `size` seen through
/// `view`, in the space of an entity placed by `world`: its origin (the
/// near plane) and direction (not of unit length there).
pub(super) fn local_ray(world: Mat4, view: &PlacedCamera, size: Vec2, pointer: Vec2) -> Option<(Vec3, Vec3)> {
    let inverse = view.view_proj(size.x / size.y.max(1.0)).inverse();
    let ndc = Vec2::new(pointer.x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - pointer.y / size.y.max(1.0) * 2.0);
    let near = inverse.project_point3(ndc.extend(0.0));
    let far = inverse.project_point3(ndc.extend(1.0));
    let to_local = world.inverse();
    let (origin, direction) = (to_local.transform_point3(near), to_local.transform_vector3(far - near));
    (origin.is_finite() && direction.is_finite() && direction != Vec3::ZERO).then_some((origin, direction))
}

impl PaintState {
    /// The stroke a left press at `pointer` begins, if it paints anything
    /// (`sets`: every brush set, for which kinds a grid allows).
    #[allow(clippy::too_many_arguments)]
    fn begin(
        &self,
        sets: &[VoxelSet],
        target: &Target,
        view: &PlacedCamera,
        size: Vec2,
        pointer: Vec2,
        erase: bool,
    ) -> Option<Drag> {
        let Target { entity, index, ref grid, flat, world } = *target;
        let (stroke, hit) = self.stroke(grid, flat, world, view, size, pointer, erase)?;
        if !matches!(stroke, Stroke::Erase(_)) && !self.allowed(sets, &grid.brushes) {
            return None; // not one of the grid's sets
        }
        let mut grid = grid.clone();
        let id = match stroke {
            Stroke::Erase(_) => 0,
            Stroke::Add(_) | Stroke::Replace(_) => grid.brushes.id_for(self.kind.as_deref()?),
        };
        let cell = stroke.cell();
        // The plane: the face hit's (adding against it, the new layer on
        // it; repainting or erasing, the hit cells' own), else the floor.
        let (axis, plane, layer) = match hit {
            _ if flat => (2, 0.0, 0),
            Some(hit) if hit.normal != IVec3::ZERO => {
                let axis = (0..3).find(|&a| hit.normal[a] != 0).unwrap_or(1);
                let plane = (hit.cell[axis] + hit.normal[axis].max(0)) as f32;
                (axis, plane, cell[axis])
            }
            Some(_) => (1, cell.y as f32 + 0.5, cell.y),
            None => (1, 0.0, 0),
        };
        let base = grid.clone();
        let shape = self.shape;
        let mut drag =
            Drag { entity, index, grid, flat, stroke, id, axis, plane, layer, last: cell, changed: false, shape, start: cell, base, height: 0 };
        drag.apply(cell);
        Some(drag)
    }

    /// The stroke let go: said, if it changed anything.
    /// The stroke over: said, with what it leaves behind cleared up. An
    /// override of a cell it erased or repainted goes (the cell's brush is
    /// gone, or another type's, which won't make what it names); a type
    /// whose last cell it erased leaves the palette. Undone with the rest.
    fn finish(&mut self, events: &mut Vec<SceneEvent>, overrides: &[FileOverride]) {
        let Some(mut drag) = self.drag.take().filter(|d| d.changed) else {
            return;
        };
        let changes = drag.grid.cells.changes_from(&drag.base.cells);
        let lost: HashSet<IVec3> = changes.iter().filter(|(_, was, _)| *was != 0).map(|(cell, _, _)| *cell).collect();
        let mut gone: Vec<usize> = overrides
            .iter()
            .filter(|o| o.grid == drag.entity && lost.contains(&o.cell))
            .map(|o| o.index)
            .collect();
        gone.sort_unstable();
        let used: HashSet<u32> = drag.grid.cells.painted().map(|(_, id)| id).collect();
        let was_used: HashSet<u32> = changes.iter().map(|(_, was, _)| *was).filter(|&id| id != 0).collect();
        let palette = std::sync::Arc::make_mut(&mut drag.grid.brushes.palette);
        for id in was_used.difference(&used) {
            palette.remove(*id);
        }
        events.push(SceneEvent::VoxelsPainted {
            grid: drag.index,
            component: if drag.flat { "PixelGrid" } else { "VoxelGrid" }.to_owned(),
            palette: drag.grid.brushes.palette_text(),
            cells: drag.grid.cells_text(),
            gone,
        });
    }
}

#[okami_block::block]
impl Block for Paint {
    fn process(&mut self, io: &Io) {
        let play = io.read(self.phase).clone();
        let tabs = io.read(self.tabs);
        for (tab, (EditorTab { id }, state, selection)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let mut events = Vec::new();
            let chosen = selection.is_some_and(|s| s.active().is_some() || s.made_in().is_some());
            self.paint_tab(io, &play, (tab, id, chosen, selection), &mut state, &mut events);
            io.write(self.events).extend(events.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            io.write(self.states).set(tab, state);
        }
    }
}

impl Paint {
    /// The tab `(tab, id)`'s step of painting.
    /// `chosen`: the tab has something selected (marked in the world a step or
    /// two after the scene is placed again, or a brush makes it again).
    fn paint_tab(&mut self, io: &Io, play: &Play, (tab, id, chosen, selection): (Entity, &str, bool, Option<&super::SelectionState>), state: &mut PaintState, events: &mut Vec<SceneEvent>) {
        let phase = play.of(id);
        let edited = io.read(self.edited).get(&tab).copied().unwrap_or_default();
        // The edited file's overrides of cells' brushes (few: read each step).
        let root = edited.root;
        let file_overrides: Vec<FileOverride> = io
            .read(self.overrides)
            .view()
            .iter()
            .filter_map(|(_, (o, parent, index))| {
                let cell = o.key.cell().filter(|_| Some(index.instance) == root)?;
                Some(FileOverride { grid: parent.get(), cell, index: index.index as usize })
            })
            .collect();
        for command in commands_for(&io.read(self.commands), id) {
            match command {
                SceneCommand::Brush { on } => {
                    state.brush = *on;
                    if !state.brush {
                        state.finish(events, &file_overrides);
                    }
                }
                SceneCommand::Paint { kind, replace, shape } => {
                    state.kind = Some(kind.clone());
                    state.replace = *replace;
                    state.shape = *shape;
                }
                _ => {}
            }
        }
        // The painted grid's sets, for the palette: said when they change.
        // Not while the edited scene is placed again (after each edit its
        // text comes back, and it has no root for a step or two): that
        // would say "every brush" and then the grid's sets again.
        if !phase.playing() && edited.root.is_some() {
            let (grids, pixel_grids) = (io.read(self.grids), io.read(self.pixel_grids));
            let target = brush_grid(&edited, &grids, &pixel_grids, &io.read(self.selected), &io.read(self.parents), selection);
            let brushes_of = |e: Entity| io.read(self.brushes).view().get(e).map(|(b,)| b.clone()).unwrap_or_default();
            let (mut ground, mut placed) = ([Vec::new(), Vec::new()], Vec::new());
            // A mesh of its own: the modes it can be edited in.
            let mut modes = Vec::new();
            let (base, brushes) = match target {
                Some((e, _)) if grids.view().get(e).is_some() => (Some(BrushBase::Voxels), brushes_of(e)),
                Some((e, _)) => (Some(BrushBase::Pixels), brushes_of(e)),
                None => {
                    let (selected, parents, csgs) = (io.read(self.selected), io.read(self.parents), io.read(self.csgs));
                    let csg = super::hide_made::brush_csg(edited.root, &selected, &parents, &csgs);
                    let pointed = io.read(self.pointed);
                    let mesh = || super::hide_made::edited_mesh(edited.root, &selected, &parents, &csgs, &pointed);
                    match csg {
                        Some(object) => (Some(BrushBase::Csg), brushes_of(object)),
                        None => {
                            let terrain = || super::sculpt::sculpted_terrain(edited.root, &selected, &parents, &io.read(self.terrains));
                            let mesh = mesh();
                            modes = mesh.map(|e| super::hide_made::mesh_modes(e, &pointed)).unwrap_or_default();
                            let base = mesh.map(|_| BrushBase::Mesh).or_else(|| {
                                let terrain = terrain()?;
                                ground = [super::sculpt::ground_layers(&io.read(self.terrains), terrain), super::sculpt::ground_plants(&io.read(self.covers), terrain)];
                                placed = super::sculpt::ground_placed(&io.read(self.point_brushes), terrain);
                                Some(BrushBase::Terrain)
                            });
                            (base, BrushSets::default())
                        }
                    }
                }
            };
            // Something chosen but not marked yet (the scene placed again
            // after an edit, a brush making it again): what's said stays until the marks catch up.
            let marked = io.read(self.selected).view().iter().any(|(_, (s,))| s.active);
            let catching_up = target.is_none() && chosen && !marked;
            if base != Some(BrushBase::Csg) {
                self.say_content_sets(&brushes, events);
            }
            let sets = brushes.sets;
            let said = ((base, sets, ground, placed), modes);
            if !catching_up && state.said_sets.as_ref() != Some(&said) {
                let ((base, sets, [layers, plants], placed), modes) = said.clone();
                state.said_sets = Some(said);
                events.push(SceneEvent::PaintSets { sets, base, layers, plants, placed, modes });
            }
        }
        let pointers = io.read(self.pointer);
        let pointers = pointers.get(&tab).map(Vec::as_slice).unwrap_or_default();
        if !state.brush || phase.playing() {
            state.finish(events, &file_overrides);
            for pointer in pointers.iter() {
                state.hover = (pointer.kind != PointerKind::Leave).then_some((Vec2::new(pointer.x, pointer.y), pointer.ctrl));
            }
            return;
        }

        let (grids, selected, parents) = (io.read(self.grids), io.read(self.selected), io.read(self.parents));
        let pixel_grids = io.read(self.pixel_grids);
        let (width, height) = io.read(self.size).get(id).copied().unwrap_or(crate::module::SIZE);
        let size = Vec2::new(width as f32, height as f32);
        let view = super::tab_view(&io.read(self.cameras), tab);
        // The grid: the stroke's, else the one painted now.
        let target = match &state.drag {
            Some(drag) => Some((drag.entity, drag.index)),
            None => brush_grid(&edited, &grids, &pixel_grids, &selected, &parents, selection),
        };
        let placed = target.and_then(|(entity, index)| {
            let (grid, flat, world) = match grids.view().get(entity) {
                Some((g, _, w)) => (g.clone(), false, w.copied()),
                None => pixel_grids.view().get(entity).map(|(g, _, w)| (as_voxels(g), true, w.copied()))?,
            };
            let grid = PaintedVoxels::new(&grid, io.read(self.brushes).view().get(entity).map(|(b,)| b));
            Some(Target { entity, index, grid, flat, world: world.map_or(Mat4::IDENTITY, |w| w.matrix()) })
        });
        let Some(target) = placed else {
            state.finish(events, &file_overrides);
            return;
        };
        let (grid, flat, world) = (&target.grid, target.flat, target.world);

        // The grid as strokes have changed it this step, to write.
        let mut written: Option<(Entity, PaintedVoxels, bool)> = None;
        for pointer in pointers.iter() {
            let at = Vec2::new(pointer.x, pointer.y);
            match pointer.kind {
                PointerKind::Down if pointer.button == PointerButton::Left && !pointer.shift => {
                    state.finish(events, &file_overrides);
                    state.drag = state.begin(&self.sets, &target, &view, size, at, pointer.ctrl);
                    if let Some(drag) = state.drag.as_ref().filter(|d| d.changed) {
                        written = Some((drag.entity, drag.grid.clone(), drag.flat));
                    }
                }
                PointerKind::Move => {
                    if let Some(drag) = &mut state.drag
                        && let Some((origin, direction)) = local_ray(world, &view, size, at)
                    {
                        // A rectangle with Shift held: raised into a box; else
                        // on to the cell under the pointer on its plane.
                        let changed = if drag.shape == PaintShape::Rect && pointer.shift && !drag.flat {
                            drag.height_to(origin, direction)
                        } else {
                            drag.cell_on_plane(origin, direction).is_some_and(|cell| drag.drag_to(cell))
                        };
                        if changed {
                            written = Some((drag.entity, drag.grid.clone(), drag.flat));
                        }
                    }
                }
                PointerKind::Up | PointerKind::Leave => state.finish(events, &file_overrides),
                _ => {}
            }
            state.hover = match pointer.kind {
                PointerKind::Leave => None,
                PointerKind::Wheel => state.hover,
                _ => Some((at, pointer.ctrl)),
            };
        }

        // In the world as it goes: its brushes make what it holds now, before
        // the file's text comes back with it (said once it's let go).
        if let Some((entity, grid, flat)) = written {
            if grid.brushes != target.grid.brushes {
                io.write(self.write_brushes).set(entity, grid.brushes);
            }
            if flat {
                io.write(self.write_pixels).set(entity, as_pixels(&grid.grid));
            } else {
                io.write(self.write).set(entity, grid.grid);
            }
        }

        // The cell under the pointer: on the stroke's plane while dragging,
        // drawn in the tab's view.
        let Some((pointer, erase)) = state.hover else { return };
        let Some(root) = root else { return };
        match &state.drag {
            Some(drag) => {
                if let Some((origin, direction)) = local_ray(world, &view, size, pointer)
                    && let Some(cell) = drag.cell_on_plane(origin, direction)
                {
                    let mut draw = io.write(self.draw);
                    let draw = draw.scene(root);
                    match drag.shape {
                        PaintShape::Free if drag.flat => pixel_preview(draw, &drag.grid, world, drag.stroke.at(cell)),
                        PaintShape::Free => preview(draw, &drag.grid, world, drag.stroke.at(cell), None),
                        PaintShape::Rect => {
                            let (low, high) = drag.rect();
                            rect_preview(draw, &drag.grid, drag.flat, world, low, high, drag.stroke.color());
                        }
                    }
                }
            }
            None => {
                if let Some((stroke, hit)) = state.stroke(grid, flat, world, &view, size, pointer, erase)
                    && (matches!(stroke, Stroke::Erase(_)) || state.allowed(&self.sets, &grid.brushes))
                {
                    let mut draw = io.write(self.draw);
                    if flat {
                        pixel_preview(draw.scene(root), grid, world, stroke);
                    } else {
                        preview(draw.scene(root), grid, world, stroke, hit);
                    }
                }
            }
        }
    }
}
