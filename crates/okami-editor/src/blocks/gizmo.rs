//! [`GizmoBlock`]: the move, rotate and scale gizmo.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Entity, Parent, Query, PrefabIndex, Store, WorldTransform};
use okami_protocol::scene::MadeRef;
use okami_sim::voxel::BrushMade;
use okami_protocol::scene::{GizmoMode, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, Snap};
use okami_visual::{
    CameraQuery, DebugDraw, PlacedCamera, Transform,
    glam::{EulerRot, Mat4, Quat, Vec2, Vec3},
};

use super::{COMMANDS, EDITED, Edited, PLAY_PHASE, POINTER_LEFT, PlayPhase, SIZE, Scenes2D, Selected};
use crate::gizmo::{AXES, Gizmo, Handle};

/// A selected entity a gizmo drag moves, as it was when the drag began.
#[derive(Debug, Clone)]
struct Held {
    entity: Entity,
    /// Its place in the file (one a brush made: its grid's, and which).
    index: usize,
    made: Option<MadeRef>,
    /// Its transform then (relative to its parent), and where it was in
    /// the world.
    start: Transform,
    start_world: Vec3,
    /// World → its parent's space, and the parent's rotation.
    to_parent: Mat4,
    parent_rotation: Quat,
    /// Its transform as the drag has made it.
    now: Transform,
}

/// A gizmo handle being dragged.
#[derive(Debug, Clone)]
struct Drag {
    /// The active entity (the gizmo's) and its place in the file.
    entity: Entity,
    index: usize,
    handle: Handle,
    /// The gizmo when the drag began (the camera doesn't move meanwhile).
    gizmo: Gizmo,
    /// Where the gizmo is now (it moves with what it moves).
    origin: Vec3,
    /// The active entity's transform then (relative to its parent).
    start: Transform,
    /// Every selected entity it moves (the active one first), but those
    /// under another selected one: they go with it.
    held: Vec<Held>,
    /// Where the pointer was then.
    pointer: Vec2,
    /// Where along the handle's axis the pointer was then (move, scale).
    along: f32,
    /// Moving in a plane: where the pointer's ray met it then.
    grab: Vec3,
    /// Rotating: the pointer from the gizmo's centre at the last move, and
    /// how far it has turned around it since the drag began (radians,
    /// clockwise on screen; past a whole turn too).
    last: Vec2,
    turned: f32,
    /// Whether it has moved yet (`moving` said).
    moved: bool,
    /// Ctrl (Cmd) held at the last move: snapping the other way.
    ctrl: bool,
}

/// The selected entities, their place in the file (none: a brush made
/// it) and where they are.
type SelectedQuery = Query<(Selected, Option<PrefabIndex>, Option<WorldTransform>)>;

/// What the world says, for the gizmo: read at the start of the step.
struct Scene<'a> {
    selected: &'a SelectedQuery,
    edited: Edited,
    indices: &'a Query<(PrefabIndex,)>,
    mades: &'a Query<(BrushMade,)>,
    transforms: &'a Query<(Transform,)>,
    parents: &'a Query<(Parent,)>,
    worlds: &'a Query<(WorldTransform,)>,
    view: PlacedCamera,
    size: Vec2,
    /// A 2D scene: the gizmo's flat.
    flat: bool,
}

/// The gizmo on the selected entity (the active one): what it does
/// (`gizmo`: move, rotate or scale; W/E/R), how its drags snap (`snap`;
/// Ctrl/Cmd inverts), the handle under the pointer, a drag moving every
/// selected entity (by `Transform`s, the active one's place said:
/// `moving` once, then `moved` per entity when it's let go). Drawn on top,
/// its handle under the pointer or dragged highlighted. Pointer events it
/// doesn't take go on to the view. None on what the view is at (there's
/// no seeing it from inside), and none while playing.
#[derive(Ports)]
pub struct GizmoBlock {
    mode: GizmoMode,
    snap: Snap,
    hover: Option<Handle>,
    drag: Option<Drag>,
    /// A press that isn't the gizmo's is held: no hovering meanwhile.
    pressed: bool,
    generation: u64,
    /// The gizmo as the step began.
    current: Option<Gizmo>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = SIZE)]
    pub size: In<(u32, u32)>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    #[input]
    pub selected: In<SelectedQuery>,
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub mades: In<Query<(BrushMade,)>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub scenes_2d: In<Scenes2D>,
    #[input]
    pub worlds: In<Query<(WorldTransform,)>>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[output]
    pub moves: Out<Store<Transform>>,
    #[output(provides = POINTER_LEFT)]
    pub left: Out<Vec<Pointer>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

