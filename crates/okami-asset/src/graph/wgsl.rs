//! WGSL from a compiled material (docs/design/materials.md §4.7): what a
//! hand-written shader used to be, against its domain's prelude in
//! okami-visual (`VertexIn`, `InstanceIn`, `instance_model`, ...): its
//! `struct Material` and `struct Instance` (the slots), `fs_main`, and
//! `vs_main` with its `VsOut` if the material has a vertex graph. Without
//! one, the renderer's default vertex stage for the domain is used (the
//! sky's is always its prelude's).
//!
//! **Variants** (design/render-passes.md §3): beside `fs_main`, every
//! domain but the sky and `post` gets `fs_coverage` (only what decides whether a
//! fragment is there: `discard`, and `opacity` below the pipeline's
//! `okami_cutoff`) and `fs_id` (the same, then the instance's `entity`), for
//! the passes that draw coverage (depth, shadows) and entity IDs. They
//! share `vs_main`, so every pass puts every vertex where the main one does.
//!
//! **Lights** are the renderer's: a graph that reads them uses
//! `okami_light_count() -> u32`, `okami_light(i: u32) -> OkamiLight` and
//! `struct OkamiLight { position: vec3<f32>, kind: u32, color: vec3<f32>,
//! intensity: f32, direction: vec3<f32>, range: f32, shadow: u32 }` (`kind`
//! 0: directional, 1: point; `shadow` 1: it casts the shadow map's
//! shadows), and `okami_shadow(position) -> f32` (how much of that light
//! reaches there), which the renderer declares beside the globals. Lights'
//! attenuation multiplies the shadow in, so every lit graph has shadows.
//! The ambient light (docs/design/ambient.md) is `okami_ambient() ->
//! vec3<f32>`, and the environment BRDF table
//! `okami_env_brdf(n_dot_v: f32, roughness: f32) -> vec2<f32>`
//! ([`crate::env_brdf`]), declared there too. What a lit graph returns goes
//! through `okami_occluded(color, pixel) -> vec4<f32>`: darker in corners and
//! creases, when the scene asks for it (docs/design/ssao.md).
//!
//! **The picture so far** (docs/design/render-stack.md §5), in a `post`
//! material only: `okami_picture(uv) -> vec4<f32>`,
//! `okami_picture_distance(uv) -> f32`, `okami_picture_position(uv) ->
//! vec3<f32>` (what's seen there, in the world) and `okami_picture_size()
//! -> vec2<f32>`, its prelude's.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
};

use super::{Constant, Domain, Type, compile::*, ops};
use crate::ShaderKind;

/// The pass a compiled shader is for. Only shaders reach the WGSL writer
/// ([`generate`] writes nothing for a texture graph), so the fallback is
/// never used.
fn kind(compiled: &CompiledMaterial) -> ShaderKind {
    compiled.domain.shader().unwrap_or(ShaderKind::Mesh)
}

/// Texture slots a material has (`texture0`..`texture3`).
pub const MAX_TEXTURES: usize = 4;

/// Whether `domain` has a vertex stage the compiler writes (the sky's and
/// `post`'s are their preludes': an `interpolate` there is computed per pixel).
pub fn has_vertex_stage(domain: Domain) -> bool {
    domain.shader().is_some_and(|kind| !kind.fullscreen())
}

/// The stage a material output belongs to.
pub fn output_stage(name: &str) -> Stage {
    match name {
        "offset" | "normal" => Stage::Vertex,
        _ => Stage::Fragment,
    }
}

/// Outputs in the domain's order (lowering's, so canonical).
pub fn output_order(name: &str) -> usize {
    ["color", "opacity", "discard", "offset", "normal"].iter().position(|n| *n == name).unwrap_or(usize::MAX)
}

/// Whether stage input `name` exists in `domain`'s `stage`.
pub fn stage_input_available(domain: Domain, stage: Stage, name: &str) -> bool {
    match domain {
        // Baked on the CPU (the evaluator's `Point`): no WGSL.
        Domain::Texture => stage == Stage::Fragment && TEXTURE_INPUTS.contains(&name),
        // Built once: no point, no texel.
        Domain::Geometry | Domain::Brushes | Domain::Prefab | Domain::Particles => false,
        Domain::Shader(kind) => stage_input(kind, stage, name).is_some(),
    }
}

/// The stage inputs of a texture graph: where the texel is.
pub const TEXTURE_INPUTS: &[&str] = &["uv", "pixel", "texture_size"];

