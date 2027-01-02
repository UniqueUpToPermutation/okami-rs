//! Generator files (`.gen.toml`, docs/design/scene-generators.md): every
//! generated asset (texture, material, mesh) is an output of a generator
//! in one. [`GeneratorImporter`] builds each output into the registry,
//! keyed by what it computes, so however many generators make the same
//! thing, one file holds it:
//!
//! | output | shared file |
//! |---|---|
//! | texture | `@textures/<key>.ktx2` (baked a texture at a time, as texture graphs were) |
//! | material | `@materials/<key>.material` (its shader in `@shaders/`, as before) |
//! | mesh | `@meshes/<key>.mesh` |
//! | brushes | `@brushes/<key>.toml` (its tileset's tiles as brushes, [`super::brushes`]) |
//! | particles | `@particles/<key>.toml` (their compute shader and settings, [`super::particles`]) |
//!
//! Generators are written in a scene (`rock.scene.toml`, beside its
//! entities: compiled here too, [`Importer::HOSTED_IN`], to
//! `rock.scene.toml.gen`) or in a library (`rock.gen.toml` → `rock.gen`).
//! That compiled output is a [redirect](super::redirect) with a part per
//! output: `prefabs/rock.gen.toml#rock.albedo` loads as a texture,
//! `#rock.material` as a material, `#rock.mesh` as a mesh, each by its own
//! importer's loader. A scene names its own outputs as `#rock.mesh`
//! ([`LoadContext::within`]).
//!
//! Inside the file, outputs read others: a texture another's texels (the
//! baked 8-bit texels, read as a picture would be), a material binds the
//! baked texture (`@textures/<key>`), another file's output by its path
//! (`materials.gen.toml#stone.albedo`; baked again here when a texture
//! reads it, so builds stay independent of each other).

use std::cell::RefCell;
use std::collections::HashMap;

use okami_block::Tag;
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::{
    CompileContext, ContentError, Importer, LoadContext,
    ktx::{self, Rgba8},
    material::{ContextFunctions, MaterialFile, compile_parsed},
    mesh::write_mesh,
    redirect_parts,
    texture::{TEXTURES, mip_levels, picture_field},
};
use crate::{
    Asset, LoadRequest, Loaded, Release,
    graph::{
        self, BakePlan, Constant, Entities, MeshPlan, Field, FunctionGraphs, GeneratorError, GeneratorFile, Library, MaterialGraph, ParamDefault, Part, Split,
        SplitOutput, TextureSettings, Type,
    },
};

/// The registry's folder of built materials: `@materials/<key>.material`.
pub const MATERIALS: &str = "@materials";
/// The registry's folder of prefabs generators made, as scenes compile:
/// `@prefabs/<key>.scene`.
pub const PREFABS: &str = "@prefabs";
/// The registry's folder of built meshes: `@meshes/<key>.mesh`.
pub const MESHES: &str = "@meshes";

/// How deep generator files may read each other's textures (a file read
/// through others back to itself would never end).
pub(super) const MAX_DEPTH: usize = 16;

/// Generator files: see the [module docs](self).
pub struct GeneratorImporter;

/// Nothing to set: a generator file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneratorParams {}

/// A generator file, loaded: the outputs it makes (`rock.albedo`) and
/// their kinds. What's loaded from it is each output, by its part.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Generators {
    /// (`<generator>.<output>`, the shared file it is.)
    pub outputs: Vec<(String, String)>,
}

impl Asset for Generators {
    type Data = ();
    const KIND: &'static str = "generator";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::generator::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::generator::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::generator::release");
}

impl Importer for GeneratorImporter {
    type Params = GeneratorParams;
    type Asset = Generators;

