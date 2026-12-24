//! **CSG objects** (design/csg.md step 2): boxes and wedges combined under
//! a [`Csg`] entity, made into meshes at run time, each face finished by
//! its **face brush**.
//!
//! ```toml
//! [[entity]]
//! name = "room"
//! [entity.Csg]
//! brush = { type = "material", material = "#stone.material" }
//!
//! [[entity]]
//! name = "doorway"
//! parent = "room"
//! [entity.Transform]
//! translation = [0, 1, -4]
//! [entity.CsgShape]
//! shape = { box = { size = [1, 2, 1] } }
//! op = "subtract"
//! faces.top = { type = "material", material = "#planks.material", uv = { scale = 0.5 } }
//! ```
//!
//! [`CsgKeeper`] (`csg keeper`) watches the objects, their primitives
//! (the object's children with a [`CsgShape`]) and the primitives'
//! `Transform`s; when one changes it builds the whole object again
//! ([`okami_geometry::CsgSolid`]) and makes **one mesh per material**:
//! entities under the object marked [`CsgMade`], each a `MeshDraw` of a
//! mesh made in code (inserted into the registry, mailed to the renderer
//! through content). A face with no brush is drawn in the engine's
//! default material (the checker), so nothing goes missing. Every face,
//! drawn or not, is in the object's **collider**: one triangle mesh
//! ([`CollisionMesh`]) on another entity under it, on the object's
//! `layers`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use crate::{Collider, ColliderShape, layers::CollisionLayers};

use glam::{Mat4, Vec2, Vec3};
use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_ecs::{Changed, Children, Component, Despawn, Entity, Parent, Query, Spawn, Store};
use okami_geometry::{CsgOp, CsgPrimitive, CsgSolid, PrimitiveShape};
use okami_visual::{
    Transform,
    okami_asset::{
        Asset, CollisionMesh, ContentPort, LoadRequest, Material, Mesh, Resource,
        import::engine::DEFAULT_MATERIAL,
        mesh::{MeshData, Vertex},
        registry,
    },
    static_mesh::MeshDraw,
};
use serde::{Deserialize, Serialize};

/// A CSG object: its children with a [`CsgShape`] combined into one solid
/// (unions, then intersections, then subtractions, each in child order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Csg {
    /// The face brush of every face that names none.
    pub brush: Option<FaceBrush>,
    /// What positions are rounded to before CSG (object space), so the
    /// same edits make the same solid. 0: not rounded.
    pub grid: f32,
    /// Its collider's layers, as a [`Collider`]'s (default: every one).
    pub layers: CollisionLayers,
    /// What its collider hits (`None`: its layers' row of the project's
    /// matrix).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<CollisionLayers>,
}

impl Default for Csg {
    fn default() -> Self {
        Self { brush: None, grid: 1.0 / 64.0, layers: CollisionLayers::ALL, mask: None }
    }
}

impl Component for Csg {}

/// A primitive of the [`Csg`] object it's a child of, placed by its own
/// `Transform` (relative to the object).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CsgShape {
    pub shape: ShapeKind,
    pub op: Operation,
    /// A face brush by face name (a box's `top`, `bottom`, `left`, `right`,
    /// `front`, `back`; a wedge's `bottom`, `back`, `slope`, `left`,
    /// `right`). On a subtract, the hole's faces.
    pub faces: BTreeMap<String, FaceBrush>,
}

impl Default for CsgShape {
    fn default() -> Self {
        Self { shape: ShapeKind::Box { size: Vec3::ONE }, op: Operation::Union, faces: BTreeMap::new() }
    }
}

impl Component for CsgShape {}

impl CsgShape {
    fn primitive(&self) -> PrimitiveShape {
        match self.shape {
            ShapeKind::Box { size } => PrimitiveShape::Box { size },
            ShapeKind::Wedge { size } => PrimitiveShape::Wedge { size },
        }
    }
}

/// A primitive's shape, centred on its entity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum ShapeKind {
    Box { size: Vec3 },
    /// A box whose top front edge dropped to the bottom: a ramp up
    /// towards −z.
    Wedge { size: Vec3 },
}

/// How a primitive joins the solid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    #[default]
    Union,
    Intersect,
    Subtract,
}

/// What finishes a face of a CSG object, by its `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FaceBrush {
    /// Drawn in a material.
    Material(MaterialBrush),
}

