//! **Thumbnails** (`okami-thumbnails <content> <out>`): a small picture of
//! every asset of a built content folder, for VS Code's content browser,
//! in `<out>/@thumbnails/` with an index (`index.json`) naming each
//! asset's.
//!
//! | asset | drawn as |
//! |---|---|
//! | a picture (`.png`, `.jpg`) | itself, made small (no GPU) |
//! | a generator's output (`file#gen.out`) | the preview's stand-in ([`Preview`](crate::Preview)): a material on its domain's scene, a texture on a card, an effect in full flow; a mesh on its own, cut out (no background), in the colour its generator's `[preview]` gives it, or clay |
//! | a scene | its entities through its camera, the engine's components only ([`scene::SceneView`]) |
//!
//! What changes by itself (an effect, a scene with an emitter, a material
//! reading the time) is kept as a loop of two seconds, an animated PNG
//! ([`looping`]).
//!
//! Each is keyed by what it's drawn from (an output's shared file, which
//! is named by what it computes; a picture's bytes; a scene's compiled
//! files and the content manifest), and its file named by that key, so
//! only what changed is drawn again and assets that are the same share
//! one picture. Pictures nothing names any more are deleted.
//!
//! Everything is a workstream of blocks ([`blocks`]): `thumbnails`
//! (planning, drawing one asset after another, saving) and `render`
//! (the renderer, offscreen, ending in `Readback`); the main thread only
//! waits for them to finish ([`run`]).

pub mod blocks;
pub mod looping;
pub(crate) mod scene;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use okami_block::{Engine, Phase, Phased, Repeat, Workstream};
use okami_visual::{
    okami_asset::{
        graph::GeneratorFile,
        import::{GeneratorImporter, GltfImporter, Importer, SCENE_EXTENSIONS, TextureImporter, has_extension},
    },
    glam::Vec4,
};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::{
    Image,
    vscode_link::Threads,
    viewport::{Viewport, add_render},
};
use blocks::{AwaitThumbnail, Thumbnails, ThumbnailsRoot};

pub(crate) use scene::SceneView;

/// The folder of the output folder they're in.
pub const FOLDER: &str = "@thumbnails";
/// The index in it.
pub const INDEX: &str = "index.json";
/// Pixels on a side of a thumbnail.
pub const SIZE: u32 = 128;
/// Pixels on a side drawn (made small after: smoother edges).
pub const DRAWN: u32 = 384;
/// Bump when thumbnails would look different: every one is drawn again.
pub const VERSION: u32 = 7;

/// What `index.json` holds: each asset's thumbnail, by its path
/// (`textures/logo.png`, `scenes/main.scene.toml`,
/// `scenes/main.scene.toml#blob.material`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub version: u32,
    pub items: BTreeMap<String, Item>,
}

/// One asset's thumbnail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// What it was drawn from (when that changes, it's drawn again).
    pub key: String,
    /// Its file, in the folder: `<md5 of the key>.png`.
    pub file: String,
    /// `picture`, `texture`, `material`, `mesh`, `particles` or `scene` (a glTF file's
    /// too: its default scene is drawn).
    pub kind: String,
}

/// How an asset is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum How {
    /// Made small on the CPU.
    Picture,
    /// A generator's output, by the preview.
    Output,
    /// A scene, from the compiled content.
    Scene,
    /// A glTF file: its default scene, from the compiled content.
    Model,
}

/// An asset to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub path: String,
    pub key: String,
    pub kind: String,
    pub how: How,
}

impl Job {
    /// Its thumbnail's file name.
    pub fn file(&self) -> String {
        self.item().file
    }

    pub fn item(&self) -> Item {
        Item::for_key(&self.key, &self.kind)
    }
}

impl Item {
    /// A thumbnail drawn from `key`: its file named by the key's MD5.
    pub fn for_key(key: &str, kind: &str) -> Self {
        Item { key: key.to_owned(), file: format!("{}.png", md5(key.as_bytes())), kind: kind.to_owned() }
    }
}

