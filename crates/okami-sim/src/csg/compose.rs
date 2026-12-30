//! CSG objects composed (docs/design/data-and-brushes.md §4), in two blocks:
//!
//! - [`ShapeData`] (`shape data`) works out each [`CsgShape`]'s mesh data:
//!   [`Points`], [`EdgeTopology`], [`FaceTopology`] and its [`CsgOp`], on
//!   its entity.
//! - [`CsgComposer`] (`csg composer`) combines the children of a [`Csg`]
//!   that have those, whatever gave them, into one mesh, on the object:
//!   its own points, edges and faces, and the [`CsgComposite`].
//!
//! Each hands what it made to the next by a tag too, so a shape changed is
//! meshes made in the same step: read from the world alone, they'd come a
//! step later at each block.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use glam::Mat4;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Changed, Children, Component, Entity, Parent, Query, Store};
use okami_geometry::{
    Channels, CsgCache, CsgOp, CsgPrimitive, CsgSolid, EdgeTopology, FaceId, FaceTopology, MeshData, MeshShape, Points, PrimitiveShape,
};
use okami_visual::Transform;

use crate::brush::BRUSH;

use super::{Csg, CsgShape, both};

/// A composite's face channel: which of its [`children`](Composite::children) a face is of.
pub const SOURCE_CHILD: &str = "source_child";
/// A composite's face channel: which face of that child's.
pub const SOURCE_FACE: &str = "source_face";

/// The tag of [`ShapeData`]'s output.
pub const SHAPES_MADE: Tag<ShapesMade> = Tag::named("okami_sim::csg::shapes_made");
/// The tag of [`CsgComposer`]'s output.
pub const COMPOSITES_MADE: Tag<CompositesMade> = Tag::named("okami_sim::csg::composites_made");

/// A child's mesh data and how it joins: what the composer combines.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeMade {
    pub mesh: MeshData,
    pub op: CsgOp,
}

/// The shapes made this step, by entity (`None`: it has none any more).
/// They're in the world from the next.
#[derive(Debug, Clone, Default)]
pub struct ShapesMade(pub HashMap<Entity, Option<ShapeMade>>);

/// The objects composed this step (`None`: no longer objects). Every other
/// object's is as the world has it.
#[derive(Debug, Clone, Default)]
pub struct CompositesMade(pub BTreeMap<Entity, Option<CsgComposite>>);

/// A child as it was when its object was composed.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    child: Entity,
    shape: ShapeMade,
    transform: Mat4,
}

/// What a CSG object's children combine into.
#[derive(Debug, Clone, PartialEq)]
pub struct Composite {
    /// What it was made of: made again only when this differs. Here, in
    /// the world, so that going back to a snapshot takes it back too.
    parts: Vec<Part>,
    grid: u32,
    /// Its polygons, each corner as exact as it was worked out;
    /// `face.primitive` is a place in [`children`](Self::children).
    pub solid: CsgSolid,
}

impl Composite {
    /// The children it's made of, in order. A child is known by its place
    /// here, the same in every program playing.
    pub fn children(&self) -> impl ExactSizeIterator<Item = Entity> + '_ {
        self.parts.iter().map(|part| part.child)
    }

    /// The children it's made of, in order, each with its mesh data (as it
    /// was then) and what places it in the object.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = (Entity, &MeshData, Mat4)> + '_ {
        self.parts.iter().map(|part| (part.child, &part.shape.mesh, part.transform))
    }

    /// The number of `face`'s brush in the object's palette, as its child's
    /// mesh data have it ([`BRUSH`] channel; 0: none).
    pub fn face_brush(&self, face: FaceId) -> u32 {
        let brushes = self.channels(face).and_then(|channels| channels.get::<u32>(BRUSH));
        brushes.and_then(|brushes| brushes.get(face.face as usize)).copied().unwrap_or(0)
    }

    /// The channels of the shape `face` is of, by the face's number there.
    pub fn channels(&self, face: FaceId) -> Option<&Channels> {
        let part = self.parts.get(usize::try_from(face.primitive).ok()?)?;
        Some(&part.shape.mesh.faces.channels)
    }

    /// The child at `place`.
    pub fn child(&self, place: u64) -> Option<Entity> {
        self.parts.get(usize::try_from(place).ok()?).map(|part| part.child)
    }
}