/// The WGSL of stage input `name` in `domain`'s `stage`, if it has it.
fn stage_input(domain: ShaderKind, stage: Stage, name: &str) -> Option<String> {
    use ShaderKind::*;
    use Stage::*;
    let s = |e: &str| Some(e.to_owned());
    match name {
        "time" => return s("globals.time"),
        "delta_time" => return s("globals.delta_time"),
        "camera_position" => return s("globals.camera_position.xyz"),
        "ambient" => return s("okami_ambient()"),
        _ => {}
    }
    match (domain, stage, name) {
        // The sky: one fragment stage.
        (Sky, Fragment, "sky_dir") => s("normalize(in.view_dir)"),
        (Sky, Fragment, "screen_uv") => s("in.uv"),
        (Sky, ..) => None,
        // An effect over the picture: one fragment stage, about what the
        // picture shows there.
        (Post, Fragment, "uv" | "screen_uv") => s("in.uv"),
        (Post, Fragment, "texture_size") => s("okami_picture_size()"),
        (Post, Fragment, "world_position") => s("okami_picture_position(in.uv)"),
        (Post, Fragment, "view_dir") => s("normalize(globals.camera_position.xyz - okami_picture_position(in.uv))"),
        (Post, ..) => None,
        // The ground's normal is its heightmap's, per pixel (`fragment`
        // reads it first: `SURFACE`); its vertices are too far apart.
        (Terrain, Fragment, "world_normal") => s("surface"),
        (Terrain, Fragment, "world_tangent") => s("okami_tangent(surface, in.world_tangent)"),
        (Terrain, Fragment, "world_bitangent") => s("cross(okami_tangent(surface, in.world_tangent), surface)"),
        // Every other domain's fragment stage reads what its vertex stage wrote.
        (_, Fragment, "uv") => s("in.uv"),
        (_, Fragment, "world_position") => s("in.world_position"),
        (_, Fragment, "world_normal") => s("normalize(in.world_normal)"),
        (_, Fragment, "vertex_color") => s("in.color"),
        (_, Fragment, "view_dir") => s("normalize(globals.camera_position.xyz - in.world_position)"),
        (_, Fragment, "screen_uv") => s("(in.clip.xy / globals.resolution)"),
        (Mesh | Skinned | Terrain, Fragment, "position") => s("in.position"),
        // Made perpendicular to the interpolated normal again.
        (Mesh | Skinned, Fragment, "world_tangent") => s("okami_tangent(in.world_normal, in.world_tangent)"),
        (Mesh | Skinned, Fragment, "world_bitangent") => s(
            "(cross(normalize(in.world_normal), okami_tangent(in.world_normal, in.world_tangent)) * okami_sign(in.world_tangent.w))",
        ),
        (Mesh | Skinned, Fragment, "normal") => s("in.normal"),
        (Text, Fragment, "text_coverage") => s("text_coverage(in.uv)"),
        (Text, Fragment, "text_distance") => s("text_screen_distance(in.uv)"),
        (Text, Fragment, "glyph_index") => s("in.glyph"),
        (Text, Fragment, "text_reach") => s("max(text_max_reach_px(in.uv), 0.0)"),
        (_, Fragment, "front_facing") => s("front"),
        // Vertex stages.
        (Mesh | Skinned, Vertex, "uv") => s("v.uv"),
        (Mesh | Skinned, Vertex, "position") => s("v.position"),
        (Mesh | Skinned, Vertex, "normal") => s("v.normal"),
        (Mesh | Skinned, Vertex, "world_position") => s("(model * vec4<f32>(v.position, 1.0)).xyz"),
        (Mesh | Skinned, Vertex, "world_normal") => s("normalize((model * vec4<f32>(v.normal, 0.0)).xyz)"),
        (Mesh | Skinned, Vertex, "vertex_color") => s("i.color"),
        (Mesh | Skinned, Vertex, "world_tangent") => s("normalize((model * vec4<f32>(v.tangent.xyz, 0.0)).xyz)"),
        (Mesh | Skinned, Vertex, "world_bitangent") => s(
            "(cross(normalize((model * vec4<f32>(v.normal, 0.0)).xyz), normalize((model * vec4<f32>(v.tangent.xyz, 0.0)).xyz)) * okami_sign(v.tangent.w))",
        ),
        (Mesh | Skinned, Vertex, "view_dir") => {
            s("normalize(globals.camera_position.xyz - (model * vec4<f32>(v.position, 1.0)).xyz)")
        }
        (Terrain, Vertex, "uv") => s("point.uv"),
        (Terrain, Vertex, "position") => s("point.position"),
        (Terrain, Vertex, "world_position") => s("point.world_position"),
        (Terrain, Vertex, "world_normal") => s("point.world_normal"),
        (Terrain, Vertex, "vertex_color") => s("vec4<f32>(1.0)"),
        (Terrain, Vertex, "view_dir") => s("normalize(globals.camera_position.xyz - point.world_position)"),
        (Sprite, Vertex, "uv") => s("corner.uv"),
        (Sprite, Vertex, "world_position") => s("corner.world_position"),
        (Sprite, Vertex, "world_normal") => s("corner.normal"),
        (Sprite, Vertex, "vertex_color") => s("sprite.color"),
        (Sprite, Vertex, "view_dir") => s("normalize(globals.camera_position.xyz - corner.world_position)"),
        (Text, Vertex, "uv") => s("corner.uv"),
        (Text, Vertex, "world_position") => s("world.xyz"),
        (Text, Vertex, "world_normal") => s("normalize(model[2].xyz)"),
        (Text, Vertex, "vertex_color") => s("glyph.color"),
        (Text, Vertex, "view_dir") => s("normalize(globals.camera_position.xyz - world.xyz)"),
        (Text, Vertex, "glyph_index") => s("f32(glyph.index)"),
        _ => None,
    }
}

