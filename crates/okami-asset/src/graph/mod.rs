//! **Material graphs** (docs/design/materials.md): materials, textures and
//! material functions as graphs of nodes, read from TOML and checked. A
//! generator file (`.gen.toml`, [`GeneratorFile`]) holds them as content
//! writes them; each output splits into one of these graphs, whose text
//! form (tests, views) is:
//!
//! ```toml
//! domain = "mesh"
//!
//! [parameters]
//! tint   = { type = "vec3", default = [1.0, 0.9, 0.8] }
//! albedo = { type = "texture", default = "textures/brick.png" }
//!
//! [nodes]
//! texel = { op = "sample", texture = "albedo", uv = "uv" }
//! base  = { op = "mul", a = "texel.rgb", b = "tint" }
//!
//! [output]
//! color = "base"
//! ```
//!
//! - [`MaterialGraph::parse`] and [`FunctionGraph::parse`] read a file
//!   (its shape: keys, constants, references; nodes written inline get ids
//!   of their own).
//! - [`check_material`] and [`check_function`] check the graph: every
//!   reference resolved (a node and its outputs, a parameter or input, a
//!   stage input such as `uv`, a light's field, a swizzle), every node
//!   typed ([`ops`] for the built-in ones, [`Functions`] for the
//!   functions it calls), `for_each` bodies, cycles. They return each
//!   node's types ([`Typed`]), or every error found.
//!
//! - A [`Library`] reads functions by path (a content folder's, through a
//!   [`FunctionSource`], and the engine's, `engine:`), checks each once,
//!   and refuses cycles; [`expand_material`] then inlines every call, so
//!   what's left is built-in ops.
//! - [`compile_material`] lowers the expanded graph to one block of
//!   instructions per stage (canonical: two materials that compute the
//!   same thing get the same text and [`CompiledMaterial::key`]), numbers
//!   its slots, and writes its WGSL. [`evaluate`] runs it on the CPU at
//!   one [`Point`]: for tests, and the inspector's previews.
//!
//! Errors are values ([`GraphError`]), each naming the node and input it's
//! about, so the inspector can mark them and a broken material fails alone.

mod bake;
mod blocks;
mod build;
mod check;
mod compile;
mod domain;
mod eval;
mod file;
mod generator;
mod library;
mod lines;
pub mod ops;
mod particles;
mod prefab;
mod source;
mod types;
mod variable;
mod view;
mod wgsl;
mod interpret;
mod wgsl_function;

use std::fmt;

pub use check::{
    Functions, NoFunctions, OUT, Signature, Typed, check_function, check_function_partly, check_material,
    check_material_partly, domain_outputs,
};
pub use compile::{
    Base, CompiledMaterial, Instr, InstrKind, Operand, Slot, Stage, StageGraph, TextureSlot, canonical_text,
    compile_material, operand_text,
};
pub use eval::{Point, PointLight, Value, apply_op, evaluate};
pub use blocks::{compile_keys, function_blocks, material_blocks};
pub use file::{
    LayerTextures,
    Comment, FunctionGraph, FunctionInput, Graph, Input, InputDefault, MaterialGraph, Node, ParamDefault, Parameter, Per, Ref,
    is_function_path, is_identifier,
};
pub use generator::{
    Generator, GeneratorError, GeneratorFile, GeneratorOutput, OutputKind, Part, Split, SplitOutput,
};
pub use library::{
    ENGINE, ENGINE_FUNCTIONS, EXTENSION, engine_functions, EngineOnly, Folder, FunctionGraphs, FunctionSource, FunctionText,
    FunctionKind, Library, function_files,
};
pub use build::{Made, MeshGraph, MeshNode, MeshPlan, no_scenes, plan_mesh, plan_prefab};
pub use lines::{LineEdge, LinePoint, Lines};
pub use prefab::Entities;
use prefab::check_setting;
pub use bake::{BakeGraph, BakeNode, BakePlan, BakedNode, Encode, Field, Fields, PlannedTexture, plan_bake};
pub(crate) use bake::{linear_to_srgb, srgb_to_linear};
pub(crate) use compile::fnv1a;
pub use domain::{Domain, Resolution, TextureOverride, TextureSettings};
pub use particles::{CompiledParticles, ENGINE_PARTICLE_FUNCTIONS, ParticleCode, ParticleTrack, SEEN_RANGE, particle_function, see_particles, ParticleValue, ParticlesOutput, compile_particles, particle_tracks};
pub use source::{SourcePlace, function_place, op_source};
pub use types::{Constant, Type};
pub use variable::{NOT_REACHED, Variable};
pub use view::{VARIABLE, inline_call, is_variable, view_node, view_variable};
pub use wgsl::{LIGHT_HELPERS, SHADER_VERSION, has_vertex_stage, output_stage};
pub use wgsl_function::{OnCpu, WgslFunction};

/// A problem with a graph: the node and input it's about, when it's about
/// one (`node` is `"output"` for the graph's outputs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphError {
    pub node: Option<String>,
    pub input: Option<String>,
    pub message: String,
}

impl GraphError {
    /// About the file, not one node.
    pub fn file(message: impl Into<String>) -> Self {
        Self { node: None, input: None, message: message.into() }
    }

    /// About node `node`.
    pub fn node(node: &str, message: impl Into<String>) -> Self {
        Self { node: Some(node.to_owned()), input: None, message: message.into() }
    }

    /// About input `input` of node `node`.
    pub fn at(node: &str, input: &str, message: impl Into<String>) -> Self {
        Self { node: Some(node.to_owned()), input: Some(input.to_owned()), message: message.into() }
    }
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.node.as_deref(), self.input.as_deref()) {
            (Some("output"), Some(input)) => write!(f, "output `{input}`: {}", self.message),
            (Some(node), Some(input)) => write!(f, "node `{node}`, input `{input}`: {}", self.message),
            (Some(node), None) => write!(f, "node `{node}`: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for GraphError {}
