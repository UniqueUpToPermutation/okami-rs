//! # okami-content
//!
//! Everything needed to get a project's content (textures, fonts, later
//! sounds, ...) into a running engine:
//!
//! - **At build time** (`okami-content-builder`, or [`build`]): every
//!   source file in `content/` is compiled by its [`Importer`] into a
//!   format that's quick to load (a PNG becomes a KTX2 texture with mips),
//!   in a separate output folder.
//! - **At run time:** an importer's online block, [`Load`], reads the
//!   compiled file and sends it out of a mailbox. The loaders run in the
//!   `content` workstream, on a thread of their own ([`runtime`]; the
//!   `content` engine module adds it, and can build first).
//!
//! ## The build is a block graph
//!
//! ```text
//!  Defaults<texture>  ──▶  Override textures.toml  ──▶  Override sub/textures.toml  ──▶  Compile sub/b.png
//!  (the importer's        (a folder's defaults:        (deeper folders override         (png → ktx2)
//!   default params)        its files and subfolders)    higher ones)
//!         │                       └──▶ Override a.png.toml ──▶ Compile a.png
//!         └──▶ Compile c.png   (no toml on the way: the defaults, directly)
//! ```
//!
//! Parameters flow along port links: each [`Override`] block takes the
//! parameters from above, replaces only what its TOML file sets, and
//! passes them on; a [`Compile`] block compiles its file with what reaches
//! it. A folder's override file is named by the importer
//! ([`Importer::CONFIG`], e.g. `textures.toml`); a file's is the file's
//! name plus `.toml` (`a.png.toml`).
//!
//! ## Only what changed is rebuilt
//!
//! The output folder keeps a manifest of MD5 checksums of every input (each
//! source file, each TOML file, each importer's defaults and version). A
//! block whose input changed is *dirty*, and so is everything downstream
//! of it; [`Compile`] blocks that aren't dirty are left out of the graph
//! (with the [`Override`] blocks only they needed), so an unchanged file
//! is never recompiled.

mod build;
mod bundle;
pub mod describe;
mod importer;
mod inspect_material;
mod load;
mod manifest;
mod params;
mod plan;
pub mod runtime;

pub use build::{BuildOptions, BuildReport, BUILD_WORKSTREAM, Inspect, build};
pub use bundle::{BUNDLED, bundle};
pub use describe::ImporterProperties;
/// Describing settings for editors: importers' here, modules' there.
pub use okami_engine::{PropertiesExt, infer_properties};
pub use importer::Importers;
pub use inspect_material::{inspect, inspect_function, inspect_generator};
// The importers live in okami-asset (render-blocks.md V5); re-exported so
// `okami_content::font::build_atlas` and the like keep working.
pub use okami_asset::import::{
    ContentError, FontImporter, FontParams, Importer, ShaderImporter, ShaderParams, TextureImporter, TextureParams, font,
    ktx, shader, texture,
};
pub use load::{Inserts, Load, Releases, compiled_path, load, load_from};
pub use params::{Compile, Defaults, Outcome, Override, Resolved, apply_overrides};
pub use runtime::{Content, ContentModule, ContentSettings, register};

/// The file in the output folder recording what each output was built from.
pub const MANIFEST: &str = "content-manifest.toml";
