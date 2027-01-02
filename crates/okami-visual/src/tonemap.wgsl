// Tone mapping: the HDR picture (linear light, past 1.0 where bright) into
// the target, scaled by the camera's exposure. The target encodes to sRGB
// itself when it's an sRGB format.

struct Settings {
    // 2^exposure.
    scale: f32,
    // 0 none (clipped), 1 Reinhard, 2 ACES (fitted), 3 AgX, 4 Uncharted 2,
    // 5: not a picture but how open each pixel is, in grey.
    curve: u32,
    // 1 / the camera's gamma: 1 leaves the picture as tone mapped.
    inv_gamma: f32,
    // 1: the target isn't sRGB, so encode here.
    encode: u32,
}

@group(0) @binding(0) var hdr: texture_2d<f32>;
@group(0) @binding(1) var<uniform> settings: Settings;

// One triangle covering the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Narkowicz's fit of the ACES filmic curve.
fn aces(x: vec3<f32>) -> vec3<f32> {
    return (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
}

// AgX's contrast curve, a polynomial fit (Wrensch's minimal AgX).
fn agx_contrast(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

// AgX: into its inset space, a log encoding, the curve, back out.
fn agx(color: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var v = inset * color;
    v = clamp(log2(max(v, vec3<f32>(1e-10))), vec3<f32>(min_ev), vec3<f32>(max_ev));
    v = agx_contrast((v - min_ev) / (max_ev - min_ev));
    // The curve's output is display-encoded (gamma 2.2): back to linear,
    // as the target encodes again.
    return pow(max(outset * v, vec3<f32>(0.0)), vec3<f32>(2.2));
}

// Hable's filmic curve (Uncharted 2): shoulder strength, linear strength,
// linear angle, toe strength, toe numerator, toe denominator.
fn hable(x: vec3<f32>) -> vec3<f32> {
    let a = 0.15;
    let b = 0.50;
    let c = 0.10;
    let d = 0.20;
    let e = 0.02;
    let f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

// Uncharted 2 as shipped: the light doubled (its exposure bias), the curve,
// then scaled so the white point (11.2) lands on 1.
fn uncharted2(x: vec3<f32>) -> vec3<f32> {
    let white = 11.2;
    return hable(x * 2.0) / hable(vec3<f32>(white));
}

// Linear light to sRGB's encoding (for a target that doesn't do it).
fn srgb_encode(x: vec3<f32>) -> vec3<f32> {
    let low = x * 12.92;
    let high = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, x <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    if settings.curve == 5u {
        // (`scale` texels a pixel: it may be smaller.)
        let open = textureLoad(hdr, vec2<i32>(position.xy * settings.scale), 0).r;
        return vec4<f32>(select(vec3<f32>(open), srgb_encode(vec3<f32>(open)), settings.encode == 1u), 1.0);
    }
    let texel = textureLoad(hdr, vec2<i32>(position.xy), 0);
    var rgb = max(texel.rgb * settings.scale, vec3<f32>(0.0));
    switch settings.curve {
        case 1u: { rgb = rgb / (1.0 + rgb); }
        case 2u: { rgb = aces(rgb); }
        case 3u: { rgb = agx(rgb); }
        case 4u: { rgb = uncharted2(rgb); }
        default: {}
    }
    rgb = pow(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(settings.inv_gamma));
    if settings.encode == 1u {
        rgb = srgb_encode(rgb);
    }
    return vec4<f32>(rgb, clamp(texel.a, 0.0, 1.0));
}
