//! Brushes on the faces of CSG objects (docs/design/data-and-brushes.md §3,
//! §4): [`Faces`], the data they run on, and their blocks:
//!
//! - [`FaceKeeper`] (`face keeper`) says which faces changed and whose
//!   brushes that triggers, as the grids' keepers do of cells.
//! - [`FaceBrushes`] (`face brushes`) runs those: the entities a face's
//!   brush makes go to the brush spawner, how the face is drawn into the
//!   object's [`FaceLooks`].
//! - [`CsgMeshes`] (`csg meshes`) and [`CsgCollider`] (`csg collider`) are
//!   global brushes, each over all the faces of an object: a mesh per
//!   material, and a collider.
//!
//! A face is one of a child's shape, all its pieces after CSG together, and
//! named by the child's place and its number ([`FaceId`]), so it's the same
//! one after the object is combined again.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};

use glam::{DVec3, Vec3};
use okami_block::{Block, In, Io, Out, Outbox, Ports, Tag};
use okami_ecs::{Changed, Component, Entity, Hidden, Query, Store};
use okami_geometry::{Channels, CsgPolygon, FaceId};
use okami_visual::{
    Transform,
    okami_asset::{Asset, CollisionMesh, ContentPort, LoadRequest, Material, Mesh, Resource},
    static_mesh::MeshDraw,
};

use crate::{
    Collider, ColliderShape,
    brush::{
        BRUSH, BrushMade, BrushOutputs, BrushSet, Cause, Data, DataChanges, DataDelta, Heard, ItemChange, Keeping, Made, MadeEntity, MadeKey, adopted,
    },
};

use super::{
    COMPOSITES_MADE, CompositesMade, Csg, CsgComposite, CsgShape, FaceBrush, FaceBrushTypes, FaceChange, FaceMade, FaceOutput, HIDE_BRUSH_MADE,
    MaterialBrush, MeshParts, Neighbour, both, default_material, face_of, registry, welded,
};

/// How far a corner may be from where it was and still be there (what
/// building the solid again in another order can do to it).
const SAME: f64 = 1e-8;

/// The faces of CSG objects, as [`Data`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Faces;

/// The faces across an edge from each.
type Adjacent = HashMap<FaceId, Vec<FaceId>>;

/// An object's faces and the brushes on them.
#[derive(Debug, Clone)]
pub struct FaceData {
    pub composite: CsgComposite,
    /// The object's palette.
    pub brushes: Arc<BrushSet<FaceBrush>>,
    /// The number of the faces that have none.
    pub default: u32,
    /// Worked out when first asked for.
    adjacent: Arc<OnceLock<Adjacent>>,
}

impl Component for FaceData {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.composite.map_entities(map);
    }
}

impl FaceData {
    /// Of `csg`, its children combined into `composite`.
    pub fn new(csg: &Csg, composite: CsgComposite) -> Self {
        let mut brushes = BrushSet::default();
        for (number, brush) in csg.palette.iter() {
            brushes.set_with(number, brush.kind(), brush.clone());
        }
        Self { composite, brushes: Arc::new(brushes), default: csg.brush, adjacent: Arc::default() }
    }

    /// The number of `face`'s brush: its own, or the object's.
    pub fn number(&self, face: FaceId) -> u32 {
        match self.composite.face_brush(face) {
            0 => self.default,
            number => number,
        }
    }

    /// The faces across an edge from `face`, in order.
    pub fn neighbours(&self, face: FaceId) -> &[FaceId] {
        let adjacent = self.adjacent.get_or_init(|| {
            let solid = &self.composite.solid;
            let mut adjacent: HashMap<FaceId, BTreeSet<FaceId>> = HashMap::new();
            let Ok(mesh) = solid.mesh() else { return Adjacent::new() };
            let Ok(view) = mesh.view() else { return Adjacent::new() };
            // Face `i` of the mesh is polygon `i`; a face may be several.
            for (i, polygon) in solid.polygons.iter().enumerate() {
                let across = view.neighbours(i as u32).into_iter().map(|j| solid.polygons[j as usize].face);
                adjacent.entry(polygon.face).or_default().extend(across.filter(|&other| other != polygon.face));
            }
            adjacent.into_iter().map(|(face, near)| (face, near.into_iter().collect())).collect()
        });
        adjacent.get(&face).map_or(&[], Vec::as_slice)
    }
}

