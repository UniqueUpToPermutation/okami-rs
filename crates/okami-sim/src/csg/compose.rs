//! CSG objects composed (docs/design/data-and-brushes.md §4):
//! [`CsgComposer`] (`csg composer`) combines the pieces under a [`Csg`]
//! object (its children with a [`Csg`] and mesh data: [`Points`],
//! [`EdgeTopology`], [`FaceTopology`]) into one mesh, on the object:
//! its own points, edges and faces, and the [`CsgComposite`].
//!
//! It hands what it made to the brushes by a tag too, so a piece changed is
//! meshes made in the same step: read from the world alone, they'd come a
//! step later.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use glam::Mat4;
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Changed, Children, Component, Entity, Parent, Query, Store};
use okami_geometry::{
    Channels, CsgCache, CsgOp, CsgPrimitive, CsgSolid, EdgeTopology, FaceId, FaceTopology, MeshData, Points, PrimitiveShape,
};
use okami_visual::Transform;

use crate::brush::BRUSH;

use super::{Csg, both};

/// A composite's face channel: which of its [`children`](Composite::children) a face is of.
pub const SOURCE_CHILD: &str = "source_child";
/// A composite's face channel: which face of that child's.
pub const SOURCE_FACE: &str = "source_face";

/// The tag of [`CsgComposer`]'s output.
pub const COMPOSITES_MADE: Tag<CompositesMade> = Tag::named("okami_sim::csg::composites_made");

/// The objects composed this step (`None`: no longer objects). Every other
/// object's is as the world has it.
#[derive(Debug, Clone, Default)]
pub struct CompositesMade(pub BTreeMap<Entity, Option<CsgComposite>>);