/// The `material` face brush: its faces drawn in `material` (the engine's
/// default without one), one mesh per material for the whole object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialBrush {
    pub material: Option<Resource<Material>>,
    /// Make triangles for the face (false: nothing drawn; it still
    /// collides, once CSG objects have colliders).
    pub emit: bool,
    pub uv: FaceUv,
}

impl Default for MaterialBrush {
    fn default() -> Self {
        Self { material: None, emit: true, uv: FaceUv::default() }
    }
}

/// How a face's texture lies on it: projected along the object's axis
/// nearest its normal, `scale` object units a repeat, turned by
/// `rotation` degrees, moved by `offset` (in repeats).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FaceUv {
    pub scale: f32,
    pub offset: Vec2,
    pub rotation: f32,
}

impl Default for FaceUv {
    fn default() -> Self {
        Self { scale: 1.0, offset: Vec2::ZERO, rotation: 0.0 }
    }
}

impl FaceUv {
    /// The texture coordinates of `position` on a face facing `normal`.
    pub fn at(&self, position: Vec3, normal: Vec3) -> Vec2 {
        let a = normal.abs();
        let planar = if a.x >= a.y && a.x >= a.z {
            Vec2::new(-position.z * normal.x.signum(), -position.y)
        } else if a.y >= a.z {
            Vec2::new(position.x, position.z * normal.y.signum())
        } else {
            Vec2::new(position.x * normal.z.signum(), -position.y)
        };
        let turned = Vec2::from_angle(self.rotation.to_radians()).rotate(planar);
        let scale = if self.scale.abs() > f32::EPSILON { self.scale } else { 1.0 };
        turned / scale + self.offset
    }
}

/// On an entity [`CsgKeeper`] made for a CSG object: made again whenever
/// the object is, never written to a scene file.
#[derive(Debug, Clone, PartialEq)]
pub struct CsgMade {
    pub object: Entity,
}

impl Component for CsgMade {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.object = map(self.object);
    }
}

/// An object's faces by brush: the triangles of each material.
#[derive(Default)]
struct MeshParts {
    data: MeshData,
}

impl MeshParts {
    fn triangle(&mut self, corners: [Vec3; 3], normal: Vec3, uv: &FaceUv) {
        let base = self.data.vertices.len() as u32;
        for c in corners {
            self.data.vertices.push(Vertex::new(c, normal, uv.at(c, normal)));
        }
        self.data.indices.extend([base, base + 1, base + 2]);
    }
}

/// The registry's requests for assets of a kind, sent through an outbox
/// (a [`ContentPort`] that queues them).
type Queued<T> = (ContentPort<T>, Arc<Mutex<Vec<LoadRequest<T>>>>);

/// A primitive: its shape, placement and parent.
type ShapeQuery = Query<(CsgShape, Option<Transform>, Option<Parent>)>;

/// Builds CSG objects ([`Csg`]) into meshes, again whenever an object, one
/// of its primitives ([`CsgShape`]) or a primitive's `Transform` changes.
/// Runs in the scene editor too.
#[derive(Ports)]
pub struct CsgKeeper {
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input]
    pub shapes_changed: In<Changed<CsgShape>>,
    #[input]
    pub moved: In<Changed<Transform>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    #[input]
    pub objects: In<Query<(Csg, Option<Children>)>>,
    #[input]
    pub shapes: In<ShapeQuery>,
    #[input]
    pub made: In<Query<(CsgMade,)>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub parents: Out<Store<Parent>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub marks: Out<Store<CsgMade>>,
    #[output]
    pub draws: Out<Store<MeshDraw>>,
    #[output]
    pub colliders: Out<Store<Collider>>,
    /// The meshes made, to content (which mails them to the renderer).
    #[outbox(requests = Mesh::LOAD)]
    pub meshes: Outbox<LoadRequest<Mesh>>,
    /// The colliders' triangles, to content (which says when they're
    /// released).
    #[outbox(requests = CollisionMesh::LOAD)]
    pub collision_meshes: Outbox<LoadRequest<CollisionMesh>>,
    /// The default material's load.
    #[outbox(requests = Material::LOAD)]
    pub materials: Outbox<LoadRequest<Material>>,
    /// Which object each primitive was built into.
    #[state]
    owners: HashMap<Entity, Entity>,
    /// Builds so far: each build's meshes have paths of their own.
    #[state]
    builds: u64,
    #[state]
    default_material: Option<Resource<Material>>,
    /// The registry's requests, sent through the outboxes.
    #[state]
    mesh_port: Queued<Mesh>,
    #[state]
    material_port: Queued<Material>,
    #[state]
    collision_port: Queued<CollisionMesh>,
}