impl Data for Faces {
    type View = FaceData;
    type Item = FaceId;
    type Properties = FaceBrush;
    const CHANGES: Tag<DataChanges<Self>> = Tag::named("okami_sim::csg::face_changes");

    fn brushes(view: &FaceData) -> &BrushSet<FaceBrush> {
        &view.brushes
    }

    fn number(view: &FaceData, face: FaceId) -> u32 {
        view.number(face)
    }

    fn numbered(view: &FaceData) -> Vec<(FaceId, u32)> {
        let faces = view.composite.solid.faces();
        faces.into_keys().map(|face| (face, view.number(face))).filter(|&(_, number)| number != 0).collect()
    }

    /// Those that came or went, whose outline is another, whose brush is, or
    /// a value of whose is in a channel.
    fn diff(before: &FaceData, now: &FaceData) -> Vec<ItemChange<FaceId>> {
        let same_shape = before.composite.is(&now.composite);
        if same_shape && before.default == now.default && before.brushes == now.brushes {
            return Vec::new();
        }
        let (old, new) = (before.composite.solid.faces(), now.composite.solid.faces());
        let faces: BTreeSet<FaceId> = old.keys().chain(new.keys()).copied().collect();
        faces
            .into_iter()
            .filter_map(|item| {
                let (was, is) = (old.get(&item), new.get(&item));
                let change = ItemChange {
                    item,
                    was: was.map_or(0, |_| before.number(item)),
                    now: is.map_or(0, |_| now.number(item)),
                };
                let same = match (was, is) {
                    (Some(was), Some(is)) => {
                        before.brushes.brush(change.was) == now.brushes.brush(change.now)
                            && (same_shape || same_region(was, is) && values(before, item) == values(now, item))
                    }
                    _ => false,
                };
                (!same).then_some(change)
            })
            .collect()
    }

    fn near(view: &FaceData, face: FaceId, reach: u32, visit: &mut dyn FnMut(FaceId, u32)) {
        let mut seen = HashSet::from([face]);
        let mut edge = vec![face];
        for distance in 1..=reach {
            let mut next = Vec::new();
            for &near in edge.iter().flat_map(|&at| view.neighbours(at)) {
                if seen.insert(near) {
                    visit(near, distance);
                    next.push(near);
                }
            }
            edge = next;
        }
    }

    fn key(face: FaceId) -> MadeKey {
        MadeKey::Face { child: face.primitive as u32, face: face.face }
    }

    fn item(key: &MadeKey) -> Option<FaceId> {
        match key {
            MadeKey::Face { child, face } => Some(FaceId { primitive: u64::from(*child), face: *face }),
            _ => None,
        }
    }

    fn made(key: &MadeKey) -> bool {
        matches!(key, MadeKey::Face { .. } | MadeKey::AllFaces { .. })
    }
}

/// `face`'s values in its channels, but its brush's number.
fn values(view: &FaceData, face: FaceId) -> Option<Channels> {
    let channels = view.composite.channels(face)?;
    if channels.iter().all(|(name, _)| &**name == BRUSH) {
        return None;
    }
    let mut row = Channels::gathered(&[channels], &[(0, face.face)]);
    row.remove(BRUSH);
    Some(row)
}

/// Whether two builds of a face cover the same: its pieces' outlines and
/// holes, in any order, each from any corner on. (Corners along a straight
/// edge don't count: a neighbour has one there.)
fn same_region(a: &[&CsgPolygon], b: &[&CsgPolygon]) -> bool {
    let rings = |polygons: &[&CsgPolygon]| polygons.iter().flat_map(|p| p.rings()).cloned().collect::<Vec<_>>();
    let (a, b) = (rings(a), rings(b));
    if a == b {
        return true;
    }
    let (a, mut b): (Vec<_>, Vec<_>) = (a.iter().map(|r| corners(r)).collect(), b.iter().map(|r| corners(r)).collect());
    a.len() == b.len()
        && a.iter().all(|ring| match b.iter().position(|other| same_ring(ring, other)) {
            Some(at) => {
                b.swap_remove(at);
                true
            }
            None => false,
        })
}

