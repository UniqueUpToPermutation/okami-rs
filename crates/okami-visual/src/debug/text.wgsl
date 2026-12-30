// ---- okami debug text (after debug.wgsl) ----
//
// A quad per glyph, instanced, of the built-in font (group 1): a signed
// distance per texel. Every letter has a dark edge, to read on anything.

struct DebugFont {
    px_range: f32,  // the distance range the atlas stores, in its texels
};
@group(1) @binding(0) var debug_font: texture_2d<f32>;
@group(1) @binding(1) var debug_font_sampler: sampler;
@group(1) @binding(2) var<uniform> debug_font_info: DebugFont;

// `GlyphRaw::kind`.
const LABEL: u32 = 0u;     // `rect` in pixels around `position`, facing the camera
const IN_WORLD: u32 = 1u;  // `rect` along `right` and `up`, from `position`
const ON_SCREEN: u32 = 2u; // `rect` in pixels from `position.xy`, itself from the top left

struct GlyphIn {
    @location(0) position: vec3<f32>,
    @location(1) kind: u32,
    @location(2) right: vec3<f32>,
    @location(3) up: vec3<f32>,
    @location(4) rect: vec4<f32>,  // min.xy, max.xy (y up)
    @location(5) uv: vec4<f32>,    // the top left, the bottom right
    @location(6) color: vec4<f32>,
};

struct TextOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn text_vs(@builtin(vertex_index) vertex: u32, glyph: GlyphIn) -> TextOut {
    var out: TextOut;
    out.color = glyph.color;
    let along = corner(vertex);
    let c = vec2<f32>(along.x, along.y * 0.5 + 0.5);
    let at = mix(glyph.rect.xy, glyph.rect.zw, c);
    out.uv = vec2<f32>(mix(glyph.uv.x, glyph.uv.z, c.x), mix(glyph.uv.w, glyph.uv.y, c.y));
    if glyph.kind == IN_WORLD {
        out.clip = globals.view_proj * vec4<f32>(glyph.position + glyph.right * at.x + glyph.up * at.y, 1.0);
    } else if glyph.kind == ON_SCREEN {
        let origin = vec2<f32>(glyph.position.x - 0.5 * globals.resolution.x, 0.5 * globals.resolution.y - glyph.position.y);
        out.clip = from_pixels(origin + at, vec4<f32>(0.0, 0.0, 0.0, 1.0));
    } else {
        let anchor = globals.view_proj * vec4<f32>(glyph.position, 1.0);
        if anchor.w < NEAR_W {
            out.clip = NOWHERE;
        } else {
            // On whole pixels: letters don't shimmer as it moves.
            out.clip = from_pixels(round(to_pixels(anchor)) + at, anchor);
        }
    }
    return out;
}

@fragment
fn text_fs(in: TextOut) -> @location(0) vec4<f32> {
    let texels = vec2<f32>(textureDimensions(debug_font));
    // Screen pixels the stored range spans here (as the text prelude's).
    let range = max(0.5 * dot(vec2<f32>(debug_font_info.px_range) / texels, vec2<f32>(1.0) / fwidth(in.uv)), 1.0);
    let distance = range * (textureSample(debug_font, debug_font_sampler, in.uv).r - 0.5);
    let fill = clamp(distance + 0.5, 0.0, 1.0);
    // As far out as distances are known, 1.5 pixels at most.
    let reach = clamp(0.5 * range - 0.5, 0.0, 1.5);
    let edge = clamp(distance + reach + 0.5, 0.0, 1.0) * 0.8;
    let alpha = max(fill, edge);
    return vec4<f32>(in.color.rgb * (fill / max(alpha, 1e-4)), in.color.a * alpha);
}
