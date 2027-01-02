//! Materials: a generator's material outputs (`op = "material"` in a
//! `.gen.toml`, docs/design/scene-generators.md), each a **material
//! graph** (docs/design/materials.md: `domain`, parameters, nodes,
//! outputs) compiled by the material compiler ([`crate::graph`]), which
//! reads the project's function files through the compile's context. Its
//! shader goes to the **registry**: shared into `@shaders/<key>.shader`,
//! written once however many materials compute the same thing. Materials
//! have no source files of their own: the generator importer builds them
//! into `@materials/<key>.material`, and this loads them.
//!
//! The compiled file names its shader, and holds the material's bindings:
//!
//! ```toml
//! shader = "@shaders/9876adeda977428a"
//! textures = ["textures/checker.png", ""]   # by slot; "": none (white)
//! blend = "opaque"                          # opaque, alpha or additive
//! double_sided = false
//! filter = "nearest"                        # its textures magnified; left out: linear
//! [defaults]                # the shader's `struct Material`, by slot
//! s0 = 0.5                  # a number: f32
//! s1 = [0.2, 0.5, 0.9]      # two to four numbers: vec2..vec4
//! [instance]                # its `struct Instance` fields' defaults
//! i0 = 1.0
//! [parameters]              # name → slot
//! tint = "s1"
//! albedo = "texture0"
//! ```
//!
//! Loading loads the shader and textures it names, which the material
//! holds. Whether the values fit the shader is the renderer's to check.

use std::collections::BTreeMap;

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::{CompileContext, ContentError, Importer, LoadContext, check_path, shader};
use crate::{
    BlendMode, GroundLayer, Material, MaterialData, ParamValue, TextureFilter,
    graph::{self, CompiledMaterial, Constant, FunctionSource, FunctionText, GraphError, Library, MaterialGraph},
};

/// The registry's folder in the output: shader `<key>` is
/// `@shaders/<key>.shader`, which materials name `@shaders/<key>`.
pub const SHADERS: &str = "@shaders";

/// Materials: see the [module docs](self).
pub struct MaterialImporter;

/// Nothing to set: a material file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialParams {}

/// The compiled file: see the [module docs](self).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MaterialFile {
    shader: String,
    /// By slot; `""`: none.
    #[serde(default)]
    pub(super) textures: Vec<String>,
    #[serde(default)]
    pub(crate) blend: BlendMode,
    #[serde(default)]
    pub(crate) double_sided: bool,
    /// By slot, up to the last that isn't linear.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    filters: Vec<TextureFilter>,
    #[serde(default)]
    pub(super) defaults: BTreeMap<String, toml::Value>,
    /// A graph material's: each parameter's slot (`tint` → `s1`,
    /// `albedo` → `texture0`, `sway` → `i0`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    parameters: BTreeMap<String, String>,
    /// A graph material's: its `struct Instance` fields' defaults (`i0`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    instance: BTreeMap<String, toml::Value>,
    /// A graph material's: the slots of its parameters that aren't smooth.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    at_once: Vec<String>,
    /// A terrain's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    layers: Vec<LayerFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerFile {
    name: String,
    color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    normal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    surface: Option<String>,
    scale: f32,
}

impl MaterialFile {
    pub(super) fn read(bytes: &[u8]) -> Result<Self, ContentError> {
        let text = std::str::from_utf8(bytes).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
        let file: Self = toml::from_str(text).map_err(|err| ContentError::Invalid(err.message().to_owned()))?;
        check_path(&file.shader)?;
        let layered = file.layers.iter().flat_map(|l| [Some(&l.color), l.normal.as_ref(), l.surface.as_ref()]).flatten();
        for texture in file.textures.iter().filter(|t| !t.is_empty()).chain(layered) {
            check_path(texture)?;
        }
        for (name, value) in file.defaults.iter().chain(&file.instance) {
            param(name, value)?;
        }
        Ok(file)
    }
}

/// The compiled material file `compiled` with its texture parameter
/// `parameter` set to the texture at `path`.
pub(super) fn with_texture(compiled: &[u8], parameter: &str, path: &str) -> Result<Vec<u8>, ContentError> {
    let mut file = MaterialFile::read(compiled)?;
    let slot = file.parameters.get(parameter).and_then(|s| s.strip_prefix("texture")?.parse::<usize>().ok());
    let slot = slot.ok_or_else(|| ContentError::Invalid(format!("no texture parameter `{parameter}`")))?;
    if file.textures.len() <= slot {
        file.textures.resize(slot + 1, String::new());
    }
    file.textures[slot] = path.to_owned();
    toml::to_string(&file).map(String::into_bytes).map_err(|err| ContentError::Invalid(err.to_string()))
}