pub(super) fn wgsl_type(ty: Type) -> &'static str {
    match ty {
        Type::F32 => "f32",
        Type::Vec2 => "vec2<f32>",
        Type::Vec3 => "vec3<f32>",
        Type::Vec4 => "vec4<f32>",
        Type::Bool => "bool",
        Type::Texture => "texture_2d<f32>",
        Type::Light => "OkamiLight",
        Type::Lights => "u32",
        // Never in a shader: checking refuses a mesh anywhere but a mesh
        // output's graph.
        Type::Mesh | Type::Tileset | Type::Brushes | Type::Prefab | Type::Lines => "f32",
    }
}

/// A slot's field type: a bool is an f32 (uniforms can't hold bools).
fn field_type(ty: Type) -> &'static str {
    if ty == Type::Bool { "f32" } else { wgsl_type(ty) }
}

fn literal(c: &Constant) -> String {
    let f = |v: f32| if v < 0.0 { format!("({v:?})") } else { format!("{v:?}") };
    match c {
        Constant::Bool(b) => b.to_string(),
        Constant::F32(v) => f(*v),
        other => {
            let parts: Vec<String> = other.floats().into_iter().map(f).collect();
            format!("{}({})", wgsl_type(other.ty()), parts.join(", "))
        }
    }
}

/// Bump when what [`generate`] writes changes: part of the version of every importer
/// whose files have shaders in them (generator files, glTF), so all are built again.
pub const SHADER_VERSION: u32 = 1;

/// The shader for `compiled`.
pub fn generate(compiled: &CompiledMaterial) -> String {
    if compiled.domain.is_texture() {
        return String::new(); // baked, not drawn
    }
    let mut out = String::new();
    let _ = writeln!(out, "// Generated by okami's material compiler (shader {}). Don't edit.", compiled.key);
    if !compiled.uniforms.is_empty() {
        out.push_str("\nstruct Material {\n");
        for slot in &compiled.uniforms {
            let _ = writeln!(out, "    {}: {},", slot.field, field_type(slot.ty));
        }
        out.push_str("};\n");
    }
    if !compiled.instance.is_empty() {
        out.push_str("\nstruct Instance {\n");
        for slot in &compiled.instance {
            let _ = writeln!(out, "    {}: {},", slot.field, field_type(slot.ty));
        }
        out.push_str("};\n");
    }
    if uses_lights(compiled) {
        out.push_str(LIGHT_HELPERS);
    }
    let code = || compiled.functions.iter().enumerate().filter_map(|(at, f)| Some((at as u32, f.wgsl.as_ref()?)));
    if code().any(|(_, f)| f.samples) {
        out.push_str(SAMPLE_HELPERS);
    }
    for (at, wgsl) in code() {
        let _ = write!(out, "\n{}\n", wgsl.text.trim());
        if wgsl.samples && compiled.vertex.as_ref().is_some_and(|g| calls(&g.block, at)) {
            let _ = write!(out, "\n{}\n", wgsl.per_vertex().1.trim());
        }
    }
    if uses_stage(compiled, &["world_tangent", "world_bitangent"]) {
        out.push_str(TANGENT_HELPERS);
    }
    let domain = compiled.domain;
    // Without a vertex graph, the renderer's default vertex stage for the
    // domain (its `VsOut` and `vs_main`) is used.
    if let (true, Some(graph)) = (has_vertex_stage(domain), &compiled.vertex) {
        out.push_str(&vs_out(compiled));
        out.push_str(&vertex(compiled, graph));
    }
    let fragment = fragment(compiled);
    // (Lit in a function it calls, or by itself.)
    let lit = ["okami_ambient(", "okami_light"].iter().any(|light| out.contains(light) || fragment.contains(light));
    out.push_str(&if lit && !kind(compiled).fullscreen() { occluded(&fragment) } else { fragment });
    if !kind(compiled).fullscreen() {
        out.push_str(&variants(compiled));
    }
    out
}

/// What the compiler writes into a shader that lights: which way a light
/// is from a point, and how much of it gets there.
pub const LIGHT_HELPERS: &str = "
fn okami_light_direction(light: OkamiLight, position: vec3<f32>) -> vec3<f32> {
    if light.kind == 0u {
        return normalize(-light.direction);
    }
    return normalize(light.position - position);
}

fn okami_light_attenuation(light: OkamiLight, position: vec3<f32>) -> f32 {
    if light.kind == 0u {
        // The light casting the shadow map's shadows: what of it gets here.
        return select(1.0, okami_shadow(position), light.shadow == 1u);
    }
    let d = length(light.position - position);
    let fade = saturate(1.0 - pow(d / max(light.range, 0.0001), 4.0));
    return fade * fade / (d * d + 1.0);
}
";

/// What functions in WGSL read textures with: `okami_sample`, given each
/// texture's sampler by [`super::wgsl_function`]; per vertex, where there
/// are no derivatives, the top mip.
pub(super) const SAMPLE_HELPERS: &str = "
fn okami_sample(image: texture_2d<f32>, image_sampler: sampler, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(image, image_sampler, uv);
}

fn okami_sample_top(image: texture_2d<f32>, image_sampler: sampler, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(image, image_sampler, uv, 0.0);
}
";

/// The sampler of texture `operand`: its slot's.
fn sampler(operand: &Operand) -> String {
    let slot = if let Base::Texture(n) = operand.base { n } else { 0 };
    format!("sampler{slot}")
}