fn queued<T: Asset>() -> Queued<T> {
    let queue: Arc<Mutex<Vec<LoadRequest<T>>>> = Arc::default();
    let sink = queue.clone();
    (ContentPort::from_fn(move |request| sink.lock().unwrap_or_else(|p| p.into_inner()).push(request)), queue)
}

impl Default for CsgKeeper {
    fn default() -> Self {
        Self {
            objects_changed: In::default(),
            shapes_changed: In::default(),
            moved: In::default(),
            reparented: In::default(),
            objects: In::default(),
            shapes: In::default(),
            made: In::default(),
            spawn: Out::default(),
            despawn: Out::default(),
            parents: Out::default(),
            transforms: Out::default(),
            marks: Out::default(),
            draws: Out::default(),
            colliders: Out::default(),
            meshes: Outbox::default(),
            collision_meshes: Outbox::default(),
            materials: Outbox::default(),
            owners: HashMap::new(),
            builds: 0,
            default_material: None,
            mesh_port: queued(),
            material_port: queued(),
            collision_port: queued(),
        }
    }
}

#[okami_block::block]
impl Block for CsgKeeper {
    /// CSG objects are made in the scene editor too.
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &Io) {
        let objects = io.read(self.objects);
        let objects = objects.view();
        let shapes = io.read(self.shapes);
        let shapes = shapes.view();

        let mut dirty: BTreeSet<Entity> = both(&io.read(self.objects_changed)).collect();
        let touched = both(&io.read(self.shapes_changed))
            .chain(io.read(self.moved).set().iter().copied())
            .chain(both(&io.read(self.reparented)))
            .collect::<Vec<_>>();
        for e in touched {
            if let Some(&object) = self.owners.get(&e) {
                dirty.insert(object);
            }
            if let Some((_, _, Some(parent))) = shapes.get(e)
                && objects.get(parent.get()).is_some()
            {
                dirty.insert(parent.get());
            }
        }
        if dirty.is_empty() {
            return;
        }

        // What was made for them goes; they're made again below.
        let made = io.read(self.made);
        let mut despawn = io.write(self.despawn);
        for (e, (mark,)) in made.view().iter() {
            if dirty.contains(&mark.object) {
                despawn.despawn(e);
            }
        }
        self.owners.retain(|_, object| !dirty.contains(object));

        let mut spawn = io.write(self.spawn);
        let mut parents = io.write(self.parents);
        let mut transforms = io.write(self.transforms);
        let mut marks = io.write(self.marks);
        let mut draws = io.write(self.draws);
        let mut colliders = io.write(self.colliders);
        for object in dirty {
            let Some((csg, children)) = objects.get(object) else { continue };
            let mut primitives = Vec::new();
            let mut shape_of: HashMap<u64, &CsgShape> = HashMap::new();
            for child in children.map(|c| c.as_slice()).unwrap_or_default() {
                let Some((shape, transform, _)) = shapes.get(*child) else { continue };
                self.owners.insert(*child, object);
                let op = match shape.op {
                    Operation::Union => CsgOp::Union,
                    Operation::Intersect => CsgOp::Intersect,
                    Operation::Subtract => CsgOp::Subtract,
                };
                let transform = transform.map_or(Mat4::IDENTITY, Transform::to_matrix);
                primitives.push(CsgPrimitive { id: child.to_bits(), shape: shape.primitive(), transform, op });
                shape_of.insert(child.to_bits(), shape);
            }
            let solid = CsgSolid::build(&primitives, csg.grid);

            let triangles = solid.triangles();
            self.builds += 1;

            // The collider: every face, drawn or not.
            let (vertices, indices) = welded(&triangles);
            if !indices.is_empty() {
                let path = format!("csg:{}/{}/collider", object.to_bits(), self.builds);
                match CollisionMesh::insert(registry(), &self.collision_port.0, &path, vertices, indices) {
                    Ok(mesh) => {
                        let id = spawn.spawn();
                        parents.set(id, Parent::new(object));
                        transforms.set(id, Transform::IDENTITY);
                        marks.set(id, CsgMade { object });
                        let shape = ColliderShape::Mesh { mesh };
                        colliders.set(id, Collider { shape, offset: Vec3::ZERO, layers: csg.layers, mask: csg.mask });
                    }
                    Err(err) => log::warn!("csg: object {object:?}'s collider: {err}"),
                }
            }

            // The triangles by material (`None`: the default), in the order met.
            let mut parts: Vec<(Option<Resource<Material>>, MeshParts)> = Vec::new();
            let default_uv = FaceUv::default();
            for triangle in triangles {
                let Some(shape) = shape_of.get(&triangle.face.primitive) else { continue };
                let name = shape.primitive().face_names().get(usize::from(triangle.face.face)).copied().unwrap_or("");
                let brush = shape.faces.get(name).or(csg.brush.as_ref());
                let (material, uv) = match brush {
                    Some(FaceBrush::Material(b)) if !b.emit => continue,
                    Some(FaceBrush::Material(b)) => (b.material.clone(), &b.uv),
                    None => (None, &default_uv),
                };
                let path = |m: &Option<Resource<Material>>| m.as_ref().map(|r| r.path().to_owned());
                let wanted = path(&material);
                let i = match parts.iter().position(|(m, _)| path(m) == wanted) {
                    Some(i) => i,
                    None => {
                        parts.push((material, MeshParts::default()));
                        parts.len() - 1
                    }
                };
                parts[i].1.triangle(triangle.corners, triangle.normal, uv);
            }

            for (i, (material, mut part)) in parts.into_iter().enumerate() {
                part.data.compute_tangents();
                let path = format!("csg:{}/{}/{i}", object.to_bits(), self.builds);
                let mesh = Mesh::insert(registry(), &self.mesh_port.0, &path, part.data);
                let material = match material {
                    Some(m) => m,
                    None => self
                        .default_material
                        .get_or_insert_with(|| registry().load(&self.material_port.0, DEFAULT_MATERIAL))
                        .clone(),
                };
                let id = spawn.spawn();
                parents.set(id, Parent::new(object));
                transforms.set(id, Transform::IDENTITY);
                marks.set(id, CsgMade { object });
                draws.set(id, MeshDraw::new(mesh, material));
            }
        }
        for request in self.mesh_port.1.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            io.send(self.meshes, request);
        }
        for request in self.material_port.1.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            io.send(self.materials, request);
        }
        for request in self.collision_port.1.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            io.send(self.collision_meshes, request);
        }
    }
}