/// `ring` without the corners along its straight edges.
fn corners(ring: &[DVec3]) -> Vec<DVec3> {
    let mut out: Vec<DVec3> = Vec::with_capacity(ring.len());
    for (i, &at) in ring.iter().enumerate() {
        let from = out.last().copied().unwrap_or(ring[(i + ring.len() - 1) % ring.len()]);
        let to = ring[(i + 1) % ring.len()];
        let along = to - from;
        let off = (at - from).cross(along).length();
        if off > SAME * along.length() {
            out.push(at);
        }
    }
    out
}

fn same_ring(a: &[DVec3], b: &[DVec3]) -> bool {
    let n = a.len();
    let close = |x: DVec3, y: DVec3| x.distance_squared(y) <= SAME * SAME;
    n == b.len() && (n == 0 || (0..n).any(|turn| (0..n).all(|i| close(a[i], b[(i + turn) % n]))))
}

/// Keeps every CSG object's faces ([`FaceData`]), and says which changed and
/// which brushes that triggers (see the [module docs](self)): as a grid's
/// [`DataKeeper`](crate::brush::DataKeeper), but of objects combined this very
/// step, which aren't in the world yet.
#[derive(Ports)]
pub struct FaceKeeper {
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input(requests = COMPOSITES_MADE)]
    pub composed: In<CompositesMade>,
    #[input]
    pub objects: In<Query<(Csg, Option<CsgComposite>)>>,
    #[input]
    pub made: In<Query<(BrushMade,)>>,
    #[input]
    pub heard: In<Query<(Heard<Faces>,)>>,
    #[output(provides = Faces::CHANGES)]
    pub changes: Out<DataChanges<Faces>>,
    #[output(name = "heard", initial = Store::derived())]
    pub write_heard: Out<Store<Heard<Faces>>>,
    #[state]
    keeping: Keeping<Faces>,
}

impl FaceKeeper {
    /// Knowing each face brush type's reach.
    pub fn new(types: &FaceBrushTypes) -> Self {
        Self {
            objects_changed: In::default(),
            composed: In::default(),
            objects: In::default(),
            made: In::default(),
            heard: In::default(),
            changes: Out::default(),
            write_heard: Out::default(),
            keeping: Keeping::new(types.reaches(), 0),
        }
    }
}

#[okami_block::block]
impl Block for FaceKeeper {
    fn process(&mut self, io: &Io) {
        let composed = io.read(self.composed);
        let sources: BTreeSet<Entity> = both(&io.read(self.objects_changed)).chain(composed.0.keys().copied()).collect();
        let mut out = DataChanges::default();
        if !sources.is_empty() {
            let (objects, heard) = (io.read(self.objects), io.read(self.heard));
            let (objects, heard) = (objects.view(), heard.view());
            let adopted = adopted::<Faces>(&io.read(self.made));
            let mut store = io.write(self.write_heard);
            for &source in &sources {
                let adopted = adopted.contains(&source);
                // As composed this step, else as the world has it.
                let data = objects.get(source).and_then(|(csg, was)| {
                    let composite = match composed.0.get(&source) {
                        Some(composite) => composite.as_ref(),
                        None => was,
                    };
                    Some(FaceData::new(csg, composite?.clone()))
                });
                let Some(now) = data else {
                    self.keeping.gone(source, adopted, &mut out);
                    continue;
                };
                self.keeping.hear(source, &now, heard.get(source).map(|(Heard(before),)| before), adopted, &mut out);
                store.set(source, Heard(now));
            }
        }
        self.keeping.finish(&mut out, !sources.is_empty());
        *io.write(self.changes) = out;
    }
}

/// On a [`Csg`] entity: how each face with a brush is drawn (`None`: it
/// isn't); one that's not here, in the default material. In the world, so
/// that a face whose brush doesn't run is still drawn as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FaceLooks(Arc<BTreeMap<FaceId, Option<MaterialBrush>>>);

impl Component for FaceLooks {}

impl FaceLooks {
    /// How `face` is drawn (`None`: it isn't).
    pub fn get(&self, face: FaceId) -> Option<MaterialBrush> {
        self.0.get(&face).cloned().unwrap_or_else(|| Some(MaterialBrush::default()))
    }
}

