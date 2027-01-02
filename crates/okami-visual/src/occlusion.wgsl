// Ambient occlusion (docs/design/ssao.md): how much of the light from all
// round reaches each pixel's surface, from the depth of what's drawn.
// Three passes over one triangle: `fs_occlusion` measures it, `fs_across` and
// `fs_down` smooth out its noise. Each writes (how open, 0 to 1; how far in
// front of the camera), the distance 0 where there's nothing.
//
// Measured as Jimenez et al. do ("Practical Realtime Strategies for Accurate
// Indirect Occlusion", 2016: GTAO), with what Intel's XeGTAO (MIT) learnt: in
// a few slices through the view direction, how high what's round it rises on
// either side, and from those two horizons, exactly, the share of the sky left.

struct Occlusion {
    // View space from a place on the picture (-1 to 1, y up) and a distance:
    // xy = ndc * (spread * distance + shift).
    spread: vec2<f32>,
    shift: vec2<f32>,
    // (z, w) of view space z from a depth: two rows of the lens, turned round.
    lens: vec4<f32>,
    radius: f32,
    strength: f32,
    slices: u32,
    steps: u32,
    perspective: u32,
};
@group(0) @binding(0) var<uniform> occlusion: Occlusion;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(1) @binding(0) var measured: texture_2d<f32>;

const PI: f32 = 3.14159265;
const HALF_PI: f32 = 1.57079633;
// The furthest looked, of the picture's height: near things would otherwise
// need samples far apart, and miss what's between.
const FURTHEST: f32 = 0.2;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// How far in front of the camera what's at `pixel` is. 0: nothing there.
fn distance_at(pixel: vec2<i32>) -> f32 {
    let d = textureLoad(depth, clamp(pixel, vec2<i32>(0), vec2<i32>(textureDimensions(depth)) - 1), 0);
    if d >= 1.0 {
        return 0.0;
    }
    return -(occlusion.lens.x * d + occlusion.lens.y) / (occlusion.lens.z * d + occlusion.lens.w);
}

// How wide a pixel's half picture is there, each way.
fn half_size(distance: f32) -> vec2<f32> {
    return occlusion.spread * distance + occlusion.shift;
}

// Where the middle of `pixel` is in view space (the camera looks along -z),
// `distance` in front of it.
fn place(pixel: vec2<i32>, distance: f32) -> vec3<f32> {
    let uv = (vec2<f32>(pixel) + 0.5) / vec2<f32>(textureDimensions(depth));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    return vec3<f32>(ndc * half_size(distance), -distance);
}

// From `p` to its neighbour `by` pixels away: the one of the two sides that's
// more likely on the same surface.
fn tangent(pixel: vec2<i32>, p: vec3<f32>, by: vec2<i32>) -> vec3<f32> {
    let after = distance_at(pixel + by);
    let before = distance_at(pixel - by);
    let ahead = place(pixel + by, after) - p;
    let behind = p - place(pixel - by, before);
    let use_behind = after == 0.0 || (before != 0.0 && abs(behind.z) < abs(ahead.z));
    return select(ahead, behind, use_behind);
}