fn md5(bytes: &[u8]) -> String {
    Md5::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The index in `out` (empty if none, unreadable, or of another version).
pub fn read_index(out: &Path) -> Index {
    std::fs::read_to_string(out.join(FOLDER).join(INDEX))
        .ok()
        .and_then(|text| serde_json::from_str::<Index>(&text).ok())
        .filter(|index| index.version == VERSION)
        .unwrap_or_default()
}

/// Every asset of the content folder `content` (built into `out`) and
/// what it'd be drawn from now, in path order: pictures, each
/// generator's outputs (a scene's or a library's, as built), scenes, glTF
/// files.
pub fn plan(content: &Path, out: &Path) -> Vec<Job> {
    let mut files = Vec::new();
    scan(content, "", &mut files);
    files.sort();
    let manifest = std::fs::read(out.join(okami_content::MANIFEST)).unwrap_or_default();
    let mut jobs = Vec::new();
    for rel in &files {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        if has_extension(name, TextureImporter::EXTENSIONS) {
            let Ok(bytes) = std::fs::read(content.join(rel)) else { continue };
            let key = format!("picture {VERSION} {}", md5(&bytes));
            jobs.push(Job { path: rel.clone(), key, kind: "picture".into(), how: How::Picture });
            continue;
        }
        if has_extension(name, GltfImporter::EXTENSIONS) {
            // As built: what it made (meshes, textures, materials) is named
            // by what it computes, so its compiled file changes when they do.
            let Ok(model) = std::fs::read(okami_content::compiled_path(out, rel, GltfImporter::OUTPUT)) else {
                continue; // not built (it failed)
            };
            let key = format!("model {VERSION} {}", md5(&model));
            jobs.push(Job { path: rel.clone(), key, kind: "scene".into(), how: How::Model });
            continue;
        }
        if !GeneratorFile::holds(name) {
            continue;
        }
        // Its outputs, as the build last made them.
        let compiled = okami_content::compiled_path(out, rel, GeneratorImporter::OUTPUT);
        if let Some((generators, ())) =
            std::fs::read(&compiled).ok().and_then(|bytes| GeneratorImporter::load(&bytes, &Default::default()).ok())
        {
            let written = std::fs::read_to_string(content.join(rel)).ok().and_then(|text| GeneratorFile::parse(&text).ok());
            // Its main output is named by the file's path alone too.
            let main = written
                .as_ref()
                .filter(|_| GeneratorFile::is_library(name))
                .and_then(|file| file.main_output())
                .map(|part| format!("{}.{}", part.generator, part.output));
            for (part, shared) in generators.outputs {
                let kind = match shared.split('/').next() {
                    Some("@textures") => "texture",
                    Some("@materials") => "material",
                    Some("@meshes") => "mesh",
                    Some("@particles") => "particles",
                    _ => continue,
                };
                // (The mesh is the same in another colour; its picture isn't.)
                let color = part.split_once('.').and_then(|(generator, output)| written.as_ref()?.generator(generator)?.preview_color(output));
                let key = format!("output {VERSION} {shared}{}", color.map(|c| format!(" {c:?}")).unwrap_or_default());
                let job = Job { path: format!("{rel}#{part}"), key, kind: kind.into(), how: How::Output };
                if main.as_ref() == Some(&part) {
                    jobs.push(Job { path: rel.clone(), ..job.clone() });
                }
                jobs.push(job);
            }
        }
        if has_extension(name, SCENE_EXTENSIONS) {
            let scene = std::fs::read(okami_content::compiled_path(out, rel, "scene"));
            let Ok(scene) = scene else { continue }; // not built (it failed)
            let generators = std::fs::read(&compiled).unwrap_or_default();
            let key = format!("scene {VERSION} {}", md5(&[scene, generators, manifest.clone()].concat()));
            jobs.push(Job { path: rel.clone(), key, kind: "scene".into(), how: How::Scene });
        }
    }
    jobs
}

/// Every file under `dir` (relative, `/` separated), hidden ones and the
/// generated folders (`@…`) skipped.
fn scan(dir: &Path, prefix: &str, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir.join(prefix)) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('@') {
            continue;
        }
        let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        if entry.path().is_dir() {
            scan(dir, &rel, files);
        } else {
            files.push(rel);
        }
    }
}