impl Default for GizmoBlock {
    fn default() -> Self {
        Self {
            mode: GizmoMode::Translate,
            snap: Snap::default(),
            hover: None,
            drag: None,
            pressed: false,
            generation: 0,
            current: None,
            commands: In::default(),
            size: In::default(),
            phase: In::default(),
            edited: In::default(),
            selected: In::default(),
            indices: In::default(),
            mades: In::default(),
            transforms: In::default(),
            parents: In::default(),
            scenes_2d: In::default(),
            worlds: In::default(),
            cameras: In::default(),
            moves: Out::default(),
            left: Out::default(),
            draw: Out::default(),
            events: Out::default(),
        }
    }
}

impl GizmoBlock {
    pub fn mode(&self) -> GizmoMode {
        self.mode
    }

    pub fn snap(&self) -> Snap {
        self.snap
    }

    /// The gizmo as the last step began (`None`: nothing selected, or the
    /// view is where it is).
    pub fn gizmo(&self) -> Option<Gizmo> {
        self.current
    }

    /// The gizmo handle under the pointer, or being dragged.
    pub fn active_handle(&self) -> Option<Handle> {
        self.drag.as_ref().map(|d| d.handle).or(self.hover)
    }

    /// The gizmo on the active entity, if it's placed.
    fn find(&self, scene: &Scene) -> Option<(Entity, usize, Gizmo)> {
        let selected = scene.selected.view();
        let (entity, (_, _, world)) = selected.iter().find(|(_, (s, _, _))| s.active)?;
        let (index, _) = Self::named(scene, entity)?;
        let (_, rotation, origin) = world?.matrix().to_scale_rotation_translation();
        let view = scene.view;
        if origin.distance(view.eye) < view.camera.near {
            return None;
        }
        // Scaling is along the entity's own axes; moving and turning, the world's.
        let axes = match self.mode {
            GizmoMode::Scale => AXES.map(|axis| (rotation * axis).normalize_or(axis)),
            GizmoMode::Translate | GizmoMode::Rotate => AXES,
            // Painting: no gizmo, every pointer event the view's.
            GizmoMode::Paint => return None,
        };
        Some((entity, index, Gizmo::new(self.mode, origin, axes, &view, scene.size).flat(scene.flat)))
    }

    /// How `entity` is named to the editor: its place in the file, or (one
    /// a brush made) its grid's and which.
    fn named(scene: &Scene, entity: Entity) -> Option<(usize, Option<MadeRef>)> {
        if let Some((_, Some(index), _)) = scene.selected.view().get(entity) {
            return Some((index.index as usize, None));
        }
        let made = super::made_ref(&scene.edited, scene.indices, scene.mades.view().get(entity)?.0)?;
        Some((made.grid, Some(made)))
    }

    /// `entity` (the file's `index`) as a drag begins, if it can move (its
    /// parent isn't scaled to nothing).
    fn held(scene: &Scene, entity: Entity) -> Option<Held> {
        let (index, made) = Self::named(scene, entity)?;
        let parent = scene.parents.view().get(entity).map(|(p,)| p.get());
        let worlds = scene.worlds.view();
        let parent_world = parent.and_then(|p| worlds.get(p)).map_or(Mat4::IDENTITY, |(w,)| w.matrix());
        let to_parent = parent_world.inverse();
        if !to_parent.is_finite() {
            return None;
        }
        let (_, parent_rotation, _) = parent_world.to_scale_rotation_translation();
        let start = scene.transforms.view().get(entity).map(|(t,)| *t).unwrap_or_default();
        let start_world = parent_world.transform_point3(start.translation);
        Some(Held { entity, index, made, start, start_world, to_parent, parent_rotation, now: start })
    }

