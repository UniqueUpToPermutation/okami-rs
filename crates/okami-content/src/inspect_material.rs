//! A generator file's output or a function described for its inspector
//! (docs/design/materials.md §9, docs/design/scene-generators.md):
//! [`inspect_generator`] reads a generator file and its functions, splits
//! out the graph making one output, compiles (a material) or plans (a
//! texture) it, and describes all of it as a [`MaterialInspection`];
//! [`inspect_function`] does the same for a function file, short of
//! compiling (a function compiles only inside a material). [`inspect`]
//! picks by the file's name (`okami-content-builder --inspect` prints it as
//! JSON).
//!
//! Both carry the blocks compiling the file builds (its compile
//! workstream, snapshotted as an `EngineGraph`), each node of the graph
//! naming its block (docs/design/material-blocks.md §3).
//!
//! It never fails: whatever can't be read or compiled becomes an error in
//! the inspection, next to whatever could be. The inspector is most useful
//! exactly when a material is broken.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

use okami_asset::{
    graph::{
        self, Base, CompiledMaterial, Constant, Field, FunctionGraph, GeneratorError, GeneratorFile, Split, FunctionGraphs, FunctionSource, Graph, GraphError,
        Input, InputDefault, Instr, InstrKind, Library, MaterialGraph, Node, OUT, Operand, ParamDefault, Per, Ref,
        Stage, StageGraph, Type, Typed, Variable, check_function_partly, check_material_partly, operand_text, ops, output_stage,
    },
    import::{CompileContext, material::SHADERS, texture::picture_field},
};
use okami_protocol::material::{
    CompiledInspection, InspectedComment, InspectedEffect, InspectedFunction, InspectedGeneratorOutput, InspectedGraph, InspectedNode, InspectedOutput, InspectedSource, InspectedVariable,
    InspectedTrack, InspectedParameter, InspectedPort, InspectedSlot, InspectedTexture, InspectedValue, InspectionError,
    MaterialInspection, PortSource,
};

use crate::manifest::Manifest;

/// Describe the function or generator output at `path` (relative to
/// `content`, `/` separated): a `.function.toml` is a function, anything
/// else a generator file's output. `out`: see [`inspect_generator`].
pub fn inspect(content: &Path, out: &Path, path: &str) -> MaterialInspection {
    if path.to_ascii_lowercase().ends_with(graph::EXTENSION) {
        inspect_function(content, path)
    } else {
        inspect_generator(content, out, path)
    }
}

/// Describe the function at `path` (`functions/rim.function.toml`,
/// relative to `content`): its signature, its graph (typed when it
/// checks), the functions it calls, and every error.
pub fn inspect_function(content: &Path, path: &str) -> MaterialInspection {
    let mut inspection = MaterialInspection { path: path.to_owned(), ..Default::default() };
    let call = path[..path.len() - graph::EXTENSION.len()].to_owned();
    let mut signature = InspectedFunction { path: call, ..Default::default() };
    let file = path.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(err) => {
            inspection.errors.push(error(format!("can't read {}: {err}", file.display())));
            inspection.function = Some(signature);
            return inspection;
        }
    };
    let function = match FunctionGraph::parse(&text) {
        Ok(function) => function,
        Err(errors) => {
            inspection.errors.extend(errors.iter().map(inspection_error));
            inspection.function = Some(signature);
            return inspection;
        }
    };
    signature.inputs = function.inputs.iter().map(|i| (i.name.clone(), i.ty.name().to_owned())).collect();
    signature.outputs = function.outputs.iter().map(|(n, t)| (n.clone(), t.name().to_owned())).collect();
    inspection.parameters = function
        .inputs
        .iter()
        .map(|i| InspectedParameter {
            name: i.name.clone(),
            ty: i.ty.name().to_owned(),
            default: match &i.default {
                Some(InputDefault::Value(constant)) => constant.to_string(),
                Some(InputDefault::Stage(name)) => name.clone(),
                None => String::new(),
            },
            value: match &i.default {
                Some(InputDefault::Value(constant)) => Some(value(constant)),
                _ => None,
            },
            per: "input".to_owned(),
            sharp: false,
        })
        .collect();
    let library = Library::new(graph::Folder(content.to_path_buf()));
    let (typed, errors) = check_function_partly(&function, &library);
    inspection.errors.extend(errors.iter().map(inspection_error));
    let names = function.inputs.iter().map(|i| i.name.clone()).collect();
    let mut graph = described(&function.graph, &Describe { typed: &typed, names, functions: &library }, "");
    graph.layout = function.layout.clone();
    graph.comments = function.comments.iter().map(comment).collect();
    inspection.blocks = blocks(graph::function_blocks(&function, &library), &name_of(path), &mut graph, &mut inspection.errors, "");
    inspection.graph = Some(graph);
    inspection.functions = functions(&function.graph, &library);
    inspection.function = Some(signature);
    inspection
}