    const KIND: &'static str = "generator";
    const CONFIG: &'static str = "generators.toml";
    const EXTENSIONS: &'static [&'static str] = GeneratorFile::LIBRARIES;
    const OUTPUT: &'static str = "gen";
    const VERSION: u32 = 19 * 1000 + crate::graph::SHADER_VERSION; // (the shaders' own, then) 2: shaders with the coverage and ID variants (render-passes.md); 3: meshes with the OKAMIMSH header; 4: lights' attenuation with shadows; 5: materials' `at_once`; 6: the engine's functions in Rust and WGSL; 7: a file's only output by its path alone; 8: particles, and a file's main output by its path alone; 9: prefabs; 10: a sampler per texture slot; 11: particles' tracks; 12: their `okami_shown`; 13: `hash` of whole numbers; 14: meshes' levels of detail; 15: copies' names, scenes read; 16: `okami_fade`; 17: `okami_tint`; 18: billboards of eight views; 19: `okami_occluded`, pixels left out last
    const READS: &'static [&'static str] = &["function.toml", "wgsl", "rs"];
    /// Its compiled file is the redirect: loading it lists its parts.
    const REDIRECTS: bool = false;
    const HOSTED_IN: &'static [&'static str] = super::SCENE_EXTENSIONS;

    /// A scene's generators and parameters (its file without entities).
    fn hosted(source: &[u8]) -> Option<Vec<u8>> {
        GeneratorFile::section(std::str::from_utf8(source).ok()?).map(String::into_bytes)
    }

    fn compile(source: &[u8], params: &GeneratorParams) -> Result<Vec<u8>, ContentError> {
        Self::compile_in(source, params, &CompileContext::detached())
    }

    fn compile_in(source: &[u8], _params: &GeneratorParams, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
        let text = std::str::from_utf8(source).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
        let built = build(text, cx)?;
        let parts: Vec<(String, String)> =
            built.into_iter().map(|b| (format!("{}.{}", b.part.generator, b.part.output), b.path)).collect();
        // Its main output: the file's own path loads it too.
        let main = GeneratorFile::parse(text).ok().and_then(|file| file.main_output());
        let main = main.map(|part| format!("{}.{}", part.generator, part.output));
        let whole = parts.iter().find(|(name, _)| Some(name) == main.as_ref()).map(|(_, path)| path.as_str());
        Ok(redirect_parts(whole, &parts))
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Generators, ()), ContentError> {
        let text = std::str::from_utf8(compiled).map_err(|_| ContentError::Invalid("not a generator file's".into()))?;
        let mut outputs = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let rest = line.strip_prefix(super::REDIRECT).unwrap_or(line);
            // (The line without a part: its main output, listed by name too.)
            let Some((path, name)) = rest.split_once(" #") else { continue };
            outputs.push((name.trim().to_owned(), path.trim().to_owned()));
        }
        Ok((Generators { outputs }, ()))
    }
}

/// One output, built: which, its kind and the shared file holding it.
#[derive(Debug, Clone, PartialEq)]
pub struct Built {
    pub part: Part,
    /// `texture`, `material`, `mesh`, `brushes`, `particles` or `scene` (a
    /// prefab).
    pub kind: &'static str,
    /// In the output folder: `@textures/<key>.ktx2`.
    pub path: String,
}

/// Build every output of the generator file `text` (its functions,
/// pictures and other generator files read through `cx`, its outputs shared
/// there), in build order.
pub fn build(text: &str, cx: &CompileContext) -> Result<Vec<Built>, ContentError> {
    let file = GeneratorFile::parse(text).map_err(broken)?;
    let functions = Library::new(ContextFunctions(cx));
    let split = file.split(&functions).map_err(broken)?;
    let others = RefCell::default();
    let baker = Baker { cx, functions: &functions, depth: 0, others: &others, values: &[], text };
    let mut baked: HashMap<Part, Baked> = HashMap::new();
    let mut out = Vec::new();
    for output in split {
        out.push(baker.make(output, &mut baked)?);
    }
    Ok(out)
}

/// One generator file, its outputs built one at a time as asked (a
/// preview's: the outputs shown, with values set for the file's
/// parameters), each with the textures it reads baked first. What's built
/// is shared into its [`CompileContext`] ([`shared`](Self::shared)).
pub struct GeneratorBuild {
    pub(super) cx: CompileContext,
    text: String,
    values: Vec<(String, Constant)>,
    outputs: Vec<SplitOutput>,
    pub(super) baked: HashMap<Part, Baked>,
    others: RefCell<HashMap<String, Baked>>,
    /// As [`Baker::depth`].
    pub(super) depth: usize,
}