    fn start_drag(&mut self, scene: &Scene, (entity, index, gizmo): (Entity, usize, Gizmo), handle: Handle, at: Vec2) -> bool {
        let along = match (gizmo.mode, handle) {
            (GizmoMode::Translate | GizmoMode::Scale, Handle::Axis(axis)) => match gizmo.along(gizmo.axes[axis], at) {
                Some(along) => along,
                None => return false,
            },
            _ => 0.0,
        };
        let grab = match plane_normal(&gizmo, handle) {
            Some(normal) => match gizmo.on_plane(normal, at) {
                Some(grab) => grab,
                None => return false, // seen edge on: nowhere on it to hold
            },
            None => Vec3::ZERO,
        };
        let Some(active) = Self::held(scene, entity) else {
            return false; // a parent scaled to nothing: nowhere to move to
        };
        // The others selected, but those under another selected entity
        // (they go with it); one that can't move stays.
        let selected = scene.selected.view();
        let picked: Vec<Entity> = selected.iter().map(|(e, _)| e).collect();
        let parents = scene.parents.view();
        let others = selected.iter().filter(|&(e, _)| e != entity).filter_map(|(e, _)| {
            let mut up = parents.get(e).map(|(p,)| p.get());
            while let Some(parent) = up {
                if picked.contains(&parent) {
                    return None;
                }
                up = parents.get(parent).map(|(p,)| p.get());
            }
            Self::held(scene, e)
        });
        let start = active.start;
        let mut held: Vec<Held> = std::iter::once(active).chain(others).collect();
        // The rest in the file's order (as they're said).
        held[1..].sort_by_key(|h| h.index);
        let centre = gizmo.screen(gizmo.origin).unwrap_or(at);
        self.drag = Some(Drag {
            entity,
            index,
            handle,
            gizmo,
            origin: gizmo.origin,
            start,
            held,
            pointer: at,
            along,
            grab,
            last: at - centre,
            turned: 0.0,
            moved: false,
            ctrl: false,
        });
        true
    }