/// Whether `block` calls function `function`.
fn calls(block: &[Instr], function: u32) -> bool {
    block.iter().any(|i| match &i.kind {
        InstrKind::Call { function: called, .. } => *called == function,
        InstrKind::ForEach { body, .. } => calls(body, function),
        InstrKind::Branch { then, otherwise, .. } => calls(then, function) || calls(otherwise, function),
        InstrKind::Op { .. } => false,
    })
}

const TANGENT_HELPERS: &str = "
fn okami_sign(w: f32) -> f32 {
    return select(-1.0, 1.0, w >= 0.0);
}

fn okami_tangent(normal: vec3<f32>, tangent: vec4<f32>) -> vec3<f32> {
    let n = normalize(normal);
    return normalize(tangent.xyz - n * dot(n, tangent.xyz));
}
";

/// Whether any stage reads one of the stage inputs `names`.
fn uses_stage(compiled: &CompiledMaterial, names: &[&str]) -> bool {
    fn operand(o: &Operand, names: &[&str]) -> bool {
        matches!(&o.base, Base::Stage(name) if names.contains(&name.as_str()))
    }
    fn block(b: &[Instr], names: &[&str]) -> bool {
        b.iter().any(|i| match &i.kind {
            InstrKind::Op { args, .. } | InstrKind::Call { args, .. } => args.iter().any(|a| operand(a, names)),
            InstrKind::ForEach { init, body, next } => {
                operand(init, names) || operand(next, names) || block(body, names)
            }
            InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                [condition, then_value, else_value].into_iter().any(|o| operand(o, names))
                    || block(then, names)
                    || block(otherwise, names)
            }
        })
    }
    compiled.stages().any(|(_, g)| block(&g.block, names) || g.outputs.iter().any(|(_, o)| operand(o, names)))
}

fn uses_lights(compiled: &CompiledMaterial) -> bool {
    fn block(b: &[Instr]) -> bool {
        b.iter().any(|i| match &i.kind {
            InstrKind::ForEach { .. } => true,
            InstrKind::Op { op, .. } => op.starts_with("light_"),
            InstrKind::Call { .. } => false,
            InstrKind::Branch { then, otherwise, .. } => block(then) || block(otherwise),
        })
    }
    compiled.stages().any(|(_, g)| block(&g.block))
        || compiled.functions.iter().any(|f| f.wgsl.as_ref().is_some_and(|w| w.light_helpers))
}

/// The fixed varyings of each domain with a vertex stage, then the graph's.
fn vs_out(compiled: &CompiledMaterial) -> String {
    let mut out = String::from(
        "\nstruct VsOut {\n    @builtin(position) clip: vec4<f32>,\n    @location(0) world_position: vec3<f32>,\n    @location(1) world_normal: vec3<f32>,\n    @location(2) uv: vec2<f32>,\n    @location(3) color: vec4<f32>,\n    @location(4) @interpolate(flat) param_slot: u32,\n",
    );
    let mut location = 5;
    match kind(compiled) {
        ShaderKind::Mesh | ShaderKind::Skinned => {
            out.push_str(
                "    @location(5) position: vec3<f32>,\n    @location(6) normal: vec3<f32>,\n    @location(7) world_tangent: vec4<f32>,\n",
            );
            location = 8;
        }
        ShaderKind::Terrain => {
            out.push_str("    @location(5) position: vec3<f32>,\n    @location(6) world_tangent: vec4<f32>,\n");
            location = 7;
        }
        ShaderKind::Text => {
            out.push_str("    @location(5) @interpolate(flat) glyph: f32,\n");
            location = 6;
        }
        _ => {}
    }
    // What `fs_id` writes (the renderer's default vertex stages have it too).
    let _ = writeln!(out, "    @location({location}) @interpolate(flat) entity: u32,");
    location += 1;
    for (k, ty) in compiled.varyings.iter().enumerate() {
        let _ = writeln!(out, "    @location({}) var{k}: {},", location + k, wgsl_type(*ty));
    }
    out.push_str("};\n");
    out
}