/// Describe output `#<generator>.<output>` of the generator file at
/// `path` (relative to `content`, `/` separated; `scenes/main.gen.toml#blob.material`;
/// no output named, or one it doesn't make: its main one, else its first), with every output
/// the file makes: the graph making it (only the nodes it reads), typed; a
/// material's compile (its blocks and shader), a texture's bake (its
/// blocks); a mesh's generator as written. `out` is the build's output
/// folder: its manifest says which other files share a material's shader,
/// as of the last build.
pub fn inspect_generator(content: &Path, out: &Path, path: &str) -> MaterialInspection {
    let (file, asked) = match path.split_once('#') {
        Some((file, output)) => (file, Some(output)),
        None => (path, None),
    };
    let mut inspection = MaterialInspection { path: file.to_owned(), ..Default::default() };
    let full = file.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
    let text = match std::fs::read_to_string(&full) {
        Ok(text) => text,
        Err(err) => {
            inspection.errors.push(error(format!("can't read {}: {err}", full.display())));
            return inspection;
        }
    };
    let parsed = match GeneratorFile::parse(&text) {
        Ok(parsed) => parsed,
        Err(errors) => {
            inspection.errors.extend(errors.iter().map(generator_error));
            return inspection;
        }
    };
    inspection.outputs = parsed
        .generators
        .iter()
        .flat_map(|g| {
            g.outputs.iter().map(|o| InspectedGeneratorOutput {
                name: format!("{}.{}", g.name, o.name),
                kind: o.kind.name().to_owned(),
            })
        })
        .collect();
    let main = parsed.main_output().map(|part| format!("{}.{}", part.generator, part.output));
    let shown = asked
        .and_then(|asked| inspection.outputs.iter().find(|o| o.name == asked))
        .or_else(|| inspection.outputs.iter().find(|o| Some(&o.name) == main.as_ref()))
        .or(inspection.outputs.first())
        .cloned();
    let Some(shown) = shown else {
        inspection.errors.push(error("it makes nothing: no generator has an output".into()));
        return inspection;
    };
    (inspection.output, inspection.kind) = (shown.name.clone(), shown.kind.clone());
    let (name, output) = shown.name.split_once('.').expect("named <generator>.<output>");
    let generator = parsed.generator(name).expect("one of its outputs");
    let library = Library::new(graph::Folder(content.to_path_buf()));
    // The file's and this generator's problems (another's aren't this
    // output's); what didn't split, its graph as written.
    let (split, errors) = parsed.split_partly(&library);
    let here: Vec<_> = errors.iter().filter(|e| e.generator.as_deref().is_none_or(|g| g == name)).collect();
    inspection.errors.extend(here.iter().map(|e| generator_error(e)));
    let made = split
        .into_iter()
        .find(|o| o.part.generator == name && o.part.output == output)
        .filter(|_| here.is_empty())
        .map(|o| o.made);
    let shown_output = generator.output(output).expect("one of its outputs");
    let nodes = generator.reads(shown_output);
    let comments = comments_on(&generator.comments, &nodes, output);
    match made {
        Some(Split::Material(mut graph) | Split::Texture(mut graph) | Split::Mesh(mut graph) | Split::Brushes(mut graph) | Split::Prefab(mut graph)) => {
            graph.layout = generator.layout.clone();
            graph.comments = comments;
            describe_graph(&mut inspection, &graph, &library, content, out, name);
        }
        // No graph: its functions' settings, and what's wrong with them.
        Some(Split::Particles { graph, particles, .. }) => {
            inspection.domain = graph.domain.name().to_owned();
            inspection.parameters = graph.parameters.iter().map(parameter).collect();
            let folder = graph::Folder(content.to_path_buf());
            let tracks = graph::particle_tracks(&particles, &folder).into_iter();
            inspection.tracks = tracks.map(|t| InspectedTrack { name: t.name, ty: t.ty.to_string(), keys: t.default }).collect();
            if let Err(errors) = graph::compile_particles(&particles, &graph.parameters, &folder) {
                inspection.errors.extend(errors.iter().map(inspection_error));
            }
            inspection.functions = particle_functions(&particles, content);
            inspection.effect = Some(InspectedEffect { start: particles.start, update: particles.update });
            let mut nothing = InspectedGraph { layout: generator.layout.clone(), ..Default::default() };
            nothing.comments = comments.iter().map(comment).collect();
            inspection.graph = Some(nothing);
        }
        // A graph that didn't split: the nodes it reads as written (not
        // its generator's other outputs'), typed as far as they check.
        None => {
            let read = generator.names_read(shown_output);
            let parameters: Vec<_> = generator.parameters.iter().filter(|p| read.contains(&p.name)).cloned().collect();
            let graph = Graph {
                nodes: generator.graph.nodes.iter().filter(|n| nodes.contains(&n.id)).cloned().collect(),
                output: shown_output.inputs.clone(),
            };
            let as_written = MaterialGraph {
                domain: graph::Domain::Texture,
                blend: okami_asset::BlendMode::default(),
                double_sided: false,
                texture: generator.texture,
                texture_outputs: Default::default(),
                parameters,
                graph,
                layout: Vec::new(),
                comments: Vec::new(),
                layers: Vec::new(),
            };
            let (typed, _) = check_material_partly(&as_written, &library);
            let names = as_written.parameters.iter().map(|p| p.name.clone()).collect();
            let mut graph = described(&as_written.graph, &Describe { typed: &typed, names, functions: &library }, "");
            graph.layout = generator.layout.clone();
            graph.comments = comments.iter().map(comment).collect();
            inspection.parameters = as_written.parameters.iter().map(parameter).collect();
            inspection.functions = functions(&as_written.graph, &library);
            inspection.graph = Some(graph);
        }
    }
    inspection
}