fn broken(errors: Vec<GraphError>) -> ContentError {
    let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
    ContentError::Invalid(list.join("\n"))
}

/// A material graph already parsed (perhaps changed: [`load_graph`]):
/// compiled, its shader shared, its material file made.
pub(crate) fn compile_parsed(material: &MaterialGraph, cx: &CompileContext) -> Result<MaterialFile, ContentError> {
    compile_with(material, &Library::new(ContextFunctions(cx)), cx)
}

fn compile_with(
    material: &MaterialGraph,
    functions: &Library<ContextFunctions>,
    cx: &CompileContext,
) -> Result<MaterialFile, ContentError> {
    let Some(kind) = material.domain.shader() else {
        return Err(ContentError::Invalid(format!("domain `{}` makes a texture, not a material", material.domain)));
    };
    let compiled = graph::compile_material(material, functions).map_err(broken)?;
    let shader = format!("{SHADERS}/{}", compiled.key);
    cx.share(&format!("{shader}.shader"), shader::compiled_file(kind, registry_source(&compiled))?)?;

    let mut file = MaterialFile {
        shader,
        textures: Vec::new(),
        blend: material.blend,
        double_sided: material.double_sided,
        filters: compiled.textures.iter().map(|t| t.filter).collect(),
        defaults: BTreeMap::new(),
        parameters: BTreeMap::new(),
        instance: BTreeMap::new(),
        at_once: Vec::new(),
        layers: material
            .layers
            .iter()
            .map(|l| LayerFile { name: l.name.clone(), color: l.color.clone(), normal: l.normal.clone(), surface: l.surface.clone(), scale: l.scale })
            .collect(),
    };
    // Textures by slot; one without a default is "" (white), and trailing
    // ones are left out.
    for (slot, texture) in compiled.textures.iter().enumerate() {
        file.parameters.insert(texture.parameter.clone(), format!("texture{slot}"));
        file.textures.push(texture.default.clone().unwrap_or_default());
    }
    while file.textures.last().is_some_and(String::is_empty) {
        file.textures.pop();
    }
    while file.filters.last() == Some(&TextureFilter::Linear) {
        file.filters.pop();
    }
    for slot in &compiled.uniforms {
        file.defaults.insert(slot.field.clone(), toml_value(&slot.value));
        if let Some(name) = &slot.parameter {
            file.parameters.insert(name.clone(), slot.field.clone());
        }
    }
    for slot in &compiled.instance {
        file.instance.insert(slot.field.clone(), toml_value(&slot.value));
        if let Some(name) = &slot.parameter {
            file.parameters.insert(name.clone(), slot.field.clone());
        }
    }
    let sudden = material.parameters.iter().filter(|p| !p.smooth && p.ty != graph::Type::Texture);
    file.at_once = sudden.filter_map(|p| file.parameters.get(&p.name).cloned()).collect();
    Ok(file)
}

/// The registry shader's source: the WGSL, then the canonical graph it was
/// made from, as comments: two graphs whose keys collide give different
/// files, which the build refuses to merge.
fn registry_source(compiled: &CompiledMaterial) -> String {
    let mut source = compiled.wgsl.clone();
    source.push_str("\n// The canonical graph (the key is its hash):\n");
    for line in compiled.text.lines() {
        source.push_str("// ");
        source.push_str(line);
        source.push('\n');
    }
    source
}

/// A slot's value in a material file: a number, or two to four (a bool is
/// 0 or 1, as the shader stores it).
pub(super) fn toml_value(value: &Constant) -> toml::Value {
    match value {
        Constant::Bool(b) => toml::Value::Float(if *b { 1.0 } else { 0.0 }),
        Constant::F32(v) => toml::Value::Float(f64::from(*v)),
        other => toml::Value::Array(other.floats().into_iter().map(|v| toml::Value::Float(f64::from(v))).collect()),
    }
}

/// The project's functions, read through the build's context (so each is
/// a dependency of the material).
pub(crate) struct ContextFunctions<'a>(pub(crate) &'a CompileContext);

impl FunctionSource for ContextFunctions<'_> {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        // Outside a build there's no folder to look in: reading says so.
        let (file, kind) = match self.0.content() {
            Some(content) => graph::function_files(path, |file| content.join(file).is_file())?,
            None => (format!("{path}{}", graph::EXTENSION), graph::FunctionKind::Graph),
        };
        let bytes = self.0.read(&file).map_err(|err| err.to_string())?;
        let text = String::from_utf8(bytes).map_err(|err| format!("`{path}`: not UTF-8: {err}"))?;
        Ok(FunctionText { kind, text })
    }
}

