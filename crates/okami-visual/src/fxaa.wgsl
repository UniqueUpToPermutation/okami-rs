// FXAA (after Timothy Lottes' "quality" version): edges found by how bright
// neighbouring pixels look, and blended along.
//
// A slanted edge is a staircase of long, flat steps. At a pixel beside one,
// walk along the step both ways to where it ends; the nearer the end, the
// more of the pixel the other side covers, and the further the picture is
// read across the edge (the sampler blends the two pixels).

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var picture_sampler: sampler;

// An edge is a difference of at least this much of the brightest pixel...
const EDGE: f32 = 0.125;
// ...and this much at all (in the dark nobody sees it).
const DARK_EDGE: f32 = 0.0312;
// How much specks and lines a pixel wide are softened: 0 to 1.
const SPECKS: f32 = 0.75;
// How many pixels each step of the walk goes: fine first, then in leaps.
const STEPS = array<f32, 12>(1.0, 1.0, 1.0, 1.0, 1.0, 1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0);

// One triangle covering the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn color(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(picture, picture_sampler, uv, 0.0);
}

// How bright `uv` looks. The picture is linear; eyes aren't, and edges in
// the dark would be missed: the square root is near enough to sRGB's curve.
fn luma(uv: vec2<f32>) -> f32 {
    return sqrt(max(dot(color(uv).rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0));
}

// How far from `start`, in pixels, the step of the stairs goes along
// `along` (a pixel), and how much brighter than the edge it's there.
fn walk(start: vec2<f32>, along: vec2<f32>, edge: f32, enough: f32) -> vec2<f32> {
    var steps = STEPS;
    var distance = 0.0;
    var delta = 0.0;
    for (var i = 0; i < 12; i++) {
        distance += steps[i];
        delta = luma(start + along * distance) - edge;
        if abs(delta) >= enough {
            break;
        }
    }
    return vec2<f32>(distance, delta);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = 1.0 / vec2<f32>(textureDimensions(picture));
    let uv = position.xy * pixel;
    let here = color(uv);

    let m = luma(uv);
    let n = luma(uv + vec2<f32>(0.0, -1.0) * pixel);
    let s = luma(uv + vec2<f32>(0.0, 1.0) * pixel);
    let w = luma(uv + vec2<f32>(-1.0, 0.0) * pixel);
    let e = luma(uv + vec2<f32>(1.0, 0.0) * pixel);
    let brightest = max(m, max(max(n, s), max(w, e)));
    let range = brightest - min(m, min(min(n, s), min(w, e)));
    if range < max(DARK_EDGE, brightest * EDGE) {
        return here;
    }
    let nw = luma(uv + vec2<f32>(-1.0, -1.0) * pixel);
    let ne = luma(uv + vec2<f32>(1.0, -1.0) * pixel);
    let sw = luma(uv + vec2<f32>(-1.0, 1.0) * pixel);
    let se = luma(uv + vec2<f32>(1.0, 1.0) * pixel);

    // Which way the edge goes: where the brightness bends most across it.
    let level = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let upright = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let is_level = level >= upright;
    let along = select(vec2<f32>(0.0, pixel.y), vec2<f32>(pixel.x, 0.0), is_level);
    var across = select(vec2<f32>(pixel.x, 0.0), vec2<f32>(0.0, pixel.y), is_level);

    // Which side of this pixel it's on: the steeper.
    let before = select(w, n, is_level);
    let after = select(e, s, is_level);
    let steepest = max(abs(before - m), abs(after - m));
    var other = after;
    if abs(before - m) >= abs(after - m) {
        across = -across;
        other = before;
    }

    // Along the edge itself, between the two rows of pixels, both ways.
    let edge = 0.5 * (m + other);
    let start = uv + across * 0.5;
    let back = walk(start, -along, edge, 0.25 * steepest);
    let forth = walk(start, along, edge, 0.25 * steepest);
    let nearest = select(forth, back, back.x < forth.x);
    // Only the side the stair turns away from is covered by the other.
    let turns = (nearest.y < 0.0) != (m < edge);
    let covered = select(0.0, 0.5 - nearest.x / (back.x + forth.x), turns);

    // A speck stands out from all round it.
    let round = (2.0 * (n + s + w + e) + nw + ne + sw + se) / 12.0;
    let speck = smoothstep(0.0, 1.0, clamp(abs(round - m) / range, 0.0, 1.0));

    return vec4<f32>(color(uv + across * max(covered, speck * speck * SPECKS)).rgb, here.a);
}