/// The looks of the objects with changed faces this step, by object.
#[derive(Debug, Clone, Default)]
pub struct LooksMade(pub BTreeMap<Entity, FaceLooks>);

/// The tag of [`FaceBrushes`]' looks.
pub const LOOKS_MADE: Tag<LooksMade> = Tag::named("okami_sim::csg::looks_made");

/// Each face's polygons.
type Pieces<'a> = BTreeMap<FaceId, Vec<&'a CsgPolygon>>;

/// Runs the set brushes on faces (see the [module docs](self)): the
/// engine's `material` and the game's face brush types.
#[derive(Ports)]
pub struct FaceBrushes {
    #[input(requests = Faces::CHANGES)]
    pub changes: In<DataChanges<Faces>>,
    #[input]
    pub shapes: In<Query<(CsgShape,)>>,
    #[input]
    pub looks: In<Query<(FaceLooks,)>>,
    /// Objects whose face brushes' entities are made hidden ([`HIDE_BRUSH_MADE`]).
    #[input(requests = HIDE_BRUSH_MADE)]
    pub hide: In<Vec<Entity>>,
    #[output]
    pub made: Out<BrushOutputs>,
    #[output(provides = LOOKS_MADE)]
    pub looks_made: Out<LooksMade>,
    #[output(initial = Store::derived())]
    pub write_looks: Out<Store<FaceLooks>>,
    /// The game's face brush types.
    #[state]
    types: FaceBrushTypes,
    /// Faces whose brush failed, said once (object, type or number).
    #[state]
    warned: HashSet<(Entity, String)>,
}

impl FaceBrushes {
    /// With the game's face brush types.
    pub fn new(types: FaceBrushTypes) -> Self {
        Self {
            changes: In::default(),
            shapes: In::default(),
            looks: In::default(),
            hide: In::default(),
            made: Out::default(),
            looks_made: Out::default(),
            write_looks: Out::default(),
            types,
            warned: HashSet::new(),
        }
    }

    /// What the brush `face` of `object` has (of a type of the game's)
    /// answers; the default look, said once, if it fails.
    /// `pieces`: every face's polygons.
    fn run(
        &mut self,
        (object, data): (Entity, &FaceData),
        pieces: &Pieces<'_>,
        (id, change): (FaceId, FaceChange),
        name_of: &dyn Fn(FaceId) -> String,
    ) -> FaceOutput {
        let Some(FaceBrush::Game { kind, properties }) = data.brushes.brush(data.number(id)).map(|b| &b.properties) else {
            return FaceOutput::Keep;
        };
        let name = name_of(id);
        let Some(child) = data.composite.child(id.primitive) else { return FaceOutput::Keep };
        let Some((reach, make)) = self.types.types.get(kind).cloned() else {
            self.warn(object, kind, &name, &format!("no face brush type `{kind}` (the game's: {:?})", self.types));
            return FaceMade::default().into();
        };
        let Some(polygons) = pieces.get(&id) else { return FaceOutput::Keep };
        let near = if reach == 0 { &[] } else { data.neighbours(id) };
        let neighbours: Vec<Neighbour> = near
            .iter()
            .filter_map(|&other| {
                let polygon = pieces.get(&other)?.first()?;
                Some(Neighbour {
                    primitive: data.composite.child(other.primitive)?,
                    name: name_of(other),
                    normal: polygon.plane.normal.as_vec3(),
                    brush: data.brushes.kind(data.number(other)).cloned(),
                })
            })
            .collect();
        let channels = data.composite.channels(id);
        match make(properties, &face_of(object, child, &name, polygons, change, &neighbours, channels.map(|c| (c, id.face)))) {
            Ok(output) => output,
            Err(err) => {
                self.warn(object, kind, &name, &err);
                FaceMade::default().into()
            }
        }
    }

    fn warn(&mut self, object: Entity, about: &str, face: &str, what: &str) {
        if self.warned.insert((object, about.to_owned())) {
            log::warn!("csg: object {object:?}, face `{face}`: {what}; drawn in the default material");
        }
    }
}

