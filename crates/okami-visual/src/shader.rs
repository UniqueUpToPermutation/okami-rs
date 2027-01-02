//! Shader descriptions, composition and error-tolerant compilation.
//!
//! A user shader (an [`okami_asset::Shader`], its kind saying which pass it
//! is for) is never compiled on its own. It is glued together as:
//!
//! ```text
//!   GLOBALS_WGSL           (shared by every kind: group 0)
//! + MATERIAL_WGSL          (the material: group 1)
//! + <the kind's prelude>   (its pass's contract: vertex inputs, helpers)
//! + <its default vertex>   (`VsOut`, `vs_main`: if the source has no vs_main)
//! + <user source>          (vs_main / fs_main, generated from a material)
//! ```
//!
//! Compilation errors are *returned*, not panicked on: GpuUploader logs them
//! and a shader replaced by a broken one keeps its previous backend.

use std::sync::Arc;

use okami_asset::{BlendMode, ShaderKind};

use crate::{
    RenderContext, RenderError,
    backend::ShaderBackend,
    params::{ParamLayout, declares_struct},
    post, skinned_mesh, sky, sprite, static_mesh, terrain, text,
};

/// Which fragment stage a pipeline draws a material's shader with
/// (design/render-passes.md §3). Every variant shares the shader's
/// `vs_main`, so each puts every vertex where the main one does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    /// `fs_main`: the picture.
    Main,
    /// `fs_coverage`: depth only, the fragments the material leaves out
    /// left out (its `discard`, and a blended one's opacity below 0.5); what's
    /// fading there while more than half of it is. Ambient occlusion's depth.
    Coverage,
    /// `fs_id`: coverage, writing the drawing entity's index + 1 into an
    /// [`ID_FORMAT`] target.
    Id,
    /// Coverage into the shadow map: depth only, pushed back a little
    /// (depth bias) so a surface doesn't shadow itself.
    Shadow,
    /// A mesh's triangles as their edges, in one colour, the far side's too
    /// ([`View::wireframe`](crate::View)). Its fragment stage is the
    /// renderer's own, so every material has it.
    Wire,
}

/// The format of the [`Variant::Id`] target.
pub const ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

/// The opacity below which a blended material's variants leave a fragment
/// out (`okami_cutoff` in the generated shader).
const BLENDED_CUTOFF: f64 = 0.5;

/// [`Variant::Wire`]'s fragment stage. It reads nothing of what the material's
/// vertex stage hands on.
const WIRE_WGSL: &str = "@fragment fn fs_wire() -> @location(0) vec4<f32> { return vec4<f32>(0.42, 0.5, 0.62, 1.0); }";

/// Frame-wide uniforms, bound at `@group(0)` for every kind of shader.
/// Must match `GlobalsUniform` in `context.rs` byte for byte.
pub const GLOBALS_WGSL: &str = r#"
// ---- okami globals (group 0) ----
struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,  // clip space -> world space
    view: mat4x4<f32>,           // world space -> view space; its rows are the camera's right/up/back
    camera_position: vec4<f32>,  // xyz = eye position
    resolution: vec2<f32>,       // render target size in pixels
    time: f32,                   // simulation time, seconds
    delta_time: f32,             // time since the previous rendered frame
};
@group(0) @binding(0) var<uniform> globals: Globals;

// The scene's lights (`Light` components): the first 16, directional first.
struct OkamiLight {
    position: vec3<f32>,   // a point light's
    kind: u32,             // 0: directional, 1: point
    color: vec3<f32>,      // linear RGB
    intensity: f32,
    direction: vec3<f32>,  // where a directional light shines, length 1
    range: f32,            // a point light's reach
    shadow: u32,           // 1: its shadows are in the shadow map
};
struct OkamiLights {
    ambient: vec3<f32>,  // the scene's ambient light (`Ambient`): colour x intensity
    count: u32,
    lights: array<OkamiLight, 16>,
};
@group(0) @binding(1) var<uniform> okami_lights: OkamiLights;

