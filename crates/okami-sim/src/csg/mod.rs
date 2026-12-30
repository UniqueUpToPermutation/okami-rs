//! **CSG objects** (design/csg.md step 2): boxes and wedges combined under
//! a [`Csg`] entity, made into meshes at run time, each face finished by
//! its **face brush**.
//!
//! ```toml
//! [[entity]]
//! name = "room"
//! [entity.Csg]
//! brush = 1
//! palette.1 = { type = "material", material = "#stone.material" }
//! palette.2 = { type = "material", material = "#planks.material", uv = { scale = 0.5 } }
//!
//! [[entity]]
//! name = "doorway"
//! parent = "room"
//! [entity.Transform]
//! translation = [0, 1, -4]
//! [entity.CsgShape]
//! shape = { box = { size = [1, 2, 1] } }
//! op = "subtract"
//! faces.top = 2
//! ```
//!
//! The object's **palette** numbers its face brushes, as a grid's does; its
//! children's faces say a number of it (the mesh data's [`BRUSH`](crate::brush::BRUSH) channel).
//!
//! Three blocks ([`CsgBlocks`], `csg`): `shape data` works out each
//! [`CsgShape`]'s points, edges and faces; `csg composer` combines an
//! object's children into one mesh, on the object ([`CsgComposite`]), again
//! when one changes ([`compose`]); and [`CsgKeeper`] (`csg keeper`) reads
//! that, runs the face brushes and makes **one mesh per material**:
//! entities under the object marked [`CsgMade`], each a `MeshDraw` of a
//! mesh made in code (inserted into the registry, mailed to the renderer
//! through content). A face with no brush is drawn in the engine's
//! default material (the checker), so nothing goes missing. Every face,
//! drawn or not, is in the object's **collider**: one triangle mesh
//! ([`CollisionMesh`]) on another entity under it, on the object's
//! `layers`.

pub mod compose;

pub use compose::{COMPOSITES_MADE, Composite, CompositesMade, CsgComposer, CsgComposite, SHAPES_MADE, SOURCE_CHILD, SOURCE_FACE, ShapeData, ShapeMade, ShapesMade};

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use crate::{Collider, ColliderShape, layers::CollisionLayers, brush::{ContentTypeInfo, MadeEntity}};

use glam::{Mat4, Vec2, Vec3};
use okami_block::{Block, In, Io, Out, Outbox, Ports, Registrar, Tag};
use okami_ecs::{Changed, Component, Despawn, DynamicStore, Entity, Hidden, Parent, Query, Spawn, Store};
use okami_geometry::{CsgCache, CsgOp, CsgPrimitive, CsgSolid, FaceId, MeshShape, PrimitiveShape};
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
    /// The number of the face brush of every face that has none (0: the
    /// engine's default material).
    #[serde(deserialize_with = "face_number")]
    pub brush: u32,
    /// Its face brushes by number, from 1.
    #[serde(skip_serializing_if = "FacePalette::is_empty")]
    pub palette: FacePalette,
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
        Self { brush: 0, palette: FacePalette::default(), grid: 1.0 / 64.0, layers: CollisionLayers::ALL, mask: None }
    }
}

impl Component for Csg {}

/// A [`Csg`]'s face brushes, by number (`palette.1 = { type = ... }`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "BTreeMap<String, FaceBrush>", into = "BTreeMap<String, FaceBrush>")]
pub struct FacePalette(BTreeMap<u32, FaceBrush>);

impl FacePalette {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The brush numbered `number` (0 is none's).
    pub fn get(&self, number: u32) -> Option<&FaceBrush> {
        self.0.get(&number)
    }

    /// `brush` under `number`; false if it's 0, which means no brush.
    pub fn set(&mut self, number: u32, brush: FaceBrush) -> bool {
        if number > 0 {
            self.0.insert(number, brush);
        }
        number > 0
    }

    /// Its numbers and brushes, in order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &FaceBrush)> {
        self.0.iter().map(|(&number, brush)| (number, brush))
    }
}

impl TryFrom<BTreeMap<String, FaceBrush>> for FacePalette {
    type Error = String;