#[okami_block::block]
impl Block for FaceBrushes {
    fn process(&mut self, io: &Io) {
        let changes = io.read(self.changes);
        if changes.deltas.is_empty() {
            return;
        }
        let shapes = io.read(self.shapes);
        let shapes = shapes.view();
        let world_looks = io.read(self.looks);
        let world_looks = world_looks.view();
        let hide = io.read(self.hide);
        let mut made = io.write(self.made);
        let mut looks_made = LooksMade::default();
        // Each face once an object, for the first of these that holds.
        let mut runs: BTreeMap<Entity, BTreeMap<FaceId, FaceChange>> = BTreeMap::new();
        let mut removed: HashMap<Entity, Vec<FaceId>> = HashMap::new();
        for trigger in &changes.triggers {
            let change = match trigger.cause {
                Cause::Removed { .. } => {
                    removed.entry(trigger.source).or_default().push(trigger.item);
                    continue;
                }
                Cause::Created => FaceChange::Created,
                Cause::Changed => FaceChange::Changed,
                Cause::Touched(_) => FaceChange::Touched,
            };
            let run = runs.entry(trigger.source).or_default().entry(trigger.item).or_insert(change);
            *run = change.min(*run);
        }
        for (object, delta) in &changes.deltas {
            let object = *object;
            let Some(data) = changes.now.get(&object) else {
                io.write(self.write_looks).remove(object);
                continue;
            };
            // (A child with mesh data of another kind names no faces.)
            let name_of = |id: FaceId| {
                let shape = data.composite.child(id.primitive).and_then(|child| shapes.get(child));
                shape.map_or("", |(shape,)| shape.face_name(id.face)).to_owned()
            };
            let (mut looks, faces) = match delta {
                DataDelta::Items(items) => {
                    let looks = world_looks.get(object).map(|(looks,)| (*looks.0).clone()).unwrap_or_default();
                    (looks, items.iter().filter(|c| c.now != 0).map(|c| (c.item, c.now)).collect())
                }
                _ => (BTreeMap::new(), Faces::numbered(data)),
            };
            for (face, number) in faces {
                if data.brushes.brush(number).is_none() {
                    self.warn(object, &number.to_string(), &name_of(face), &format!("its palette has no brush {number}"));
                }
            }
            for face in removed.remove(&object).unwrap_or_default() {
                looks.remove(&face);
            }
            let pieces = OnceLock::new();
            for (id, change) in runs.remove(&object).unwrap_or_default() {
                let output = match data.brushes.brush(data.number(id)).map(|b| &b.properties) {
                    // (Whatever another brush made there went with it.)
                    Some(FaceBrush::Material(brush)) => {
                        looks.insert(id, brush.emit.then(|| brush.clone()));
                        continue;
                    }
                    Some(FaceBrush::Game { .. }) => {
                        let pieces = pieces.get_or_init(|| data.composite.solid.faces());
                        self.run((object, data), pieces, (id, change), &name_of)
                    }
                    None => continue,
                };
                let FaceOutput::Replace(FaceMade { look, mut entities }) = output else { continue };
                looks.insert(id, look);
                if hide.contains(&object) {
                    entities = entities.into_iter().map(|e| e.with(Hidden)).collect();
                }
                made.push(Made { grid: object, key: Faces::key(id), entities });
            }
            let looks = FaceLooks(Arc::new(looks));
            io.write(self.write_looks).set(object, looks.clone());
            looks_made.0.insert(object, looks);
        }
        *io.write(self.looks_made) = looks_made;
    }
}

/// The registry's requests for assets of a kind, sent through an outbox
/// (a [`ContentPort`] that queues them).
struct Queued<T: Asset> {
    port: ContentPort<T>,
    queue: Arc<Mutex<Vec<LoadRequest<T>>>>,
}

impl<T: Asset> Default for Queued<T> {
    fn default() -> Self {
        let queue: Arc<Mutex<Vec<LoadRequest<T>>>> = Arc::default();
        let sink = queue.clone();
        let port = ContentPort::from_fn(move |request| sink.lock().unwrap_or_else(|p| p.into_inner()).push(request));
        Self { port, queue }
    }
}

impl<T: Asset> Queued<T> {
    fn send(&self, io: &Io, outbox: Outbox<LoadRequest<T>>) {
        for request in self.queue.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            io.send(outbox, request);
        }
    }
}