fn okami_light_count() -> u32 {
    return min(okami_lights.count, 16u);
}

fn okami_light(i: u32) -> OkamiLight {
    return okami_lights.lights[i];
}

// The scene's ambient light: from every direction alike (black without one).
fn okami_ambient() -> vec3<f32> {
    return okami_lights.ambient;
}

// How much of the light round it reaches what's drawn there
// (docs/design/ssao.md): (how open, 0 to 1; how far in front of the camera).
// One texel: this view has none.
@group(0) @binding(7) var okami_occlusion_map: texture_2d<f32>;

// A lit surface's colour, darker in corners and creases: the material compiler
// writes it round what a fragment at `pixel` (`@builtin(position)`) returns.
fn okami_occluded(color: vec4<f32>, pixel: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(color.rgb * okami_occlusion(pixel), color.a);
}

// How much of it reaches the fragment at `pixel`. What was measured counts only
// where it's of something as far away: not behind glass, nor beside an edge.
fn okami_occlusion(pixel: vec4<f32>) -> f32 {
    let size = vec2<i32>(textureDimensions(okami_occlusion_map));
    if size.x <= 1 {
        return 1.0;
    }
    let uv = pixel.xy / globals.resolution;
    let world = globals.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, pixel.z, 1.0);
    let distance = -(globals.view * vec4<f32>(world.xyz / world.w, 1.0)).z;
    let at = uv * vec2<f32>(size) - 0.5;
    let first = floor(at + 0.001);
    let part = clamp(at - first, vec2<f32>(0.0), vec2<f32>(1.0));
    // Nearly always: the pixel itself, measured at the picture's own size.
    let itself = textureLoad(okami_occlusion_map, clamp(vec2<i32>(round(at)), vec2<i32>(0), size - 1), 0).xy;
    if f32(size.x) >= globals.resolution.x && abs(itself.y - distance) < 0.02 * distance {
        return itself.x;
    }
    var open = 0.0;
    var weights = 0.0;
    // The four round it; those it isn't between, hardly, for where the
    // nearest is of something else.
    for (var i = -1; i <= 1; i += 1) {
        for (var j = -1; j <= 1; j += 1) {
            let side = vec2<f32>(f32(i), f32(j));
            let near = max(vec2<f32>(1.0) - abs(side - part), vec2<f32>(0.0));
            let texel = clamp(vec2<i32>(first) + vec2<i32>(i, j), vec2<i32>(0), size - 1);
            let there = textureLoad(okami_occlusion_map, texel, 0).xy;
            let same = saturate(2.0 - abs(there.y - distance) / (0.02 * distance));
            let weight = (near.x * near.y + 0.001) * same;
            open += there.x * weight;
            weights += weight;
        }
    }
    // (As much less as less is known: no seam where it ends.)
    return mix(1.0, open / max(weights, 1e-6), saturate(weights * 1000.0));
}

// The environment BRDF table: how much a GGX surface reflects of light from
// every direction alike, F0 * x + y, by n.v (across) and roughness (down);
// baked by `cargo xtask env-brdf` (okami_asset::env_brdf).
@group(0) @binding(5) var okami_env_brdf_table: texture_2d<f32>;
@group(0) @binding(6) var okami_env_brdf_sampler: sampler;

fn okami_env_brdf(n_dot_v: f32, roughness: f32) -> vec2<f32> {
    let at = saturate(vec2<f32>(n_dot_v, roughness));
    return textureSampleLevel(okami_env_brdf_table, okami_env_brdf_sampler, at, 0.0).xy;
}

// The shadow maps: depth seen from the light that casts shadows (the
// light whose `shadow` is 1), one per cascade, each over a slice of the
// camera's view (the nearest first).
struct OkamiShadow {
    view_proj: array<mat4x4<f32>, 4>,  // world space -> each map's clip space
    splits: vec4<f32>,                 // each slice's far end, in front of the camera
    bias: vec4<f32>,                   // each map's depth subtracted before comparing
    blend_from: vec4<f32>,             // where each slice starts turning into the next one
    texel: f32,                        // one texel, in a map's 0..1
    count: u32,                        // cascades in use
};
@group(0) @binding(2) var<uniform> okami_shadow_info: OkamiShadow;
@group(0) @binding(3) var okami_shadow_map: texture_depth_2d_array;
@group(0) @binding(4) var okami_shadow_sampler: sampler_comparison;

