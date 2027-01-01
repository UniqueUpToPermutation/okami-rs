// A layer's depth stamped into the scene's, where the layer drew something:
// the same distance in front of the camera, through the scene's lens.

@group(0) @binding(0) var layer_depth: texture_depth_2d;  // or multisampled: merge_depth.rs
// (z, w) through the scene's lens = this * (depth through the layer's, 1).
@group(0) @binding(1) var<uniform> to_scene: vec4<f32>;  // two rows

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
    let depth = textureLoad(layer_depth, vec2<i32>(at.xy), 0);
    if depth >= 1.0 {
        discard;  // nothing of the layer's here
    }
    let z = to_scene.x * depth + to_scene.y;
    let w = to_scene.z * depth + to_scene.w;
    // Nearer than the scene's lens sees: as near as it does.
    return clamp(z / w, 0.0, 1.0);
}
