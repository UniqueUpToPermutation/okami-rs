// An editor icon (icons.rs): the glyph in the sprite's colour, edged dark to
// be seen on anything, in front of the whole scene. `texture0` holds its
// distance field (as a font's atlas does): 0.5 on the outline, from 0
// outside to 1 inside over RANGE texels.

const RANGE: f32 = 8.0;
// How far the dark edge reaches, of that.
const EDGE: f32 = 0.35;
override okami_cutoff: f32 = 0.0;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) entity: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, sprite: SpriteIn) -> VsOut {
    let corner = sprite_corner(vertex, sprite);
    var out: VsOut;
    out.clip = globals.view_proj * vec4<f32>(corner.world_position, 1.0);
    // Squeezed against the near plane: in front of what's nearer, icons
    // still in order among themselves.
    out.clip.z *= 0.001;
    out.uv = corner.uv;
    out.color = sprite.color;
    out.entity = sprite.entity;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(texture0));
    // Not past the outer texels' middles: the sampler repeats, and mixed with
    // the other side's, the three channels can make an outline (a thin line).
    let uv = clamp(in.uv, 0.5 / size, 1.0 - 0.5 / size);
    let field = textureSample(texture0, material_sampler, uv).rgb;
    let distance = max(min(field.r, field.g), min(max(field.r, field.g), field.b)) - 0.5;
    // The field's range in screen pixels: how sharp an edge can be. At
    // least 4, so that far outside (-0.5) is nothing however small it's
    // drawn, not a faint square.
    let texels = fwidth(in.uv) * size;
    let pixels = max(RANGE / max(max(texels.x, texels.y), 0.0001), 4.0);
    let glyph = saturate(distance * pixels + 0.5);
    let edge = saturate((distance + EDGE) * pixels + 0.5);
    // Its depth is written (nothing drawn later covers it): not where it
    // isn't.
    if edge * in.color.a < 0.02 {
        discard;
    }
    return vec4<f32>(mix(vec3<f32>(0.02), in.color.rgb, glyph), edge * in.color.a);
}

// Clicked anywhere on its disc, the gaps in the glyph too.
fn outside(uv: vec2<f32>) -> bool {
    return length(uv - 0.5) > 0.5;
}

@fragment
fn fs_coverage(in: VsOut) {
    if outside(in.uv) || in.color.a < okami_cutoff {
        discard;
    }
}

@fragment
fn fs_id(in: VsOut) -> @location(0) u32 {
    if outside(in.uv) || in.color.a < okami_cutoff {
        discard;
    }
    return in.entity;
}