/// On a [`Csg`] entity: its [`Composite`]. Face `i` of the entity's
/// [`FaceTopology`] is polygon `i` of the solid.
#[derive(Debug, Clone, PartialEq)]
pub struct CsgComposite(Arc<Composite>);

impl CsgComposite {
    /// Whether it's the very same one (then it's equal).
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for CsgComposite {
    type Target = Composite;

    fn deref(&self) -> &Composite {
        &self.0
    }
}

impl Component for CsgComposite {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        // Written to the world it was made in, they're the same: still shared.
        if self.0.children().any(|child| map(child) != child) {
            for part in &mut Arc::make_mut(&mut self.0).parts {
                part.child = map(part.child);
            }
        }
    }
}

/// The outputs mesh data is written by.
#[derive(Clone, Copy)]
struct MeshOuts {
    points: Out<Store<Points>>,
    edges: Out<Store<EdgeTopology>>,
    faces: Out<Store<FaceTopology>>,
}

impl MeshOuts {
    fn set(self, io: &Io, entity: Entity, mesh: MeshData) {
        io.write(self.points).set(entity, mesh.points);
        io.write(self.edges).set(entity, mesh.edges);
        io.write(self.faces).set(entity, mesh.faces);
    }

    fn remove(self, io: &Io, entity: Entity) {
        io.write(self.points).remove(entity);
        io.write(self.edges).remove(entity);
        io.write(self.faces).remove(entity);
    }
}

/// Works out the mesh data of each [`CsgShape`] when it changes (see the
/// [module docs](self)). One on a [`Csg`] is left out: objects don't nest,
/// and the mesh data there are the object's.
#[derive(Default, Ports)]
pub struct ShapeData {
    #[input]
    pub changed: In<Changed<CsgShape>>,
    #[input]
    pub shapes: In<Query<(CsgShape,)>>,
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input]
    pub objects: In<Query<(Csg,)>>,
    #[input]
    pub ops: In<Query<(CsgOp,)>>,
    #[output(provides = SHAPES_MADE)]
    pub made: Out<ShapesMade>,
    #[output(initial = Store::derived())]
    pub points: Out<Store<Points>>,
    #[output(initial = Store::derived())]
    pub edges: Out<Store<EdgeTopology>>,
    #[output(initial = Store::derived())]
    pub faces: Out<Store<FaceTopology>>,
    #[output(initial = Store::derived())]
    pub write_ops: Out<Store<CsgOp>>,
    /// Changed while disabled (no query has them): worked out once they aren't.
    #[state]
    waiting: HashSet<Entity>,
}


/// `shape`'s mesh data; none if it has no volume, or isn't a mesh.
fn shape_made(entity: Entity, shape: &CsgShape) -> Option<ShapeMade> {
    let primitive = shape.primitive();
    let size = primitive.size();
    if !(size.is_finite() && size.min_element() > 0.0) {
        return None;
    }
    match primitive.to_mesh().data() {
        Ok(mut mesh) => {
            if let Some(brushes) = shape.face_brushes() {
                mesh.faces.channels = Channels::new(brushes.len());
                mesh.faces.channels.set(BRUSH, brushes);
            }
            Some(ShapeMade { mesh, op: shape.op.into() })
        }
        Err(err) => {
            log::warn!("csg: {entity:?}'s shape isn't a mesh ({err:?}): left out");
            None
        }
    }
}

#[okami_block::block]
impl Block for ShapeData {
    fn process(&mut self, io: &Io) {
        let changed = io.read(self.changed);
        let mut out = ShapesMade::default();
        self.waiting.extend(changed.set());
        for removed in changed.removed() {
            self.waiting.remove(removed);
        }
        let outs = MeshOuts { points: self.points, edges: self.edges, faces: self.faces };
        let (shapes, ops, objects) = (io.read(self.shapes), io.read(self.ops), io.read(self.objects));
        let (shapes, ops, objects) = (shapes.view(), ops.view(), objects.view());
        // An object now, or no longer: whether its own shape counts.
        let objects_changed = io.read(self.objects_changed);
        self.waiting.extend(both(&objects_changed).filter(|&e| shapes.get(e).is_some()));
        let mut made: Vec<(Entity, Option<ShapeMade>)> = changed.removed().iter().map(|&e| (e, None)).collect();
        self.waiting.retain(|&entity| {
            let Some((shape,)) = shapes.get(entity) else { return true };
            let object = objects.get(entity).is_some();
            if object {
                log::warn!("csg: {entity:?} has a Csg and a CsgShape: its CsgShape is left out (objects don't nest)");
            }
            made.push((entity, if object { None } else { shape_made(entity, shape) }));
            false
        });
        for (entity, shape) in made {
            match &shape {
                Some(ShapeMade { mesh, op }) => {
                    outs.set(io, entity, mesh.clone());
                    io.write(self.write_ops).set(entity, *op);
                }
                None if ops.get(entity).is_some() => {
                    // (An object's are the composer's.)
                    if objects.get(entity).is_none() {
                        outs.remove(io, entity);
                    }
                    io.write(self.write_ops).remove(entity);
                }
                None => {}
            }
            out.0.insert(entity, shape);
        }
        *io.write(self.made) = out;
    }
}