/// `vs_main` with `graph`: the fixed fields (as the renderer's default
/// vertex stage writes them, with the graph's `offset` and `normal`), then
/// the varyings.
fn vertex(compiled: &CompiledMaterial, graph: &StageGraph) -> String {
    let mut out = String::from("\n@vertex\n");
    let instance = !compiled.instance.is_empty();
    let (head, tail) = match kind(compiled) {
        ShaderKind::Mesh | ShaderKind::Skinned => {
            let (input, model) = if kind(compiled) == ShaderKind::Mesh {
                ("v: VertexIn", "instance_model(i)")
            } else {
                ("v: SkinnedVertexIn", "instance_model(i) * skin_matrix(v, i)")
            };
            (
                format!(
                    "fn vs_main({input}, i: InstanceIn) -> VsOut {{\n    let model = {model};\n{}",
                    if instance { "    let inst = instance_data(i);\n" } else { "" }
                ),
                "    let local_normal = NORMAL;\n    let local = v.position + OFFSET;\n    let world = model * vec4<f32>(local, 1.0);\n    var out: VsOut;\n    out.clip = globals.view_proj * world;\n    out.world_position = world.xyz;\n    out.world_normal = normalize((model * vec4<f32>(local_normal, 0.0)).xyz);\n    out.uv = v.uv;\n    out.color = i.color;\n    out.param_slot = i.param_slot;\n    out.entity = i.entity;\n    out.position = local;\n    out.normal = local_normal;\n    out.world_tangent = vec4<f32>((model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);\n".to_owned(),
            )
        }
        ShaderKind::Sprite => (
            format!(
                "fn vs_main(@builtin(vertex_index) vertex: u32, sprite: SpriteIn) -> VsOut {{\n    let corner = sprite_corner(vertex, sprite);\n{}",
                if instance { "    let inst = instance_data(sprite);\n" } else { "" }
            ),
            "    var out: VsOut;\n    out.clip = globals.view_proj * vec4<f32>(corner.world_position, 1.0);\n    out.world_position = corner.world_position;\n    out.world_normal = corner.normal;\n    out.uv = corner.uv;\n    out.color = sprite.color;\n    out.param_slot = sprite.param_slot;\n    out.entity = sprite.entity;\n".to_owned(),
        ),
        ShaderKind::Terrain => (
            format!(
                "fn vs_main(@builtin(vertex_index) vertex: u32, patch_in: PatchIn) -> VsOut {{\n    let point = terrain_point(vertex, patch_in);\n{}",
                if instance { "    let inst = instance_data(patch_in);\n" } else { "" }
            ),
            "    var out: VsOut;\n    out.clip = globals.view_proj * vec4<f32>(point.world_position, 1.0);\n    out.world_position = point.world_position;\n    out.world_normal = point.world_normal;\n    out.uv = point.uv;\n    out.color = vec4<f32>(1.0);\n    out.param_slot = patch_in.param_slot;\n    out.entity = patch_in.entity;\n    out.position = point.position;\n    out.world_tangent = point.world_tangent;\n".to_owned(),
        ),
        ShaderKind::Text => (
            format!(
                "fn vs_main(@builtin(vertex_index) vertex: u32, glyph: GlyphIn) -> VsOut {{\n    let corner = glyph_corner(vertex, glyph);\n    let model = instance_model(glyph);\n    let world = model * vec4<f32>(corner.position, 0.0, 1.0);\n{}",
                if instance { "    let inst = instance_data(glyph);\n" } else { "" }
            ),
            // The offset moves the glyph in the text's plane, after the
            // graph read `world` (as a mesh's reads the unmoved vertex).
            "    let placed = model * vec4<f32>(corner.position + (OFFSET).xy, 0.0, 1.0);\n    var out: VsOut;\n    out.clip = globals.view_proj * placed;\n    out.world_position = placed.xyz;\n    out.world_normal = normalize(model[2].xyz);\n    out.uv = corner.uv;\n    out.color = glyph.color;\n    out.param_slot = glyph.param_slot;\n    out.entity = glyph.entity;\n    out.glyph = f32(glyph.index);\n".to_owned(),
        ),
        ShaderKind::Sky | ShaderKind::Post => unreachable!("its vertex stage is its prelude's"),
    };
    out.push_str(&head);
    let mut writer = Writer::new(compiled, Stage::Vertex, graph);
    writer.block(&graph.block, 1);
    let output = |name: &str, want: Type, writer: &Writer| {
        graph.outputs.iter().find(|(n, _)| n == name).map(|(_, o)| writer.widened(o, want))
    };
    let normal = output("normal", Type::Vec3, &writer).unwrap_or_else(|| "v.normal".to_owned());
    let offset = output("offset", Type::Vec3, &writer).unwrap_or_else(|| "vec3<f32>(0.0)".to_owned());
    out.push_str(&writer.out);
    out.push_str(&tail.replace("NORMAL", &normal).replace("OFFSET", &offset));
    for (k, ty) in compiled.varyings.iter().enumerate() {
        if let Some(value) = output(&format!("varying{k}"), *ty, &writer) {
            let _ = writeln!(out, "    out.var{k} = {value};");
        }
    }
    out.push_str("    return out;\n}\n");
    without_unused_instance(out)
}

/// `function` without its `let inst = ..` line if nothing reads `inst`,
/// nor its [`SURFACE`] if nothing reads that.
fn without_unused_instance(function: String) -> String {
    let code = function.replace(SURFACE, "");
    let surface = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|word| word == "surface");
    let function = if surface { function } else { code };
    if function.contains("inst.") {
        return function;
    }
    function.lines().filter(|l| !l.trim_start().starts_with("let inst = ")).map(|l| format!("{l}\n")).collect()
}

/// The first line of a terrain material's fragment stage: the ground's
/// normal. Read once and first, since WGSL lets a texture be sampled at the
/// right level only where every pixel goes (not in a branch).
const SURFACE: &str = "    let surface = terrain_normal(in.uv);\n";

/// The fragment stage's parameters.
fn fragment_input(compiled: &CompiledMaterial) -> String {
    let mut input = match kind(compiled) {
        ShaderKind::Sky => "in: SkyIn",
        ShaderKind::Post => "in: PostIn",
        _ => "in: VsOut",
    }
    .to_owned();
    if uses_stage(compiled, &["front_facing"]) {
        input.push_str(", @builtin(front_facing) front: bool");
    }
    input
}

/// Whether the renderer draws `compiled`'s things in part while they come and go
/// (okami-visual's `fade.wgsl`): not the ground, nor what covers the picture.
fn fades(compiled: &CompiledMaterial) -> bool {
    !kind(compiled).fullscreen() && kind(compiled) != ShaderKind::Terrain
}