    fn try_from(written: BTreeMap<String, FaceBrush>) -> Result<Self, String> {
        let mut palette = Self::default();
        for (key, brush) in written {
            // (`01` isn't: it'd be `1` again.)
            let number = key.parse().ok().filter(|n: &u32| n.to_string() == key);
            if !number.is_some_and(|number| palette.set(number, brush)) {
                return Err(format!("a palette's keys are numbers from 1, not `{key}`"));
            }
        }
        Ok(palette)
    }
}

impl From<FacePalette> for BTreeMap<String, FaceBrush> {
    fn from(palette: FacePalette) -> Self {
        palette.0.into_iter().map(|(number, brush)| (number.to_string(), brush)).collect()
    }
}

/// A face brush's number as files write it: a brush written in its place
/// (as they were before the palette) says where it goes.
#[derive(Deserialize)]
#[serde(untagged)]
enum FaceNumber {
    Number(u32),
    Other(serde::de::IgnoredAny),
}

impl FaceNumber {
    fn read<E: serde::de::Error>(self) -> Result<u32, E> {
        match self {
            Self::Number(number) => Ok(number),
            Self::Other(_) => Err(E::custom(
                "a face's brush is a number of its Csg's palette: write the brush there, under [entity.Csg] \
                 (`palette.1 = { type = \"material\", ... }`), and its number here (`faces.top = 1`, or `brush = 1` on the Csg)",
            )),
        }
    }
}

fn face_number<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    FaceNumber::deserialize(from)?.read()
}

fn face_numbers<'de, D: serde::Deserializer<'de>>(from: D) -> Result<BTreeMap<String, u32>, D::Error> {
    BTreeMap::<String, FaceNumber>::deserialize(from)?.into_iter().map(|(name, number)| Ok((name, number.read()?))).collect()
}

/// A primitive of the [`Csg`] object it's a child of, placed by its own
/// `Transform` (relative to the object).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CsgShape {
    pub shape: ShapeKind,
    pub op: Operation,
    /// The number of a face's brush in the object's palette, by face name (a box's `top`, `bottom`, `left`, `right`,
    /// `front`, `back`; a wedge's `bottom`, `back`, `slope`, `left`,
    /// `right`). On a subtract, the hole's faces.
    #[serde(deserialize_with = "face_numbers")]
    pub faces: BTreeMap<String, u32>,
}

impl Default for CsgShape {
    fn default() -> Self {
        Self { shape: ShapeKind::Box { size: Vec3::ONE }, op: Operation::Union, faces: BTreeMap::new() }
    }
}

impl Component for CsgShape {}

impl CsgShape {
    /// Its shape as okami-geometry's.
    pub fn primitive(&self) -> PrimitiveShape {
        match &self.shape {
            ShapeKind::Box { size } => PrimitiveShape::Box { size: *size },
            ShapeKind::Wedge { size } => PrimitiveShape::Wedge { size: *size },
            ShapeKind::Mesh { vertices, faces, names } => {
                PrimitiveShape::Mesh(MeshShape { vertices: vertices.clone(), faces: faces.clone(), names: names.clone() })
            }
        }
    }

    /// Its faces' names, by number.
    pub fn face_names(&self) -> Vec<&str> {
        match &self.shape {
            ShapeKind::Mesh { names, .. } => names.iter().map(String::as_str).collect(),
            ShapeKind::Box { .. } => PrimitiveShape::Box { size: Vec3::ONE }.face_names(),
            ShapeKind::Wedge { .. } => PrimitiveShape::Wedge { size: Vec3::ONE }.face_names(),
        }
    }

    /// The name of its face number `face` (`""`: no such face).
    pub fn face_name(&self, face: u32) -> &str {
        self.face_names().get(face as usize).copied().unwrap_or("")
    }

    /// Each face's brush number, by its own number; none if no face has one.
    pub fn face_brushes(&self) -> Option<Vec<u32>> {
        let brushes: Vec<u32> = self.face_names().iter().map(|&name| self.faces.get(name).copied().unwrap_or(0)).collect();
        brushes.iter().any(|&number| number != 0).then_some(brushes)
    }