@fragment
fn fs_occlusion(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let distance = distance_at(pixel);
    if distance <= 0.0 {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    let size = vec2<f32>(textureDimensions(depth));
    let p = place(pixel, distance);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), normalize(-p), occlusion.perspective == 1u);

    // How far to look, in pixels, and in the world.
    let pixels = 0.5 * size.y / max(half_size(distance).y, 1e-6);
    let reach = min(occlusion.radius * pixels, size.y * FURTHEST);
    let radius = reach / pixels;
    // Less than two pixels: too little to see anything by.
    let seen = saturate(reach - 1.0);
    if seen <= 0.0 {
        return vec4<f32>(1.0, distance, 0.0, 0.0);
    }

    var n = normalize(cross(tangent(pixel, p, vec2<i32>(0, 1)), tangent(pixel, p, vec2<i32>(1, 0))));
    n = select(n, -n, dot(n, v) < 0.0);

    // Each pixel turns its slices and moves its steps by its own amount, the
    // same every frame; a few pixels together have them all.
    let noise = fract(52.9829189 * fract(dot(vec2<f32>(pixel), vec2<f32>(0.06711056, 0.00583715))));
    let shift = fract(dot(vec2<f32>(pixel), vec2<f32>(0.75487766, 0.56984029)));
    var open = 0.0;
    for (var s = 0u; s < occlusion.slices; s += 1u) {
        let angle = (f32(s) + noise) * PI / f32(occlusion.slices);
        // On the picture, where y goes down.
        let way = vec2<f32>(cos(angle), -sin(angle));
        let along = vec3<f32>(cos(angle), sin(angle), 0.0);
        let t = normalize(along - v * dot(along, v));
        let axis = cross(t, v);
        // The normal as the slice sees it.
        let flat_n = n - axis * dot(n, axis);
        let length_n = max(length(flat_n), 1e-5);
        let gamma = sign(dot(flat_n, t)) * acos(clamp(dot(flat_n, v) / length_n, -1.0, 1.0));
        // Nothing in the way: the surface itself is the horizon.
        let lowest = vec2<f32>(cos(gamma + HALF_PI), cos(gamma - HALF_PI));
        var horizon = lowest;
        for (var k = 0u; k < occlusion.steps; k += 1u) {
            let part = (f32(k) + shift) / f32(occlusion.steps);
            // Closer together near by.
            let by = max(part * part * reach, 1.3 + f32(k));
            let offset = vec2<i32>(round(way * by));
            horizon.x = max(horizon.x, rise(p, v, pixel + offset, radius, lowest.x));
            horizon.y = max(horizon.y, rise(p, v, pixel - offset, radius, lowest.y));
        }
        let h1 = gamma + max(-acos(clamp(horizon.y, -1.0, 1.0)) - gamma, -HALF_PI);
        let h2 = gamma + min(acos(clamp(horizon.x, -1.0, 1.0)) - gamma, HALF_PI);
        open += length_n * 0.25 * (arc(h1, gamma) + arc(h2, gamma));
    }
    open = saturate(open / f32(occlusion.slices));
    open = mix(1.0, pow(open, occlusion.strength), seen);
    return vec4<f32>(open, distance, 0.0, 0.0);
}

// The light between the view direction and the horizon `h` in a slice, seen
// by a normal turned `gamma`: GTAO's inner integral (1 in all, flat and open).
fn arc(h: f32, gamma: f32) -> f32 {
    return -cos(2.0 * h - gamma) + cos(gamma) + 2.0 * h * sin(gamma);
}

// The cosine, from the view direction, of how high what's at `pixel` rises
// seen from `p`: less and less of it over the last of the radius.
fn rise(p: vec3<f32>, v: vec3<f32>, pixel: vec2<i32>, radius: f32, lowest: f32) -> f32 {
    let size = vec2<i32>(textureDimensions(depth));
    if any(pixel < vec2<i32>(0)) || any(pixel >= size) {
        return lowest;
    }
    let distance = distance_at(pixel);
    if distance <= 0.0 {
        return lowest;
    }
    let to = place(pixel, distance) - p;
    let far = length(to);
    let counts = saturate(2.5 - 2.5 * far / radius);
    return mix(lowest, dot(to, v) / max(far, 1e-6), counts);
}

// The average of the pixels on the same surface, seven along `by`. One over the
// distance goes up evenly along a flat surface, however it's turned.
fn smoothed(pixel: vec2<i32>, by: vec2<i32>) -> vec4<f32> {
    let here = textureLoad(measured, pixel, 0).xy;
    if here.y <= 0.0 {
        return vec4<f32>(here, 0.0, 0.0);
    }
    let last = vec2<i32>(textureDimensions(measured)) - 1;
    var values: array<vec2<f32>, 7>;
    for (var i = 0; i < 7; i += 1) {
        values[i] = textureLoad(measured, clamp(pixel + by * (i - 3), vec2<i32>(0), last), 0).xy;
    }
    let near = 1.0 / here.y;
    let ahead = 1.0 / max(values[4].y, 1e-6) - near;
    let behind = near - 1.0 / max(values[2].y, 1e-6);
    let slope = select(ahead, behind, abs(behind) < abs(ahead));
    var sum = here.x;
    var weights = 1.0;
    for (var i = 0; i < 7; i += 1) {
        if i == 3 || values[i].y <= 0.0 {
            continue;
        }
        let expected = near + slope * f32(i - 3);
        let off = abs(1.0 / values[i].y - expected) / near;
        let weight = saturate(1.0 - off * 60.0);
        sum += values[i].x * weight;
        weights += weight;
    }
    return vec4<f32>(sum / weights, here.y, 0.0, 0.0);
}

@fragment
fn fs_across(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return smoothed(vec2<i32>(position.xy), vec2<i32>(1, 0));
}

@fragment
fn fs_down(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return smoothed(vec2<i32>(position.xy), vec2<i32>(0, 1));
}