/// `fragment`, its colour darkened where what's near keeps the light out
/// (okami-visual's `okami_occluded`): what's lit, not what only glows.
fn occluded(fragment: &str) -> String {
    let Some((before, rest)) = fragment.split_once(COLOR) else { return fragment.to_owned() };
    let Some((color, after)) = rest.split_once(";\n") else { return fragment.to_owned() };
    format!("{before}{COLOR}okami_occluded({color}, in.clip);\n{after}")
}

/// What a fragment stage returns, worked out before any pixel is left out: Mesa's
/// software renderer crashes on a texture read after that.
const COLOR: &str = "    let okami_color = ";

/// What's drawn in part: leave out the pixels that aren't there.
const FADE: &str = "    okami_fade(in.clip, in.entity);\n";

fn fragment(compiled: &CompiledMaterial) -> String {
    let input = fragment_input(compiled);
    let mut out = format!("\n@fragment\nfn fs_main({input}) -> @location(0) vec4<f32> {{\n");
    if kind(compiled) == ShaderKind::Terrain {
        out.push_str(SURFACE);
    }
    if !compiled.instance.is_empty() {
        out.push_str("    let inst = instances[in.param_slot];\n");
    }
    let graph = &compiled.fragment;
    let mut writer = Writer::new(compiled, Stage::Fragment, graph);
    writer.block(&graph.block, 1);
    out.push_str(&writer.out);
    let find = |name: &str| graph.outputs.iter().find(|(n, _)| n == name).map(|(_, o)| o);
    let opacity = find("opacity").map(|o| writer.widened(o, Type::F32)).unwrap_or_else(|| "1.0".to_owned());
    let color = match find("color") {
        Some(o) => {
            let (e, ty) = writer.operand(o);
            match ty {
                Type::Vec4 => e,
                Type::Vec3 => format!("vec4<f32>({e}, {opacity})"),
                _ => format!("vec4<f32>(vec3<f32>({e}), {opacity})"),
            }
        }
        None => format!("vec4<f32>(1.0, 1.0, 1.0, {opacity})"),
    };
    let color = if fades(compiled) { format!("okami_tint({color}, in.color)") } else { color };
    let _ = writeln!(out, "{COLOR}{color};");
    if fades(compiled) {
        out.push_str(FADE);
    }
    if let Some(discard) = find("discard") {
        let _ = writeln!(out, "    if {} {{\n        discard;\n    }}", writer.operand(discard).0);
    }
    out.push_str("    return okami_color;\n}\n");
    without_unused_instance(out)
}

/// The variants' fragment stages, `fs_coverage` and `fs_id`: only the
/// instructions `discard` and the opacity need (`opacity`, or a vec4
/// colour's alpha), then the cut-off (a blended
/// material's pipelines set `okami_cutoff`; an opaque one's leave it at 0,
/// which no opacity is below).
fn variants(compiled: &CompiledMaterial) -> String {
    let graph = &compiled.fragment;
    let find = |name: &str| graph.outputs.iter().find(|(n, _)| n == name).map(|(_, o)| o);
    let (discard, opacity) = (find("discard"), find("opacity"));
    let mut writer = Writer::new(compiled, Stage::Fragment, graph);
    // Without an `opacity`, a vec4 colour's alpha is the opacity.
    let alpha = match opacity {
        Some(_) => None,
        None => find("color").filter(|o| writer.operand(o).1 == Type::Vec4),
    };
    let block = needed(&graph.block, discard.into_iter().chain(opacity).chain(alpha));
    writer.block(&block, 1);
    let mut body = String::new();
    if kind(compiled) == ShaderKind::Terrain {
        body.push_str(SURFACE);
    }
    if !compiled.instance.is_empty() {
        body.push_str("    let inst = instances[in.param_slot];\n");
    }
    body.push_str(&writer.out);
    if let Some(discard) = discard {
        let _ = writeln!(body, "    if {} {{\n        discard;\n    }}", writer.operand(discard).0);
    }
    let opacity = match (opacity, alpha) {
        (Some(opacity), _) => Some(writer.widened(opacity, Type::F32)),
        (None, Some(color)) => Some(format!("({}).w", writer.operand(color).0)),
        (None, None) => None,
    };
    if let Some(opacity) = opacity {
        let _ = writeln!(body, "    if {opacity} < okami_cutoff {{\n        discard;\n    }}");
    }
    let input = fragment_input(compiled);
    // (A click is on one thing: the one there's more of.)
    let (fade, whole) = if fades(compiled) { (FADE, "    okami_fade_whole(in.entity);\n") } else { ("", "") };
    let coverage = without_unused_instance(format!("\n@fragment\nfn fs_coverage({input}) {{\n{body}{fade}}}\n"));
    let id = without_unused_instance(format!(
        "\n@fragment\nfn fs_id({input}) -> @location(0) u32 {{\n{body}{whole}    return okami_entity(in.entity);\n}}\n"
    ));
    format!(
        "\n// The opacity below which the variants leave a fragment out (set per pipeline).\noverride okami_cutoff: f32 = 0.0;\n{coverage}{id}"
    )
}