    /// The dragged entities as the pointer at `at` makes them: moved along
    /// the arrow (all by as much), turned around the ring's axis (all
    /// around the gizmo), or scaled (each in place, by as much).
    fn drag_to(&mut self, mut drag: Drag, at: Vec2, moves: &mut Store<Transform>) -> Option<SceneEvent> {
        let gizmo = drag.gizmo;
        /// What the drag does to each held entity.
        enum Change {
            Move(Vec3),
            Turn(Quat),
            Scale(Vec3),
        }
        // In whole steps when snapping (Ctrl/Cmd: the other way).
        let snapping = self.snap.on != drag.ctrl;
        let step = |x: f32, size: f32| if snapping && size.is_finite() && size > 0.0 { (x / size).round() * size } else { x };
        let snap = self.snap;
        let change = match (gizmo.mode, drag.handle) {
            (GizmoMode::Translate, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                Change::Move(gizmo.axes[axis] * step(along - drag.along, snap.translate))
            }
            (GizmoMode::Translate, Handle::Plane(_) | Handle::Centre) => {
                let now = gizmo.on_plane(plane_normal(&gizmo, drag.handle)?, at)?;
                Change::Move(Vec3::from((now - drag.grab).to_array().map(|x| step(x, snap.translate))))
            }
            (GizmoMode::Rotate, Handle::Axis(axis)) => {
                let now = at - gizmo.screen(gizmo.origin)?;
                if now.length() < 2.0 || drag.last.length() < 2.0 {
                    drag.last = now;
                    self.drag = Some(drag);
                    return None; // too near the centre to say which way
                }
                drag.turned += drag.last.perp_dot(now).atan2(drag.last.dot(now));
                drag.last = now;
                // On screen (y down) a positive turn is clockwise; turning
                // around an axis pointing at the viewer, positive is
                // anticlockwise.
                let toward = gizmo.axes[axis].dot(gizmo.eye - gizmo.origin) > 0.0;
                let angle = if toward { -drag.turned } else { drag.turned };
                let angle = step(angle.to_degrees(), snap.rotate_degrees).to_radians();
                Change::Turn(Quat::from_axis_angle(gizmo.axes[axis], angle))
            }
            (GizmoMode::Scale, Handle::Axis(axis)) => {
                let along = gizmo.along(gizmo.axes[axis], at)?;
                if drag.along.abs() < 1e-6 {
                    return None;
                }
                let start = drag.start.scale[axis];
                let scaled = start * (along / drag.along).max(0.01);
                // A step bigger, or smaller, never to nothing (the active
                // entity's; the others by as much).
                let snapped = start + step(scaled - start, snap.scale);
                let now = if snapped > 0.0 { snapped } else { scaled };
                let mut factor = Vec3::ONE;
                factor[axis] = if start.abs() > 1e-6 { now / start } else { (along / drag.along).max(0.01) };
                Change::Scale(factor)
            }
            (GizmoMode::Scale, Handle::Centre) => {
                let moved = at - drag.pointer;
                // Right or up: bigger; doubled every 100 pixels.
                let mut factor = ((moved.x - moved.y) / 100.0).exp2();
                // Snapped on its largest axis, the others in proportion.
                let largest = drag.start.scale.abs().max_element();
                if largest > 0.0 {
                    let snapped = largest + step(largest * factor - largest, snap.scale);
                    if snapped > 0.0 {
                        factor = snapped / largest;
                    }
                }
                // Flat: Z's scale left alone.
                Change::Scale(if gizmo.flat { Vec3::new(factor, factor, 1.0) } else { Vec3::splat(factor) })
            }
            _ => return None,
        };
        // Turning: around the active entity (held first), where it was.
        let pivot = drag.held.first().map_or(gizmo.origin, |h| h.start_world);
        if let Change::Move(offset) = change {
            drag.origin = gizmo.origin + offset;
        }
        let active = drag.entity;
        for held in &mut drag.held {
            let mut transform = held.start;
            match change {
                Change::Move(offset) => transform.translation = held.to_parent.transform_point3(held.start_world + offset),
                // The one turned around stays put (no rounding off).
                Change::Turn(turn) if held.entity == active => {
                    transform.rotation =
                        (held.parent_rotation.inverse() * turn * held.parent_rotation * held.start.rotation).normalize();
                }
                Change::Turn(turn) => {
                    let world = pivot + turn * (held.start_world - pivot);
                    transform.translation = held.to_parent.transform_point3(world);
                    transform.rotation =
                        (held.parent_rotation.inverse() * turn * held.parent_rotation * held.start.rotation).normalize();
                }
                Change::Scale(factor) => transform.scale = held.start.scale * factor,
            }
            held.now = transform;
            moves.set(held.entity, transform);
        }
        let first = !drag.moved;
        drag.moved = true;
        let entity = drag.index;
        self.drag = Some(drag);
        first.then_some(SceneEvent::Moving { entity })
    }
}

#[okami_block::block]
impl Block for GizmoBlock {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        for command in io.read(self.commands).iter() {
            match *command {
                SceneCommand::Gizmo { mode } if mode != self.mode => {
                    self.mode = mode;
                    self.drag = None;
                    self.hover = None;
                }
                SceneCommand::Snap(snap) => self.snap = snap,
                _ => {}
            }
        }
        let edited = *io.read(self.edited);
        if std::mem::replace(&mut self.generation, edited.generation) != edited.generation || phase.playing() {
            self.drag = None;
            self.hover = None;
        }
        let (width, height) = *io.read(self.size);
        let (indices, mades) = (io.read(self.indices), io.read(self.mades));
        let (selected, transforms, parents, worlds, cameras) = (
            io.read(self.selected),
            io.read(self.transforms),
            io.read(self.parents),
            io.read(self.worlds),
            io.read(self.cameras),
        );
        let scene = Scene {
            selected: &selected,
            edited,
            indices: &indices,
            mades: &mades,
            transforms: &transforms,
            parents: &parents,
            worlds: &worlds,
            view: okami_visual::looked_through(&cameras).unwrap_or_default(),
            size: Vec2::new(width as f32, height as f32),
            flat: edited.is_2d(&io.read(self.scenes_2d)),
        };
        let found = if phase.playing() { None } else { self.find(&scene) };
        // Another entity active now (selected anew): the drag is over.
        if self.drag.as_ref().is_some_and(|d| found.is_none_or(|(e, _, _)| e != d.entity)) {
            self.drag = None;
        }
        self.current = found.map(|(_, _, g)| g);