// How much of the casting light reaches `position` (world space) by one
// cascade's map: 1 lit, 0 in shadow, between at shadows' edges (3x3
// samples, each filtered). Lit outside the map.
fn okami_shadow_in(cascade: u32, position: vec3<f32>) -> f32 {
    let clip = okami_shadow_info.view_proj[cascade] * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || ndc.z > 1.0 {
        return 1.0;
    }
    let depth = ndc.z - okami_shadow_info.bias[cascade];
    var lit = 0.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * okami_shadow_info.texel;
            lit += textureSampleCompareLevel(okami_shadow_map, okami_shadow_sampler, at, i32(cascade), depth);
        }
    }
    return lit / 9.0;
}

// How much of the casting light reaches `position` (world space), from the
// map of the slice it's in; near the slice's far end blended with the next
// slice's, so no line shows where a coarser map takes over (only there are
// two maps read). Beyond the last slice: lit (fading out over its last tenth).
fn okami_shadow(position: vec3<f32>) -> f32 {
    let count = min(okami_shadow_info.count, 4u);
    let distance = -(globals.view * vec4<f32>(position, 1.0)).z;
    var cascade = 0u;
    for (var i = 0u; i < count; i += 1u) {
        if distance > okami_shadow_info.splits[i] {
            cascade = i + 1u;
        }
    }
    if cascade >= count {
        return 1.0;
    }
    var lit = okami_shadow_in(cascade, position);
    let blend_from = okami_shadow_info.blend_from[cascade];
    if cascade + 1u < count && distance > blend_from {
        let next = smoothstep(blend_from, okami_shadow_info.splits[cascade], distance);
        lit = mix(lit, okami_shadow_in(cascade + 1u, position), next);
    }
    let far = okami_shadow_info.splits[count - 1u];
    let fade = smoothstep(far * 0.9, far, distance);
    return mix(lit, 1.0, fade);
}
"#;

/// The material WGSL contract, included in every shader (`@group(1)`).
pub(crate) const MATERIAL_WGSL: &str = include_str!("material.wgsl");
/// Drawing in part ([`Fade`](crate::Fade)): in every kind's that's made of instances.
pub(crate) const FADE_WGSL: &str = include_str!("fade.wgsl");

/// `GLOBALS_WGSL` + each of `parts` + the user's source.
pub(crate) fn compose(parts: &[&str], user_source: &str) -> String {
    let mut out = String::from(GLOBALS_WGSL);
    for part in parts {
        out.push_str(part);
    }
    out.push_str("\n// ---- user shader ----\n");
    out.push_str(user_source);
    out
}

/// [`compose`], plus an empty placeholder for each struct in `structs` the
/// user's shader doesn't declare (preludes refer to them).
pub(crate) fn compose_with_structs(parts: &[&str], user_source: &str, structs: &[&str]) -> String {
    let mut out = compose(parts, user_source);
    for &name in structs {
        if !declares_struct(user_source, name) {
            out.push_str(&format!(
                "\n// (no `struct {name}` declared: empty placeholder)\nstruct {name} {{ _unused: vec4<f32> }};\n"
            ));
        }
    }
    out
}

/// Whether `source` uses the identifier `word` outside `//` comments.
/// Errs towards `true` (e.g. inside `/* */` comments), so it is safe for
/// "is this feature *not* used?" checks.
pub(crate) fn mentions(source: &str, word: &str) -> bool {
    source.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == word)
    })
}

/// Whether `source` reads the time (outside line comments).
fn reads_time(source: &str) -> bool {
    let code = |line: &str| line.split("//").next().unwrap_or("").replace(' ', "");
    source.lines().map(code).any(|line| line.contains("globals.time") || line.contains("globals.delta_time"))
}