/// A default's value: a number, or two to four.
pub(super) fn param(name: &str, value: &toml::Value) -> Result<ParamValue, ContentError> {
    let number = |v: &toml::Value| match v {
        toml::Value::Float(f) => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    };
    let bad = || ContentError::Invalid(format!("default `{name}`: a number, or a list of two to four numbers"));
    if let Some(x) = number(value) {
        return Ok(ParamValue::F32(x));
    }
    let toml::Value::Array(items) = value else { return Err(bad()) };
    let v: Vec<f32> = items.iter().map(number).collect::<Option<_>>().ok_or_else(bad)?;
    Ok(match v[..] {
        [x, y] => ParamValue::Vec2(Vec2::new(x, y)),
        [x, y, z] => ParamValue::Vec3(Vec3::new(x, y, z)),
        [x, y, z, w] => ParamValue::Vec4(Vec4::new(x, y, z, w)),
        _ => return Err(bad()),
    })
}

impl Importer for MaterialImporter {
    type Params = MaterialParams;
    type Asset = Material;

    const KIND: &'static str = "material";
    const CONFIG: &'static str = "materials.toml";
    /// None: materials are generators' outputs.
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "material";
    const VERSION: u32 = 1;
    const READS: &'static [&'static str] = &["function.toml", "wgsl", "rs"];

    fn compile(_source: &[u8], _params: &MaterialParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid(
            "a material is a generator's output (`op = \"material\"` in a `.material.toml`)".into(),
        ))
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(Material, MaterialData), ContentError> {
        let file = MaterialFile::read(compiled)?;
        let mut material =
            Material::new(cx.load(&file.shader)?).with_blend(file.blend).with_double_sided(file.double_sided).with_filters(file.filters);
        for texture in &file.textures {
            material.textures.push(if texture.is_empty() { None } else { Some(cx.load(texture)?) });
        }
        for (name, value) in &file.defaults {
            material = material.with_param(name, param(name, value)?);
        }
        for (field, value) in &file.instance {
            material = material.with_instance_param(field, param(field, value)?);
        }
        for (name, field) in &file.parameters {
            material = material.with_parameter(name, field);
        }
        for field in &file.at_once {
            material = material.with_at_once(field);
        }
        for layer in &file.layers {
            let other = |path: &Option<String>| path.as_ref().map(|path| cx.load(path)).transpose();
            material.layers.push(GroundLayer {
                name: layer.name.clone(),
                color: cx.load(&layer.color)?,
                normal: other(&layer.normal)?,
                surface: other(&layer.surface)?,
                scale: layer.scale,
            });
        }
        let data = material.data();
        Ok((material, data))
    }
}

