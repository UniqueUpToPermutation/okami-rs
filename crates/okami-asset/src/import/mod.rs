//! Importers: how each kind of asset is compiled from its source file
//! (offline, at build time) and loaded from the compiled file (online).
//! okami-content runs them in its build graph and its `content` workstream;
//! anything else (okami-visual's examples) can call them directly
//! ([`import`]).

mod billboard;
pub mod animation;
mod brushes;
mod capture;
pub mod clip;
mod compile_context;
mod context;
pub mod density;
pub mod engine;
pub mod font;
pub mod generator;
pub mod gltf;
pub mod ktx;
pub mod heightmap;
pub mod material;
pub mod mesh;
mod params;
pub mod particles;
pub mod shader;
pub mod skeleton;
pub mod sound;
pub mod texture;
mod unsaved;
pub mod weights;

use std::path::{Component, Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use crate::Asset;

pub use animation::{AnimationImporter, AnimationParams};
pub use brushes::{BrushLibrary, BrushesImporter, BrushesParams, ContentBrush, Neighbour, Piece, Quarter, Subtiles, TileVariant, is_content_set};
pub use capture::Views;
pub use clip::{ClipImporter, ClipParams};
pub use compile_context::{CompileContext, CompileExtras};
pub use context::LoadContext;
pub use density::{DensityImporter, DensityParams, read_density, write_density};
pub use font::{FontImporter, FontParams};
pub use generator::{Built, GeneratorBuild, GeneratorImporter, GeneratorParams, Generators};
pub use gltf::{GltfImporter, GltfParams, Model};
pub use heightmap::{HeightmapImporter, HeightmapParams};
pub use material::{MaterialImporter, MaterialParams};
pub use mesh::{MeshImporter, MeshParams};
pub use params::{apply_overrides, params_for};
pub use particles::{ParticlesImporter, ParticlesParams};
pub use shader::{ShaderImporter, ShaderParams};
pub use skeleton::{SkeletonImporter, SkeletonParams};
pub use sound::{SoundImporter, SoundParams};
pub use texture::{TextureImporter, TextureParams};
pub use unsaved::{Unsaved, UnsavedFolder};
pub use weights::{WeightsImporter, WeightsParams, read_weights, write_weights};

/// Anything that can go wrong compiling or loading content.
#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file that couldn't be decoded, encoded or understood.
    #[error("{0}")]
    Invalid(String),
}

impl ContentError {
    /// For `map_err` on file operations: the error, naming `path`.
    pub fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| ContentError::Io { path, source }
    }
}