/// Read the parameter struct bound at `@group(group) @binding(0)` from a
/// composed shader source.
pub(crate) fn reflect_params(label: &str, source: &str, group: u32) -> Result<ParamLayout, RenderError> {
    ParamLayout::reflect(source, group, 0).map_err(|message| RenderError::ShaderParams { label: label.to_owned(), message })
}

/// Run `build` while capturing wgpu validation errors, returning them as a
/// [`RenderError::ShaderCompile`] instead of letting wgpu's default handler
/// panic.
///
/// In the browser the answer comes later and can't be waited for: what
/// `build` made is returned, and an error only logged when it comes.
/// [`build_shader`] checks the source itself first there.
pub(crate) fn capture_errors<T>(device: &wgpu::Device, label: &str, build: impl FnOnce() -> T) -> Result<T, RenderError> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = build();
    let error = scope.pop();
    #[cfg(not(target_arch = "wasm32"))]
    match pollster::block_on(error) {
        None => Ok(value),
        Some(err) => Err(RenderError::ShaderCompile { label: label.to_owned(), message: err.to_string() }),
    }
    #[cfg(target_arch = "wasm32")]
    {
        let label = label.to_owned();
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(err) = error.await {
                log::error!("render: {}", RenderError::ShaderCompile { label, message: err.to_string() });
            }
        });
        Ok(value)
    }
}

/// Check a whole WGSL module without the GPU, as wgpu does natively: in the
/// browser, whose own answer comes too late ([`capture_errors`]), so that a
/// broken shader isn't used there either.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn check_source(label: &str, source: &str) -> Result<(), RenderError> {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let failed = |message| RenderError::ShaderCompile { label: label.to_owned(), message };
    let module = naga::front::wgsl::parse_str(source).map_err(|e| failed(e.emit_to_string(source)))?;
    // Default: what WebGPU has without asking for more.
    let checked = Validator::new(ValidationFlags::all(), Capabilities::default()).validate(&module);
    checked.map(drop).map_err(|e| failed(e.emit_to_string(source)))
}

/// The bind group of `struct Instance` blocks for `kind` (none for the sky).
pub(crate) fn instance_group(kind: ShaderKind) -> Option<u32> {
    match kind {
        ShaderKind::Sky => None,
        ShaderKind::Mesh | ShaderKind::Sprite => Some(2),
        ShaderKind::Skinned | ShaderKind::Text | ShaderKind::Terrain | ShaderKind::Post => Some(3),
    }
}

/// The whole module a shader of `kind` with WGSL `source` compiles as: the
/// globals, the material contract, the kind's prelude, the source, and
/// placeholders for the `Material` / `Instance` structs it doesn't declare.
/// A source without a `vs_main` (a material without a vertex graph) gets
/// the kind's default vertex stage (`DEFAULT_VERTEX`: `struct VsOut` and
/// `vs_main`); the sky's and an effect's vertex stage is always their prelude's.
pub fn compose_shader(kind: ShaderKind, source: &str) -> String {
    match kind {
        ShaderKind::Sky => compose_with_structs(&[MATERIAL_WGSL, sky::PRELUDE], source, &["Material"]),
        ShaderKind::Post => compose_with_structs(&[MATERIAL_WGSL, post::PRELUDE], source, &["Material", "Instance"]),
        _ => {
            let (prelude, vertex) = match kind {
                ShaderKind::Mesh => (static_mesh::PRELUDE, static_mesh::DEFAULT_VERTEX),
                ShaderKind::Skinned => (skinned_mesh::PRELUDE, skinned_mesh::DEFAULT_VERTEX),
                ShaderKind::Sprite => (sprite::PRELUDE, sprite::DEFAULT_VERTEX),
                ShaderKind::Terrain => (terrain::PRELUDE, terrain::DEFAULT_VERTEX),
                _ => (text::PRELUDE, text::DEFAULT_VERTEX),
            };
            let parts: &[&str] =
                if mentions(source, "vs_main") { &[MATERIAL_WGSL, FADE_WGSL, prelude] } else { &[MATERIAL_WGSL, FADE_WGSL, prelude, vertex] };
            compose_with_structs(parts, source, &["Material", "Instance"])
        }
    }
}

