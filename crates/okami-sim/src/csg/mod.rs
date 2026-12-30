//! **CSG objects** (design/csg.md): meshes combined into one at run time,
//! each face finished by its **face brush**.
//!
//! ```toml
//! [[entity]]
//! name = "room"
//! [entity.Csg]
//! brush = 1
//! [entity.BrushSets]
//! palette.1 = { type = "material", material = "#stone.material" }
//! palette.2 = { type = "material", material = "#planks.material", uv = { scale = 0.5 } }
//!
//! [[entity]]
//! name = "doorway"
//! parent = "room"
//! [entity.Transform]
//! translation = [0, 1, -4]
//! [entity.Csg]
//! op = "subtract"
//! [entity.Points]
//! positions = [[-0.5, -1, 0.5], ...]
//! [entity.EdgeTopology]
//! edges = [[0, 1], ...]
//! [entity.FaceTopology]
//! faces = [[0, 2, 4, 6], ...]
//! names = ["top", ...]
//! brush = [2, 0, 0, 0, 0, 0]
//! ```
//!
//! A [`Csg`] under another is a **piece**: its own mesh data
//! ([`Points`](okami_geometry::Points), [`EdgeTopology`](okami_geometry::EdgeTopology),
//! [`FaceTopology`](okami_geometry::FaceTopology)) and how they join (`op`).
//! One that isn't is the **object** its pieces make: it gets their mesh.
//! Two levels, no more: a piece's own children aren't combined.
//!
//! The object's [`BrushSets`](crate::brush::BrushSets) number its face
//! brushes, as a grid's do its cells'; its pieces' faces say a number (their
//! `brush`).
//!
//! Its blocks ([`CsgBlocks`], `csg`): `csg composer` combines an
//! object's pieces into one mesh, on the object ([`CsgComposite`]), again
//! when one changes ([`compose`]); and the brushes run on that ([`faces`]):
//! only those on faces that changed, or beside one that did. A face with no
//! brush is drawn in the engine's default material (the checker), so nothing
//! goes missing. All an object's faces of one material are **one mesh**, an
//! entity under it, and every face, drawn or not, is in its **collider**, one
//! triangle mesh ([`CollisionMesh`](okami_visual::okami_asset::CollisionMesh)) on another. What brushes made, these too,
//! is marked [`BrushMade`](crate::brush::BrushMade), as a grid's.

pub mod compose;
pub mod faces;

pub(crate) use compose::is_composed;
pub use compose::{COMPOSITES_MADE, Composite, CompositesMade, CsgComposer, CsgComposite, SOURCE_CHILD, SOURCE_FACE};
pub use faces::{CsgCollider, CsgMeshes, FaceBrushes, FaceData, FaceKeeper, FaceLooks, Faces, LOOKS_MADE, LooksMade};

use std::{
    collections::HashMap,
    sync::Arc,
};

use crate::{layers::CollisionLayers, brush::{ContentTypeInfo, MadeEntity}};

use glam::{Vec2, Vec3};
use okami_block::{Block, Ports, Registrar, Tag};
use okami_ecs::{Changed, Component, Entity};
use okami_geometry::{ChannelValue, Channels, CsgOp};
use okami_visual::{
    okami_asset::{
        ContentPort, Material, Resource,
        import::engine::DEFAULT_MATERIAL,
        mesh::{MeshData, Vertex},
        registry,
    },
};
use serde::{Deserialize, Serialize};

/// Under an entity with a `Csg`, a **piece** of it: `op` is how its mesh
/// data join, and nothing else here counts. Else a CSG **object**: its pieces
/// combined into one solid (unions, then intersections, then subtractions,
/// each in child order), and `op` doesn't count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Csg {
    /// How a piece joins the solid.
    pub op: CsgOp,
    /// The number of the face brush of every face that has none (0: the
    /// engine's default material).
    #[serde(deserialize_with = "face_number")]
    pub brush: u32,
    /// What positions are rounded to before CSG (object space), so the
    /// same edits make the same solid. 0: not rounded.
    pub grid: f32,
    /// Its collider's layers, as a [`Collider`]'s (default: every one).
    pub collision_layers: CollisionLayers,
    /// What its collider hits (`None`: its layers' row of the project's
    /// matrix).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision_mask: Option<CollisionLayers>,
}

impl Default for Csg {
    fn default() -> Self {
        Self { op: CsgOp::Union, brush: 0, grid: 1.0 / 64.0, collision_layers: CollisionLayers::ALL, collision_mask: None }
    }
}

