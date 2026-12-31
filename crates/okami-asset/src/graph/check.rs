//! Checking a graph: every reference resolved, every node typed, every
//! error found (each naming its node and input), cycles refused.
//!
//! The checking is done by the graph's blocks ([`super::blocks`]): each
//! node's block types what it gets and reports what's wrong; a call is one
//! block, typed by the function's signature.

use std::collections::BTreeMap;

use super::{
    FunctionGraph, GraphError, MaterialGraph, Type,
    blocks::{self, Calls, Subject},
};
use crate::ShaderKind;
use super::Domain;

/// What a function looks like from outside: its inputs (with whether each
/// has a default) and outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct Signature {
    pub inputs: Vec<(String, Type, bool)>,
    pub outputs: Vec<(String, Type)>,
}

impl FunctionGraph {
    pub fn signature(&self) -> Signature {
        Signature {
            inputs: self.inputs.iter().map(|i| (i.name.clone(), i.ty, i.default.is_some())).collect(),
            outputs: self.outputs.clone(),
        }
    }
}

/// Where checking finds the functions a graph calls, by path. Loading
/// them (and `engine:` paths) is the caller's.
pub trait Functions {
    fn signature(&self, path: &str) -> Result<Signature, String>;
}

/// No functions: a graph that calls one fails.
pub struct NoFunctions;

impl Functions for NoFunctions {
    fn signature(&self, _path: &str) -> Result<Signature, String> {
        Err("no functions are available here".to_owned())
    }
}

impl<F: Fn(&str) -> Result<Signature, String>> Functions for F {
    fn signature(&self, path: &str) -> Result<Signature, String> {
        self(path)
    }
}

/// A checked graph: each node's outputs and their types, by id. A body's
/// nodes are `<for_each id>/<id>` (`direct/next`). A built-in op has one
/// output, `out`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typed {
    pub(crate) nodes: BTreeMap<String, Vec<(String, Type)>>,
    /// The type each input got from its source, by (scoped node id, input
    /// name); the graph's outputs are node `output`'s, a body's `acc` is
    /// its `for_each`'s. For the inspector.
    pub(crate) inputs: BTreeMap<(String, String), Type>,
}

impl Typed {
    /// The outputs of the node `id` (scoped: `direct/next`).
    pub fn outputs(&self, id: &str) -> Option<&[(String, Type)]> {
        self.nodes.get(id).map(Vec::as_slice)
    }

    /// The type of a node with one output.
    pub fn ty(&self, id: &str) -> Option<Type> {
        match self.outputs(id)? {
            [(_, ty)] => Some(*ty),
            _ => None,
        }
    }

    /// The type input `name` of node `id` (scoped) got, if it resolved.
    pub fn input(&self, id: &str, name: &str) -> Option<Type> {
        self.inputs.get(&(id.to_owned(), name.to_owned())).copied()
    }

    /// Every typed node, by scoped id.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[(String, Type)])> {
        self.nodes.iter().map(|(id, outs)| (id.as_str(), outs.as_slice()))
    }
}

/// The name a built-in op's one output has.
pub const OUT: &str = "out";

/// A domain's outputs: each with the types it takes. `color` is required.
pub fn domain_outputs(domain: Domain) -> &'static [(&'static str, &'static [Type])] {
    const COLOR: (&str, &[Type]) = ("color", &[Type::Vec3, Type::Vec4]);
    const OPACITY: (&str, &[Type]) = ("opacity", &[Type::F32]);
    const DISCARD: (&str, &[Type]) = ("discard", &[Type::Bool]);
    const OFFSET: (&str, &[Type]) = ("offset", &[Type::Vec3]);
    let Domain::Shader(kind) = domain else {
        // A texel: its colour (vec3: opaque), or a colour and its opacity.
        return &[COLOR, OPACITY];
    };
    match kind {
        ShaderKind::Mesh | ShaderKind::Skinned => &[COLOR, OPACITY, DISCARD, OFFSET, ("normal", &[Type::Vec3])],
        ShaderKind::Sprite | ShaderKind::Terrain => &[COLOR, OPACITY, DISCARD],
        // A glyph's offset is in the text's plane: x and y.
        ShaderKind::Text => &[COLOR, OPACITY, DISCARD, OFFSET],
        ShaderKind::Sky | ShaderKind::Post => &[COLOR],
    }
}

/// Check a material's graph against its domain and parameters, with
/// `functions` for the functions it calls.
pub fn check_material(material: &MaterialGraph, functions: &dyn Functions) -> Result<Typed, Vec<GraphError>> {
    let (typed, errors) = check_material_partly(material, functions);
    if errors.is_empty() { Ok(typed) } else { Err(errors) }
}

/// As [`check_material`], but the types found are kept even when there
/// are errors (the inspector draws a broken graph with what's known).
pub fn check_material_partly(material: &MaterialGraph, functions: &dyn Functions) -> (Typed, Vec<GraphError>) {
    let ran = blocks::run(blocks::plan(&Subject::Material(material), &Calls::Signatures(functions)), None);
    (ran.typed, ran.errors)
}

/// Check a function's graph against its inputs and outputs.
pub fn check_function(function: &FunctionGraph, functions: &dyn Functions) -> Result<Typed, Vec<GraphError>> {
    let (typed, errors) = check_function_partly(function, functions);
    if errors.is_empty() { Ok(typed) } else { Err(errors) }
}

/// As [`check_function`], keeping the types found when there are errors.
pub fn check_function_partly(function: &FunctionGraph, functions: &dyn Functions) -> (Typed, Vec<GraphError>) {
    let ran = blocks::run(blocks::plan(&Subject::Function(function), &Calls::Signatures(functions)), None);
    (ran.typed, ran.errors)
}

/// `ty` swizzled by `part` (`xyz`, `rgb`, `x`): one to four components it
/// has, all from `xyzw` or all from `rgba`.
pub(crate) fn swizzle(ty: Type, part: &str) -> Result<Type, String> {
    let Some(width) = ty.width() else {
        return Err(format!("a {ty} has no components or outputs (`{part}`)"));
    };
    let index = |c: char| "xyzw".find(c).or_else(|| "rgba".find(c));
    let xyzw = part.chars().all(|c| "xyzw".contains(c));
    let rgba = part.chars().all(|c| "rgba".contains(c));
    if part.is_empty() || part.len() > 4 || !(xyzw || rgba) {
        return Err(format!("`{part}` isn't an output or a swizzle (`xyz`, `rgb`, `x`)"));
    }
    if let Some(c) = part.chars().find(|&c| index(c).is_some_and(|i| i >= width)) {
        return Err(format!("a {ty} has no `{c}`"));
    }
    Ok(Type::float(part.len()).expect("1..=4"))
}