/// A kind of content: which source files it takes, its parameters, how it
/// compiles them (offline, at build time) and loads the result (online, in
/// a running engine).
///
/// okami-content gives an importer its blocks for free (the build graph's
/// `Defaults`, `Override` and `Compile`; the `content` workstream's `Load`
/// and `Releases`), and describes its parameters for editors.
pub trait Importer: Send + Sync + 'static {
    /// The settings a file is compiled with. `Default` is the importer's
    /// defaults; TOML files override fields by name (so use
    /// `#[serde(default, deny_unknown_fields)]`: a missing field keeps its
    /// value, a misspelt one is an error).
    type Params: Serialize + DeserializeOwned + Default + Clone + PartialEq + std::fmt::Debug + Send + Sync + 'static;
    /// What loading a compiled file gives: the asset's front end (what
    /// everyone sees, in a [`Resource`](crate::Resource)), whose data goes
    /// to the backends once, in [`Loaded`](crate::Loaded).
    type Asset: Asset;

    /// For messages and the manifest: `"texture"`.
    const KIND: &'static str;
    /// A folder's override file for this kind: `"textures.toml"`.
    const CONFIG: &'static str;
    /// Source file extensions, lowercase, without the first dot:
    /// `["png", "jpg"]`. Several parts are fine: `["gen.toml"]` takes
    /// `main.gen.toml`.
    const EXTENSIONS: &'static [&'static str];
    /// The compiled file's extension: `"ktx2"` (`a.png` → `a.png.ktx2`;
    /// `main.gen.toml` → `main.gen`, see okami-content's `compiled_path`).
    const OUTPUT: &'static str;
    /// Bump when `compile`'s output changes, to rebuild everything of this
    /// kind.
    const VERSION: u32;
    /// Extensions of other files its compile reads through the context
    /// ([`CompileContext::read`]): materials read `function.toml` files.
    /// They aren't sources, and a build doesn't warn about them.
    const READS: &'static [&'static str] = &[];
    /// Whether its compiled file may be a [redirect](redirect) that loading
    /// follows (to a shared output, by part). A generator file's is one,
    /// but loading it as itself lists its parts instead: `false`.
    const REDIRECTS: bool = true;
    /// Another kind's files that may hold this kind's sources too, built
    /// by both importers: scenes hold generators (`["scene.toml"]`). One
    /// is built (to `<file>.<OUTPUT>`, `main.scene.toml.gen`) when
    /// [`hosted`](Self::hosted) finds something of this kind in it.
    const HOSTED_IN: &'static [&'static str] = &[];

    /// What of a file of [`HOSTED_IN`](Self::HOSTED_IN) is this kind's,
    /// as bytes a build checksums (`None`: nothing, it isn't built), so
    /// changing the rest of the file (a scene's entities) builds nothing.
    fn hosted(source: &[u8]) -> Option<Vec<u8>> {
        let _ = source;
        None
    }

    /// Offline: the compiled file's bytes, from the source file's.
    fn compile(source: &[u8], params: &Self::Params) -> Result<Vec<u8>, ContentError>;

    /// Offline, in a build: as [`compile`](Self::compile), with a context
    /// to read other content files (dependencies) and hand the build
    /// shared outputs. Override it if the importer needs either; the
    /// default ignores the context. It must only read and return: builds
    /// may run compiles in parallel (see [`CompileContext`]).
    fn compile_in(source: &[u8], params: &Self::Params, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
        let _ = cx;
        Self::compile(source, params)
    }

    /// Online: the asset's front end and its data, from the compiled
    /// file's bytes. Assets the file names are loaded through `cx`
    /// ([`LoadContext::load`]) and held by the front end.
    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(Self::Asset, <Self::Asset as Asset>::Data), ContentError>;
}

/// The first bytes of a **redirect**: a source's compiled output that is
/// a shared one (`@textures/<key>.ktx2`, what a generator's texture output
/// bakes), so however many sources make the same thing, the output folder
/// holds it once. Each line is this, then a shared output's path, then
/// (for one of several, a **part**: a generator file's `rock.normal`) ` #`
/// and its name:
///
/// ```text
/// okami-redirect @textures/0123456789abcdef.ktx2
/// okami-redirect @textures/0123456789abcdef.ktx2 #albedo
/// okami-redirect @textures/fedcba9876543210.ktx2 #normal
/// ```
///
/// The line without a part is what the source's own name loads; a part
/// is loaded as `<source>#<part>` ([`split_part`]). Loaders follow it
/// ([`redirect`]).
pub const REDIRECT: &str = "okami-redirect ";

/// A compiled output redirecting to the shared output at `path`.
pub fn redirect_to(path: &str) -> Vec<u8> {
    redirect_parts(Some(path), &[])
}

/// A compiled output redirecting to shared outputs: `whole` what the
/// source's name loads (if anything), each part's by its name.
pub fn redirect_parts(whole: Option<&str>, parts: &[(String, String)]) -> Vec<u8> {
    let mut text = whole.map(|path| format!("{REDIRECT}{path}\n")).unwrap_or_default();
    for (name, path) in parts {
        text.push_str(&format!("{REDIRECT}{path} #{name}\n"));
    }
    text.into_bytes()
}

/// `path` split at its part: `rock.texture.toml#rock.normal` is
/// `rock.texture.toml` and `rock.normal`.
pub fn split_part(path: &str) -> (&str, Option<&str>) {
    match path.split_once('#') {
        Some((file, part)) => (file, Some(part)),
        None => (path, None),
    }
}