impl GeneratorBuild {
    /// The generator file `text`, checked and split; its functions,
    /// pictures and other files read through `cx`; `values` for its
    /// parameters' defaults (baked into textures; a material keeps its
    /// parameters).
    pub fn new(text: &str, cx: CompileContext, values: Vec<(String, Constant)>) -> Result<Self, ContentError> {
        let file = GeneratorFile::parse(text).map_err(broken)?;
        let outputs = file.split(&Library::new(ContextFunctions(&cx))).map_err(broken)?;
        Ok(Self { cx, text: text.to_owned(), values, outputs, baked: HashMap::new(), others: RefCell::default(), depth: 0 })
    }

    /// Every output and its kind (`texture`, `material`, `mesh`), in build
    /// order.
    pub fn outputs(&self) -> Vec<(Part, &'static str)> {
        self.outputs.iter().map(|o| (o.part.clone(), kind(&o.made))).collect()
    }

    /// The output the file's own path loads ([`GeneratorFile::main_output`]).
    pub(super) fn main_output(&self) -> Option<Part> {
        GeneratorFile::parse(&self.text).ok()?.main_output()
    }

    /// What makes the output `part` (this file's), as split; `None`: the
    /// file has no such output.
    pub fn output(&self, part: &Part) -> Option<&SplitOutput> {
        self.outputs.iter().find(|o| o.part.generator == part.generator && o.part.output == part.output)
    }

    /// The output `part` (this file's, `Part::here`) built and shared.
    pub fn build(&mut self, part: &Part) -> Result<Built, ContentError> {
        let output = self.prepare(part)?;
        let functions = Library::new(ContextFunctions(&self.cx));
        let baker = Baker { cx: &self.cx, functions: &functions, depth: self.depth, others: &self.others, values: &self.values, text: &self.text };
        baker.make(output, &mut self.baked)
    }

    /// What makes `part`, the textures it reads baked: a material's graph
    /// has its texture defaults naming them bound to the baked textures
    /// (`@textures/<key>`, shared).
    pub fn made(&mut self, part: &Part) -> Result<Split, ContentError> {
        let output = self.prepare(part)?;
        Ok(match output.made {
            Split::Material(mut graph) => {
                bind_baked(&mut graph, &self.baked);
                Split::Material(graph)
            }
            made => made,
        })
    }

    /// The texture graph `graph` (a texture output's, maybe changed: a call
    /// inlined) planned as `part`'s bake is: its values, its pictures and
    /// this file's textures as texels (those `part` reads baked first).
    pub fn plan(&mut self, part: &Part, graph: &MaterialGraph) -> Result<BakePlan, ContentError> {
        self.prepare(part)?;
        let functions = Library::new(ContextFunctions(&self.cx));
        let baker = self.baker(&functions);
        let pictures = |path: &str| baker.picture(path, &self.baked);
        graph::plan_bake(graph, &functions, &self.values, &pictures).map_err(|errors| {
            ContentError::Invalid(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
        })
    }

    /// The mesh graph `graph` (a mesh output's) planned with this build's
    /// values: built by [`MeshPlan::build`], a node by
    /// [`MeshPlan::build_node`].
    pub fn mesh_plan(&self, graph: &MaterialGraph) -> Result<MeshPlan, ContentError> {
        let functions = Library::new(ContextFunctions(&self.cx));
        self.baker(&functions).mesh_plan(graph)
    }

    /// The prefab graph `graph` (a prefab output's): its entities, the cards they ask for not drawn.
    pub(super) fn entities(&self, graph: &MaterialGraph) -> Result<Entities, ContentError> {
        let functions = Library::new(ContextFunctions(&self.cx));
        self.baker(&functions).prefab_plan(graph)?.build_prefab().map_err(ContentError::Invalid)
    }

    /// The shared outputs made so far: a path (`@textures/<key>.ktx2`) and
    /// its bytes.
    pub fn shared(&self) -> Vec<(String, Vec<u8>)> {
        self.cx.shared()
    }

    fn baker<'a>(&'a self, functions: &'a dyn FunctionGraphs) -> Baker<'a> {
        Baker { cx: &self.cx, functions, depth: self.depth, others: &self.others, values: &self.values, text: &self.text }
    }

    /// `part`'s output, every texture of this file it reads (through
    /// others) baked.
    fn prepare(&mut self, part: &Part) -> Result<SplitOutput, ContentError> {
        let here = Part::here(&part.generator, &part.output);
        let Some(at) = self.outputs.iter().position(|o| o.part == here) else {
            return Err(ContentError::Invalid(format!("no output `{}`", here.to_string().trim_start_matches('#'))));
        };
        // What it reads, through what those read (each before it: build order).
        let mut needed: Vec<Part> = self.outputs[at].reads.clone();
        for output in self.outputs[..at].iter().rev() {
            if needed.contains(&output.part) {
                needed.extend(output.reads.iter().cloned());
            }
        }
        let functions = Library::new(ContextFunctions(&self.cx));
        let baker = Baker { cx: &self.cx, functions: &functions, depth: self.depth, others: &self.others, values: &self.values, text: &self.text };
        for output in &self.outputs[..at] {
            if let Split::Texture(graph) = &output.made
                && needed.contains(&output.part)
                && !self.baked.contains_key(&output.part)
            {
                let (texture, _) = baker
                    .bake(graph, &self.baked)
                    .map_err(|err| ContentError::Invalid(format!("`{}`: {err}", output.part)))?;
                self.baked.insert(output.part.clone(), texture);
            }
        }
        Ok(self.outputs[at].clone())
    }
}

/// An output's kind, as its asset's is called ([`Asset::KIND`]).
fn kind(made: &Split) -> &'static str {
    match made {
        Split::Texture(_) => "texture",
        Split::Material(_) => "material",
        Split::Mesh(_) => "mesh",
        Split::Brushes(_) => "brushes",
        Split::Prefab(_) => "scene",
        Split::Particles { .. } => "particles",
    }
}