/// `image` (RGBA8) made [`SIZE`] on its longer side, as a PNG.
pub fn small_png(image: &Image) -> Result<Vec<u8>, String> {
    let rgba = image::RgbaImage::from_raw(image.width, image.height, image.pixels.clone())
        .ok_or("the image's size and its pixels don't agree")?;
    small(image::DynamicImage::ImageRgba8(rgba))
}

/// The picture file `path`, made small, as a PNG.
pub fn picture_png(path: &Path) -> Result<Vec<u8>, String> {
    small(image::open(path).map_err(|err| err.to_string())?)
}

fn small(image: image::DynamicImage) -> Result<Vec<u8>, String> {
    let image = image.resize(SIZE, SIZE, image::imageops::FilterType::Triangle);
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).map_err(|err| err.to_string())?;
    Ok(bytes)
}

/// The scenes' background: the project's (`clear_color` in its
/// `config/engine.toml`, beside `content`), else nearly black.
pub fn clear_color(content: &Path) -> Vec4 {
    let config = content.parent().map(|p| p.join("config").join("engine.toml"));
    let found = config.and_then(|c| std::fs::read_to_string(c).ok()).and_then(|text| {
        let table: toml::Table = text.parse().ok()?;
        let modules = table.get("modules")?.as_table()?;
        modules.values().find_map(|m| {
            let rgb = m.get("clear_color")?.as_array()?;
            let n: Vec<f32> = rgb.iter().filter_map(|v| v.as_float().or(v.as_integer().map(|i| i as f64))).map(|f| f as f32).collect();
            (n.len() == 3).then(|| Vec4::new(n[0], n[1], n[2], 1.0))
        })
    });
    found.unwrap_or(Vec4::new(0.01, 0.01, 0.02, 1.0))
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Drawn (or made small) now.
    pub drawn: Vec<String>,
    /// Kept: drawn from the same as before.
    pub kept: usize,
    /// (path, why).
    pub failed: Vec<(String, String)>,
    /// Pictures deleted: nothing names them any more.
    pub removed: usize,
}

/// The thumbnails of `content` (built into `out`), drawn: the workstreams
/// ([`blocks`]) on threads of their own until they're done, this thread
/// waiting.
pub fn run(content: &Path, out: &Path) -> Result<Report, String> {
    // The engine's components, for scene files (a game's aren't known
    // here: skipped). Already there is fine.
    {
        let mut components = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
        let _ = okami_visual::register_components(&mut components);
    }
    let err = |err: okami_block::EngineError| err.to_string();
    let mut engine = Engine::new();
    let viewport = Viewport::new((DRAWN, DRAWN))?;
    let (render, readback) = add_render(&mut engine, &viewport, &okami_visual::runtime::RenderSettings::default())?;

    let done = Arc::new(AtomicBool::new(false));
    let report = Arc::new(std::sync::Mutex::new(Report::default()));
    let root = Phased::new(
        AwaitThumbnail::default(),
        Thumbnails::new(content, out, clear_color(content), done.clone(), report.clone()),
        Repeat::default(),
    )
    .named(Phase::Begin, "await frame")
    .named(Phase::Parallel, "draw thumbnails");
    let thumbnails = engine.add("thumbnails", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(thumbnails, "file-media").map_err(err)?;
    let root = engine.root::<ThumbnailsRoot>(thumbnails).map_err(err)?;
    let (drawn, await_asked) = {
        let begin = engine.get(root.begin).map_err(err)?;
        (begin.drawn, begin.asked)
    };
    let asked = engine.get(root.parallel).map_err(err)?.asked;
    engine.connect_mail(readback, drawn).map_err(err)?;
    engine.connect_mail(asked, await_asked).map_err(err)?;

    let mut running = Threads::default();
    running.start(&mut engine, "okami-thumbnails", render, true);
    running.start(&mut engine, "okami-thumbnails", thumbnails, true);
    while !done.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(20));
    }
    running.stop();
    let report = report.lock().unwrap_or_else(|p| p.into_inner()).clone();
    Ok(report)
}

/// The thumbnail folder of `out`.
pub fn folder(out: &Path) -> PathBuf {
    out.join(FOLDER)
}