    /// The number of its face named `name` (none: no such face).
    pub fn face_index(&self, name: &str) -> Option<u32> {
        self.face_names().iter().position(|n| *n == name).map(|i| i as u32)
    }

    /// As okami-geometry's primitive, numbered `id`, placed by `transform`
    /// (in its object's space).
    pub fn as_primitive(&self, id: u64, transform: Option<&Transform>) -> CsgPrimitive {
        let transform = transform.map_or(Mat4::IDENTITY, Transform::to_matrix);
        CsgPrimitive { id, shape: self.primitive(), transform, op: self.op.into() }
    }
}

/// A CSG object's solid, worked out here and now: of `children` those
/// `shape_of` gives a [`CsgShape`] (and their `Transform`), in order, each
/// numbered by its entity's bits. For the editor's picking too.
pub fn object_solid<'a>(
    csg: &Csg,
    children: &[Entity],
    shape_of: impl Fn(Entity) -> Option<(&'a CsgShape, Option<&'a Transform>)>,
) -> CsgSolid {
    object_solid_cached(csg, children, shape_of, &mut CsgCache::default())
}

/// As [`object_solid`], its islands kept in `cache` (the object's own):
/// only islands whose primitives changed since are built again
/// ([`CsgSolid::build_cached`]).
pub fn object_solid_cached<'a>(
    csg: &Csg,
    children: &[Entity],
    shape_of: impl Fn(Entity) -> Option<(&'a CsgShape, Option<&'a Transform>)>,
    cache: &mut CsgCache,
) -> CsgSolid {
    let primitives: Vec<CsgPrimitive> = children
        .iter()
        .filter_map(|&child| shape_of(child).map(|(shape, transform)| shape.as_primitive(child.to_bits(), transform)))
        .collect();
    CsgSolid::build_cached(&primitives, csg.grid, cache)
}

/// A primitive's shape, centred on its entity (a mesh's: where its
/// vertices are, in its entity's space).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum ShapeKind {
    Box { size: Vec3 },
    /// A box whose top front edge dropped to the bottom: a ramp up
    /// towards −z.
    Wedge { size: Vec3 },
    /// A closed polygon mesh, convex or not (csg.md §9): what a box or
    /// wedge becomes when the editor moves one of its vertices or edges.
    /// `faces` are loops of `vertices`, anticlockwise seen from outside;
    /// `names` each face's name (a box's and wedge's keep theirs, new ones
    /// are `f<n>`), what `faces.<name>` brushes it.
    Mesh { vertices: Vec<Vec3>, faces: Vec<Vec<u32>>, names: Vec<String> },
}

impl From<PrimitiveShape> for ShapeKind {
    /// okami-geometry's shape as the component's (the other way:
    /// [`CsgShape::primitive`]).
    fn from(shape: PrimitiveShape) -> Self {
        match shape {
            PrimitiveShape::Box { size } => ShapeKind::Box { size },
            PrimitiveShape::Wedge { size } => ShapeKind::Wedge { size },
            PrimitiveShape::Mesh(MeshShape { vertices, faces, names }) => ShapeKind::Mesh { vertices, faces, names },
        }
    }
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

impl From<Operation> for CsgOp {
    fn from(op: Operation) -> Self {
        match op {
            Operation::Union => CsgOp::Union,
            Operation::Intersect => CsgOp::Intersect,
            Operation::Subtract => CsgOp::Subtract,
        }
    }
}

/// What finishes a face of a CSG object, by its `type`: the engine's
/// `material`, or a type of the game's ([`Game::face_brush_type`](crate::Game::face_brush_type)),
/// its other fields the type's properties.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "toml::Table", into = "toml::Table")]
pub enum FaceBrush {
    /// `type = "material"`: drawn in a material.
    Material(MaterialBrush),
    /// A game's type, by name, and its properties (read as the type's
    /// own when the face is made).
    Game { kind: String, properties: toml::Table },
}

impl TryFrom<toml::Table> for FaceBrush {
    type Error = String;