/// Whether `now`'s solid isn't the one its object's brushes last heard of.
fn reshaped(heard: Option<(&Heard<Faces>,)>, now: &FaceData) -> bool {
    heard.is_none_or(|(Heard(before),)| !before.composite.is(&now.composite) && before.composite.solid != now.composite.solid)
}

/// A global brush over an object's faces: draws them, one mesh per material,
/// each an entity with a `MeshDraw` of a mesh made in code. Again when a
/// face's shape or look changes.
#[derive(Ports, Default)]
pub struct CsgMeshes {
    #[input(requests = Faces::CHANGES)]
    pub changes: In<DataChanges<Faces>>,
    #[input(requests = LOOKS_MADE)]
    pub looks_made: In<LooksMade>,
    #[input]
    pub looks: In<Query<(FaceLooks,)>>,
    #[input]
    pub heard: In<Query<(Heard<Faces>,)>>,
    #[output]
    pub made: Out<BrushOutputs>,
    /// The meshes made, to content (which mails them to the renderer).
    #[outbox(requests = Mesh::LOAD)]
    pub meshes: Outbox<LoadRequest<Mesh>>,
    /// The default material's load.
    #[outbox(requests = Material::LOAD)]
    pub materials: Outbox<LoadRequest<Material>>,
    /// Builds so far: each build's meshes have paths of their own.
    #[state]
    builds: u64,
    #[state]
    default_material: Option<Resource<Material>>,
    #[state]
    mesh_port: Queued<Mesh>,
    #[state]
    material_port: Queued<Material>,
}

#[okami_block::block]
impl Block for CsgMeshes {
    fn process(&mut self, io: &Io) {
        let changes = io.read(self.changes);
        if changes.deltas.is_empty() {
            return;
        }
        let (looks_made, looks_were, heard) = (io.read(self.looks_made), io.read(self.looks), io.read(self.heard));
        let (looks_were, heard) = (looks_were.view(), heard.view());
        let mut made = io.write(self.made);
        for (object, delta) in &changes.deltas {
            let object = *object;
            let (Some(data), Some(looks)) = (changes.now.get(&object), looks_made.0.get(&object)) else { continue };
            let same_looks = looks_were.get(object).is_some_and(|(were,)| were == looks);
            if *delta != DataDelta::All && same_looks && !reshaped(heard.get(object), data) {
                continue;
            }
            self.builds += 1;
            // The triangles by material (`None`: the default), in the order met.
            let mut parts: Vec<(Option<Resource<Material>>, MeshParts)> = Vec::new();
            for polygon in &data.composite.solid.polygons {
                let Some(look) = looks.get(polygon.face) else { continue };
                let path = |m: &Option<Resource<Material>>| m.as_ref().map(|r| r.path().to_owned());
                let wanted = path(&look.material);
                let i = match parts.iter().position(|(m, _)| path(m) == wanted) {
                    Some(i) => i,
                    None => {
                        parts.push((look.material.clone(), MeshParts::default()));
                        parts.len() - 1
                    }
                };
                let normal = polygon.plane.normal.as_vec3();
                for triangle in polygon.triangles() {
                    parts[i].1.triangle(triangle.map(|v| v.as_vec3()), normal, &look.uv);
                }
            }
            let mut entities = Vec::new();
            for (i, (material, mut part)) in parts.into_iter().enumerate() {
                if part.data.indices.is_empty() {
                    continue;
                }
                part.data.compute_tangents();
                let path = format!("csg:{}/{}/{i}", object.to_bits(), self.builds);
                let mesh = Mesh::insert(registry(), &self.mesh_port.port, &path, part.data);
                let material = match material {
                    Some(material) => material,
                    None => self.default_material.get_or_insert_with(|| default_material(&self.material_port.port)).clone(),
                };
                entities.push(MadeEntity::new(format!("mesh {i}")).with(Transform::IDENTITY).with(MeshDraw::new(mesh, material)));
            }
            made.push(Made { grid: object, key: MadeKey::AllFaces { brush: "meshes".into() }, entities });
        }
        self.mesh_port.send(io, self.meshes);
        self.material_port.send(io, self.materials);
    }
}