/// A child's mesh data, and how it joins.
type ChildQuery = Query<(Points, EdgeTopology, FaceTopology, CsgOp)>;

/// An object, its children and what they were composed into last.
type ObjectQuery = Query<(Csg, Option<Children>, Option<CsgComposite>)>;

/// Combines each [`Csg`]'s children into one mesh when one changes (see the
/// [module docs](self)).
#[derive(Default, Ports)]
pub struct CsgComposer {
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input(requests = SHAPES_MADE)]
    pub shapes_made: In<ShapesMade>,
    #[input]
    pub points_changed: In<Changed<Points>>,
    #[input]
    pub edges_changed: In<Changed<EdgeTopology>>,
    #[input]
    pub faces_changed: In<Changed<FaceTopology>>,
    #[input]
    pub ops_changed: In<Changed<CsgOp>>,
    #[input]
    pub moved: In<Changed<Transform>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    #[input]
    pub objects: In<ObjectQuery>,
    #[input]
    pub composites: In<Query<(CsgComposite,)>>,
    #[input]
    pub children: In<ChildQuery>,
    #[input]
    pub placed: In<Query<(Transform,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[output(provides = COMPOSITES_MADE)]
    pub made: Out<CompositesMade>,
    #[output(initial = Store::derived())]
    pub write_composites: Out<Store<CsgComposite>>,
    #[output(initial = Store::derived())]
    pub points: Out<Store<Points>>,
    #[output(initial = Store::derived())]
    pub edges: Out<Store<EdgeTopology>>,
    #[output(initial = Store::derived())]
    pub faces: Out<Store<FaceTopology>>,
    /// Each object's islands as last built: only those changed are built
    /// again. (Any will do: a build with others is only slower.)
    #[state]
    caches: HashMap<Entity, CsgCache>,
}


/// `mesh` as okami-geometry's shape: none if a face of it has a hole (it
/// combines faces of one loop each).
fn shape_of(mesh: &MeshData) -> Option<PrimitiveShape> {
    let view = mesh.view().ok()?;
    let faces = (0..view.faces().len() as u32)
        .map(|face| match view.faces().loops(face) {
            [outline] => view.round(*outline).map(|half| view.from(half)).collect(),
            _ => None,
        })
        .collect::<Option<Vec<Vec<u32>>>>()?;
    let names = vec![String::new(); faces.len()];
    Some(PrimitiveShape::Mesh(MeshShape { vertices: mesh.points.positions.to_vec(), faces, names }))
}

/// The mesh data of `solid`, made of `parts`: each face with its child's
/// face's channels, and which it was.
fn composite_mesh(solid: &CsgSolid, parts: &[Part]) -> Option<MeshData> {
    let mut mesh = match solid.mesh() {
        Ok(mesh) => mesh,
        Err(err) => {
            log::warn!("csg: a composite isn't a mesh: {err:?}");
            return None;
        }
    };
    let picks: Vec<(u32, u32)> = solid.polygons.iter().map(|p| (p.face.primitive as u32, p.face.face)).collect();
    let from: Vec<&Channels> = parts.iter().map(|part| &part.shape.mesh.faces.channels).collect();
    let mut channels = Channels::gathered(&from, &picks);
    channels.set(SOURCE_CHILD, picks.iter().map(|&(child, _)| child).collect::<Vec<u32>>());
    channels.set(SOURCE_FACE, picks.iter().map(|&(_, face)| face).collect::<Vec<u32>>());
    mesh.faces.channels = channels;
    Some(mesh)
}