impl Component for Csg {}

impl Csg {
    /// A piece that joins by `op`.
    pub fn piece(op: CsgOp) -> Self {
        Self { op, ..Self::default() }
    }

    /// Whether anything is set here that only an object has a use for.
    fn is_for_an_object(&self) -> bool {
        *self != Self::piece(self.op)
    }
}

/// The CSG object `entity` is or is in, going up by `parent` (none: neither).
/// `is_csg`: whether an entity has a [`Csg`].
pub fn object_of(entity: Entity, parent: impl Fn(Entity) -> Option<Entity>, is_csg: impl Fn(Entity) -> bool) -> Option<Entity> {
    let nearest = std::iter::successors(Some(entity), |&e| parent(e)).find(|&e| is_csg(e))?;
    std::iter::successors(Some(nearest), |&e| parent(e).filter(|&up| is_csg(up))).last()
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
                "a face's brush is a number of its object's BrushSets: write the brush there (`palette.1 = { type = \"material\", ... }`), \
                 and its number here (`brush = 1`)",
            )),
        }
    }
}

fn face_number<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    FaceNumber::deserialize(from)?.read()
}

/// A brush as a palette's file has it ([`BrushSets`](crate::brush::BrushSets)):
/// its `type` and that type's properties, or the type's name alone (`"wall"`:
/// all a grid's brushes are). What finishes a face of a CSG object: the engine's
/// `material`, or a type of the game's ([`Game::face_brush_type`](crate::Game::face_brush_type)),
/// its other fields the type's properties.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "toml::Value", into = "toml::Value")]
pub enum FaceBrush {
    /// `type = "material"`: drawn in a material.
    Material(MaterialBrush),
    /// A game's type, by name, and its properties (read as the type's
    /// own when the face is made).
    Game { kind: String, properties: toml::Table },
}

impl FaceBrush {
    /// Of type `kind`, with nothing said of it.
    pub fn of(kind: &str) -> Self {
        match kind {
            "material" => Self::Material(MaterialBrush::default()),
            _ => Self::Game { kind: kind.to_owned(), properties: toml::Table::new() },
        }
    }

    /// Its type's name.
    pub fn kind(&self) -> &str {
        match self {
            FaceBrush::Material(_) => "material",
            FaceBrush::Game { kind, .. } => kind,
        }
    }
}

impl TryFrom<toml::Value> for FaceBrush {
    type Error = String;