/// `triangles` as one indexed mesh, corners at the same place one vertex
/// (the solid is closed, so its triangles share their corners exactly).
fn welded(triangles: &[okami_geometry::CsgTriangle]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut vertices = Vec::new();
    let mut index: HashMap<[u32; 3], u32> = HashMap::new();
    let indices = triangles
        .iter()
        .map(|t| {
            t.corners.map(|c| {
                let c = c + Vec3::ZERO; // -0 as 0: one vertex
                *index.entry(c.to_array().map(f32::to_bits)).or_insert_with(|| {
                    vertices.push(c);
                    vertices.len() as u32 - 1
                })
            })
        })
        .collect();
    (vertices, indices)
}

fn both<T>(changed: &Changed<T>) -> impl Iterator<Item = Entity> + '_ {
    changed.set().iter().chain(changed.removed()).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_read_from_toml() {
        let shape: CsgShape = toml::from_str(
            r#"
            shape = { wedge = { size = [2, 1, 4] } }
            op = "subtract"
            faces.slope = { type = "material", emit = false, uv = { scale = 0.5, rotation = 90 } }
            "#,
        )
        .unwrap();
        assert_eq!(shape.shape, ShapeKind::Wedge { size: Vec3::new(2.0, 1.0, 4.0) });
        assert_eq!(shape.op, Operation::Subtract);
        let Some(FaceBrush::Material(slope)) = shape.faces.get("slope") else { panic!("a material brush") };
        assert!(!slope.emit && slope.material.is_none());
        assert_eq!(slope.uv, FaceUv { scale: 0.5, offset: Vec2::ZERO, rotation: 90.0 });
        let object: Csg = toml::from_str("").unwrap();
        assert_eq!(object, Csg::default());
    }

    #[test]
    fn uvs_lie_along_the_nearest_axis() {
        let uv = FaceUv::default();
        // A top face: x and z.
        assert_eq!(uv.at(Vec3::new(1.0, 5.0, 2.0), Vec3::Y), Vec2::new(1.0, 2.0));
        // A front face (+z): x across, y up (v down).
        assert_eq!(uv.at(Vec3::new(1.0, 2.0, 7.0), Vec3::Z), Vec2::new(1.0, -2.0));
        // Half the scale, twice the repeats.
        let half = FaceUv { scale: 0.5, ..uv };
        assert_eq!(half.at(Vec3::new(1.0, 2.0, 7.0), Vec3::Z), Vec2::new(2.0, -4.0));
    }
}
