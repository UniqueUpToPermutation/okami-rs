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
    round: u32,
    seed: u32,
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

// The water of an erosion, each sample of its job `FIELDS` of it, lengths as
// from one sample to the next.
@group(0) @binding(5) var<storage, read_write> flow: array<f32>;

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

// ---- erosion ----
//
// Rain falls under the tip and runs downhill, to all eight samples around by
// how steep each way is. What moves fast down a slope takes some of the
// ground along, and leaves it where it slows: gullies, and fans at their
// feet. `rain`, then rounds of `run_off`, `carry` and `settle`, each reading
// of its neighbours only what the one before wrote; `drop_rest` at the end.
// Ground cut too steep slides, or gullies would end in straight walls.

const FIELDS = 8u;
const WATER = 0u;
// What the water carries.
const SILT = 1u;
// Of each unit of drop to a neighbour, what goes there; and all that goes.
const SHARE = 2u;
const LEAVES = 3u;
const CHANGE = 4u;
const NEXT_WATER = 5u;
const NEXT_SILT = 6u;
const SLIDE = 7u;

const RAIN = 0.01;
const RAINS_FOR = 11u;
// As steep as eroded ground stands (rise over run): steeper, and it slides down.
const STANDS = 1.3;

// Where `field` of the sample `p` of the job is.
fn in_flow(p: vec2<i32>, field: u32) -> u32 {
    return (u32(p.y) * job.size.x + u32(p.x)) * FIELDS + field;
}

fn in_job(p: vec2<i32>) -> bool {
    return all(p >= vec2(0)) && all(p < vec2<i32>(job.size));
}

fn ground(p: vec2<i32>) -> f32 {
    return heights[read_at(vec2<i32>(job.start) + p)] / job.level;
}

// The nth of the eight around, 0 to 8 but 4.
fn around(n: i32) -> vec2<i32> {
    return vec2(n % 3, n / 3) - 1;
}

fn rain_at(p: vec2<i32>) -> f32 {
    if job.round >= RAINS_FOR || tip(vec2<f32>(vec2<i32>(job.start) + p)) <= 0.0 { return 0.0; }
    // (Not everywhere alike: that's where gullies begin.)
    let noise = hash(vec2<i32>(job.start) + p + vec2<i32>(vec2(job.seed * 131u + job.round * 1009u, job.seed * 177u + job.round * 2003u) & vec2(0xffffffu)));
    return RAIN * 2.0 * noise;
}

@compute @workgroup_size(8, 8)
fn rain(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let p = vec2<i32>(id.xy);
    flow[in_flow(p, WATER)] = rain_at(p);
    flow[in_flow(p, SILT)] = 0.0;
}

// How much of its water each sample loses.
@compute @workgroup_size(8, 8)
fn run_off(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let p = vec2<i32>(id.xy);
    let water = flow[in_flow(p, WATER)];
    let top = ground(p) + water;
    var drop = 0.0;
    for (var n = 0; n < 9; n++) {
        let by = around(n);
        if n == 4 || !in_job(p + by) { continue; }
        drop += max(0.0, top - ground(p + by) - flow[in_flow(p + by, WATER)]) / length(vec2<f32>(by));
    }
    let leaves = min(water * 0.9, drop * 0.15);
    flow[in_flow(p, LEAVES)] = leaves;
    flow[in_flow(p, SHARE)] = leaves / max(drop, 1e-9);
}

// What comes, and what it does to the ground.
@compute @workgroup_size(8, 8)
fn carry(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let p = vec2<i32>(id.xy);
    let water = flow[in_flow(p, WATER)];
    let silt = flow[in_flow(p, SILT)];
    let leaves = flow[in_flow(p, LEAVES)];
    let here = ground(p);
    let top = here + water;
    let much = tip(vec2<f32>(vec2<i32>(job.start) + p));
    var comes = 0.0;
    var brings = 0.0;
    var slide = 0.0;
    for (var n = 0; n < 9; n++) {
        let by = around(n);
        if n == 4 || !in_job(p + by) { continue; }
        let there = flow[in_flow(p + by, WATER)];
        let sent = max(0.0, ground(p + by) + there - top) / length(vec2<f32>(by)) * flow[in_flow(p + by, SHARE)];
        comes += sent;
        brings += sent * flow[in_flow(p + by, SILT)] / max(there, 1e-9);
        // (What leaves one comes to the other: both work it out alike.)
        let far = length(vec2<f32>(by));
        let over = ground(p + by) - here;
        let both = min(much, tip(vec2<f32>(vec2<i32>(job.start) + p + by)));
        slide += sign(over) * max(0.0, abs(over) - STANDS * far) * 0.05 * both;
    }
    let rise = vec2(ground(p + vec2(1, 0)) - ground(p - vec2(1, 0)), ground(p + vec2(0, 1)) - ground(p - vec2(0, 1))) * 0.5;
    let steep = max(0.0, length(rise) / sqrt(1.0 + dot(rise, rise)) - 0.03);
    let room = job.amount * min((leaves + comes) * 0.5, RAIN * 20.0) * steep;
    let carried = max(0.0, silt - silt / max(water, 1e-9) * leaves + brings);
    var change = 0.0;
    if room > carried {
        change = (carried - room) * 0.3 * much;
    } else if much > 0.0 {
        change = (carried - room) * 0.3;
    }
    flow[in_flow(p, CHANGE)] = clamp(change, -0.02, 0.02);
    flow[in_flow(p, SLIDE)] = slide;
    flow[in_flow(p, NEXT_WATER)] = water - leaves + comes;
    flow[in_flow(p, NEXT_SILT)] = carried;
}

// The mean of `field` around `p`, out to `reach` samples, the nearer counting more.
fn spread(p: vec2<i32>, field: u32, reach: i32) -> f32 {
    var sum = 0.0;
    var all = 0.0;
    for (var y = -reach; y <= reach; y++) {
        for (var x = -reach; x <= reach; x++) {
            let weight = f32((reach + 1 - abs(x)) * (reach + 1 - abs(y)));
            all += weight;
            if in_job(p + vec2(x, y)) { sum += flow[in_flow(p + vec2(x, y), field)] * weight; }
        }
    }
    return sum / all;
}

fn add_to(p: vec2<i32>, change: f32) {
    let i = write_at(job.start + vec2<u32>(p));
    heights[i] = clamp(heights[i] + change * job.level, 0.0, 65535.0);
}

// The change, a little spread (a gully is wider than one sample), and on to the next round.
@compute @workgroup_size(8, 8)
fn settle(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let p = vec2<i32>(id.xy);
    let change = spread(p, CHANGE, 1);
    add_to(p, change + flow[in_flow(p, SLIDE)]);
    flow[in_flow(p, SILT)] = max(0.0, flow[in_flow(p, NEXT_SILT)] - change);
    flow[in_flow(p, WATER)] = flow[in_flow(p, NEXT_WATER)] * 0.98 + rain_at(p);
}

// Half of what the water still has stays here; the rest is washed away.
@compute @workgroup_size(8, 8)
fn drop_rest(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= job.size) { return; }
    let p = vec2<i32>(id.xy);
    add_to(p, spread(p, SILT, 2) * 0.5);
}