    fn try_from(mut table: toml::Table) -> Result<Self, String> {
        let kind = match table.remove("type") {
            Some(toml::Value::String(kind)) => kind,
            Some(other) => return Err(format!("a face brush's `type` is a name, not {other}")),
            None => return Err("a face brush needs a `type` (\"material\", or one of the game's)".into()),
        };
        if kind == "material" {
            // Through serde: a `material` path loads in the file's context.
            let brush = MaterialBrush::deserialize(toml::Value::Table(table)).map_err(|e| e.to_string())?;
            return Ok(FaceBrush::Material(brush));
        }
        Ok(FaceBrush::Game { kind, properties: table })
    }
}

impl From<FaceBrush> for toml::Table {
    fn from(brush: FaceBrush) -> Self {
        let (kind, mut table) = match brush {
            FaceBrush::Material(b) => ("material".to_owned(), toml::Table::try_from(b).unwrap_or_default()),
            FaceBrush::Game { kind, properties } => (kind, properties),
        };
        table.insert("type".into(), toml::Value::String(kind));
        table
    }
}

/// The `material` face brush: its faces drawn in `material` (the engine's
/// default without one), one mesh per material for the whole object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialBrush {
    pub material: Option<Resource<Material>>,
    /// Make triangles for the face (false: nothing drawn; it still
    /// collides).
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

impl MaterialBrush {
    /// Drawn in `material`.
    pub fn new(material: Resource<Material>) -> Self {
        Self { material: Some(material), ..Self::default() }
    }

    /// With texture coordinates laid by `uv`.
    pub fn with_uv(mut self, uv: FaceUv) -> Self {
        self.uv = uv;
        self
    }
}

/// A face of a CSG object, as a face brush type sees it: in the object's
/// space (what it makes goes under the object, so it's placed there too).
#[derive(Debug, Clone)]
pub struct Face<'a> {
    pub object: Entity,
    /// The primitive whose face it is (on a subtract, the hole's).
    pub primitive: Entity,
    /// Its name on the primitive's shape (`top`, `slope`...).
    pub name: &'a str,
    /// Which way it faces, unit length.
    pub normal: Vec3,
    /// What's left of it after CSG, as triangles counter-clockwise seen
    /// from the front (its outline and holes: `CsgPolygon`).
    pub triangles: Vec<[Vec3; 3]>,
    pub area: f32,
    /// Its middle (by area).
    pub centre: Vec3,
}

/// What a face brush type makes of a face: how the face is drawn (or not),
/// and entities of its own, under the object.
#[derive(Debug)]
pub struct FaceMade {
    /// Drawn as the `material` brush would (`None`: not drawn; it still
    /// collides).
    pub look: Option<MaterialBrush>,
    pub entities: Vec<MadeEntity>,
}

impl Default for FaceMade {
    /// Drawn in the engine's default material, nothing more.
    fn default() -> Self {
        Self { look: Some(MaterialBrush::default()), entities: Vec::new() }
    }
}

impl FaceMade {
    /// Drawn by `brush`.
    pub fn drawn(brush: MaterialBrush) -> Self {
        Self { look: Some(brush), entities: Vec::new() }
    }

    /// Not drawn (it still collides).
    pub fn hidden() -> Self {
        Self { look: None, entities: Vec::new() }
    }

    /// With `entity` made too (under the object; its `parent` names
    /// another of this face's).
    pub fn with(mut self, entity: MadeEntity) -> Self {
        self.entities.push(entity);
        self
    }
}

type FaceFn = Arc<dyn Fn(&toml::Table, &Face<'_>) -> Result<FaceMade, String> + Send + Sync>;

/// The game's face brush types, by name: given to [`CsgKeeper`].
#[derive(Clone, Default)]
pub struct FaceBrushTypes {
    types: HashMap<String, FaceFn>,
    /// Each type's properties' defaults, for editors.
    defaults: std::collections::BTreeMap<String, crate::brush::content::TypeDefaults>,
}

impl std::fmt::Debug for FaceBrushTypes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.types.keys()).finish()
    }
}