    fn try_from(value: toml::Value) -> Result<Self, String> {
        let mut table = match value {
            toml::Value::String(kind) if !kind.is_empty() => return Ok(Self::of(&kind)),
            toml::Value::Table(table) => table,
            other => return Err(format!("a brush is its type's name, or `{{ type = ... }}` with its properties, not {other}")),
        };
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

impl From<FaceBrush> for toml::Value {
    fn from(brush: FaceBrush) -> Self {
        let (kind, mut table) = match brush {
            FaceBrush::Game { kind, properties } if properties.is_empty() => return Self::String(kind),
            FaceBrush::Material(b) => ("material".to_owned(), toml::Table::try_from(b).unwrap_or_default()),
            FaceBrush::Game { kind, properties } => (kind, properties),
        };
        table.insert("type".into(), Self::String(kind));
        Self::Table(table)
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
    /// The piece whose face it is (on a subtract, the hole's).
    pub primitive: Entity,
    /// Its name on its piece (`top`, `slope`...), or its number there.
    pub name: &'a str,
    /// Which way it faces, unit length.
    pub normal: Vec3,
    /// What's left of it after CSG, as triangles counter-clockwise seen
    /// from the front (its outline and holes: `CsgPolygon`).
    pub triangles: Vec<[Vec3; 3]>,
    pub area: f32,
    /// Its middle (by area).
    pub centre: Vec3,
    /// Why its brush runs.
    pub change: FaceChange,
    /// The faces across an edge from it (none for a type of reach 0).
    pub neighbours: &'a [Neighbour],
    /// Its shape's channels, and its number there.
    channels: Option<(&'a Channels, u32)>,
}

impl Face<'_> {
    /// Its value in the channel `name` (none: no such channel, or of
    /// another type).
    pub fn value<T: ChannelValue>(&self, name: &str) -> Option<T> {
        let (channels, face) = self.channels?;
        channels.get::<T>(name)?.get(face as usize).copied()
    }
}

/// Why a face's brush runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FaceChange {
    /// It's new, or it was given this brush.
    Created,
    /// Its outline, or a value it has in a channel, is another.
    Changed,
    /// A face within its type's reach changed.
    Touched,
}

/// A face across an edge from another.
#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    /// The primitive whose face it is.
    pub primitive: Entity,
    pub name: String,
    pub normal: Vec3,
    /// Its brush's type (none: no brush).
    pub brush: Option<Arc<str>>,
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

/// What a face brush answers when it runs.
#[derive(Debug)]
pub enum FaceOutput {
    /// How it's drawn and what it made before stay as they are.
    Keep,
    /// This, in place of those.
    Replace(FaceMade),
}

impl From<FaceMade> for FaceOutput {
    fn from(made: FaceMade) -> Self {
        Self::Replace(made)
    }
}

type FaceFn = Arc<dyn Fn(&toml::Table, &Face<'_>) -> Result<FaceOutput, String> + Send + Sync>;

/// The game's face brush types, by name: given to [`FaceBrushes`].
#[derive(Clone, Default)]
pub struct FaceBrushTypes {
    /// Each one's reach, and what it does.
    types: HashMap<String, (u32, FaceFn)>,
    /// Each type's properties' defaults, for editors.
    defaults: std::collections::BTreeMap<String, crate::brush::content::TypeDefaults>,
    /// Each type's brush sets, as they were given.
    sets: HashMap<String, Vec<String>>,
}

/// A face brush type just registered ([`Game::face_brush_type`](crate::Game::face_brush_type)):
/// give it the brush sets it's in.
pub struct FaceBrushType<'t> {
    types: &'t mut FaceBrushTypes,
    name: String,
}

impl FaceBrushType<'_> {
    /// In the brush set `set` (as well as any others given): the editor
    /// offers it for the faces of an object naming `set`
    /// ([`BrushSets::sets`](crate::brush::BrushSets::sets)).
    pub fn set(self, set: &str) -> Self {
        let sets = self.types.sets.entry(self.name.clone()).or_default();
        if !sets.iter().any(|s| s == set) {
            sets.push(set.to_owned());
        }
        self
    }
}

impl std::fmt::Debug for FaceBrushTypes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.types.keys()).finish()
    }
}

impl FaceBrushTypes {
    /// A type named `name`: its properties read as `P` (missing ones its
    /// default's), `make` what it makes of a face, again when that or one
    /// across an edge from it changes.
    pub fn add<P: serde::Serialize + serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        make: impl Fn(&P, &Face<'_>) -> FaceMade + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_output(name, 1, move |p: &P, face| make(p, face).into())
    }

    /// As [`add`](Self::add), run when a face within `reach` changes (0: only
    /// its own), and answering with what to make or to keep what it made.
    pub fn add_output<P: serde::Serialize + serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        reach: u32,
        run: impl Fn(&P, &Face<'_>) -> FaceOutput + Send + Sync + 'static,
    ) -> &mut Self {
        let read = move |properties: &toml::Table, face: &Face<'_>| {
            let p = if properties.is_empty() {
                P::default()
            } else {
                P::deserialize(toml::Value::Table(properties.clone())).map_err(|e| e.to_string())?
            };
            Ok(run(&p, face))
        };
        self.types.insert(name.to_owned(), (reach, Arc::new(read)));
        self.defaults.insert(name.to_owned(), crate::brush::content::defaults_of::<P>());
        self
    }

    /// The type `name`, registered already: to give it a brush set.
    pub fn face_type(&mut self, name: &str) -> FaceBrushType<'_> {
        FaceBrushType { types: self, name: name.to_owned() }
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
                sets: self.sets.get(name).cloned().unwrap_or_default(),
            })
            .collect()
    }

    /// Each type's reach.
    fn reaches(&self) -> HashMap<Arc<str>, u32> {
        self.types.iter().map(|(name, (reach, _))| (name.as_str().into(), *reach)).collect()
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

/// The CSG objects whose face brushes' entities [`FaceBrushes`] makes
/// [`Hidden`] as it makes them (the scene editor's brush mode, csg.md §9:
/// provided by its `hide made` block, so a rebuild never shows them for a
/// frame). Nothing provides it in a game: nothing hidden.
pub const HIDE_BRUSH_MADE: Tag<Vec<Entity>> = Tag::named("okami_sim::csg::hide_brush_made");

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
        "CSG objects: combines an object's pieces into one mesh, and runs the brushes on \
         its faces: what they make, the meshes drawn and the collider. (The brush spawner makes it.)"
    }
}