/// The instructions of `block` that `outputs` need (with everything inside
/// the loops and branches they keep). Instructions only read earlier ones,
/// so one pass from the end finds them all.
fn needed<'a>(block: &[Instr], outputs: impl Iterator<Item = &'a Operand>) -> Vec<Instr> {
    fn reads(operand: &Operand, into: &mut HashSet<u32>) {
        if let Base::Value(n) | Base::Acc(n) = operand.base {
            into.insert(n);
        }
    }
    fn instr_reads(instr: &Instr, into: &mut HashSet<u32>) {
        match &instr.kind {
            InstrKind::Op { args, .. } | InstrKind::Call { args, .. } => args.iter().for_each(|a| reads(a, into)),
            InstrKind::ForEach { init, body, next } => {
                reads(init, into);
                reads(next, into);
                body.iter().for_each(|i| instr_reads(i, into));
            }
            InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                [condition, then_value, else_value].into_iter().for_each(|o| reads(o, into));
                then.iter().chain(otherwise).for_each(|i| instr_reads(i, into));
            }
        }
    }
    let mut wanted = HashSet::new();
    outputs.for_each(|o| reads(o, &mut wanted));
    let mut kept: Vec<Instr> = Vec::new();
    for instr in block.iter().rev() {
        if wanted.contains(&instr.id) {
            instr_reads(instr, &mut wanted);
            kept.push(instr.clone());
        }
    }
    kept.reverse();
    kept
}

/// Writes a stage's instructions.
struct Writer<'c> {
    compiled: &'c CompiledMaterial,
    stage: Stage,
    types: HashMap<u32, Type>,
    /// The instructions giving a struct: which function's.
    structs: HashMap<u32, u32>,
    out: String,
}

impl<'c> Writer<'c> {
    fn new(compiled: &'c CompiledMaterial, stage: Stage, graph: &StageGraph) -> Self {
        fn collect(block: &[Instr], types: &mut HashMap<u32, Type>, calls: &mut HashMap<u32, u32>) {
            for instr in block {
                types.insert(instr.id, instr.ty);
                match &instr.kind {
                    InstrKind::ForEach { body, .. } => collect(body, types, calls),
                    InstrKind::Branch { then, otherwise, .. } => {
                        collect(then, types, calls);
                        collect(otherwise, types, calls);
                    }
                    InstrKind::Call { function, .. } => {
                        calls.insert(instr.id, *function);
                    }
                    InstrKind::Op { .. } => {}
                }
            }
        }
        let mut types = HashMap::new();
        let mut structs = HashMap::new();
        collect(&graph.block, &mut types, &mut structs);
        structs.retain(|_, f| compiled.functions[*f as usize].wgsl.as_ref().is_some_and(|w| w.returns_struct));
        Self { compiled, stage, types, structs, out: String::new() }
    }