/// `material` (a graph in memory, not a file: the preview's view of a
/// node, [`graph::view_node`]) compiled with `root`'s functions and loaded
/// through `cx`, as [`load_file`](super::load_file) loads a file of
/// `root`: its shader kept in `cx` as a generated file. `variable`: the
/// function it calls at [`graph::VARIABLE`], if it's a view of a variable
/// ([`graph::view_variable`]).
pub fn load_graph(
    root: &std::path::Path,
    material: &MaterialGraph,
    variable: Option<std::rc::Rc<graph::FunctionGraph>>,
    cx: &LoadContext,
) -> Result<Material, ContentError> {
    let compile = CompileContext::new(root).with_unsaved(cx.unsaved().clone());
    let mut functions = Library::new(ContextFunctions(&compile));
    if let Some(variable) = variable {
        functions = functions.with(graph::VARIABLE, variable);
    }
    let file = compile_with(material, &functions, &compile)?;
    drop(functions);
    for (path, bytes) in compile.finish().shared {
        cx.add_generated(&path, bytes);
    }
    let text = toml::to_string(&file).map_err(|err| ContentError::Invalid(err.to_string()))?;
    MaterialImporter::load(text.as_bytes(), cx).map(|(material, _)| material)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A material graph's text compiled into its material file, as a
    /// generator's material output is.
    fn compile(text: &str) -> Result<Vec<u8>, ContentError> {
        let graph = MaterialGraph::parse(text).map_err(broken)?;
        let file = compile_parsed(&graph, &CompileContext::detached())?;
        Ok(toml::to_string(&file).unwrap().into_bytes())
    }

    #[test]
    fn a_material_is_a_generators_output() {
        let err = MaterialImporter::compile(b"domain = \"mesh\"", &MaterialParams::default()).unwrap_err().to_string();
        assert!(err.contains("generator's output"), "{err}");
    }

    #[test]
    fn each_texture_has_its_filter() {
        let graph = |a: &str, b: &str| {
            format!(
                "domain = \"sprite\"\n[parameters]\na = {{ type = \"texture\"{a} }}\nb = {{ type = \"texture\"{b} }}\n[output]\n\
                 color = {{ op = \"mul\", a = {{ op = \"sample\", texture = \"a\", uv = \"uv\" }}, b = {{ op = \"sample\", texture = \"b\", uv = \"uv\" }} }}\n"
            )
        };
        let read = |bytes: &[u8]| MaterialFile::read(bytes).unwrap();
        let sharp = ", filter = \"nearest\"";
        let (smooth, first, second) = (compile(&graph("", "")).unwrap(), compile(&graph(sharp, "")).unwrap(), compile(&graph("", sharp)).unwrap());
        assert_eq!(read(&first).filters, [TextureFilter::Nearest]);
        assert_eq!(read(&second).filters, [TextureFilter::Linear, TextureFilter::Nearest]);
        assert!(!String::from_utf8(smooth.clone()).unwrap().contains("filters"), "left out: all linear");
        assert_eq!([&smooth, &first].map(|m| read(m).shader), [&second, &second].map(|m| read(m).shader), "one shader");

        let refused = |text: &str| compile(text).unwrap_err().to_string();
        assert!(refused(&graph(", filter = \"sharp\"", "")).contains("nearest"));
        assert!(refused(&graph("", "").replace("[output]", "n = { type = \"f32\", filter = \"nearest\" }\n[output]")).contains("for a texture"));
        assert!(refused(&format!("filter = \"nearest\"\n{}", graph("", ""))).contains("unknown key `filter`"), "no longer the material's");
    }

    #[test]
    fn textures_keep_their_slots() {
        let text = "domain = \"mesh\"\n[parameters]\na = { type = \"texture\" }\nb = { type = \"texture\", default = \"b.png\" }\nc = { type = \"texture\" }\n[output]\ncolor = { op = \"add\", a = { op = \"sample\", texture = \"a\", uv = \"uv\" }, b = { op = \"add\", a = { op = \"sample\", texture = \"b\", uv = \"uv\" }, b = { op = \"sample\", texture = \"c\", uv = \"uv\" } } }\n";
        let file = MaterialFile::read(&compile(text).unwrap()).unwrap();
        assert_eq!(file.textures, ["", "b.png"], "a gap before, none after");
        assert_eq!(file.parameters["c"], "texture2");
    }

    #[test]
    fn what_isnt_smooth_is_said_by_slot() {
        let text = "domain = \"mesh\"\n[parameters]\nglow = { type = \"f32\" }\npicture = { type = \"f32\", smooth = false }\nlit = { type = \"bool\" }\nbegan = { type = \"f32\", per = \"instance\", smooth = false }\n[output]\ncolor = { op = \"vec3\", x = { op = \"add\", a = \"glow\", b = \"picture\" }, y = \"began\", z = { op = \"select\", if = \"lit\", then = 1.0, else = 0.0 } }\n";
        let file = MaterialFile::read(&compile(text).unwrap()).unwrap();
        let sudden = |name: &str| file.at_once.contains(&file.parameters[name]);
        assert_eq!(["glow", "picture", "lit", "began"].map(sudden), [false, true, true, true], "{:?}", file.at_once);
        let err = compile(&text.replace("type = \"bool\"", "type = \"bool\", smooth = true")).unwrap_err().to_string();
        assert!(err.contains("`smooth`"), "{err}");
    }

    #[test]
    fn a_compiled_file_is_checked_when_loaded() {
        let err =
            |text: &str| MaterialImporter::load(text.as_bytes(), &LoadContext::default()).unwrap_err().to_string();
        assert!(err("textures = []").contains("shader"), "the shader is required");
        assert!(err("shader = \"@shaders/a\"\ncolour = 1").contains("colour"), "unknown fields");
        assert!(err("shader = \"../a\"").contains("content folder"));
        assert!(err("shader = \"@shaders/a\"\n[defaults]\nc = [1.0]").contains("`c`"));
        assert!(err("shader = \"@shaders/a\"").contains("nothing loads a shader"));
    }
}
