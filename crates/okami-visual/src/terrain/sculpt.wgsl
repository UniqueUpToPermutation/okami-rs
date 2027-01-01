// A stroke on a heightmap (sculpt.rs): each dab changes the heights, then
// what's made of them (the smaller levels, the slopes) is made again where
// they changed. All in buffers: WebGPU can't write `R16Uint` and
// `Rg16Float` textures from a shader, but copies into them from a buffer.

struct Job {
    // What's made: `size` from `start`, in a level of `write_size`.
    start: vec2<u32>,
    size: vec2<u32>,
    write_base: u32,
    write_stride: u32,
    write_size: vec2<u32>,
    // The level it's made from.
    read_base: u32,
    read_stride: u32,
    read_size: vec2<u32>,
    // The dab, in samples.
    middle: vec2<f32>,
    radius: vec2<f32>,
    tool: u32,
    softness: f32,
    amount: f32,
    level: f32,
}

@group(0) @binding(0) var<uniform> job: Job;
// 0 to 65535, every level.
@group(0) @binding(1) var<storage, read_write> heights: array<f32>;
// The finest level before this dab, for `smooth`, which looks around it.
@group(0) @binding(2) var<storage, read_write> before: array<f32>;
// Two 16-bit floats each, every level, as the texture has them.
@group(0) @binding(3) var<storage, read_write> slopes: array<u32>;
// Rounded to 16 bits, two samples each, every level, as the texture has them.
@group(0) @binding(4) var<storage, read_write> rounded: array<u32>;

const RAISE = 0u;
const FLATTEN = 1u;
const SMOOTH = 2u;
const NOISE = 3u;

fn read_at(at: vec2<i32>) -> u32 {
    let p = vec2<u32>(clamp(at, vec2(0), vec2<i32>(job.read_size) - 1));
    return job.read_base + p.y * job.read_stride + p.x;
}

fn write_at(at: vec2<u32>) -> u32 {
    return job.write_base + at.y * job.write_stride + at.x;
}

// PCG2D (Jarzynski and Olano, 2020), as `hash` in the materials' functions.
fn hash(at: vec2<i32>) -> f32 {
    var v = bitcast<vec2<u32>>(at) * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2(16u);
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2(16u);
    return f32(v.x >> 8u) / 16777216.0;
}

// -1 to 1, smooth.
fn bumps(at: vec2<f32>) -> f32 {
    let cell = floor(at);
    let part = at - cell;
    let k = part * part * (3.0 - 2.0 * part);
    let c = vec2<i32>(cell);
    let near = mix(hash(c), hash(c + vec2(1, 0)), k.x);
    let far = mix(hash(c + vec2(0, 1)), hash(c + vec2(1, 1)), k.x);
    return mix(near, far, k.y) * 2.0 - 1.0;
}

// How much of the dab is at `p`: all of it in the middle, none at its edge.
fn tip(p: vec2<f32>) -> f32 {
    let out = length((p - job.middle) / job.radius);
    if out >= 1.0 { return 0.0; }
    let hard = 1.0 - job.softness;
    return 1.0 - smoothstep(0.0, 1.0, (out - hard) / max(job.softness, 1e-4));
}

@compute @workgroup_size(8, 8)
fn dab(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let at = job.start + id.xy;
    let i = write_at(at);
    let p = vec2<f32>(at);
    let much = tip(p);
    if much <= 0.0 { return; }
    var h = heights[i];
    switch job.tool {
        case RAISE: { h += job.amount * much; }
        case FLATTEN: { h = mix(h, job.level, job.amount * much); }
        case SMOOTH: {
            let c = vec2<i32>(at);
            var sum = 0.0;
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    sum += before[read_at(c + vec2(x, y))] * f32((2 - abs(x)) * (2 - abs(y)));
                }
            }
            h = mix(h, sum / 16.0, job.amount * much);
        }
        default: {
            let q = p / max(job.radius * 0.4, vec2(1.0));
            h += job.amount * much * (bumps(q) + 0.5 * bumps(q * 2.03 + 17.0) + 0.25 * bumps(q * 4.1 + 31.0));
        }
    }
    heights[i] = clamp(h, 0.0, 65535.0);
}

// A level's heights, from those of the one before (`halved` in okami-asset's heightmap.rs).
@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let at = job.start + id.xy;
    let c = min(vec2<i32>(at) * 2, vec2<i32>(job.read_size) - 1);
    var sum = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            sum += heights[read_at(c + vec2(x, y))] * f32((2 - abs(x)) * (2 - abs(y)));
        }
    }
    heights[write_at(at)] = sum / 16.0;
}

// The finest level's slopes (`slope` there).
@compute @workgroup_size(8, 8)
fn slope(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let at = job.start + id.xy;
    let c = vec2<i32>(at);
    let last = vec2<i32>(job.read_size) - 1;
    let low = max(c - 1, vec2(0));
    let high = min(c + 1, last);
    let rise = vec2(
        heights[read_at(vec2(high.x, c.y))] - heights[read_at(vec2(low.x, c.y))],
        heights[read_at(vec2(c.x, high.y))] - heights[read_at(vec2(c.x, low.y))],
    );
    slopes[write_at(at)] = pack2x16float(rise / vec2<f32>(high - low) / 65535.0);
}

// A level's slopes: the mean of those each covers in the one before (`mean` there).
@compute @workgroup_size(8, 8)
fn shrink_slopes(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let at = job.start + id.xy;
    let low = at * job.read_size / job.write_size;
    let high = ((at + 1u) * job.read_size + job.write_size - 1u) / job.write_size;
    var sum = vec2(0.0);
    for (var y = low.y; y < high.y; y++) {
        for (var x = low.x; x < high.x; x++) {
            sum += unpack2x16float(slopes[read_at(vec2(i32(x), i32(y)))]);
        }
    }
    let count = (high - low).x * (high - low).y;
    slopes[write_at(at)] = pack2x16float(sum / f32(count));
}

// A level's heights as its texture has them, two at a time: `start.x` is even,
// `size.x` is pairs. Past the last sample, it again.
@compute @workgroup_size(8, 8)
fn round_off(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let at = vec2(job.start.x + id.x * 2u, job.start.y + id.y);
    let c = vec2<i32>(at);
    let pair = vec2<u32>(vec2(heights[read_at(c)], heights[read_at(c + vec2(1, 0))]) + 0.5);
    rounded[write_at(at) / 2u] = pair.x | (pair.y << 16u);
}
