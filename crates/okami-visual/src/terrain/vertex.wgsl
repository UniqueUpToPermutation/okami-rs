// The default vertex stage of terrain: what a material without a vertex graph
// draws with (see static_mesh/vertex.wgsl).

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) param_slot: u32,
    @location(5) position: vec3<f32>,
    @location(6) world_tangent: vec4<f32>,
    @location(7) @interpolate(flat) entity: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, patch_in: PatchIn) -> VsOut {
    let point = terrain_point(vertex, patch_in);
    var out: VsOut;
    out.clip = globals.view_proj * vec4<f32>(point.world_position, 1.0);
    out.world_position = point.world_position;
    out.world_normal = point.world_normal;
    out.uv = point.uv;
    out.color = vec4<f32>(1.0);
    out.param_slot = patch_in.param_slot;
    out.entity = patch_in.entity;
    out.position = point.position;
    out.world_tangent = point.world_tangent;
    return out;
}