/// The shared output `compiled` redirects to for `part` (`None`: the
/// source's own name), if it's a redirect (checked: a path in the output
/// folder's generated part). An `Err` for a redirect to anywhere else, a
/// part it doesn't have, or a part of what isn't a redirect.
pub fn redirect(compiled: &[u8], part: Option<&str>) -> Result<Option<String>, ContentError> {
    if !compiled.starts_with(REDIRECT.as_bytes()) {
        return match part {
            Some(part) => Err(ContentError::Invalid(format!("`#{part}`: it has no parts, it makes one asset"))),
            None => Ok(None),
        };
    }
    let text = std::str::from_utf8(compiled).map_err(|_| ContentError::Invalid("a redirect that isn't text".into()))?;
    let mut names = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let rest = line.strip_prefix(REDIRECT).ok_or_else(|| ContentError::Invalid(format!("not a redirect: {line:?}")))?;
        let (path, name) = match rest.split_once(" #") {
            Some((path, name)) => (path.trim(), Some(name.trim())),
            None => (rest.trim(), None),
        };
        check_path(path)?;
        if !path.starts_with('@') {
            return Err(ContentError::Invalid(format!("a redirect to {path:?}, not to a shared output")));
        }
        if name == part {
            return Ok(Some(path.to_owned()));
        }
        names.extend(name.map(|n| format!("`#{n}`")));
    }
    Err(ContentError::Invalid(match part {
        Some(part) => format!("no part `#{part}`: it has {}", names.join(", ")),
        None => format!("it makes several: name one ({})", names.join(", ")),
    }))
}

/// Whether `file_name` is a source file of `I`: it ends in `.` and one of
/// `I`'s extensions, case ignored.
pub fn handles<I: Importer>(file_name: &str) -> bool {
    has_extension(file_name, I::EXTENSIONS)
}

/// What scene files end in: a scene (`level.scene.toml`) or a prefab
/// (`crate.prefab.toml`, a scene meant to be placed in others): the same
/// file, the same importer; the name only says how it's meant to be used
/// (owner, 2026-12-22). Generators may be in either.
pub const SCENE_EXTENSIONS: &[&str] = &["scene.toml", "prefab.toml"];

/// Whether `file_name` is a scene file ([`SCENE_EXTENSIONS`]), case ignored.
pub fn is_scene(file_name: &str) -> bool {
    has_extension(file_name, SCENE_EXTENSIONS)
}

/// Whether `file_name` ends in `.` and one of `extensions`, case ignored.
pub fn has_extension(file_name: &str, extensions: &[&str]) -> bool {
    // By bytes, copying nothing: a behaviour setting a component's field comes by here every step.
    let name = file_name.as_bytes();
    extensions.iter().any(|ext| {
        name.len().checked_sub(ext.len()).is_some_and(|at| {
            let (stem, end) = name.split_at(at);
            end.eq_ignore_ascii_case(ext.as_bytes()) && stem.len() > 1 && stem.ends_with(b".")
        })
    })
}

/// Compile `source` (a source file's bytes) with `params` and load the
/// result, in memory: an asset without the content machinery (no build
/// folder, no `content` workstream). The compile can't read other content
/// files, and shared outputs are dropped (but a redirect to one is
/// followed, for an importer that follows them).
pub fn import<I: Importer>(
    source: &[u8],
    params: &I::Params,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    import_part::<I>(source, None, params, cx)
}

/// As [`import`], `part` of what it makes (a generator file's
/// `rock.normal`; `None`: what its own name loads).
pub fn import_part<I: Importer>(
    source: &[u8],
    part: Option<&str>,
    params: &I::Params,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    let compile = CompileContext::detached();
    let compiled = I::compile_in(source, params, &compile)?;
    if let Some(target) = redirect(&compiled, part).map(|t| t.filter(|_| I::REDIRECTS))? {
        let shared = compile.finish().shared;
        let (_, bytes) = shared
            .iter()
            .find(|(path, _)| *path == target)
            .ok_or_else(|| ContentError::Invalid(format!("{target}: not made")))?;
        return I::load(bytes, cx);
    }
    I::load(&compiled, cx)
}