#[okami_block::block]
impl Block for CsgBlocks {
    /// CSG objects are made in the scene editor too.
    fn in_editor(&self) -> bool {
        true
    }

    fn register(&mut self, r: &mut Registrar) {
        r.child("csg composer", CsgComposer::default());
        r.child("face keeper", FaceKeeper::new(&self.types));
        r.child("face brushes", FaceBrushes::new(self.types.clone()));
        r.child("csg meshes", CsgMeshes::default());
        r.child("csg collider", CsgCollider::default());
    }
}

/// The engine's default material, loaded through `port`.
fn default_material(port: &ContentPort<Material>) -> Resource<Material> {
    registry().load(port, DEFAULT_MATERIAL)
}

/// `polygons` (a face's, after CSG) as a face brush type sees them.
fn face_of<'a>(
    object: Entity,
    primitive: Entity,
    name: &'a str,
    polygons: &[&okami_geometry::CsgPolygon],
    change: FaceChange,
    neighbours: &'a [Neighbour],
    channels: Option<(&'a Channels, u32)>,
) -> Face<'a> {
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
    Face { object, primitive, name, normal, triangles, area, centre, change, neighbours, channels }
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
    use crate::brush::BrushSets;

    #[test]
    fn objects_and_pieces_read_from_toml() {
        let object: Csg = toml::from_str("brush = 1").unwrap();
        let brushes: BrushSets =
            toml::from_str("palette.3 = { type = \"material\", emit = false, uv = { scale = 0.5, rotation = 90 } }").unwrap();
        assert_eq!(object.brush, 1);
        let Some(FaceBrush::Material(slope)) = brushes.palette.brush(3).map(|b| &b.properties) else { panic!("a material brush") };
        assert!(!slope.emit && slope.material.is_none());
        assert_eq!(slope.uv, FaceUv { scale: 0.5, offset: Vec2::ZERO, rotation: 90.0 });
        assert!(object.is_for_an_object());
        let piece: Csg = toml::from_str("op = \"subtract\"").unwrap();
        assert_eq!(piece, Csg::piece(CsgOp::Subtract));
        assert!(!piece.is_for_an_object());
        assert_eq!(toml::from_str::<Csg>(&toml::to_string(&piece).unwrap()).unwrap(), piece);
        assert_eq!(toml::from_str::<Csg>("").unwrap(), Csg::default());
    }

    #[test]
    fn face_brushes_of_the_games_types_keep_their_properties() {
        let object: BrushSets = toml::from_str(
            r#"
            palette.1 = { type = "grass", height = 0.3 }
            palette.12 = { type = "material", emit = false }
            "#,
        )
        .unwrap();
        let mut properties = toml::Table::new();
        properties.insert("height".into(), toml::Value::Float(0.3));
        assert_eq!(object.palette.brush(1).map(|b| &b.properties), Some(&FaceBrush::Game { kind: "grass".into(), properties }));
        // Written back as read.
        assert_eq!(toml::from_str::<BrushSets>(&toml::to_string(&object).unwrap()).unwrap(), object);
        let brushes: Vec<toml::Table> = object.palette.iter().map(|(id, _)| toml::Table::try_from(&object.palette.brush(id).unwrap().properties).unwrap()).collect();
        let (top, left) = (&brushes[0], &brushes[1]);
        assert_eq!(top["type"].as_str(), Some("grass"));
        assert_eq!(top["height"].as_float(), Some(0.3));
        assert_eq!((left["type"].as_str(), left["emit"].as_bool()), (Some("material"), Some(false)));
        // A brush needs its type; a material brush knows its fields.
        assert!(toml::from_str::<BrushSets>("palette.1 = { height = 1 }").is_err());
        assert!(toml::from_str::<BrushSets>("palette.1 = { type = \"material\", colour = 1 }").is_err());
        // Numbers from 1.
        for key in ["0", "01", "stone"] {
            assert!(toml::from_str::<BrushSets>(&format!("palette.{key} = {{ type = \"material\" }}")).is_err(), "{key}");
        }
        // A brush where its number goes: told where it does.
        let whole = toml::from_str::<Csg>("brush = { type = \"material\" }").unwrap_err().to_string();
        assert!(whole.contains("palette.1 = "), "{whole}");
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
