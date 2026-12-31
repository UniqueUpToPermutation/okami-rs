// Fractal noise as `engine:functions/fbm`, but the same on every GPU. The
// engine's hash multiplies a sine by 43758, and GPUs' sines differ in their
// last digits: where the snow begins would differ from one to the next. This
// one scrambles whole numbers, whose sums and products are exact.

struct Noise {
    value: f32,    // 0..1, blocky
    gradient: f32, // about -1..1, rounder
}

// A number 0..1 for a grid corner (PCG's mixing; the numbers only scramble).
fn scramble(cell: vec2<i32>) -> f32 {
    var n = bitcast<u32>(cell.x) * 1664525u + bitcast<u32>(cell.y) * 1013904223u + 1013904223u;
    n = ((n >> ((n >> 28u) + 4u)) ^ n) * 277803737u;
    n = (n >> 22u) ^ n;
    // The top 24 bits: as many as an f32 holds exactly.
    return f32(n >> 8u) / 16777216.0;
}

// A corner's slope, a direction from its number, dotted with the way to p.
fn slope(number: f32, to_p: vec2<f32>) -> f32 {
    let angle = number * 6.2831853;
    return dot(vec2<f32>(cos(angle), sin(angle)), to_p);
}

// One octave: a number and a slope at each corner of p's cell, blended.
fn octave(p: vec2<f32>) -> vec2<f32> {
    let cell = vec2<i32>(floor(p));
    let f = fract(p);
    let s = f * f * (3.0 - f * 2.0);
    let n00 = scramble(cell);
    let n10 = scramble(cell + vec2<i32>(1, 0));
    let n01 = scramble(cell + vec2<i32>(0, 1));
    let n11 = scramble(cell + vec2<i32>(1, 1));
    let g00 = slope(n00, f);
    let g10 = slope(n10, f - vec2<f32>(1.0, 0.0));
    let g01 = slope(n01, f - vec2<f32>(0.0, 1.0));
    let g11 = slope(n11, f - vec2<f32>(1.0, 1.0));
    return vec2<f32>(
        mix(mix(n00, n10, s.x), mix(n01, n11, s.x), s.y),
        1.41421356 * mix(mix(g00, g10, s.x), mix(g01, g11, s.x), s.y),
    );
}

// Five octaves, each twice as fine and half as strong, and offset so their
// grids don't line up. Written out: Metal has got loops wrong
// (docs/design/materials.md, 2.4).
fn ground_noise(p: vec2<f32>) -> Noise {
    let offset = vec2<f32>(17.3, 9.1);
    var sum = octave(p);
    sum += octave(p * 2.0 + offset) * 0.5;
    sum += octave(p * 4.0 + offset * 2.0) * 0.25;
    sum += octave(p * 8.0 + offset * 3.0) * 0.125;
    sum += octave(p * 16.0 + offset * 4.0) * 0.0625;
    // By the octaves' weights, to keep the sum in range.
    sum /= 1.9375;
    return Noise(sum.x, sum.y);
}
