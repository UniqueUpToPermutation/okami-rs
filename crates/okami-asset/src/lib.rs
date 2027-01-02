//! Assets by path (design: `docs/design/assets.md`).
//!
//! What the engine sees of an asset is its **front end**: a plain struct
//! with everything public about it ([`Texture`]: format, size, mips, ...;
//! [`Font`]: metrics), never its data (pixels). Front ends come from the
//! global [`registry()`], wrapped in a reference-counted [`Resource<T>`]:
//!
//! ```ignore
//! let port = ContentPort::<Texture>::from_engine(&engine)?;   // once, in configure
//! let sky: Resource<Texture> = registry().load(&port, "textures/sky.png");
//! sky.is_loaded();   // false: content loads it in the background
//! ```
//!
//! - **Loading** happens in the content workstream: `load` mails a
//!   [`LoadRequest`] through the [`ContentPort`]; content's loader fills
//!   the resource's front end ([`Resource::fulfil`], or
//!   [`fail`](Resource::fail)) and mails a [`Loaded<T>`] with the data
//!   (or the error) to whoever builds backends (tag [`Asset::LOADED`]).
//!   Loads that fail are announced, never retried.
//! - **Releasing:** when the last `Resource` for a path drops, the registry
//!   queues a [`Release<T>`]; content's release block mails it (tag
//!   [`Asset::RELEASE`]), and backends are dropped.
//! - **[`AssetKey`]**: the path as a `Copy` key, not counted. Backends are
//!   kept by key (the ECS's asset section), so they never keep their own
//!   asset alive. A path loaded again after its release gets a new key (the
//!   next generation), so late messages about the old one can't touch it.
//!
//! ## Kinds
//!
//! | Front end | Data | Made by |
//! |---|---|---|
//! | [`Texture`] | [`TextureData`]: texels per mip | `.png`/`.jpg`, or a generator's texture output, baked → `@textures/<key>.ktx2` ([`import::TextureImporter`]) |
//! | [`Font`] | [`FontData`]: the MSDF atlas | `.ttf`/`.otf` ([`import::FontImporter`]) |
//! | [`Shader`]: its [`ShaderKind`] | [`ShaderData`]: WGSL | generated from a material's graph (`@shaders/<key>`, [`import::ShaderImporter`]) |
//! | [`Mesh`]: counts, bounds | [`MeshGeometry`] | a generator's mesh output (`.gen.toml`, [`import::GeneratorImporter`]) → binary `@meshes/<key>.mesh` ([`import::MeshImporter`]), or code ([`Mesh::insert`]) |
//! | [`Heightmap`]: its heights | [`HeightmapData`]: levels of detail, slopes, a quadtree | `.heightmap.png` ([`import::HeightmapImporter`]), or code ([`Heightmap::insert`]) |
//! | [`Weights`]: how much of which layer is where on a terrain | `()` | `.weights.ktx2` ([`import::WeightsImporter`]), or code ([`Weights::insert`]) |
//! | [`Density`]: how much of each kind of plant grows where on a terrain | `()` | `.density.ktx2` ([`import::DensityImporter`]), or code ([`Density::insert`]) |
//! | [`Skeleton`]: joints, rest pose | [`SkeletonData`]: inverse binds | a glTF file's skin → `@skeletons/<key>.skeleton`, `.skeleton.toml` ([`import::SkeletonImporter`]), or code ([`Skeleton::insert`]) |
//! | [`PoseClip`]: how a skeleton's joints move for a few seconds | `()` | a glTF file's animation → `@clips/<key>.clip` ([`import::ClipImporter`]), or code ([`PoseClip::insert`]) |
//! | [`AnimationTree`]: which clips a character plays when, blended how | `()` | `.animation.toml` ([`import::AnimationImporter`]) |
//! | [`Material`]: shader, textures, blend, defaults | [`MaterialData`]: the same, by key | a generator's material output → `@materials/<key>.material` ([`import::MaterialImporter`]), or code ([`Material::insert`]) |
//! | [`ParticleSystem`]: material, rate, settings | [`ParticleSystemData`]: the compute shader | a generator's particles output → `@particles/<key>.toml` ([`import::ParticlesImporter`]) |
//! | [`SoundClip`]: its samples | `()` | `.wav`/`.ogg`/`.mp3`/`.flac` ([`import::SoundImporter`]), or code ([`SoundClip::insert`]) |
//!
//! A file can name other assets (a material its shader): loading it loads
//! them through a [`LoadContext`](import::LoadContext), and its front end
//! holds them.
//!
//! Without content (okami-visual's examples, tools): [`ContentPort::direct`]
//! loads on the caller's thread and hands each [`Loaded`] to a function
//! ([`ContentPort::direct_in`] for files that name other assets).
//!
//! This crate is what content (which loads) and the renderer (which keeps
//! backends) share; they find each other by the tags, not by name.

// What `#[material_functions]` writes names this crate as others see it.
extern crate self as okami_asset;

mod animation_tree;
mod collision_mesh;
mod density;
pub mod env_brdf;
mod font;
pub mod functions;
pub mod graph;
pub mod heightmap;
pub mod import;
mod key;
mod material;
pub mod mesh;
mod message;
mod particles;
mod pose_clip;
mod registry;
mod resource;
mod shader;
mod skeleton;
mod sound;
mod texture;
mod transform;
mod weights;

pub use animation_tree::AnimationTree;
pub use collision_mesh::CollisionMesh;
pub use density::{Density, MAX_PLANTS, UNPAINTED};
pub use font::{Font, FontData};
pub use heightmap::{HeightPyramid, HeightTree, Heightmap, HeightmapData};
pub use key::AssetKey;
pub use material::{BlendMode, GroundLayer, GroundLayerData, MAX_LAYERS, Material, MaterialData, ParamValue, TextureFilter};
pub use mesh::{Mesh, MeshGeometry};
pub use message::{ContentPort, Contents, LoadRequest, Loaded, Release, Settle};
pub use particles::{ParticleSystem, ParticleSystemData};
pub use pose_clip::{ClipBinding, JointKeys, Keys, PoseClip};
pub use registry::{Registry, registry};
pub use resource::{Asset, Dependency, LoadState, Resource, WeakResource};
pub use shader::{Shader, ShaderData, ShaderKind};
pub use skeleton::{Skeleton, SkeletonData};
pub use sound::SoundClip;
pub use texture::{Texture, TextureData, TextureDimension, TextureFormat};
pub use transform::Transform;
pub use weights::{Tip, WEIGHTS_SIDE, WeightSection, Weights};
// The maths types in front ends (mesh bounds, rest poses, parameters).
pub use glam;