/// Compile the user's WGSL `source` as a shader of `kind`: glued to the
/// globals, the material contract and the kind's prelude, its parameter
/// structs reflected, its module made, and one pipeline built to check
/// it links (entry points, inputs). Errors are returned, never panicked on.
pub(crate) fn build_shader(
    ctx: &RenderContext,
    kind: ShaderKind,
    label: &str,
    source: &str,
) -> Result<ShaderBackend, RenderError> {
    let composed = compose_shader(kind, source);
    let material_layout = Arc::new(reflect_params(label, &composed, crate::context::MATERIAL_GROUP)?);
    let instance_layout = Arc::new(match instance_group(kind) {
        Some(group) => reflect_params(label, &composed, group)?,
        None => ParamLayout::empty(),
    });
    #[cfg(target_arch = "wasm32")]
    check_source(label, &composed)?;
    let device = &ctx.gpu.device;
    let module = capture_errors(device, label, || {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(composed.as_str().into()),
        })
    })?;
    let backend = ShaderBackend {
        kind,
        label: label.into(),
        module,
        material_layout,
        instance_layout,
        discards: mentions(source, "discard"),
        variants: mentions(source, "fs_coverage") && mentions(source, "fs_id"),
        reads_time: reads_time(source),
        fades: mentions(source, "okami_fade"),
        fading: false,
        tints: mentions(source, "okami_tint"),
        tinted: false,
    };
    pipeline(ctx, &backend, BlendMode::Opaque, false, Variant::Main, 1)?;
    Ok(backend)
}