/// Every name `graph`'s nodes (and their bodies) and outputs read.
fn names_in(graph: &Graph) -> BTreeSet<String> {
    fn walk(graph: &Graph, into: &mut BTreeSet<String>) {
        let inputs = graph.nodes.iter().flat_map(|n| &n.inputs).chain(&graph.output);
        for (_, input) in inputs {
            if let Input::Ref(r) = input {
                into.insert(r.base.clone());
            }
        }
        for body in graph.nodes.iter().filter_map(|n| n.body.as_ref()) {
            walk(body, into);
        }
    }
    let mut names = BTreeSet::new();
    walk(graph, &mut names);
    names
}

/// The comments of a generator that belong to output `output`'s graph,
/// which reads `nodes`: free ones, on those nodes, and on the output
/// (`output.<output>`, as the graph names it, `output`). Not another
/// output's.
fn comments_on(comments: &[graph::Comment], nodes: &BTreeSet<String>, output: &str) -> Vec<graph::Comment> {
    let own = format!("output.{output}");
    comments
        .iter()
        .filter_map(|c| {
            let node = match c.node.as_deref() {
                None => None,
                Some(node) if nodes.contains(node) => Some(node.to_owned()),
                Some(node) if node == own || node.starts_with(&format!("{own}.")) => Some("output".to_owned()),
                Some(_) => return None,
            };
            Some(graph::Comment { node, ..c.clone() })
        })
        .collect()
}

/// A generator file's problem, as the inspector shows one.
fn generator_error(err: &GeneratorError) -> InspectionError {
    inspection_error(&err.error)
}

/// The material, texture or mesh graph `material` (an output's, split out
/// of generator `name`) described into `inspection`: its settings,
/// parameters, typed graph, functions, its blocks (a texture's bake, a
/// mesh's build, a material's compile) and a material's shader.
fn describe_graph(
    inspection: &mut MaterialInspection,
    material: &MaterialGraph,
    library: &Library<graph::Folder>,
    content: &Path,
    out: &Path,
    name: &str,
) {
    inspection.domain = material.domain.name().to_owned();
    inspection.blend = blend_name(material);
    inspection.double_sided = material.double_sided;
    // Its generator's parameters that this graph reads (the others are
    // other outputs').
    let read = names_in(&material.graph);
    inspection.parameters = material.parameters.iter().filter(|p| read.contains(&p.name)).map(parameter).collect();

    // Types, as far as it checks (the errors come from compiling, below).
    let (typed, _) = check_material_partly(material, library);
    let names = material.parameters.iter().map(|p| p.name.clone()).collect();
    let mut authored = described(&material.graph, &Describe { typed: &typed, names, functions: library }, "");
    // Where each node runs: a shader's stages (a mesh or a prefab is built
    // once, a brush set cut once: none).
    let built = material.domain.is_geometry() || material.domain.is_brushes() || material.domain.is_prefab();
    let placed = if built { Vec::new() } else { placement(material) };
    for node in &mut authored.nodes {
        node.stages = placed.iter().filter(|(id, _)| *id == node.id).map(|(_, s)| s.name().to_owned()).collect();
        node.position = material.layout.iter().find(|(id, _)| *id == node.id).map(|(_, at)| *at);
    }
    authored.layout = material.layout.clone();
    authored.comments = material.comments.iter().map(comment).collect();
    if material.domain.is_geometry() || material.domain.is_prefab() {
        // A mesh or prefab isn't compiled: it's planned, and its blocks are the
        // build's (a block per node), or the checking ones when it doesn't
        // plan.
        let scenes = |path: Option<&str>| {
            let bytes = CompileContext::new(content).read(path.unwrap_or(&inspection.path)).map_err(|err| err.to_string())?;
            graph::Entities::of_scene(&String::from_utf8_lossy(&bytes), path)
        };
        match graph::plan_mesh(material, library, &[], &scenes) {
            Ok(plan) => {
                inspection.blocks = blocks(plan.workstream(), name, &mut authored, &mut inspection.errors, BUILD_NODES);
            }
            Err(errors) => {
                inspection.errors.extend(errors.iter().map(inspection_error));
                inspection.blocks = blocks(graph::material_blocks(material, library), name, &mut authored, &mut inspection.errors, "");
            }
        }
        inspection.graph = Some(authored);
        inspection.functions = functions(&material.graph, library);
        return;
    }
    if material.domain.is_texture() {
        // A texture isn't compiled: it's planned, and its blocks are the
        // bake's (a block per node, making its texture), or the checking
        // ones when it doesn't plan. (Another output it reads stands in as
        // one white texel here: the blocks are what's shown.)
        let pictures = |picture: &str| {
            if picture.contains('#') || GeneratorFile::is_library(picture) {
                return Ok(Field { ty: Type::Vec4, width: 1, height: 1, data: [1.0; 4].into() });
            }
            let file = picture.split('/').fold(content.to_path_buf(), |dir, part| dir.join(part));
            std::fs::read(&file).map_err(|err| format!("can't read {}: {err}", file.display())).and_then(|b| picture_field(&b))
        };
        match graph::plan_bake(material, library, &[], &pictures) {
            Ok(plan) => {
                inspection.blocks = blocks(plan.workstream(), name, &mut authored, &mut inspection.errors, BAKE_NODES);
            }
            Err(errors) => {
                inspection.errors.extend(errors.iter().map(inspection_error));
                inspection.blocks = blocks(graph::material_blocks(material, library), name, &mut authored, &mut inspection.errors, "");
            }
        }
        inspection.graph = Some(authored);
        inspection.functions = functions(&material.graph, library);
        return;
    }
    inspection.blocks = blocks(graph::material_blocks(material, library), name, &mut authored, &mut inspection.errors, "");
    inspection.graph = Some(authored);
    inspection.functions = functions(&material.graph, library);
    if material.domain.is_brushes() {
        // A brush set isn't compiled: it's built into a list of brushes
        // (`okami_asset::import::build_brushes`), never a shader.
        return;
    }

    match graph::compile_material(material, library) {
        Ok(compiled) => inspection.compiled = Some(compiled_inspection(&compiled, out, &inspection.path)),
        Err(errors) => inspection.errors.extend(errors.iter().map(inspection_error)),
    }
}