fn broken_graph(errors: &[graph::GraphError]) -> ContentError {
    ContentError::Invalid(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

fn broken(errors: Vec<GeneratorError>) -> ContentError {
    ContentError::Invalid(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

/// A texture output, baked: its key and its texels as a graph reads them.
#[derive(Clone)]
pub(super) struct Baked {
    pub(super) key: String,
    pub(super) field: Field,
}

/// Builds outputs: what's baked is kept, so a texture is read by later
/// outputs as its texels.
pub(super) struct Baker<'a> {
    pub(super) cx: &'a CompileContext,
    functions: &'a dyn FunctionGraphs,
    /// How many generator files deep this is (reading another's texture).
    pub(super) depth: usize,
    /// Other files' textures already baked here.
    others: &'a RefCell<HashMap<String, Baked>>,
    /// Values for this file's parameters' defaults (a preview's).
    pub(super) values: &'a [(String, Constant)],
    /// This file's.
    pub(super) text: &'a str,
}

impl Baker<'_> {
    fn make(&self, output: SplitOutput, baked: &mut HashMap<Part, Baked>) -> Result<Built, ContentError> {
        let part = output.part.clone();
        let at = |err: ContentError| ContentError::Invalid(format!("`{part}`: {err}"));
        Ok(match output.made {
            Split::Texture(graph) => {
                let (texture, path) = self.bake(&graph, baked).map_err(at)?;
                baked.insert(part.clone(), texture);
                Built { part, kind: "texture", path }
            }
            Split::Material(mut graph) => {
                bind_baked(&mut graph, baked);
                let file = compile_parsed(&graph, self.cx).map_err(at)?;
                let path = share_material(&file, self.cx).map_err(at)?;
                Built { part, kind: "material", path }
            }
            Split::Mesh(graph) => {
                let geometry = self.mesh_plan(&graph).map_err(at)?.build().map_err(|e| at(ContentError::Invalid(e)))?;
                let bytes = write_mesh(&geometry.with_levels());
                let path = format!("{MESHES}/{:016x}.mesh", graph::fnv1a(&bytes));
                self.cx.share(&path, bytes).map_err(at)?;
                Built { part, kind: "mesh", path }
            }
            Split::Prefab(graph) => {
                let entities = self.prefab_plan(&graph).map_err(at)?.build_prefab();
                let scene = entities
                    .and_then(|entities| super::billboard::draw_cards(entities, self, baked))
                    .and_then(|entities| match entities.places(&part.to_string()) {
                        true => Err("places itself: read only some of the scene it's in (its `scene` node's `entity`)".into()),
                        false => entities.to_scene(),
                    })
                    .map_err(|e| at(ContentError::Invalid(e)))?;
                let path = format!("{PREFABS}/{:016x}.scene", graph::fnv1a(scene.as_bytes()));
                self.cx.share(&path, scene.into_bytes()).map_err(at)?;
                Built { part, kind: "scene", path }
            }
            Split::Brushes(graph) => {
                let bytes = super::brushes::build_brushes(&graph, self.cx).map_err(at)?;
                let path = super::brushes::share_brushes(bytes, self.cx).map_err(at)?;
                Built { part, kind: "brushes", path }
            }
            Split::Particles { graph, particles, elsewhere } => {
                let path = super::particles::share_particles(&particles, &graph.parameters, &elsewhere, self.cx).map_err(at)?;
                Built { part, kind: "particles", path }
            }
        })
    }

    /// A mesh graph of one output, planned: a block per node.
    fn mesh_plan(&self, graph: &MaterialGraph) -> Result<MeshPlan, ContentError> {
        graph::plan_mesh(graph, self.functions, self.values, &|path| self.scene(path)).map_err(|errors| broken_graph(&errors))
    }

    /// The entities of the scene at `path` (`None`: of this file), as its
    /// file has them.
    fn scene(&self, path: Option<&str>) -> Result<Entities, String> {
        let Some(path) = path else { return Entities::of_scene(self.text, None) };
        let bytes = self.cx.read(path).map_err(|err| err.to_string())?;
        let text = std::str::from_utf8(&bytes).map_err(|_| format!("`{path}`: not UTF-8"))?;
        Entities::of_scene(text, Some(path)).map_err(|err| format!("`{path}`: {err}"))
    }

    /// A prefab graph of one output, planned as a mesh's is.
    fn prefab_plan(&self, graph: &MaterialGraph) -> Result<MeshPlan, ContentError> {
        graph::plan_prefab(graph, self.functions, self.values, &|path| self.scene(path)).map_err(|errors| broken_graph(&errors))
    }

    /// A texture graph of one output: baked, shared, and its texels kept.
    fn bake(&self, graph: &MaterialGraph, baked: &HashMap<Part, Baked>) -> Result<(Baked, String), ContentError> {
        let pictures = |path: &str| self.picture(path, baked);
        let plan = graph::plan_bake(graph, self.functions, self.values, &pictures)
            .map_err(|errors| ContentError::Invalid(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")))?;
        let texels = plan.bake().map_err(ContentError::Invalid)?.into_iter().next().ok_or_else(|| {
            ContentError::Invalid("baked nothing".into())
        })?;
        let planned = &plan.textures()[0];
        let TextureSettings { width, height, srgb, mips } = planned.settings;
        let key = planned.key();
        let image = RgbaImage::from_raw(width, height, texels)
            .ok_or_else(|| ContentError::Invalid("baked the wrong size".into()))?;
        let field = texels_field(&image, srgb);
        let path = format!("{TEXTURES}/{key}.ktx2");
        self.cx.share(&path, ktx::write(&Rgba8 { width, height, srgb, levels: mip_levels(image, mips) })?)?;
        Ok((Baked { key, field }, path))
    }

    /// What a texture parameter's default names, as texels: this file's
    /// output (baked already: outputs come in order), another file's
    /// (baked here), or a picture.
    fn picture(&self, path: &str, baked: &HashMap<Part, Baked>) -> Result<Field, String> {
        if path.contains('#') || GeneratorFile::is_library(path) {
            let part = if path.contains('#') { Part::parse(path)? } else { self.main_output(path)? };
            return match &part.file {
                None => baked.get(&part).map(|b| b.field.clone()).ok_or_else(|| format!("`{part}` isn't baked yet")),
                Some(_) => self.other(&part).map(|b| b.field),
            };
        }
        self.cx.read(path).map_err(|err| err.to_string()).and_then(|bytes| picture_field(&bytes))
    }

    /// What library `path` alone names ([`GeneratorFile::main_output`]).
    fn main_output(&self, path: &str) -> Result<Part, String> {
        let bytes = self.cx.read(path).map_err(|err| err.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| format!("`{path}`: not UTF-8"))?;
        let file = GeneratorFile::parse(&text).map_err(|e| broken(e).to_string())?;
        let part = file.main_output().ok_or_else(|| format!("`{path}` makes several: name one (`{path}#generator.output`)"))?;
        Ok(Part { file: Some(path.to_owned()), ..part })
    }

    /// Another generator file's texture output, baked here (with what it
    /// reads of its own file).
    fn other(&self, part: &Part) -> Result<Baked, String> {
        let name = part.to_string();
        if let Some(found) = self.others.borrow().get(&name) {
            return Ok(found.clone());
        }
        if self.depth >= MAX_DEPTH {
            return Err(format!("`{name}`: generator files read each other's textures more than {MAX_DEPTH} deep (a cycle?)"));
        }
        let path = part.file.as_deref().expect("another file's");
        let bytes = self.cx.read(path).map_err(|err| err.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| format!("`{path}`: not UTF-8"))?;
        let file = GeneratorFile::parse(&text).map_err(|e| broken(e).to_string())?;
        let split = file.split(self.functions).map_err(|e| broken(e).to_string())?;
        let here = Part::here(&part.generator, &part.output);
        let others = RefCell::default();
        let inner = Baker { cx: self.cx, functions: self.functions, depth: self.depth + 1, others: &others, values: &[], text: &text };
        let mut baked = HashMap::new();
        // Its outputs in order until the one asked for: the textures it reads come first.
        for output in split {
            let done = output.part == here;
            match output.made {
                Split::Texture(graph) => {
                    let (texture, _) = inner.bake(&graph, &baked).map_err(|err| format!("`{name}`: {err}"))?;
                    baked.insert(output.part, texture);
                }
                _ if done => return Err(format!("`{name}` isn't a texture: a graph reads only textures")),
                _ => {}
            }
            if done {
                let found = baked.get(&here).expect("just baked").clone();
                self.others.borrow_mut().insert(name, found.clone());
                return Ok(found);
            }
        }
        Err(format!("`{path}` makes no `{}`", here.to_string().trim_start_matches('#')))
    }
}

/// A material's texture parameters naming this file's outputs, bound to
/// the baked textures (`@textures/<key>`); another file's stay its path.
fn bind_baked(graph: &mut MaterialGraph, baked: &HashMap<Part, Baked>) {
    let parameters = graph.parameters.iter_mut().filter(|p| p.ty == Type::Texture).filter_map(|p| match &mut p.default {
        ParamDefault::Texture(Some(path)) => Some(path),
        _ => None,
    });
    for path in parameters.chain(graph.layers.iter_mut().flat_map(|l| l.textures_mut().map(|(_, path)| path))) {
        if let Ok(part) = Part::parse(path)
            && part.file.is_none()
            && let Some(texture) = baked.get(&part)
        {
            *path = format!("{TEXTURES}/{}", texture.key);
        }
    }
}

/// A material file shared by its text's hash: `@materials/<key>.material`.
pub(crate) fn share_material(file: &MaterialFile, cx: &CompileContext) -> Result<String, ContentError> {
    let text = toml::to_string(file).map_err(|err| ContentError::Invalid(err.to_string()))?;
    let path = format!("{MATERIALS}/{:016x}.material", graph::fnv1a(text.as_bytes()));
    cx.share(&path, text.into_bytes())?;
    Ok(path)
}

/// Baked 8-bit texels as a graph reads them: RGBA, decoded from sRGB to
/// linear when they're colour (as a shader sampling them gets).
pub(super) fn texels_field(image: &RgbaImage, srgb: bool) -> Field {
    let (width, height) = image.dimensions();
    let data: Vec<f32> = image
        .pixels()
        .flat_map(|p| {
            let [r, g, b, a] = p.0.map(|c| c as f32 / 255.0);
            if srgb {
                [graph::srgb_to_linear(r), graph::srgb_to_linear(g), graph::srgb_to_linear(b), a]
            } else {
                [r, g, b, a]
            }
        })
        .collect();
    Field { ty: Type::Vec4, width, height, data: data.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_output_is_a_shared_file_and_a_part() {
        let text = r##"
[generators.rock.nodes]
texel = { op = "sample", texture = "albedo", uv = "uv" }
[generators.rock.outputs.albedo]
size = 8
value = { op = "vec3", x = "uv.x", y = 0.5, z = 0.25 }
[generators.rock.outputs.material]
op = "material"
domain = "mesh"
color = "texel.rgb"
[generators.rock.outputs.mesh]
value = { op = "cube", size = 1.0 }
"##;
        let cx = CompileContext::detached();
        let built = build(text, &cx).unwrap();
        let kinds: Vec<(String, &str)> = built.iter().map(|b| (b.part.to_string(), b.kind)).collect();
        assert_eq!(kinds, [("#rock.albedo".into(), "texture"), ("#rock.mesh".into(), "mesh"), ("#rock.material".into(), "material")]);
        let shared = cx.finish().shared;
        let material = shared.iter().find(|(p, _)| p.starts_with(MATERIALS)).unwrap();
        let material = std::str::from_utf8(&material.1).unwrap();
        let texture = &built[0].path;
        let bound = texture.trim_end_matches(".ktx2");
        assert!(material.contains(bound), "the material binds the baked albedo: {material}");
        assert!(shared.iter().any(|(p, _)| p == texture));
        assert!(shared.iter().any(|(p, _)| p.starts_with("@shaders/")));

        let redirect = GeneratorImporter::compile(text.as_bytes(), &GeneratorParams::default()).unwrap();
        assert_eq!(super::super::redirect(&redirect, Some("rock.mesh")).unwrap().as_deref(), Some(built[1].path.as_str()));
        let (front, ()) = GeneratorImporter::load(&redirect, &LoadContext::default()).unwrap();
        assert_eq!(front.outputs.len(), 3);
    }

    /// A terrain's material lists its layers' baked textures; what's wrong with one is said.
    #[test]
    fn a_terrains_material_has_layers() {
        let text = r##"
[generators.land.nodes]
ground = { op = "engine:functions/layers" }
[generators.land.outputs]
grass = { op = "vec3", x = "uv.x", y = 0.5, z = 0.25 }
bumps = { op = "vec3", x = 0.5, y = 0.5, z = 1.0 }
[generators.land.outputs.material]
op = "material"
domain = "terrain"
color = "ground.color"
[[generators.land.layers]]
name = "grass"
color = "grass"
normal = "bumps"
[[generators.land.layers]]
name = "rock"
color = "rock.png"
scale = 2.5
"##;
        let cx = CompileContext::detached();
        let built = build(text, &cx).unwrap();
        let shared = cx.finish().shared;
        let material = shared.iter().find(|(p, _)| p.starts_with(MATERIALS)).unwrap();
        let file: toml::Table = std::str::from_utf8(&material.1).unwrap().parse().unwrap();
        let layers = file["layers"].as_array().unwrap();
        let of = |i: usize, key: &str| layers[i].get(key).and_then(toml::Value::as_str);
        let baked = |part: &str| built.iter().find(|b| b.part.to_string() == part).map(|b| b.path.trim_end_matches(".ktx2"));
        assert_eq!((of(0, "name"), of(0, "color"), of(0, "normal")), (Some("grass"), baked("#land.grass"), baked("#land.bumps")));
        assert_eq!((of(1, "name"), of(1, "color"), of(1, "normal")), (Some("rock"), Some("rock.png"), None));
        assert_eq!(layers[1]["scale"].as_float(), Some(2.5));

        let refused = |from: &str, to: &str, why: &str| {
            assert!(text.contains(from));
            let said = format!("{:?}", build(&text.replace(from, to), &CompileContext::detached()).err());
            assert!(said.contains(why), "{from} → {to}: {said}");
        };
        refused("color = \"grass\"", "color = \"gras\"", "makes no `gras`");
        refused("color = \"grass\"", "color = \"material\"", "not a texture");
        refused("name = \"rock\"", "name = \"grass\"", "two layers are named");
        refused("domain = \"terrain\"", "domain = \"mesh\"", "domain");
    }

    #[test]
    fn one_output_is_built_on_demand_with_values() {
        let text = r##"
[generators.a.parameters]
level = { type = "f32", default = 0.25 }
[generators.a.outputs.grey]
size = 4
srgb = false
value = "level"
[generators.b.nodes]
texel = { op = "sample", texture = "#a.grey", uv = "uv" }
[generators.b.outputs.material]
op = "material"
domain = "mesh"
color = "texel.rgb"
[generators.b.outputs.ball]
value = { op = "sphere", radius = 0.5 }
"##;
        let values = vec![("level".to_owned(), Constant::F32(1.0))];
        let mut build = GeneratorBuild::new(text, CompileContext::detached(), values).unwrap();
        let kinds: Vec<_> = build.outputs().into_iter().map(|(p, k)| (p.to_string(), k)).collect();
        assert_eq!(kinds, [("#a.grey".into(), "texture"), ("#b.ball".into(), "mesh"), ("#b.material".into(), "material")]);
        // The material: what it reads baked (with the value), its default bound.
        let Split::Material(graph) = build.made(&Part::here("b", "material")).unwrap() else { panic!("a material") };
        let default = graph.parameters.iter().find(|p| p.ty == Type::Texture).map(|p| p.default.clone());
        let Some(ParamDefault::Texture(Some(bound))) = default else { panic!("{default:?}") };
        assert!(bound.starts_with("@textures/"), "{bound}");
        let shared = build.shared();
        let (_, bytes) = shared.iter().find(|(p, _)| p.starts_with(&bound)).expect("baked and shared");
        assert_eq!(ktx::read(bytes).unwrap().levels[0][0], 255, "the value given, not the default");
        assert!(matches!(build.made(&Part::here("b", "ball")).unwrap(), Split::Mesh(_)));
        assert!(build.build(&Part::here("b", "nope")).is_err());
        assert!(build.output(&Part::here("a", "grey")).is_some());
    }

    /// `rock.texture.toml` alone is what it makes, read by another file's
    /// texture and loaded; when it makes two, one has to be named.
    #[test]
    fn a_file_making_one_asset_is_that_asset() {
        use crate::import::TextureImporter;
        let root = std::env::temp_dir().join(format!("okami-only-output-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let grey = "[generators.a.outputs.grey]\nsize = 4\nsrgb = false\nvalue = 1.0\n";
        let reads = "[generators.b.parameters]\nimage = { type = \"texture\", default = \"grey.texture.toml\" }\n\
                     [generators.b.nodes]\ntexel = { op = \"sample\", texture = \"image\", uv = \"uv\" }\n\
                     [generators.b.outputs.same]\nsize = 4\nsrgb = false\nvalue = \"texel.r\"\n";
        std::fs::write(root.join("grey.texture.toml"), grey).unwrap();
        std::fs::write(root.join("same.texture.toml"), reads).unwrap();
        let cx = LoadContext::default();
        let load = |path: &str| crate::import::load_file::<TextureImporter>(&root, path, &cx);
        for path in ["grey.texture.toml", "grey.texture.toml#a.grey", "same.texture.toml"] {
            let (_, data) = load(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert_eq!(data.levels[0][0], 255, "{path}");
        }
        let two = grey.to_owned() + "[generators.a.outputs.dark]\nsize = 4\nvalue = 0.0\n";
        std::fs::write(root.join("grey.texture.toml"), two).unwrap();
        for path in ["grey.texture.toml", "same.texture.toml"] {
            let why = load(path).unwrap_err().to_string();
            assert!(why.contains("makes several"), "{path}: {why}");
        }
        std::fs::remove_dir_all(&root).ok();

        assert_eq!(GeneratorFile::named_kind("a/Player.Mesh.toml"), Some("mesh"));
        assert_eq!(GeneratorFile::named_kind("rock.gen.toml"), None);
        assert_eq!(GeneratorFile::named_kind("mesh.toml"), None, "a folder's settings, if anything");
        assert!(GeneratorFile::is_library("rock.gen.toml") && !GeneratorFile::is_library("a.scene.toml"));
    }

    #[test]
    fn a_texture_reads_another_as_its_texels() {
        let text = r##"
[generators.a.outputs.grey]
size = 4
srgb = false
value = 0.5
[generators.b.nodes]
texel = { op = "sample", texture = "#a.grey", uv = "uv" }
[generators.b.outputs.twice]
size = 4
srgb = false
value = { op = "mul", a = "texel.r", b = 2.0 }
"##;
        let cx = CompileContext::detached();
        let built = build(text, &cx).unwrap();
        let shared = cx.finish().shared;
        let twice = &shared.iter().find(|(p, _)| *p == built[1].path).unwrap().1;
        let Rgba8 { levels, .. } = ktx::read(twice).unwrap();
        // 0.5 stored as 128, read back as 128/255, doubled: 255 (clamped 1.0 → 255 or 0.5·2 rounding).
        assert!(levels[0][0] >= 254, "{}", levels[0][0]);
    }
}