/// The pipeline drawing `shader` with `blend` (and back faces too, if
/// `double_sided`; sprites and text always are, the sky and effects ignore both), as
/// `variant`. A shader without the variants (the sky's, an effect's, a hand-written
/// one) has only [`Variant::Main`]: asking for another is an error.
/// Into an image with `samples` samples a pixel.
pub(crate) fn pipeline(
    ctx: &RenderContext,
    shader: &ShaderBackend,
    blend: BlendMode,
    double_sided: bool,
    variant: Variant,
    samples: u32,
) -> Result<wgpu::RenderPipeline, RenderError> {
    let device = &ctx.gpu.device;
    let multisample = wgpu::MultisampleState { count: samples, ..Default::default() };
    let layout = ctx.pipeline_layout(shader.kind);
    let label = &*shader.label;
    if variant != Variant::Main && (shader.kind.fullscreen() || !shader.variants && variant != Variant::Wire) {
        return Err(RenderError::ShaderCompile {
            label: label.to_owned(),
            message: format!("the shader has no {variant:?} variant (not made by the material compiler, the sky's or an effect's)"),
        });
    }
    if shader.kind.fullscreen() {
        let sky = shader.kind == ShaderKind::Sky;
        return capture_errors(device, label, || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader.module,
                    entry_point: Some(if sky { "sky_vs_main" } else { "post_vs_main" }),
                    compilation_options: Default::default(),
                    buffers: &[], // positions come from @builtin(vertex_index)
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                // An effect's pass has no depth buffer (it reads it). The
                // sky's has, so the pipeline must declare
                // it, but the sky neither tests against nor writes depth:
                // it is drawn first and everything else lands on top.
                depth_stencil: sky.then(|| wgpu::DepthStencilState {
                    format: ctx.depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &shader.module,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: ctx.color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    let (buffers, double_sided): (&[Option<wgpu::VertexBufferLayout<'static>>], bool) = match shader.kind {
        ShaderKind::Mesh => (&static_mesh::VERTEX_BUFFERS, double_sided),
        ShaderKind::Skinned => (&skinned_mesh::VERTEX_BUFFERS, double_sided),
        // Fixed sprites can be seen from behind; billboards never need culling.
        ShaderKind::Sprite => (&sprite::VERTEX_BUFFERS, true),
        // From under it too, a hill keeps out the light.
        ShaderKind::Terrain => (&terrain::VERTEX_BUFFERS, double_sided || variant == Variant::Shadow),
        // Glyph quads must be visible from behind too (text spinning in 3D).
        _ => (&text::VERTEX_BUFFERS, true),
    };
    let blend_state = match blend {
        BlendMode::Opaque => wgpu::BlendState::REPLACE,
        BlendMode::Alpha | BlendMode::AlphaDepth => wgpu::BlendState::ALPHA_BLENDING,
        BlendMode::Additive => {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            wgpu::BlendState { color: add, alpha: add }
        }
    };
    // A variant writes depth even for a blended material: what's left of
    // it after the cut-off is there.
    let (entry, targets, depth_write, cutoff) = match variant {
        Variant::Main => (
            "fs_main",
            vec![Some(wgpu::ColorTargetState {
                format: ctx.color_format,
                blend: Some(blend_state),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            matches!(blend, BlendMode::Opaque | BlendMode::AlphaDepth),
            None,
        ),
        Variant::Coverage | Variant::Shadow => ("fs_coverage", vec![], true, Some(blend)),
        Variant::Id => (
            "fs_id",
            vec![Some(wgpu::ColorTargetState { format: ID_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            true,
            Some(blend),
        ),
        Variant::Wire => (
            "fs_wire",
            vec![Some(wgpu::ColorTargetState { format: ctx.color_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            true,
            None,
        ),
    };
    let wire = variant == Variant::Wire;
    let mut constants = Vec::new();
    if let Some(blend) = cutoff {
        constants.push(("okami_cutoff", if blend == BlendMode::Opaque { 0.0 } else { BLENDED_CUTOFF }));
    }
    // (A wireframe's module is its own: all of its edges.)
    if shader.fading && !wire {
        constants.push(("okami_fading", 1.0));
        if variant == Variant::Coverage {
            constants.push(("okami_fade_at_once", 1.0));
        }
    }
    if shader.tinted && !wire {
        constants.push(("okami_tinted", 1.0));
    }
    let fragment_options = wgpu::PipelineCompilationOptions {
        constants: &constants,
        ..Default::default()
    };
    capture_errors(device, label, || {
        let wire_module = wire.then(|| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("okami wireframe"),
                source: wgpu::ShaderSource::Wgsl(WIRE_WGSL.into()),
            })
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &shader.module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: (!double_sided && !wire).then_some(wgpu::Face::Back),
                polygon_mode: if wire { wgpu::PolygonMode::Line } else { wgpu::PolygonMode::Fill },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: ctx.depth_format,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                // Steeper surfaces, seen edge-on by the light, need more.
                bias: if variant == Variant::Shadow { crate::shadow::DEPTH_BIAS } else { Default::default() },
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: wire_module.as_ref().unwrap_or(&shader.module),
                entry_point: Some(entry),
                compilation_options: fragment_options,
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use okami_asset::graph::{EngineOnly, Library, MaterialGraph, compile_material};

    use super::*;
    use crate::Gpu;

    /// A material whose opacity is its colour's alpha.
    fn compile_alpha(kind: ShaderKind) -> String {
        let text = format!("domain = \"{kind}\"\n[output]\ncolor = [1.0, 0.0, 0.0, 0.5]\n");
        let material = MaterialGraph::parse(&text).unwrap();
        compile_material(&material, &Library::new(EngineOnly)).unwrap().wgsl
    }

    /// Every variant of a compiled material links into a pipeline (the
    /// shared `vs_main` and `VsOut`, the instance's `entity`, the
    /// `okami_cutoff` override, the ID target), for every domain with them,
    /// opaque and blended; the sky and effects have only the main one.
    #[test]
    fn every_variant_of_a_compiled_material_builds() {
        let gpu = Gpu::new_blocking(Gpu::create_instance(), None).expect("this test needs a GPU adapter");
        let ctx = RenderContext::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        for kind in ShaderKind::ALL {
            // Opacity and discard from a texture, a lit colour, a vertex
            // graph moving the vertices (so the generated VsOut is used).
            let mut text = format!(
                "domain = \"{kind}\"\n[parameters]\nalbedo = {{ type = \"texture\" }}\n[nodes]\ntap = {{ op = \"sample\", texture = \"albedo\", uv = \"uv\" }}\n[output]\ncolor = \"tap.xyz\"\n"
            );
            if kind.fullscreen() {
                text = format!("domain = \"{kind}\"\n[output]\ncolor = [0.2, 0.4, 0.8]\n");
            } else {
                text.push_str("opacity = \"tap.w\"\ndiscard = { op = \"lt\", a = \"tap.x\", b = 0.1 }\n");
                text = text.replace(
                    "color = \"tap.xyz\"",
                    "color = { op = \"interpolate\", value = \"vertex_color.xyz\" }",
                );
            }
            let material = MaterialGraph::parse(&text).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
            let compiled = compile_material(&material, &Library::new(EngineOnly))
                .unwrap_or_else(|e| panic!("{kind}: {:?}", e.iter().map(ToString::to_string).collect::<Vec<_>>()));
            let shader = build_shader(&ctx, kind, &format!("{kind}"), &compiled.wgsl)
                .unwrap_or_else(|e| panic!("{kind}: {e}\n{}", compiled.wgsl));
            assert_eq!(shader.variants, !kind.fullscreen(), "{kind}");
            assert!(build_shader(&ctx, kind, "alpha", &compile_alpha(kind)).is_ok(), "{kind}: a vec4 colour");
            for blend in [BlendMode::Opaque, BlendMode::Alpha] {
                for variant in [Variant::Main, Variant::Coverage, Variant::Id, Variant::Wire] {
                    if variant == Variant::Wire && !ctx.gpu().draws_wireframes() {
                        continue;
                    }
                    let built = pipeline(&ctx, &shader, blend, false, variant, 1);
                    if kind.fullscreen() && variant != Variant::Main {
                        assert!(built.is_err(), "{kind} has no {variant:?} variant");
                    } else {
                        built.unwrap_or_else(|e| panic!("{kind} {blend:?} {variant:?}: {e}\n{}", compiled.wgsl));
                    }
                    // The picture's, with MSAA too (effects come after it).
                    if matches!(variant, Variant::Main | Variant::Wire) && (!kind.fullscreen() || (kind, variant) == (ShaderKind::Sky, Variant::Main)) {
                        for samples in crate::MSAA_SAMPLES.map(|n| ctx.sample_counts.nearest(n)) {
                            pipeline(&ctx, &shader, blend, false, variant, samples)
                                .unwrap_or_else(|e| panic!("{kind} {blend:?} {variant:?}, {samples} samples: {e}"));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mentions_finds_words_outside_line_comments() {
        assert!(mentions("if x < 0.0 { discard; }", "discard"));
        assert!(!mentions("let y = 1.0; // we never discard", "discard"));
        assert!(!mentions("let discarded = 1.0;", "discard"));
        // Inside block comments it errs towards "yes", the safe answer.
        assert!(mentions("/* discard */", "discard"));
    }

    #[test]
    fn a_shader_reading_the_time_is_known() {
        assert!(reads_time("let t = globals.time * 2.0;") && reads_time("x += globals . delta_time;"));
        assert!(!reads_time("let t = globals.resolution.x; // not globals.time"));
    }

    /// The browser's check, which stands in for the GPU's there.
    #[test]
    fn a_broken_shader_is_found_without_the_gpu() {
        let good = compose_shader(ShaderKind::Mesh, "@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> { return vec4(1.0); }");
        check_source("good", &good).unwrap();
        // It parses; only checking its types finds what's wrong.
        let bad = compose_shader(ShaderKind::Mesh, "@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> { return vec3(1.0); }");
        let err = check_source("bad", &bad).unwrap_err();
        assert!(matches!(&err, RenderError::ShaderCompile { label, .. } if label == "bad"), "{err}");
    }
}
