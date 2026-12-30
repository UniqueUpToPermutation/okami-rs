// What a particle is, and what `start` and `update` functions may call
// (docs/design/particles.md). Put after them in the compute shader.

struct Particle {
    position: vec3<f32>,  // in the world (in `start`: from the emitter, +Y its up)
    age: f32,             // seconds since it was born
    velocity: vec3<f32>,  // units a second (in `start`: the emitter's axes)
    life: f32,            // it's gone once `age` gets here; less than it had: gone sooner
    color: vec4<f32>,     // `vertex_color` in its material
    size: f32,            // a side, times the emitter's scale
    spin: f32,            // turned about the way it faces, in radians
    seed: u32,            // its own, for `okami_random`
};

// 0..1, always the same for a particle and `which` (0 to 15: as many of its
// own as it needs, each unlike the others).
fn okami_random(seed: u32, which: u32) -> f32 {
    var x = (seed ^ (which & 15u)) * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    x = (x >> 22u) ^ x;
    return f32(x >> 8u) / 16777216.0;
}

// A direction at most `spread` degrees from +Y (180: any at all), by two
// numbers of 0..1.
fn okami_cone(spread: f32, a: f32, b: f32) -> vec3<f32> {
    let y = mix(1.0, cos(radians(clamp(spread, 0.0, 180.0))), a);
    let across = sqrt(max(0.0, 1.0 - y * y));
    let turn = b * 6.2831853;
    return vec3<f32>(cos(turn) * across, y, sin(turn) * across);
}

// A place in a ball of radius 1, as likely anywhere, by three numbers of 0..1.
fn okami_ball(a: f32, b: f32, c: f32) -> vec3<f32> {
    return okami_cone(180.0, a, b) * pow(c, 1.0 / 3.0);
}

fn okami_abc(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sin(p.z) + cos(p.y), sin(p.x) + cos(p.z), sin(p.y) + cos(p.x));
}

// Swirling air at `at` (times 2: swirls half as big): two sizes of an ABC
// flow, which only goes round (it gathers and scatters nothing), drifting
// with time.
fn okami_swirl(at: vec3<f32>, time: f32) -> vec3<f32> {
    return okami_abc(at + vec3<f32>(0.0, time * 0.4, 0.0)) + 0.6 * okami_abc(at.zxy * 2.3 + time * 0.7);
}
