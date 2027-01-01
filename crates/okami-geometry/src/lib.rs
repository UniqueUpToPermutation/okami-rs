//! Geometry (docs/design/visibility.md): primitives and the tests between
//! them, and a dynamic bounding volume hierarchy over boxes.
//!
//! - [`Aabb`]: an axis-aligned box; union, surface area, overlap, a local
//!   box carried into the world by a matrix.
//! - [`Frustum`]: a camera's six planes, from its `view_proj`; whether a box
//!   is outside, crossing or inside it.
//! - [`DynamicTree`]: a binary tree of boxes kept good as objects come, go
//!   and move, after Erin Catto's *Dynamic Bounding Volume Hierarchies*
//!   (GDC 2019): a new leaf's sibling chosen by branch and bound on the
//!   surface area heuristic, enlarged boxes so small moves cost nothing,
//!   tree rotations on the way back up; queries by box and by frustum.
//! - [`Convex`]: the convex primitives (sphere, capsule, box, triangle), and
//!   [`Placed`], one carried into a space by any affine transform (scale and
//!   shear too), as a core grown by a radius; rays against each
//!   ([`Convex::raycast`]).
//! - The tests between two placed shapes, by GJK (and EPA when their cores
//!   overlap): [`closest`], [`intersects`], [`contact`] (the shortest way
//!   out) and [`shape_cast`] (when one moving meets the other). The
//!   collision design (docs/design/collision.md) builds its `Collider`s on
//!   them.
//! - [`Collider`]: what every collision shape answers (a ray's first hit,
//!   overlaps, contacts, shape casts), given its [`Placement`] and answering
//!   in the query's space; [`Convex`] is one, [`TriangleMesh`] (triangles in
//!   a tree of their own) another, [`HeightField`] (ground, a height at each
//!   corner of a grid) a third. A hit names what it hit by a [`Part`]
//!   (ids down to it); a [`QueryContext`] carries the filter and reusable
//!   working memory.
//! - The collision world: one [`Tlas`] per scene (its nodes in a
//!   [`DynamicTree`], behind the [`InstanceSet`] trait so another can replace
//!   it), keyed by the scene's root entity and nested as scenes are (a
//!   placed scene a node of the scene above); [`CollisionWorld`], changed
//!   only by applying a [`CollisionWorldDelta`] (everything named by entity;
//!   only assets shared), with an [`Owner`] per node who alone may move it.
//!   Each scene answers as a [`Collider`] ([`SceneRef`]).
//! - [`Heights`]: a grid of heights in shared sections, cheap to copy and to
//!   change a part of: a terrain's ([`HeightField`] collides with them).
//! - [`Channels`]: named arrays of values, one per item (a point's normal, a
//!   face's brush number); each a [`Channel`] of a [`ChannelKind`].
//! - Mesh data: [`Points`], [`EdgeTopology`] (half-edges) and
//!   [`FaceTopology`] (which go round each face, holes too), each with its
//!   channels, made together as a [`MeshData`] and read together as a
//!   [`MeshRef`]. Trees over it, to find points and faces by: [`PointBvh`],
//!   [`FaceBvh`]. Tools that cut, join and extrude it, on a [`MeshSelection`]
//!   ([`MeshData::subdivided`] and those beside it).
//!
//! Plain data, no blocks: the blocks keeping a tree (the renderer's
//! `BoundsTree`) live in the workstream that owns it. Nothing here panics on
//! bad input (a NaN box, an unknown proxy): it's on the live path.

mod aabb;
mod bvh;
mod channel;
mod collider;
mod contact;
mod convex;
mod csg;
mod csg_faces;
mod csg_mesh;
mod frustum;
mod gjk;
mod height_field;
mod heights;
mod mesh;
mod mesh_data;
mod mesh_edit;
mod ray;
mod tree;
mod world;

pub use aabb::Aabb;
pub use bvh::{FaceBvh, FaceHit, PointBvh};
pub use channel::{BRUSH, Channel, ChannelKind, ChannelValue, Channels};
pub use collider::{Collider, Flow, Hit, MAX_PART_DEPTH, Part, Placement, QueryContext, QueryFilter};
pub use csg::{CsgCache, CsgOp, CsgPolygon, CsgPrimitive, CsgSolid, CsgTriangle, FaceId, PLANE_EPSILON, Plane, PrimitiveShape};
pub use csg_mesh::{MeshProblem, MeshShape, SplitFaces};
pub use contact::{CAST_TOLERANCE, CastHit, Closest, Contact, closest, contact, intersects, shape_cast};
pub use convex::{Convex, Placed};
pub use frustum::{Containment, Frustum};
pub use height_field::HeightField;
pub use heights::{Heights, SECTION};
pub use mesh::{MeshError, TriangleMesh};
pub use mesh_data::{EdgeTopology, FaceTopology, MeshData, MeshDataProblem, MeshRef, Points};
pub use mesh_edit::{MeshEdit, MeshEditProblem, MeshSelection};
pub use ray::{Ray, SurfaceHit};
pub use tree::{DynamicTree, ProxyId, QueryStack};
pub use world::{
    CollisionWorld, CollisionWorldDelta, InstanceSet, Node, NodeCollider, Owner, Refusal, Refused, SceneRef, Tlas, Within, WorldOp,
};