        let mut left = io.write(self.left);
        left.clear();
        let mut moves = io.write(self.moves);
        let mut events = io.write(self.events);
        for command in io.read(self.commands).iter() {
            let SceneCommand::Pointer(pointer) = command else { continue };
            let pointer = *pointer;
            let at = Vec2::new(pointer.x, pointer.y);
            let mut taken = false;
            match pointer.kind {
                PointerKind::Down => {
                    let hit = found.filter(|_| pointer.button == PointerButton::Left).and_then(|f| Some((f, f.2.hit(at)?)));
                    taken = hit.is_some_and(|(found, handle)| self.start_drag(&scene, found, handle, at));
                    self.pressed = !taken;
                }
                PointerKind::Move => {
                    if let Some(mut drag) = self.drag.clone() {
                        drag.ctrl = pointer.ctrl;
                        events.extend(self.drag_to(drag, at, &mut moves));
                        taken = true;
                    } else if !self.pressed {
                        self.hover = found.and_then(|(_, _, g)| g.hit(at));
                    }
                }
                PointerKind::Up | PointerKind::Leave => {
                    if let Some(drag) = self.drag.take() {
                        taken = pointer.kind == PointerKind::Up;
                        if drag.moved {
                            // One per entity moved, the last without `more`.
                            let count = drag.held.len();
                            for (i, held) in drag.held.iter().enumerate() {
                                let mut said = moved(held.index, drag.gizmo.mode, &held.start, &held.now, i + 1 < count);
                                if let SceneEvent::Moved { made, .. } = &mut said {
                                    made.clone_from(&held.made);
                                }
                                events.push(said);
                            }
                        }
                    }
                    self.pressed = false;
                    if pointer.kind == PointerKind::Leave {
                        self.hover = None;
                    }
                }
                PointerKind::Wheel => {}
            }
            if !taken {
                left.push(pointer);
            }
        }

        // Drawn where it is now (with what it's moving).
        let shown = match &self.drag {
            Some(drag) => Some(Gizmo::new(drag.gizmo.mode, drag.origin, drag.gizmo.axes, &scene.view, scene.size).flat(drag.gizmo.flat)),
            None => self.current,
        };
        if let Some(gizmo) = shown {
            gizmo.debug(&mut io.write(self.draw).on_top, self.active_handle());
        }
    }
}

/// The plane a move handle moves in, across this (`None`: not one that
/// moves in a plane): a square's axis, or for the middle box the camera's
/// looking direction (the plane facing it).
fn plane_normal(gizmo: &Gizmo, handle: Handle) -> Option<Vec3> {
    match (gizmo.mode, handle) {
        (GizmoMode::Translate, Handle::Plane(axis)) => Some(gizmo.axes[axis]),
        (GizmoMode::Translate, Handle::Centre) => Some(gizmo.forward),
        _ => None,
    }
}

/// What a drag in `mode` changed of `entity`'s transform (`start` →
/// `now`), as the editor writes it: a moved entity's translation, a turned
/// one's rotation (Euler degrees, X then Y then Z), a scaled one's scale;
/// and its translation whenever that changed (one of several turned around
/// the gizmo moves round it).
fn moved(entity: usize, mode: GizmoMode, start: &Transform, now: &Transform, more: bool) -> SceneEvent {
    let (mut translation, mut rotation_degrees, mut scale) = (None, None, None);
    match mode {
        GizmoMode::Translate => translation = Some(now.translation.to_array()),
        GizmoMode::Rotate => {
            let (x, y, z) = now.rotation.to_euler(EulerRot::XYZ);
            rotation_degrees = Some([x.to_degrees(), y.to_degrees(), z.to_degrees()]);
        }
        GizmoMode::Scale => scale = Some(now.scale.to_array()),
        GizmoMode::Paint => {}
    }
    if translation.is_none() && now.translation.distance(start.translation) > 1e-5 {
        translation = Some(now.translation.to_array());
    }
    SceneEvent::Moved { entity, translation, rotation_degrees, scale, more, made: None }
}