/// A global brush over an object's faces: collides with every one, drawn or
/// not, on the object's layers. Again when a face's shape changes, or the
/// layers do.
#[derive(Ports, Default)]
pub struct CsgCollider {
    #[input(requests = Faces::CHANGES)]
    pub changes: In<DataChanges<Faces>>,
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input]
    pub objects: In<Query<(Csg,)>>,
    #[input]
    pub heard: In<Query<(Heard<Faces>,)>>,
    #[input]
    pub colliders: In<Query<(BrushMade, Collider)>>,
    #[output]
    pub made: Out<BrushOutputs>,
    /// The colliders' triangles, to content (which says when they're
    /// released).
    #[outbox(requests = CollisionMesh::LOAD)]
    pub meshes: Outbox<LoadRequest<CollisionMesh>>,
    /// Builds so far: each build's mesh has a path of its own.
    #[state]
    builds: u64,
    #[state]
    port: Queued<CollisionMesh>,
}

#[okami_block::block]
impl Block for CsgCollider {
    fn process(&mut self, io: &Io) {
        let (changes, changed) = (io.read(self.changes), io.read(self.objects_changed));
        if changes.deltas.is_empty() && changed.set().is_empty() {
            return;
        }
        let (objects, heard, colliders) = (io.read(self.objects), io.read(self.heard), io.read(self.colliders));
        let (objects, heard, colliders) = (objects.view(), heard.view(), colliders.view());
        let key = MadeKey::AllFaces { brush: "collider".into() };
        let collider = |csg: &Csg, mesh| {
            let collider = Collider { shape: ColliderShape::Mesh { mesh }, offset: Vec3::ZERO, layers: csg.layers, mask: csg.mask };
            vec![MadeEntity::new("collider").with(Transform::IDENTITY).with(collider)]
        };
        let mut made = io.write(self.made);
        let mut done = HashSet::new();
        for (object, delta) in &changes.deltas {
            let object = *object;
            let (Some(data), Some((csg,))) = (changes.now.get(&object), objects.get(object)) else { continue };
            if *delta != DataDelta::All && !reshaped(heard.get(object), data) {
                continue;
            }
            done.insert(object);
            self.builds += 1;
            let (vertices, indices) = welded(&data.composite.solid.triangles());
            let mut entities = Vec::new();
            if !indices.is_empty() {
                let path = format!("csg:{}/{}/collider", object.to_bits(), self.builds);
                match CollisionMesh::insert(registry(), &self.port.port, &path, vertices, indices) {
                    Ok(mesh) => entities = collider(csg, mesh),
                    Err(err) => log::warn!("csg: object {object:?}'s collider: {err}"),
                }
            }
            made.push(Made { grid: object, key: key.clone(), entities });
        }
        // The same triangles on other layers.
        for &object in changed.set().iter().filter(|&object| !done.contains(object)) {
            let Some((csg,)) = objects.get(object) else { continue };
            let had = colliders.iter().find(|(_, (mark, _))| mark.grid == object && mark.key == key);
            let Some((_, (_, had))) = had.filter(|(_, (_, had))| (had.layers, had.mask) != (csg.layers, csg.mask)) else { continue };
            if let ColliderShape::Mesh { mesh } = &had.shape {
                made.push(Made { grid: object, key: key.clone(), entities: collider(csg, mesh.clone()) });
            }
        }
        self.port.send(io, self.meshes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_is_the_same_from_any_corner_and_with_more_along_its_edges() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let square = [v(0.0, 0.0), v(2.0, 0.0), v(2.0, 2.0), v(0.0, 2.0)];
        let turned = [v(0.0, 1.0), v(0.0, 0.0), v(1.0, 0.0), v(2.0, 0.0), v(2.0, 2.0), v(0.0, 2.0)];
        assert!(same_ring(&corners(&square), &corners(&turned)));
        let bigger = [v(0.0, 0.0), v(2.0, 0.0), v(2.0, 2.001), v(0.0, 2.0)];
        assert!(!same_ring(&corners(&square), &corners(&bigger)));
        // The other way round is the other side.
        let back: Vec<DVec3> = square.iter().rev().copied().collect();
        assert!(!same_ring(&corners(&square), &corners(&back)));
    }
}