/// A child as it was when its object was composed.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    child: Entity,
    mesh: MeshData,
    op: CsgOp,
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
        self.parts.iter().map(|part| (part.child, &part.mesh, part.transform))
    }

    /// The number of `face`'s brush in the object's palette, as its child's
    /// mesh data have it ([`BRUSH`] channel; 0: none).
    pub fn face_brush(&self, face: FaceId) -> u32 {
        let brushes = self.channels(face).and_then(|channels| channels.get::<u32>(BRUSH));
        brushes.and_then(|brushes| brushes.get(face.face as usize)).copied().unwrap_or(0)
    }

    /// What `face` is called on its child ([`FaceTopology::name`]).
    pub fn face_name(&self, face: FaceId) -> String {
        let part = usize::try_from(face.primitive).ok().and_then(|place| self.parts.get(place));
        part.map(|part| part.mesh.faces.name(face.face)).unwrap_or_default()
    }

    /// The channels of the child `face` is of, by the face's number there.
    pub fn channels(&self, face: FaceId) -> Option<&Channels> {
        let part = self.parts.get(usize::try_from(face.primitive).ok()?)?;
        Some(&part.mesh.faces.channels)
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

/// An entity with a [`Csg`]: an object or a piece ([`Csg`]), its mesh data,
/// what's under it, and what it was composed into last.
type CsgQuery = Query<(Csg, Option<Parent>, Option<Children>, Option<Points>, Option<EdgeTopology>, Option<FaceTopology>, Option<CsgComposite>)>;

/// Combines each CSG object's pieces into one mesh when one changes (see the
/// [module docs](self)). An object with no piece has no mesh of its own
/// made: one it has stays as it is.
#[derive(Default, Ports)]
pub struct CsgComposer {
    #[input]
    pub csgs_changed: In<Changed<Csg>>,
    #[input]
    pub points_changed: In<Changed<Points>>,
    #[input]
    pub edges_changed: In<Changed<EdgeTopology>>,
    #[input]
    pub faces_changed: In<Changed<FaceTopology>>,
    #[input]
    pub moved: In<Changed<Transform>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    #[input]
    pub csgs: In<CsgQuery>,
    #[input]
    pub composites: In<Query<(CsgComposite, Option<FaceTopology>)>>,
    #[input]
    pub placed: In<Query<(Transform,)>>,
    /// Whatever isn't disabled: its parent, its children.
    #[input]
    pub there: In<Query<(Option<Parent>, Option<Children>)>>,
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
    /// Changed while disabled (no query has them): looked at once they aren't.
    #[state]
    waiting: HashSet<Entity>,
    /// Told of once: a piece or object with what doesn't count there.
    #[state]
    warned: HashSet<Entity>,
    /// Each object's islands as last built: only those changed are built
    /// again. (Any will do: a build with others is only slower.)
    #[state]
    caches: HashMap<Entity, CsgCache>,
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
    let from: Vec<&Channels> = parts.iter().map(|part| &part.mesh.faces.channels).collect();
    let mut channels = Channels::gathered(&from, &picks);
    channels.set(SOURCE_CHILD, picks.iter().map(|&(child, _)| child).collect::<Vec<u32>>());
    channels.set(SOURCE_FACE, picks.iter().map(|&(_, face)| face).collect::<Vec<u32>>());
    mesh.faces.channels = channels;
    Some(mesh)
}

/// Whether these faces are ones [`CsgComposer`] made.
fn is_composed(faces: Option<&FaceTopology>) -> bool {
    faces.is_some_and(|faces| faces.channels.channel(SOURCE_CHILD).is_some())
}

impl CsgComposer {
    fn warn(&mut self, entity: Entity, what: &str) {
        if self.warned.insert(entity) {
            log::warn!("csg: {entity:?} {what}");
        }
    }

    /// The entities to look at again: those whose pieces, or whose being an
    /// object, may have changed. And those of them no longer disabled.
    fn dirty(&mut self, io: &Io) -> (BTreeSet<Entity>, HashSet<Entity>) {
        let (csgs, points, edges, faces) =
            (io.read(self.csgs_changed), io.read(self.points_changed), io.read(self.edges_changed), io.read(self.faces_changed));
        let (moved, reparented) = (io.read(self.moved), io.read(self.reparented));
        let there = io.read(self.there);
        let there = there.view();
        let mut seen: HashSet<Entity> = HashSet::new();
        for set in [csgs.set(), points.set(), edges.set(), faces.set()] {
            seen.extend(set);
        }
        let mut woken = std::mem::take(&mut self.waiting);
        seen.extend(&woken);
        // (Gone: nothing to wait for.)
        for removed in [csgs.removed(), points.removed(), edges.removed(), faces.removed()] {
            seen.retain(|entity| !removed.contains(entity));
        }
        self.waiting.extend(seen.extract_if(|entity| there.get(*entity).is_none()));

        let mut dirty: BTreeSet<Entity> = both(&csgs).chain(both(&reparented)).chain(seen).filter(|e| !self.waiting.contains(e)).collect();
        // An object no more, or one now, its children are pieces no more, or now.
        let roles: Vec<Entity> = dirty.iter().copied().collect();
        dirty.extend(roles.iter().filter_map(|&e| there.get(e)?.1).flat_map(|children| children.iter()));
        // The object a piece is in now.
        let touched = roles.iter().chain(moved.set());
        dirty.extend(touched.filter_map(|&e| Some(there.get(e)?.0?.get())).collect::<Vec<_>>());
        // The objects pieces may have left (rare: only then are all looked through).
        let mut left: HashSet<Entity> = both(&reparented).collect();
        for removed in [csgs.removed(), points.removed(), edges.removed(), faces.removed(), moved.removed()] {
            left.extend(removed);
        }
        if !left.is_empty() {
            let composites = io.read(self.composites);
            let composites = composites.view();
            let had = composites.iter().filter(|(_, (composite, _))| composite.children().any(|child| left.contains(&child)));
            dirty.extend(had.map(|(object, _)| object));
        }
        woken.retain(|entity| !self.waiting.contains(entity));
        (dirty, woken)
    }
}

#[okami_block::block]
impl Block for CsgComposer {
    fn process(&mut self, io: &Io) {
        let mut out = CompositesMade::default();
        let (dirty, woken) = self.dirty(io);
        let csgs = io.read(self.csgs);
        let csgs = csgs.view();
        let composites = io.read(self.composites);
        let composites = composites.view();
        let placed = io.read(self.placed);
        let placed = placed.view();
        let outs = MeshOuts { points: self.points, edges: self.edges, faces: self.faces };
        let is_csg = |entity: Entity| csgs.get(entity).is_some();
        for object in dirty {
            let item = csgs.get(object);
            let piece = item.is_some_and(|(_, parent, ..)| parent.is_some_and(|parent| is_csg(parent.get())));
            let mut parts = Vec::new();
            if let Some((csg, _, Some(under), ..)) = item {
                for child in under.iter() {
                    let Some((of, _, _, points, edges, faces, _)) = csgs.get(child) else { continue };
                    if piece {
                        self.warn(child, "is a piece of a piece: left out (CSG objects don't nest)");
                        continue;
                    }
                    if of.is_for_an_object() {
                        self.warn(child, "is a piece of a CSG object: its Csg's brush, palette, grid, layers and mask don't count");
                    }
                    // (One that was an object still has its composite this step.)
                    let (Some(points), Some(edges), Some(faces)) = (points, edges, faces.filter(|faces| !is_composed(Some(faces)))) else {
                        continue;
                    };
                    parts.push(Part {
                        child,
                        mesh: MeshData { points: points.clone(), edges: edges.clone(), faces: faces.clone() },
                        op: of.op,
                        transform: placed.get(child).map_or(Mat4::IDENTITY, |(t,)| t.to_matrix()),
                    });
                }
                if !piece && csg.op != CsgOp::Union {
                    self.warn(object, "is a CSG object, a piece of none: its `op` doesn't count");
                }
            }
            if parts.is_empty() {
                self.caches.remove(&object);
                if let Some((_, faces)) = composites.get(object) {
                    if is_composed(faces) {
                        outs.remove(io, object);
                    }
                    io.write(self.write_composites).remove(object);
                }
                out.0.insert(object, None);
                continue;
            }
            let Some((csg, .., points, _, faces, was)) = item else { continue };
            let grid = csg.grid.to_bits();
            if was.is_some_and(|was| was.grid == grid && was.parts == parts) {
                // (Its brushes were told it was gone.)
                if woken.contains(&object) {
                    out.0.insert(object, was.cloned());
                }
                continue;
            }
            if points.is_some() && !is_composed(faces) {
                self.warn(object, "is a CSG object with a mesh of its own: its pieces' is in its place");
            }
            let mut primitives = Vec::new();
            for (place, part) in parts.iter().enumerate() {
                let shape = match part.mesh.view() {
                    Ok(mesh) => mesh.shape().ok_or("a face of it has a hole".to_owned()),
                    Err(err) => Err(err.to_string()),
                };
                match shape {
                    Ok(shape) => {
                        let shape = PrimitiveShape::Mesh(shape);
                        primitives.push(CsgPrimitive { id: place as u64, shape, transform: part.transform, op: part.op });
                    }
                    Err(why) => self.warn(part.child, &format!("has mesh data that can't be combined ({why}): left out")),
                }
            }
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