/// A file's name without its folder and extensions (`rim` for
/// `functions/rim.function.toml`): its compile workstream's label.
fn name_of(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.split('.').next().unwrap_or(file).to_owned()
}

/// The compile workstream `built` as the inspector's blocks (a snapshot of
/// an engine holding just it), and each of `graph`'s nodes (a body's too)
/// given the id of its block, found by path: a node's block is labelled
/// with its id, inside its `for_each`'s (`sum/glow`).
/// Where a texture's node blocks are in its bake workstream: under
/// the Parallel phase, labelled `bake`.
const BAKE_NODES: &str = "bake/";

/// Where a mesh's node blocks are in its build workstream: under the
/// Parallel phase, labelled `build`.
const BUILD_NODES: &str = "build/";

/// `built`'s blocks as an engine graph labelled `label`, each node of
/// `graph` told its block (at `prefix` + its id).
fn blocks(
    built: Result<okami_block::Workstream, String>,
    label: &str,
    graph: &mut InspectedGraph,
    errors: &mut Vec<InspectionError>,
    prefix: &str,
) -> Option<okami_protocol::EngineGraph> {
    let ws = match built {
        Ok(ws) => ws,
        Err(message) => {
            errors.push(error(format!("couldn't build the graph's blocks: {message}")));
            return None;
        }
    };
    let mut engine = okami_block::Engine::new();
    engine.add(label, ws);
    let snapshot = okami_vscode::graph(&engine.snapshot());
    let by_path: HashMap<&str, &str> = snapshot
        .workstreams
        .iter()
        .flat_map(|w| &w.blocks)
        .map(|b| (b.path.as_str(), b.id.as_str()))
        .collect();
    fn link(graph: &mut InspectedGraph, by_path: &HashMap<&str, &str>, prefix: &str) {
        for node in &mut graph.nodes {
            let path = format!("{prefix}{}", node.id);
            if let Some(id) = by_path.get(path.as_str()) {
                node.block = (*id).to_owned();
            }
            if let Some(body) = &mut node.body {
                link(body, by_path, &format!("{path}/"));
            }
        }
    }
    link(graph, &by_path, prefix);
    Some(snapshot)
}

fn comment(c: &graph::Comment) -> InspectedComment {
    InspectedComment { id: c.id.clone(), text: c.text.clone(), node: c.node.clone() }
}

fn error(message: String) -> InspectionError {
    InspectionError { node: None, input: None, message }
}

fn inspection_error(err: &GraphError) -> InspectionError {
    InspectionError { node: err.node.clone(), input: err.input.clone(), message: err.message.clone() }
}

/// How it's blended (`""` for a texture: it isn't drawn).
fn blend_name(material: &MaterialGraph) -> String {
    if material.domain.has_free_outputs() || material.domain.is_particles() {
        return String::new();
    }
    match material.blend {
        okami_asset::BlendMode::Opaque => "opaque",
        okami_asset::BlendMode::Alpha | okami_asset::BlendMode::AlphaDepth => "alpha",
        okami_asset::BlendMode::Additive => "additive",
    }
    .to_owned()
}

fn parameter(p: &graph::Parameter) -> InspectedParameter {
    InspectedParameter {
        name: p.name.clone(),
        ty: p.ty.name().to_owned(),
        default: match &p.default {
            ParamDefault::Value(value) => value.to_string(),
            ParamDefault::Texture(path) => path.clone().unwrap_or_default(),
        },
        value: match &p.default {
            ParamDefault::Value(constant) => Some(value(constant)),
            ParamDefault::Texture(_) => None,
        },
        per: match p.per {
            Per::Material => "material",
            Per::Instance => "instance",
        }
        .to_owned(),
        sharp: p.filter == okami_asset::TextureFilter::Nearest,
    }
}

/// What describing an authored graph needs: its types (as far as it
/// checks), the names that aren't nodes (a material's parameters, a
/// function's inputs), and the functions it calls (their signatures).
struct Describe<'a> {
    typed: &'a Typed,
    names: Vec<String>,
    functions: &'a dyn FunctionGraphs,
}

/// A constant as numbers (a `bool` is 0 or 1).
fn value(constant: &Constant) -> InspectedValue {
    let values = match constant {
        Constant::Bool(b) => vec![if *b { 1.0 } else { 0.0 }],
        other => other.floats(),
    };
    InspectedValue { ty: constant.ty().name().to_owned(), values }
}

/// An authored graph, described. `prefix` scopes body nodes for their
/// types (`direct/`).
fn described(graph: &Graph, cx: &Describe<'_>, prefix: &str) -> InspectedGraph {
    described_in(graph, cx, prefix, &[])
}