impl FaceBrushTypes {
    /// A type named `name`: its properties read as `P` (missing ones its
    /// default's), `make` what it makes of a face.
    pub fn add<P: serde::Serialize + serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        make: impl Fn(&P, &Face<'_>) -> FaceMade + Send + Sync + 'static,
    ) -> &mut Self {
        let read = move |properties: &toml::Table, face: &Face<'_>| {
            let p = if properties.is_empty() {
                P::default()
            } else {
                P::deserialize(toml::Value::Table(properties.clone())).map_err(|e| e.to_string())?
            };
            Ok(make(&p, face))
        };
        self.types.insert(name.to_owned(), Arc::new(read));
        self.defaults.insert(name.to_owned(), crate::brush::content::defaults_of::<P>());
        self
    }

    /// The types as an editor sees them (`grid` is `"faces"`), by name.
    pub fn infos(&self) -> Vec<ContentTypeInfo> {
        self.defaults
            .iter()
            .map(|(name, d)| ContentTypeInfo {
                name: name.clone(),
                grid: "faces".into(),
                properties: d.properties.clone(),
                layer_fields: d.layer_fields.clone(),
            })
            .collect()
    }

    /// The types' names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.types.keys().map(String::as_str)
    }
}

/// The face brush types of the game the sim module was last configured
/// with: what `OKAMI_DESCRIBE=brush_types` says of them (`face_types`).
static REGISTERED_FACES: std::sync::Mutex<Vec<ContentTypeInfo>> = std::sync::Mutex::new(Vec::new());

/// What the sim module last recorded of the game's face brush types.
pub fn registered_face_types() -> Vec<ContentTypeInfo> {
    REGISTERED_FACES.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

pub(crate) fn note_face_types(types: Vec<ContentTypeInfo>) {
    *REGISTERED_FACES.lock().unwrap_or_else(|p| p.into_inner()) = types;
}

/// The CSG objects whose face brushes' entities [`CsgKeeper`] makes
/// [`Hidden`] as it makes them (the scene editor's brush mode, csg.md §9:
/// provided by its `hide made` block, so a rebuild never shows them for a
/// frame). Nothing provides it in a game: nothing hidden.
pub const HIDE_BRUSH_MADE: Tag<Vec<Entity>> = Tag::named("okami_sim::csg::hide_brush_made");

/// On an entity [`CsgKeeper`] made for a CSG object: made again whenever
/// the object is, never written to a scene file.
#[derive(Debug, Clone, PartialEq)]
pub struct CsgMade {
    pub object: Entity,
    /// Made by a face brush (a lamp's light, grass tufts), not the object's
    /// own meshes or collider: what the scene editor's brush mode hides
    /// (csg.md §9).
    pub by_brush: bool,
}

impl Component for CsgMade {
    // (Not told apart: nothing refers to one of an object's meshes.)
    const MADE: bool = true;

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

/// The CSG objects' blocks (see the [module docs](self)): a composite in a
/// Parallel phase with an ECS (the sim's, the play's, the editor's).
pub struct CsgBlocks {
    types: FaceBrushTypes,
}

impl CsgBlocks {
    /// With the game's face brush types.
    pub fn new(types: FaceBrushTypes) -> Self {
        Self { types }
    }
}

impl Ports for CsgBlocks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "CSG objects: works out each shape's mesh data, combines an object's into one mesh, and makes what its faces' \
         brushes say, the meshes drawn and the collider."
    }
}

#[okami_block::block]
impl Block for CsgBlocks {
    /// CSG objects are made in the scene editor too.
    fn in_editor(&self) -> bool {
        true
    }

    fn register(&mut self, r: &mut Registrar) {
        r.child("shape data", ShapeData::default());
        r.child("csg composer", CsgComposer::default());
        r.child("csg keeper", CsgKeeper::new(self.types.clone()));
    }
}

