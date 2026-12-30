// ---- okami post contract ----
//
// Prepended to every post shader: an effect over the whole picture
// (docs/design/render-stack.md §5), after the globals and the material
// declarations. The vertex stage is provided: one triangle covering the
// screen. The shader defines only:
//
//   @fragment fn fs_main(in: PostIn) -> @location(0) vec4<f32>
//
// what this pixel is from now on, and may declare `struct Material { .. }`
// and `struct Instance { .. }` (the values one entry of a `PostProcess`
// gives: `instances[in.param_slot]`). Before tone mapping the picture is
// light (past 1.0 where it's bright), after it the screen's colours; linear
// both.

@group(2) @binding(0) var okami_picture_texture: texture_2d<f32>;
@group(2) @binding(1) var okami_picture_sampler: sampler;
@group(2) @binding(2) var okami_picture_depth: texture_depth_2d;
@group(3) @binding(0) var<storage, read> instances: array<Instance>;

struct PostIn {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,  // 0..1 across the picture, (0, 0) = top-left
    @location(1) @interpolate(flat) param_slot: u32,
};

@vertex
fn post_vs_main(@builtin(vertex_index) index: u32) -> PostIn {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: PostIn;
    out.clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    out.param_slot = 0u; // (each effect has its values bound for it alone)
    return out;
}

// The picture so far at `uv`, smoothly; past its edges, its edge.
fn okami_picture(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(okami_picture_texture, okami_picture_sampler, uv, 0.0);
}

// Its size in pixels.
fn okami_picture_size() -> vec2<f32> {
    return vec2<f32>(textureDimensions(okami_picture_texture));
}

// Where what's seen at `uv` is in the world (where nothing is: on the
// camera's far plane). Never between two things: the nearest pixel's.
fn okami_picture_position(uv: vec2<f32>) -> vec3<f32> {
    let size = okami_picture_size();
    let pixel = clamp(floor(uv * size), vec2<f32>(0.0), size - 1.0);
    let depth = textureLoad(okami_picture_depth, vec2<i32>(pixel), 0);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let world = globals.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return world.xyz / world.w;
}

// How far in front of the camera it is.
fn okami_picture_distance(uv: vec2<f32>) -> f32 {
    return -(globals.view * vec4<f32>(okami_picture_position(uv), 1.0)).z;
}