/// The file at `path` in `root`, compiled with its TOML settings and
/// loaded through `cx`, as a [direct](crate::ContentPort::direct) port
/// loads it (each call compiles it again: for hot reload). As a build
/// compiles: other files of `root` may be read (a material's functions),
/// and its shared outputs are kept in `cx`, where a direct port asked for
/// a generated path (`@shaders/<key>`) finds them.
pub fn load_file<I: Importer>(
    root: &Path,
    path: &str,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    // Embedded in the engine: built once, not read from `root`.
    if engine::is_engine(path) {
        return engine::load::<I>(path, cx);
    }
    // One of several (a generator file's `#rock.normal`): a part of the file.
    let (path, part) = split_part(path);
    check_path(path)?;
    // A generated file (`@shaders/<key>`): what a compile through this
    // context shared, already compiled.
    if path.starts_with('@') {
        let file = format!("{path}.{}", I::OUTPUT);
        let bytes = cx.generated(&file).ok_or_else(|| {
            ContentError::Invalid(format!("{file}: no compile made it (yet), and it has no source"))
        })?;
        return I::load(&bytes, cx);
    }
    let source = cx.unsaved().read(root, path)?;
    let compile = CompileContext::new(root).with_unsaved(cx.unsaved().clone());
    // Generators are compiled as such, whatever is loaded from them.
    let compiled = if reads_generators(path, part, I::KIND) && I::KIND != GeneratorImporter::KIND {
        GeneratorImporter::compile_in(&source, &GeneratorParams::default(), &compile)?
    } else {
        I::compile_in(&source, &params_for::<I>(root, path)?, &compile)?
    };
    for (path, bytes) in compile.finish().shared {
        cx.add_generated(&path, bytes);
    }
    // A generated asset: the shared output it names, just made.
    if let Some(target) = redirect(&compiled, part).map(|t| t.filter(|_| I::REDIRECTS))? {
        let bytes = cx.generated(&target).ok_or_else(|| ContentError::Invalid(format!("{target}: not made")))?;
        return cx.within(path, || I::load(&bytes, cx));
    }
    cx.within(path, || I::load(&compiled, cx))
}

/// Whether loading `file` (its `part`, if named) as a `kind` reads its
/// generators' compiled file (every kind they make is loaded through it, by
/// part): anything of a library (`a.gen.toml`), a part of a scene
/// (`a.scene.toml#rock.mesh`) or a scene's generators themselves.
pub fn reads_generators(file: &str, part: Option<&str>, kind: &str) -> bool {
    use crate::graph::GeneratorFile;
    GeneratorFile::is_library(file)
        || (GeneratorFile::holds(file) && (part.is_some() || kind == GeneratorImporter::KIND))
}

/// The compiled file's extension to read for `file` (its `part`, if
/// named) when loading an `I`: its generators' (`gen`) for one of theirs,
/// else `I`'s own. A scene compiles to both: `main.scene.toml` →
/// `main.scene` (its entities) and `main.scene.toml.gen` (its generators).
/// A glTF file's everything is its redirect (`chess.glb.model`): its
/// scene, meshes and materials.
pub fn compiled_extension<I: Importer>(file: &str, part: Option<&str>) -> &'static str {
    if gltf::takes(file) {
        GltfImporter::OUTPUT
    } else if reads_generators(file, part, I::KIND) {
        GeneratorImporter::OUTPUT
    } else {
        I::OUTPUT
    }
}

/// `Ok` if `path` names a file in the content folder: relative, not
/// empty, no `..`, no `:` (which marks paths of assets made in code,
/// `gen:cube`, and drive letters).
pub fn check_path(path: &str) -> Result<(), ContentError> {
    let escapes = Path::new(path).components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
    if escapes || path.is_empty() || path.contains(':') {
        return Err(ContentError::Invalid(format!("{path:?} isn't a path in the content folder")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Scenes and prefabs are scene files (any case); libraries and look-alikes aren't.
    #[test]
    fn scene_files_are_scenes_and_prefabs() {
        assert!(super::is_scene("scenes/level.scene.toml") && super::is_scene("props/Crate.PREFAB.toml"));
        assert!(!super::is_scene("rock.gen.toml") && !super::is_scene("prefab.toml") && !super::is_scene("a.prefab.toml.bak"));
    }
}