/// Finishes CSG objects: their composites' faces brushed, drawn and
/// collided with, again whenever an object is composed again, or its [`Csg`]
/// (its palette) changes.
#[derive(Ports)]
pub struct CsgKeeper {
    #[input]
    pub objects_changed: In<Changed<Csg>>,
    #[input(requests = COMPOSITES_MADE)]
    pub composed: In<CompositesMade>,
    #[input]
    pub objects: In<Query<(Csg, Option<CsgComposite>)>>,
    #[input]
    pub shapes: In<Query<(CsgShape,)>>,
    #[input]
    pub made: In<Query<(CsgMade,)>>,
    /// Objects whose face brushes' entities are made hidden ([`HIDE_BRUSH_MADE`]).
    #[input(requests = HIDE_BRUSH_MADE)]
    pub hide: In<Vec<Entity>>,
    #[output(initial = Spawn::derived())]
    pub spawn: Out<Spawn>,
    #[output(initial = Store::derived())]
    pub hidden: Out<Store<Hidden>>,
    #[output(initial = Despawn::derived())]
    pub despawn: Out<Despawn>,
    #[output(initial = Store::derived())]
    pub parents: Out<Store<Parent>>,
    #[output(initial = Store::derived())]
    pub transforms: Out<Store<Transform>>,
    #[output(initial = Store::derived())]
    pub marks: Out<Store<CsgMade>>,
    #[output(initial = Store::derived())]
    pub draws: Out<Store<MeshDraw>>,
    #[output(initial = Store::derived())]
    pub colliders: Out<Store<Collider>>,
    /// The components of what face brush types made (`Transform`s go
    /// through `transforms`, typed).
    #[output(initial = DynamicStore::derived())]
    pub components: Out<DynamicStore>,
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
    /// The game's face brush types.
    #[state]
    types: FaceBrushTypes,
    /// Faces whose brush failed, said once (object, type).
    #[state]
    warned: std::collections::HashSet<(Entity, String)>,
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
        Self::new(FaceBrushTypes::default())
    }
}