/// A node's outputs, typed where known: a built-in op's one (`out`), a
/// function's each (from its signature if the graph didn't check).
fn node_outputs(node: &Node, key: &str, cx: &Describe<'_>) -> Vec<InspectedOutput> {
    if let Some(outputs) = cx.typed.outputs(key) {
        return outputs.iter().map(|(n, t)| InspectedOutput { name: n.clone(), ty: t.name().to_owned() }).collect();
    }
    if node.calls_function()
        && let Ok(function) = cx.functions.function(&node.op)
    {
        return function
            .outputs
            .iter()
            .map(|(n, t)| InspectedOutput { name: n.clone(), ty: t.name().to_owned() })
            .collect();
    }
    vec![InspectedOutput { name: OUT.to_owned(), ty: String::new() }]
}

/// `outer`: the graphs around a body, which its references may name.
fn described_in(graph: &Graph, cx: &Describe<'_>, prefix: &str, outer: &[&Graph]) -> InspectedGraph {
    let mut scopes: Vec<&Graph> = vec![graph];
    scopes.extend_from_slice(outer);
    let in_body = !prefix.is_empty();
    // Where a reference leads: a node of this graph (and which output), a
    // node around the body, a parameter or input, or the stage.
    let source = |r: &Ref| -> PortSource {
        if let Some(node) = graph.node(&r.base) {
            let outputs = node_outputs(node, &format!("{prefix}{}", node.id), cx);
            let mut path = r.path.clone();
            let output = match path.first().and_then(|p| outputs.iter().find(|o| o.name == *p)) {
                Some(named) => {
                    path.remove(0);
                    named.name.clone()
                }
                None => outputs.first().map(|o| o.name.clone()).unwrap_or_else(|| OUT.to_owned()),
            };
            return PortSource::Node { node: node.id.clone(), output, path };
        }
        if outer.iter().any(|g| g.node(&r.base).is_some()) {
            return PortSource::Outer { node: r.base.clone(), path: r.path.clone() };
        }
        if in_body && (r.base == "item" || r.base == "acc") {
            let ty = if r.base == "item" { Type::Light.name().to_owned() } else { String::new() };
            return PortSource::Stage { name: r.base.clone(), path: r.path.clone(), ty };
        }
        if cx.names.contains(&r.base) {
            return PortSource::Parameter { name: r.base.clone(), path: r.path.clone() };
        }
        let ty = match r.base.as_str() {
            "lights" => Some(Type::Lights),
            stage => ops::stage_input(stage),
        };
        PortSource::Stage {
            name: r.base.clone(),
            path: r.path.clone(),
            ty: ty.map(|t| t.name().to_owned()).unwrap_or_default(),
        }
    };
    let port = |key: &str, name: &str, input: &Input| {
        let ty = cx.typed.input(key, name).map(|t| t.name().to_owned()).unwrap_or_default();
        let (text, from) = match input {
            Input::Constant(c) => (c.to_string(), PortSource::Constant { value: value(c) }),
            Input::Ref(r) => (r.to_string(), source(r)),
        };
        InspectedPort { name: name.to_owned(), ty, source: text, from: Some(from) }
    };
    let nodes = graph
        .nodes
        .iter()
        .map(|node| {
            let key = format!("{prefix}{}", node.id);
            let mut inputs: Vec<InspectedPort> = Vec::new();
            // In the op's (or the function's) order, then any it doesn't
            // know (an error says so).
            let declared: Vec<(String, Option<String>, String)> = if node.calls_function() {
                cx.functions
                    .function(&node.op)
                    .map(|f| {
                        f.inputs
                            .iter()
                            .map(|i| {
                                let default = match &i.default {
                                    Some(InputDefault::Value(c)) => format!("default {c}"),
                                    Some(InputDefault::Stage(s)) => format!("default {s}"),
                                    None => "missing".to_owned(),
                                };
                                (i.name.clone(), Some(default), i.ty.name().to_owned())
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                // An input with a default (a mesh primitive's `rings`) says
                // it, as a function's does.
                ops::builtin(&node.op)
                    .map(|op| {
                        op.inputs
                            .iter()
                            .map(|n| match op.default_of(n) {
                                Some(v) => ((*n).to_owned(), Some(format!("default {}", Constant::F32(v))), Type::F32.name().to_owned()),
                                None => ((*n).to_owned(), None, String::new()),
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            };
            // What's written on it beside them (an entity's name and
            // components; a tileset's tiles have a view of their own).
            for (name, setting) in &node.settings {
                let source = match setting {
                    toml::Value::String(text) => text.clone(),
                    toml::Value::Table(t) if name == "components" => t.keys().cloned().collect::<Vec<_>>().join(", "),
                    _ => continue,
                };
                inputs.push(InspectedPort { name: name.clone(), ty: String::new(), source, from: None });
            }
            for (name, default, ty) in &declared {
                match node.input(name) {
                    Some(input) => inputs.push(port(&key, name, input)),
                    None => inputs.push(InspectedPort {
                        name: name.clone(),
                        ty: ty.clone(),
                        source: default.clone().unwrap_or_else(|| "missing".to_owned()),
                        from: None,
                    }),
                }
            }
            for (name, input) in &node.inputs {
                if !declared.iter().any(|(n, _, _)| n == name) {
                    inputs.push(port(&key, name, input));
                }
            }
            InspectedNode {
                doc: ops::builtin(&node.op).map(|op| op.doc.to_owned()).unwrap_or_default(),
                outputs: node_outputs(node, &key, cx),
                inputs,
                body: node.body.as_ref().map(|body| Box::new(described_in(body, cx, &format!("{key}/"), &scopes))),
                id: node.id.clone(),
                op: node.op.clone(),
                stages: Vec::new(),
                position: None,
                block: String::new(),
            }
        })
        .collect();
    // A graph's outputs are node `output`'s inputs; a body's `acc` is its
    // `for_each`'s.
    let outputs = graph
        .output
        .iter()
        .map(|(name, input)| {
            let key = format!("{prefix}output");
            let mut described = port(&key, name, input);
            if described.ty.is_empty() && in_body {
                described.ty =
                    cx.typed.input(prefix.trim_end_matches('/'), name).map(|t| t.name().to_owned()).unwrap_or_default();
            }
            described
        })
        .collect();
    InspectedGraph { nodes, outputs, layout: Vec::new(), comments: Vec::new() }
}

/// The stages each top-level node of the material runs in, as written: a
/// node feeds a vertex output (`offset`, `normal`) or an `interpolate`
/// runs per vertex; one feeding anything else runs per pixel. A node can
/// do both (the compiler then computes it in each). `(id, stage)` pairs.
fn placement(material: &MaterialGraph) -> Vec<(String, Stage)> {
    fn mark(graph: &Graph, input: &Input, stage: Stage, placed: &mut Vec<(String, Stage)>) {
        let Input::Ref(r) = input else { return };
        let Some(node) = graph.node(&r.base) else { return };
        if placed.iter().any(|(id, s)| *id == node.id && *s == stage) {
            return;
        }
        placed.push((node.id.clone(), stage));
        let inner = if node.op == "interpolate" { Stage::Vertex } else { stage };
        for (_, input) in &node.inputs {
            mark(graph, input, inner, placed);
        }
        // A body's references to the graph around it.
        if let Some(body) = &node.body {
            for input in body.nodes.iter().flat_map(|n| n.inputs.iter().map(|(_, i)| i)) {
                mark(graph, input, inner, placed);
            }
        }
    }
    let has_vertex = graph::has_vertex_stage(material.domain);
    let mut placed = Vec::new();
    for (name, input) in &material.graph.output {
        let stage = if has_vertex { output_stage(name) } else { Stage::Fragment };
        mark(&material.graph, input, stage, &mut placed);
    }
    placed
}

/// Every function `graph` calls, directly or not, each once, in the order
/// first met; and its built-in ops that are a Rust function of okami's.
fn functions<S: FunctionSource>(graph: &Graph, library: &Library<S>) -> Vec<InspectedFunction> {
    fn calls(graph: &Graph, into: &mut Vec<String>) {
        for node in &graph.nodes {
            if (node.calls_function() || graph::op_source(&node.op).is_some()) && !into.contains(&node.op) {
                into.push(node.op.clone());
            }
            if let Some(body) = &node.body {
                calls(body, into);
            }
        }
    }
    let mut paths = Vec::new();
    calls(graph, &mut paths);
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    let mut next = 0;
    while next < paths.len() {
        let path = paths[next].clone();
        next += 1;
        if !seen.insert(path.clone()) {
            continue;
        }
        let mut function = InspectedFunction { path: path.clone(), ..Default::default() };
        if let Some((code, place)) = graph::op_source(&path) {
            function.code = Some(code);
            function.graph = Some(InspectedGraph::default());
            function.source = source(place);
            found.push(function);
            continue;
        }
        function.source = graph::function_place(&path).and_then(source);
        match library.function(&path) {
            Ok(graph_) => {
                function.inputs = graph_.inputs.iter().map(|i| (i.name.clone(), i.ty.name().to_owned())).collect();
                function.outputs = graph_.outputs.iter().map(|(n, t)| (n.clone(), t.name().to_owned())).collect();
                let (typed, _) = check_function_partly(&graph_, library);
                let names = graph_.inputs.iter().map(|i| i.name.clone()).collect();
                let cx = Describe { typed: &typed, names, functions: library };
                let mut described = described(&graph_.graph, &cx, "");
                // Its file's `[layout]`, so it's drawn as saved there.
                described.layout = graph_.layout.clone();
                described.comments = graph_.comments.iter().map(comment).collect();
                function.graph = Some(described);
                function.file = (!path.starts_with(graph::ENGINE)).then(|| format!("{path}{}", graph_.kind().extension()));
                if let Some(code) = &graph_.wgsl {
                    function.code = Some(code.source.clone());
                    function.variables = code.variables().into_iter().map(variable).collect();
                }
                calls(&graph_.graph, &mut paths);
            }
            Err(err) => function.error = Some(err),
        }
        found.push(function);
    }
    found
}

fn source(place: graph::SourcePlace) -> Option<InspectedSource> {
    place.is_there().then_some(InspectedSource { file: place.file, line: place.line })
}

/// The functions `particles` could use: the engine's, and every WGSL file of
/// the content folder that is one for particles; its own two, whatever's
/// wrong with them.
fn particle_functions(particles: &graph::ParticlesOutput, content: &Path) -> Vec<InspectedFunction> {
    fn files(dir: &Path, under: &str, into: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            if name.starts_with('.') {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                files(&entry.path(), &format!("{under}{name}/"), into);
            } else if let Some(stem) = name.strip_suffix(".wgsl") {
                into.push(format!("{under}{stem}"));
            }
        }
    }
    let mut paths: Vec<String> = graph::ENGINE_PARTICLE_FUNCTIONS.iter().map(|(path, _)| format!("engine:{path}")).collect();
    let mut own = Vec::new();
    files(content, "", &mut own);
    own.sort();
    paths.extend(own);
    let used = [&particles.start, &particles.update];
    paths.extend(used.into_iter().filter(|p| !paths.contains(p)).cloned().collect::<BTreeSet<_>>());
    let folder = graph::Folder(content.to_path_buf());
    let functions = paths.into_iter().map(|path| {
        let graph::ParticleCode { code, inputs, variables, error } = graph::particle_function(&path, &folder);
        InspectedFunction { path, inputs, code, variables: variables.into_iter().map(variable).collect(), error, ..Default::default() }
    });
    functions.filter(|f| f.error.is_none() || used.contains(&&f.path)).collect()
}

fn variable(v: Variable) -> InspectedVariable {
    InspectedVariable { id: v.id, start: v.start, end: v.end, repeats: v.repeats }
}

fn compiled_inspection(compiled: &CompiledMaterial, out: &Path, path: &str) -> CompiledInspection {
    let shader = format!("{SHADERS}/{}.shader", compiled.key);
    let manifest = Manifest::load(out);
    let shared_with = manifest
        .shared
        .iter()
        .filter(|(source, shared)| *source != path && shared.contains(&shader))
        .map(|(source, _)| source.clone())
        .collect();
    let types = CompiledTypes::new(compiled);
    let slot = |s: &graph::Slot| InspectedSlot {
        field: s.field.clone(),
        ty: s.ty.name().to_owned(),
        parameter: s.parameter.clone(),
        // `lit/power` → `lit.power`, as the file would write it.
        default_of: s.default_of.as_ref().map(|k| match k.rsplit_once('/') {
            Some((call, input)) => format!("{call}.{input}"),
            None => k.clone(),
        }),
        value: s.value.to_string(),
    };
    CompiledInspection {
        key: compiled.key.clone(),
        text: compiled.text.clone(),
        wgsl: compiled.wgsl.clone(),
        stages: compiled.stages().map(|(stage, g)| (stage.name().to_owned(), stage_graph(g, &types, &compiled.functions))).collect(),
        slots: compiled.uniforms.iter().chain(&compiled.instance).map(slot).collect(),
        textures: compiled
            .textures
            .iter()
            .enumerate()
            .map(|(n, t)| InspectedTexture {
                field: format!("texture{n}"),
                parameter: t.parameter.clone(),
                default: t.default.clone(),
            })
            .collect(),
        shared_with,
    }
}

/// A compiled stage as a graph: an instruction is a node (`v3`), its
/// arguments its inputs (named as the op names them).
fn stage_graph(stage: &StageGraph, types: &CompiledTypes, functions: &[std::sync::Arc<FunctionGraph>]) -> InspectedGraph {
    let mut graph = block(&stage.block, types, functions);
    graph.outputs = stage.outputs.iter().map(|(name, operand)| port(name, operand, types)).collect();
    graph
}

/// The types a compiled stage's values have, for its ports.
#[derive(Default)]
struct CompiledTypes {
    values: BTreeMap<u32, Type>,
    uniforms: Vec<Type>,
    instance: Vec<Type>,
    varyings: Vec<Type>,
    /// The outputs of what gives a struct (a WGSL function's call).
    outputs: BTreeMap<u32, Vec<(String, Type)>>,
}

impl CompiledTypes {
    fn new(compiled: &CompiledMaterial) -> Self {
        fn walk_calls(block: &[Instr], compiled: &CompiledMaterial, into: &mut BTreeMap<u32, Vec<(String, Type)>>) {
            for instr in block {
                match &instr.kind {
                    InstrKind::Op { .. } => {}
                    InstrKind::Call { function, .. } => {
                        let function = &compiled.functions[*function as usize];
                        if function.wgsl.as_ref().is_some_and(|w| w.returns_struct) {
                            into.insert(instr.id, function.outputs.clone());
                        }
                    }
                    InstrKind::ForEach { body, .. } => walk_calls(body, compiled, into),
                    InstrKind::Branch { then, otherwise, .. } => {
                        walk_calls(then, compiled, into);
                        walk_calls(otherwise, compiled, into);
                    }
                }
            }
        }
        fn walk(block: &[Instr], values: &mut BTreeMap<u32, Type>) {
            for instr in block {
                values.insert(instr.id, instr.ty);
                match &instr.kind {
                    InstrKind::Op { .. } | InstrKind::Call { .. } => {}
                    InstrKind::ForEach { body, .. } => walk(body, values),
                    InstrKind::Branch { then, otherwise, .. } => {
                        walk(then, values);
                        walk(otherwise, values);
                    }
                }
            }
        }
        let mut types = Self {
            uniforms: compiled.uniforms.iter().map(|s| s.ty).collect(),
            instance: compiled.instance.iter().map(|s| s.ty).collect(),
            varyings: compiled.varyings.clone(),
            ..Self::default()
        };
        for (_, stage) in compiled.stages() {
            walk(&stage.block, &mut types.values);
            walk_calls(&stage.block, compiled, &mut types.outputs);
        }
        types
    }

    fn of(&self, operand: &Operand) -> Option<Type> {
        let base = match &operand.base {
            Base::Value(n) | Base::Acc(n) => self.values.get(n).copied(),
            Base::Uniform(n) => self.uniforms.get(*n as usize).copied(),
            Base::Instance(n) => self.instance.get(*n as usize).copied(),
            Base::Texture(_) => Some(Type::Texture),
            Base::Stage(name) if name == "lights" => Some(Type::Lights),
            Base::Stage(name) => ops::stage_input(name),
            Base::Varying(k) => self.varyings.get(*k as usize).copied(),
            Base::Item(_) => Some(Type::Light),
            Base::Literal(c) => Some(c.ty()),
        }?;
        let mut path = operand.path.as_slice();
        let mut base = base;
        if let (Base::Value(n), Some((output, rest))) = (&operand.base, path.split_first())
            && let Some(outputs) = self.outputs.get(n)
        {
            base = outputs.iter().find(|(name, _)| name == output)?.1;
            path = rest;
        }
        path.iter().try_fold(base, |ty, part| match ty {
            Type::Light => ops::light_field(part),
            _ if ty.width().is_some() => Type::float(part.len()),
            _ => None,
        })
    }
}

fn port(name: &str, operand: &Operand, types: &CompiledTypes) -> InspectedPort {
    let path = operand.path.clone();
    // A stage input's or varying's own type (before its path).
    let own = Operand { base: operand.base.clone(), path: Vec::new() };
    let ty = types.of(&own).map(|t| t.name().to_owned()).unwrap_or_default();
    let from = match &operand.base {
        Base::Value(n) => {
            let mut path = path;
            let output = if types.outputs.contains_key(n) && !path.is_empty() { path.remove(0) } else { OUT.to_owned() };
            PortSource::Node { node: format!("v{n}"), output, path }
        }
        Base::Uniform(n) => PortSource::Parameter { name: format!("s{n}"), path },
        Base::Instance(n) => PortSource::Parameter { name: format!("i{n}"), path },
        Base::Texture(n) => PortSource::Parameter { name: format!("texture{n}"), path },
        Base::Stage(stage) => PortSource::Stage { name: stage.clone(), path, ty },
        Base::Varying(k) => PortSource::Stage { name: format!("var{k}"), path, ty },
        Base::Item(_) => PortSource::Stage { name: "item".to_owned(), path, ty },
        Base::Acc(_) => PortSource::Stage { name: "acc".to_owned(), path, ty },
        Base::Literal(c) => PortSource::Constant { value: value(c) },
    };
    InspectedPort {
        name: name.to_owned(),
        ty: types.of(operand).map(|t| t.name().to_owned()).unwrap_or_default(),
        source: operand_text(operand),
        from: Some(from),
    }
}

fn block(instrs: &[Instr], types: &CompiledTypes, functions: &[std::sync::Arc<FunctionGraph>]) -> InspectedGraph {
    let nodes = instrs
        .iter()
        .map(|instr| {
            let (op, inputs, body) = match &instr.kind {
                InstrKind::Op { op, args } => {
                    let names = ops::builtin(op).map(|o| o.inputs).unwrap_or_default();
                    let inputs = args
                        .iter()
                        .enumerate()
                        .map(|(k, a)| {
                            let name = names.get(k).map(|n| (*n).to_owned()).unwrap_or_else(|| format!("a{k}"));
                            port(&name, a, types)
                        })
                        .collect();
                    (op.clone(), inputs, None)
                }
                InstrKind::Call { function, args } => {
                    let function = &functions[*function as usize];
                    let inputs = function.inputs.iter().zip(args).map(|(i, a)| port(&i.name, a, types)).collect();
                    (function.wgsl.as_ref().map(|w| w.name.clone()).unwrap_or_default(), inputs, None)
                }
                InstrKind::ForEach { init, body, next } => {
                    let mut inner = block(body, types, functions);
                    inner.outputs = vec![port("acc", next, types)];
                    let lights = Operand { base: Base::Stage("lights".to_owned()), path: Vec::new() };
                    ("for_each".to_owned(), vec![port("over", &lights, types), port("init", init, types)], Some(inner))
                }
                InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                    let mut inner = block(then, types, functions);
                    inner.nodes.extend(block(otherwise, types, functions).nodes);
                    inner.outputs = vec![port("then", then_value, types), port("else", else_value, types)];
                    ("branch".to_owned(), vec![port("condition", condition, types)], Some(inner))
                }
            };
            InspectedNode {
                id: format!("v{}", instr.id),
                doc: ops::builtin(&op).map(|o| o.doc.to_owned()).unwrap_or_default(),
                op,
                outputs: match types.outputs.get(&instr.id) {
                    Some(outputs) => {
                        outputs.iter().map(|(n, t)| InspectedOutput { name: n.clone(), ty: t.name().to_owned() }).collect()
                    }
                    None => vec![InspectedOutput { name: OUT.to_owned(), ty: instr.ty.name().to_owned() }],
                },
                inputs,
                stages: Vec::new(),
                body: body.map(Box::new),
                position: None,
                block: String::new(),
            }
        })
        .collect();
    InspectedGraph { nodes, outputs: Vec::new(), layout: Vec::new(), comments: Vec::new() }
}
