// Moves one emitter's particles by a frame (`ParticlePrep`), and writes
// each as a sprite's instance (`SpriteIn`, sprite/prelude.wgsl): the
// vertex buffer the sprite pipelines draw.

struct Emitter {
    world: mat4x4<f32>,
    before: vec3<f32>,          // where it was a frame ago
    dt: f32,
    gravity: vec3<f32>,
    time: f32,
    color: vec4<f32>,
    end_color: vec4<f32>,
    lifetime: vec2<f32>,
    speed: vec2<f32>,
    size: vec2<f32>,
    cos_spread: f32,
    radius: f32,
    drag: f32,
    turbulence: f32,
    turbulence_scale: f32,
    scale: f32,
    first: u32,                 // the slot of this frame's first newborn
    births: u32,                // how many are born, in the slots from there on
    burst: u32,                 // of those, how many at once, the first
    capacity: u32,
    number: u32,                // how many were born before them
    entity: u32,
    seed: u32,                  // the emitter's own
    pad: u32,
};

struct Particle {
    position: vec3<f32>,
    age: f32,
    velocity: vec3<f32>,
    life: f32,                  // 0: never born
};

struct Sprite {
    model: mat4x4<f32>,
    color: vec4<f32>,
    uv_rect: vec4<f32>,
    size_anchor: vec4<f32>,
    spin: f32,
    billboard: u32,
    param_slot: u32,
    entity: u32,
};

@group(0) @binding(0) var<uniform> emitter: Emitter;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
@group(0) @binding(2) var<storage, read_write> sprites: array<Sprite>;

// 0..1, always the same for a particle's number, its emitter's seed and `which`.
fn random(number: u32, which: u32) -> f32 {
    var x = (number * 16u + which) ^ (emitter.seed * 2654435769u);
    x = x * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    x = (x >> 22u) ^ x;
    return f32(x >> 8u) / 16777216.0;
}

// A direction within the angle whose cosine is `cos_angle` of +Y.
fn direction(cos_angle: f32, a: f32, b: f32) -> vec3<f32> {
    let y = mix(1.0, cos_angle, a);
    let across = sqrt(max(0.0, 1.0 - y * y));
    let turn = b * 6.2831853;
    return vec3<f32>(cos(turn) * across, y, sin(turn) * across);
}

// Swirling air: two sizes of an ABC flow, which only goes round (it
// gathers and scatters nothing), drifting with time.
fn abc(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(sin(p.z) + cos(p.y), sin(p.x) + cos(p.z), sin(p.y) + cos(p.x));
}
fn swirl(p: vec3<f32>) -> vec3<f32> {
    let q = p * emitter.turbulence_scale;
    return abc(q + vec3<f32>(0.0, emitter.time * 0.4, 0.0)) + 0.6 * abc(q.zxy * 2.3 + emitter.time * 0.7);
}

@compute @workgroup_size(64)
fn step_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = id.x;
    if slot >= emitter.capacity {
        return;
    }
    var p = particles[slot];
    var dt = emitter.dt;

    let nth = (slot + emitter.capacity - emitter.first) % emitter.capacity;
    if nth < emitter.births {
        let n = emitter.number + nth;
        // A stream's are born evenly through the frame, along the way the
        // emitter went; a burst's at its end.
        var born = 1.0;
        if nth >= emitter.burst {
            born = (f32(nth - emitter.burst) + random(n, 0u)) / f32(emitter.births - emitter.burst);
        }
        dt *= 1.0 - born;
        let within = direction(-1.0, random(n, 1u), random(n, 2u)) * emitter.radius * pow(random(n, 3u), 1.0 / 3.0);
        let out = (emitter.world * vec4<f32>(direction(emitter.cos_spread, random(n, 4u), random(n, 5u)), 0.0)).xyz;
        p.position = mix(emitter.before, emitter.world[3].xyz, born) + (emitter.world * vec4<f32>(within, 0.0)).xyz;
        p.velocity = out / max(length(out), 1e-6) * mix(emitter.speed.x, emitter.speed.y, random(n, 6u));
        p.age = 0.0;
        p.life = mix(emitter.lifetime.x, emitter.lifetime.y, random(n, 7u));
    }

    var s: Sprite;
    if p.age < p.life {
        p.age += dt;
        p.velocity += (emitter.gravity + emitter.turbulence * swirl(p.position)) * dt;
        p.velocity *= exp(-emitter.drag * dt);
        p.position += p.velocity * dt;
        particles[slot] = p;
        let t = min(p.age / p.life, 1.0);
        s.model = mat4x4<f32>(
            vec4<f32>(1.0, 0.0, 0.0, 0.0),
            vec4<f32>(0.0, 1.0, 0.0, 0.0),
            vec4<f32>(0.0, 0.0, 1.0, 0.0),
            vec4<f32>(p.position, 1.0),
        );
        s.color = mix(emitter.color, emitter.end_color, t);
        s.uv_rect = vec4<f32>(0.0, 0.0, 1.0, 1.0);
        // Over: no size, so nothing is drawn.
        let size = select(0.0, mix(emitter.size.x, emitter.size.y, t) * emitter.scale, p.age < p.life);
        s.size_anchor = vec4<f32>(size, size, 0.5, 0.5);
        s.billboard = 1u; // facing the camera
        s.entity = emitter.entity;
    }
    sprites[slot] = s;
}