impl CsgKeeper {
    /// With the game's face brush types.
    pub fn new(types: FaceBrushTypes) -> Self {
        Self {
            objects_changed: In::default(),
            composed: In::default(),
            objects: In::default(),
            shapes: In::default(),
            made: In::default(),
            hide: In::default(),
            spawn: Out::default(),
            hidden: Out::default(),
            despawn: Out::default(),
            parents: Out::default(),
            transforms: Out::default(),
            marks: Out::default(),
            draws: Out::default(),
            colliders: Out::default(),
            components: Out::default(),
            meshes: Outbox::default(),
            collision_meshes: Outbox::default(),
            materials: Outbox::default(),
            types,
            warned: Default::default(),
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
    fn process(&mut self, io: &Io) {
        let objects = io.read(self.objects);
        let objects = objects.view();
        let shapes = io.read(self.shapes);
        let shapes = shapes.view();

        let composed = io.read(self.composed);
        let dirty: BTreeSet<Entity> = both(&io.read(self.objects_changed)).chain(composed.0.keys().copied()).collect();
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

        let mut spawn = io.write(self.spawn);
        let mut parents = io.write(self.parents);
        let mut transforms = io.write(self.transforms);
        let mut marks = io.write(self.marks);
        let mut draws = io.write(self.draws);
        let mut colliders = io.write(self.colliders);
        let mut components = io.write(self.components);
        for object in dirty {
            let Some((csg, was)) = objects.get(object) else { continue };
            // As composed this step, else as the world has it.
            let composite = match composed.0.get(&object) {
                Some(composite) => composite.as_ref(),
                None => was,
            };
            let Some(composite) = composite else { continue };
            let solid = &composite.solid;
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
                        marks.set(id, CsgMade { object, by_brush: false });
                        let shape = ColliderShape::Mesh { mesh };
                        colliders.set(id, Collider { shape, offset: Vec3::ZERO, layers: csg.layers, mask: csg.mask });
                    }
                    Err(err) => log::warn!("csg: object {object:?}'s collider: {err}"),
                }
            }

            // Each face's look, by its brush; game types make entities too.
            let mut looks: HashMap<FaceId, Option<MaterialBrush>> = HashMap::new();
            for (id, polygons) in solid.faces() {
                let Some(child) = composite.child(id.primitive) else { continue };
                // (A child with mesh data of another kind names no faces.)
                let shape = shapes.get(child).map(|(shape,)| shape);
                let name = shape.map_or("", |shape| shape.face_name(id.face));
                let number = Some(composite.face_brush(id)).filter(|&number| number != 0).unwrap_or(csg.brush);
                let brush = csg.palette.get(number);
                if brush.is_none() && number != 0 && self.warned.insert((object, number.to_string())) {
                    log::warn!("csg: object {object:?}, face `{name}`: its palette has no brush {number}; drawn in the default material");
                }
                let made = match brush {
                    None => FaceMade::default(),
                    Some(FaceBrush::Material(b)) => FaceMade { look: b.emit.then(|| b.clone()), entities: Vec::new() },
                    Some(FaceBrush::Game { kind, properties }) => {
                        let face = face_of(object, child, name, &polygons);
                        let made = match self.types.types.get(kind) {
                            Some(make) => make(properties, &face),
                            None => Err(format!("no face brush type `{kind}` (the game's: {:?})", self.types)),
                        };
                        match made {
                            Ok(made) => made,
                            Err(err) => {
                                if self.warned.insert((object, kind.clone())) {
                                    log::warn!("csg: object {object:?}, face `{name}`: {err}; drawn in the default material");
                                }
                                FaceMade::default()
                            }
                        }
                    }
                };
                let ids = spawn_made(object, made.entities, &mut spawn, &mut parents, &mut marks, &mut transforms, &mut components);
                if io.read(self.hide).contains(&object) {
                    let mut hidden = io.write(self.hidden);
                    ids.into_iter().for_each(|id| hidden.set(id, Hidden));
                }
                looks.insert(id, made.look);
            }

            // The triangles by material (`None`: the default), in the order met.
            let mut parts: Vec<(Option<Resource<Material>>, MeshParts)> = Vec::new();
            for triangle in triangles {
                let Some(Some(look)) = looks.get(&triangle.face) else { continue };
                let (material, uv) = (look.material.clone(), &look.uv);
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
                marks.set(id, CsgMade { object, by_brush: false });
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

/// `polygons` (a face's, after CSG) as a face brush type sees them.
fn face_of<'a>(object: Entity, primitive: Entity, name: &'a str, polygons: &[&okami_geometry::CsgPolygon]) -> Face<'a> {
    let normal = polygons.first().map_or(Vec3::Y, |p| p.plane.normal.as_vec3());
    let triangles: Vec<[Vec3; 3]> =
        polygons.iter().flat_map(|p| p.triangles()).map(|t| t.map(|v| v.as_vec3())).collect();
    let (mut area, mut weighted) = (0.0, Vec3::ZERO);
    for &[a, b, c] in &triangles {
        let size = (b - a).cross(c - a).length() * 0.5;
        area += size;
        weighted += (a + b + c) / 3.0 * size;
    }
    let centre = if area > 0.0 { weighted / area } else { Vec3::ZERO };
    Face { object, primitive, name, normal, triangles, area, centre }
}

/// What a face brush type made, under `object`: their ids.
fn spawn_made(
    object: Entity,
    entities: Vec<MadeEntity>,
    spawn: &mut Spawn,
    parents: &mut Store<Parent>,
    marks: &mut Store<CsgMade>,
    transforms: &mut Store<Transform>,
    components: &mut DynamicStore,
) -> Vec<Entity> {
    let ids: Vec<Entity> = entities.iter().map(|_| spawn.spawn()).collect();
    let named: HashMap<&str, Entity> = entities.iter().zip(&ids).map(|(e, &id)| (e.name.as_str(), id)).collect();
    let parent_of: Vec<Entity> =
        entities.iter().map(|e| e.parent.as_deref().and_then(|p| named.get(p).copied()).unwrap_or(object)).collect();
    for ((entity, &id), parent) in entities.into_iter().zip(&ids).zip(parent_of) {
        parents.set(id, Parent::new(parent));
        marks.set(id, CsgMade { object, by_brush: true });
        for component in entity.components {
            if component.as_any().is::<Transform>() {
                if let Ok(transform) = component.into_any().downcast::<Transform>() {
                    transforms.set(id, *transform);
                }
            } else {
                components.set(id, component);
            }
        }
    }
    ids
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
            faces.slope = 3
            "#,
        )
        .unwrap();
        assert_eq!(shape.shape, ShapeKind::Wedge { size: Vec3::new(2.0, 1.0, 4.0) });
        assert_eq!(shape.op, Operation::Subtract);
        // By face: a wedge's are bottom, back, slope...
        assert_eq!((shape.faces["slope"], shape.face_brushes()), (3, Some(vec![0, 0, 3, 0, 0])));
        assert_eq!(CsgShape::default().face_brushes(), None);
        let object: Csg =
            toml::from_str("brush = 1\npalette.3 = { type = \"material\", emit = false, uv = { scale = 0.5, rotation = 90 } }").unwrap();
        assert_eq!(object.brush, 1);
        let Some(FaceBrush::Material(slope)) = object.palette.get(3) else { panic!("a material brush") };
        assert!(!slope.emit && slope.material.is_none());
        assert_eq!(slope.uv, FaceUv { scale: 0.5, offset: Vec2::ZERO, rotation: 90.0 });
        let object: Csg = toml::from_str("").unwrap();
        assert_eq!(object, Csg::default());
    }

    #[test]
    fn mesh_shapes_read_from_toml() {
        // A tetrahedron, its faces named as the file names them.
        let shape: CsgShape = toml::from_str(
            r##"
            shape = { mesh = { vertices = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], faces = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]], names = ["bottom", "back", "left", "f0"] } }
            faces.f0 = 2
            "##,
        )
        .unwrap();
        assert_eq!(shape.face_names(), ["bottom", "back", "left", "f0"]);
        assert_eq!((shape.face_index("f0"), shape.face_name(1)), (Some(3), "back"));
        let PrimitiveShape::Mesh(mesh) = shape.primitive() else { panic!("a mesh") };
        assert_eq!(mesh.check(), Ok(()));
        let solid = shape.as_primitive(1, None);
        assert!((CsgSolid::build(&[solid], 0.0).volume() - 1.0 / 6.0).abs() < 1e-6);
        // Written back as it was read.
        let written = toml::to_string(&shape).unwrap();
        assert_eq!(toml::from_str::<CsgShape>(&written).unwrap(), shape);
    }

    #[test]
    fn face_brushes_of_the_games_types_keep_their_properties() {
        let object: Csg = toml::from_str(
            r#"
            palette.1 = { type = "grass", height = 0.3 }
            palette.12 = { type = "material", emit = false }
            "#,
        )
        .unwrap();
        let mut properties = toml::Table::new();
        properties.insert("height".into(), toml::Value::Float(0.3));
        assert_eq!(object.palette.get(1), Some(&FaceBrush::Game { kind: "grass".into(), properties }));
        // Written back as read.
        assert_eq!(toml::from_str::<Csg>(&toml::to_string(&object).unwrap()).unwrap(), object);
        let brushes: Vec<toml::Table> = object.palette.iter().map(|(_, brush)| brush.clone().into()).collect();
        let (top, left) = (&brushes[0], &brushes[1]);
        assert_eq!(top["type"].as_str(), Some("grass"));
        assert_eq!(top["height"].as_float(), Some(0.3));
        assert_eq!((left["type"].as_str(), left["emit"].as_bool()), (Some("material"), Some(false)));
        // A brush needs its type; a material brush knows its fields.
        assert!(toml::from_str::<Csg>("palette.1 = { height = 1 }").is_err());
        assert!(toml::from_str::<Csg>("palette.1 = { type = \"material\", colour = 1 }").is_err());
        // Numbers from 1.
        for key in ["0", "01", "stone"] {
            assert!(toml::from_str::<Csg>(&format!("palette.{key} = {{ type = \"material\" }}")).is_err(), "{key}");
        }
        // A brush where its number goes: told where it does.
        let face = toml::from_str::<CsgShape>("faces.top = { type = \"material\" }").unwrap_err().to_string();
        let whole = toml::from_str::<Csg>("brush = { type = \"material\" }").unwrap_err().to_string();
        assert!(face.contains("palette.1 = ") && whole.contains("palette.1 = "), "{face}\n{whole}");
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
