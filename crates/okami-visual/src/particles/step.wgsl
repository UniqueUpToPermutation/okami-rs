
// ---- okami: the renderer's part (okami-visual, particles/step.wgsl) ----
// After an effect's functions (okami-asset, `compile_particles`): moves one
// emitter's particles by a frame (`ParticlePrep`), and writes each as a
// sprite's instance (`SpriteIn`, sprite/prelude.wgsl): the vertex buffer the
// sprite pipelines draw.

struct Emitter {
    world: mat4x4<f32>,
    before: vec3<f32>,          // where it was a frame ago
    dt: f32,
    lifetime: vec2<f32>,
    time: f32,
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
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;  // life 0: never born
@group(0) @binding(2) var<storage, read_write> sprites: array<Sprite>;
@group(0) @binding(3) var<uniform> okami_values: OkamiValues;

// One as `okami_start` gets it: its seed says how long it lives.
fn newborn(seed: u32) -> Particle {
    var p: Particle;
    p.life = mix(emitter.lifetime.x, emitter.lifetime.y, okami_random(seed, 7u));
    p.color = vec4<f32>(1.0);
    p.size = 0.2;
    p.seed = seed;
    return p;
}

@compute @workgroup_size(64)
fn step_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = id.x;
    if slot >= emitter.capacity {
        return;
    }
    var p = particles[slot];
    var dt = emitter.dt;
    let longest = max(emitter.lifetime.x, emitter.lifetime.y);

    let nth = (slot + emitter.capacity - emitter.first) % emitter.capacity;
    if nth < emitter.births {
        // Its number and its emitter's seed: its own random numbers.
        let seed = ((emitter.number + nth) * 16u) ^ (emitter.seed * 2654435769u);
        // A stream's are born evenly through the frame, along the way the
        // emitter went; a burst's at its end.
        var born = 1.0;
        if nth >= emitter.burst {
            born = (f32(nth - emitter.burst) + okami_random(seed, 0u)) / f32(emitter.births - emitter.burst);
        }
        dt *= 1.0 - born;
        p = okami_start(newborn(seed), dt, emitter.time, okami_values);
        // From the emitter's axes into the world: its scale spreads them
        // out, but doesn't speed them up.
        let out = (emitter.world * vec4<f32>(p.velocity, 0.0)).xyz;
        p.velocity = out / max(length(out), 1e-6) * length(p.velocity);
        p.position = mix(emitter.before, emitter.world[3].xyz, born) + (emitter.world * vec4<f32>(p.position, 0.0)).xyz;
        p.age = 0.0;
        p.life = min(p.life, longest); // its slot is the next one's by then
        p.seed = seed;
    }

    var s: Sprite;
    if p.age < p.life {
        let age = p.age + dt;
        let seed = p.seed;
        p.age = age;
        p = okami_update(p, dt, emitter.time, okami_values);
        p.age = age;
        p.life = min(p.life, longest);
        p.seed = seed;
        particles[slot] = p;
        // As it's drawn (in a preview, a variable's value may be its colour).
        let drawn = okami_shown(p, newborn(seed), emitter.time, okami_values);
        s.model = mat4x4<f32>(
            vec4<f32>(1.0, 0.0, 0.0, 0.0),
            vec4<f32>(0.0, 1.0, 0.0, 0.0),
            vec4<f32>(0.0, 0.0, 1.0, 0.0),
            vec4<f32>(drawn.position, 1.0),
        );
        s.color = drawn.color;
        s.uv_rect = vec4<f32>(0.0, 0.0, 1.0, 1.0);
        // Over: no size, so nothing is drawn.
        let size = select(0.0, max(drawn.size, 0.0) * emitter.scale, p.age < p.life);
        s.size_anchor = vec4<f32>(size, size, 0.5, 0.5);
        s.spin = drawn.spin;
        s.billboard = 1u; // facing the camera
        s.entity = emitter.entity;
    }
    sprites[slot] = s;
}