#[okami_block::block]
impl Block for CsgComposer {
    fn process(&mut self, io: &Io) {
        let mut out = CompositesMade::default();
        let shapes_made = io.read(self.shapes_made);
        let objects = io.read(self.objects);
        let objects = objects.view();
        let composites = io.read(self.composites);
        let composites = composites.view();
        let parents = io.read(self.parents);
        let parents = parents.view();

        let mut dirty: BTreeSet<Entity> = both(&io.read(self.objects_changed)).collect();
        // The object a changed child is in now.
        let mut touch = |child: Entity| {
            let object = parents.get(child).map(|(parent,)| parent.get());
            dirty.extend(object.filter(|&object| objects.get(object).is_some()));
        };
        shapes_made.0.keys().copied().for_each(&mut touch);
        io.read(self.points_changed).set().iter().copied().for_each(&mut touch);
        io.read(self.edges_changed).set().iter().copied().for_each(&mut touch);
        io.read(self.faces_changed).set().iter().copied().for_each(&mut touch);
        io.read(self.ops_changed).set().iter().copied().for_each(&mut touch);
        io.read(self.moved).set().iter().copied().for_each(&mut touch);
        io.read(self.reparented).set().iter().copied().for_each(&mut touch);
        // The objects children may have left (rare: only then are all looked through).
        let mut left: HashSet<Entity> = shapes_made.0.iter().filter(|(_, made)| made.is_none()).map(|(&e, _)| e).collect();
        left.extend(both(&io.read(self.reparented)));
        left.extend(io.read(self.points_changed).removed());
        left.extend(io.read(self.edges_changed).removed());
        left.extend(io.read(self.faces_changed).removed());
        left.extend(io.read(self.ops_changed).removed());
        left.extend(io.read(self.moved).removed());
        if !left.is_empty() {
            let had = composites.iter().filter(|(_, (composite,))| composite.children().any(|child| left.contains(&child)));
            dirty.extend(had.map(|(object, _)| object));
        }

        let children = io.read(self.children);
        let children = children.view();
        let placed = io.read(self.placed);
        let placed = placed.view();
        let outs = MeshOuts { points: self.points, edges: self.edges, faces: self.faces };
        for object in dirty {
            let Some((csg, under, was)) = objects.get(object) else {
                self.caches.remove(&object);
                if composites.get(object).is_some() {
                    // (Its own shape's now, if it has one.)
                    if !matches!(shapes_made.0.get(&object), Some(Some(_))) {
                        outs.remove(io, object);
                    }
                    io.write(self.write_composites).remove(object);
                }
                out.0.insert(object, None);
                continue;
            };
            let mut parts = Vec::new();
            for &child in under.map(|c| c.as_slice()).unwrap_or_default() {
                if objects.get(child).is_some() {
                    continue; // objects don't nest
                }
                // As made this step, else as the world has it.
                let shape = match shapes_made.0.get(&child) {
                    Some(made) => made.clone(),
                    None => children.get(child).map(|(points, edges, faces, op)| ShapeMade {
                        mesh: MeshData { points: points.clone(), edges: edges.clone(), faces: faces.clone() },
                        op: *op,
                    }),
                };
                if let Some(shape) = shape {
                    let transform = placed.get(child).map_or(Mat4::IDENTITY, |(t,)| t.to_matrix());
                    parts.push(Part { child, shape, transform });
                }
            }
            let grid = csg.grid.to_bits();
            if was.is_some_and(|was| was.grid == grid && was.parts == parts) {
                continue;
            }
            let primitives: Vec<CsgPrimitive> = parts
                .iter()
                .enumerate()
                .filter_map(|(place, part)| {
                    let Some(shape) = shape_of(&part.shape.mesh) else {
                        log::warn!("csg: object {object:?}: {:?}'s mesh has a face with a hole, or isn't one: left out", part.child);
                        return None;
                    };
                    Some(CsgPrimitive { id: place as u64, shape, transform: part.transform, op: part.shape.op })
                })
                .collect();
            let solid = CsgSolid::build_cached(&primitives, csg.grid, self.caches.entry(object).or_default());
            match composite_mesh(&solid, &parts) {
                Some(mesh) => outs.set(io, object, mesh),
                None => outs.remove(io, object),
            }
            let composite = CsgComposite(Arc::new(Composite { parts, grid, solid }));
            io.write(self.write_composites).set(object, composite.clone());
            out.0.insert(object, Some(composite));
        }
        *io.write(self.made) = out;
    }
}