    fn block(&mut self, block: &[Instr], depth: usize) {
        let pad = "    ".repeat(depth);
        for instr in block {
            let v = format!("v{}", instr.id);
            let ty = wgsl_type(instr.ty);
            match &instr.kind {
                InstrKind::Op { op, args } => {
                    let expr = self.op(op, args, instr.ty);
                    let _ = writeln!(self.out, "{pad}let {v}: {ty} = {expr};");
                }
                InstrKind::Call { function, args } => {
                    let function = &self.compiled.functions[*function as usize];
                    let mut given = Vec::with_capacity(args.len());
                    for (input, arg) in function.inputs.iter().zip(args) {
                        given.push(self.widened(arg, input.ty));
                        // A texture goes with its sampler.
                        if input.ty == Type::Texture {
                            given.push(sampler(arg));
                        }
                    }
                    let name = match &function.wgsl {
                        Some(w) if w.samples && self.stage == Stage::Vertex => w.per_vertex().0,
                        Some(w) => w.name.clone(),
                        None => String::new(),
                    };
                    let _ = writeln!(self.out, "{pad}let {v} = {name}({});", given.join(", "));
                }
                InstrKind::ForEach { init, body, next } => {
                    let n = format!("n{}", instr.id);
                    let _ = writeln!(self.out, "{pad}var {v}: {ty} = {};", self.widened(init, instr.ty));
                    let _ = writeln!(self.out, "{pad}for (var {n} = 0u; {n} < okami_light_count(); {n} += 1u) {{");
                    let _ = writeln!(self.out, "{pad}    let item{} = okami_light({n});", instr.id);
                    self.block(body, depth + 1);
                    let _ = writeln!(self.out, "{pad}    {v} = {};", self.widened(next, instr.ty));
                    let _ = writeln!(self.out, "{pad}}}");
                }
                InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                    let (condition, _) = self.operand(condition);
                    let _ = writeln!(self.out, "{pad}var {v}: {ty};");
                    let _ = writeln!(self.out, "{pad}if {condition} {{");
                    self.block(then, depth + 1);
                    let _ = writeln!(self.out, "{pad}    {v} = {};", self.widened(then_value, instr.ty));
                    let _ = writeln!(self.out, "{pad}}} else {{");
                    self.block(otherwise, depth + 1);
                    let _ = writeln!(self.out, "{pad}    {v} = {};", self.widened(else_value, instr.ty));
                    let _ = writeln!(self.out, "{pad}}}");
                }
            }
        }
    }

    /// An operand's WGSL and type.
    fn operand(&self, operand: &Operand) -> (String, Type) {
        let slot = |prefix: &str, slots: &[Slot], n: u32| {
            let slot = &slots[n as usize];
            match slot.ty {
                Type::Bool => (format!("({prefix}.{} != 0.0)", slot.field), Type::Bool),
                ty => (format!("{prefix}.{}", slot.field), ty),
            }
        };
        let (mut e, mut ty) = match &operand.base {
            Base::Value(n) | Base::Acc(n) => (format!("v{n}"), self.types.get(n).copied().unwrap_or(Type::F32)),
            Base::Uniform(n) => slot("material", &self.compiled.uniforms, *n),
            Base::Instance(n) => slot("inst", &self.compiled.instance, *n),
            Base::Texture(n) => (format!("texture{n}"), Type::Texture),
            Base::Stage(name) => (
                stage_input(kind(self.compiled), self.stage, name).unwrap_or_else(|| format!("/* no {name} */ 0.0")),
                ops::stage_input(name).unwrap_or(Type::F32),
            ),
            Base::Varying(k) => (format!("in.var{k}"), self.compiled.varyings[*k as usize]),
            Base::Item(f) => (format!("item{f}"), Type::Light),
            Base::Literal(c) => (literal(c), c.ty()),
        };
        let mut path = operand.path.as_slice();
        if let (Base::Value(n), Some((output, rest))) = (&operand.base, path.split_first())
            && let Some(function) = self.structs.get(n)
        {
            let outputs = &self.compiled.functions[*function as usize].outputs;
            ty = outputs.iter().find(|(name, _)| name == output).map_or(Type::F32, |(_, ty)| *ty);
            e = format!("{e}.{output}");
            path = rest;
        }
        for part in path {
            if ty == Type::Light {
                ty = ops::light_field(part).unwrap_or(Type::F32);
                e = format!("{e}.{part}");
            } else {
                let width = part.len();
                let wide = Type::float(width).unwrap_or(Type::F32);
                e = match (ty, width) {
                    (Type::F32, 1) => e,
                    (Type::F32, _) => format!("{}({e})", wgsl_type(wide)),
                    _ => format!("({e}).{part}"),
                };
                ty = wide;
            }
        }
        (e, ty)
    }

    /// An operand, an f32 widened to `to` if `to` is a vector.
    fn widened(&self, operand: &Operand, to: Type) -> String {
        let (e, ty) = self.operand(operand);
        if ty == Type::F32 && to.is_vector() { format!("{}({e})", wgsl_type(to)) } else { e }
    }

    fn op(&self, op: &str, args: &[Operand], ty: Type) -> String {
        let all = |to: Type| args.iter().map(|a| self.widened(a, to)).collect::<Vec<_>>();
        let raw = || args.iter().map(|a| self.operand(a)).collect::<Vec<_>>();
        // The widest argument's type, for ops that reduce to an f32.
        let common = || {
            let width = raw().iter().filter_map(|(_, t)| t.width()).max().unwrap_or(1);
            Type::float(width).unwrap_or(Type::F32)
        };
        let call = |name: &str, args: Vec<String>| format!("{name}({})", args.join(", "));
        let binary = |sym: &str, args: Vec<String>| format!("({} {sym} {})", args[0], args[1]);
        match op {
            "add" => binary("+", all(ty)),
            "sub" => binary("-", all(ty)),
            "mul" => binary("*", all(ty)),
            "div" => binary("/", all(ty)),
            "neg" => format!("(-{})", all(ty)[0]),
            "interpolate" | "value" => all(ty)[0].clone(),
            "dot" | "distance" | "length" => call(op, all(common())),
            "vec2" | "vec3" | "vec4" | "append" => call(wgsl_type(ty), raw().into_iter().map(|(e, _)| e).collect()),
            "lt" => binary("<", all(Type::F32)),
            "le" => binary("<=", all(Type::F32)),
            "gt" => binary(">", all(Type::F32)),
            "ge" => binary(">=", all(Type::F32)),
            "eq" => binary("==", all(Type::F32)),
            "ne" => binary("!=", all(Type::F32)),
            "and" => binary("&&", all(Type::Bool)),
            "or" => binary("||", all(Type::Bool)),
            "not" => format!("(!{})", all(Type::Bool)[0]),
            "select" => {
                let (condition, _) = self.operand(&args[0]);
                format!("select({}, {}, {condition})", self.widened(&args[2], ty), self.widened(&args[1], ty))
            }
            "sample" => {
                let (texture, _) = self.operand(&args[0]);
                let sampler = sampler(&args[0]);
                let (uv, _) = self.operand(&args[1]);
                match self.stage {
                    // No derivatives per vertex: the top mip.
                    Stage::Vertex => format!("textureSampleLevel({texture}, {sampler}, {uv}, 0.0)"),
                    Stage::Fragment => format!("textureSample({texture}, {sampler}, {uv})"),
                }
            }
            "env_brdf" => call("okami_env_brdf", raw().into_iter().map(|(e, _)| e).collect()),
            "picture" | "picture_distance" => call(&format!("okami_{op}"), raw().into_iter().map(|(e, _)| e).collect()),
            "light_direction" | "light_attenuation" => {
                call(&format!("okami_{op}"), raw().into_iter().map(|(e, _)| e).collect())
            }
            // Componentwise functions, named as in WGSL.
            name => call(name, all(ty)),
        }
    }
}
