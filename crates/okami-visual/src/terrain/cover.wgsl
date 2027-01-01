// What grows on a terrain near a camera (`CoverPrep`): one invocation a cell
// of a grid over the ground, `spacing` across. Which cells have a plant, where in them it
// stands, how it's turned and how big it is follow from a hash of the cell, so they're
// the same every frame, with nothing kept.

struct Cover {
    model: mat4x4<f32>,
    planes: array<vec4<f32>, 6>,  // inwards; all 0: everything's in sight
    color: vec4<f32>,
    eye: vec3<f32>,               // in the terrain's space, as what follows
    reach: f32,
    size: vec2<f32>,
    sizes: vec2<f32>,
    first: vec2<i32>,             // the first cell of these
    height: f32,
    spacing: f32,
    layers: u32,                  // a bit for each of the material's it grows on
    plane: u32,                   // its plane in the density; 0xffffffff: none
    seed: u32,
    entity: u32,
    level: f32,                   // the least its ground's normal goes up
    lean: f32,
    radius: f32,                  // in the world, at size 1
    pad: f32,
    cells: vec2<f32>,             // the ground's
};

// The arguments of an indexed draw.
struct Draw {
    indices: u32,
    instances: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<uniform> cover: Cover;
@group(0) @binding(1) var<storage, read_write> draw: Draw;
// A mesh's instances (`InstanceRaw`, static_mesh/prep.rs), 22 words each: as words, as a struct
// with a matrix would be padded to 24.
@group(0) @binding(2) var<storage, read_write> plants: array<u32>;
@group(0) @binding(3) var heights: texture_2d<u32>;
@group(0) @binding(4) var numbers: texture_2d<u32>;
@group(0) @binding(5) var weights: texture_2d<f32>;
@group(0) @binding(6) var density: texture_2d_array<u32>;

const WORDS: u32 = 22u;
const UNPAINTED: f32 = 32768.0;

// pcg3d (Jarzynski and Olano, "Hash Functions for GPU Rendering").
fn hash(at: vec3<u32>) -> vec3<u32> {
    var v = at * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

fn random(at: vec3<u32>) -> vec3<f32> {
    return vec3<f32>(hash(at) >> vec3<u32>(8u)) / 16777216.0;
}

fn sample_height(at: vec2<i32>) -> f32 {
    return f32(textureLoad(heights, at, 0).x) / 65535.0 * cover.height;
}

// How much of the layers it grows on there is, `at` so many cells across and down.
fn grown(at: vec2<f32>) -> f32 {
    let last = vec2<i32>(textureDimensions(numbers)) - 1;
    let section = min(vec2<i32>(at / 8.0), last);
    let four = textureLoad(numbers, section, 0);
    let within = clamp(at - vec2<f32>(section) * 8.0, vec2<f32>(0.0), vec2<f32>(8.0));
    let corner = min(vec2<i32>(within), vec2<i32>(7));
    let part = within - vec2<f32>(corner);
    let start = section * 9 + corner;
    let end = vec2<i32>(textureDimensions(weights)) - 1;
    let top = mix(textureLoad(weights, min(start, end), 0), textureLoad(weights, min(start + vec2<i32>(1, 0), end), 0), part.x);
    let low = mix(textureLoad(weights, min(start + vec2<i32>(0, 1), end), 0), textureLoad(weights, min(start + 1, end), 0), part.x);
    let much = mix(top, low, part.y);
    let has = (vec4<u32>(cover.layers) >> min(four, vec4<u32>(31u))) & vec4<u32>(1u);
    return saturate(dot(much, vec4<f32>(has)));
}

// How much there is of it: what grows by itself, more or less of it as it's painted.
fn much(at: vec2<f32>) -> f32 {
    let itself = grown(at);
    if cover.plane == 0xffffffffu {
        return itself;
    }
    let last = vec2<i32>(textureDimensions(density)) - 1;
    let corner = min(vec2<i32>(at), max(last - 1, vec2<i32>(0)));
    let part = at - vec2<f32>(corner);
    let plane = i32(cover.plane);
    let a = f32(textureLoad(density, corner, plane, 0).x);
    let b = f32(textureLoad(density, min(corner + vec2<i32>(1, 0), last), plane, 0).x);
    let c = f32(textureLoad(density, min(corner + vec2<i32>(0, 1), last), plane, 0).x);
    let d = f32(textureLoad(density, min(corner + 1, last), plane, 0).x);
    let painted = mix(mix(a, b, part.x), mix(c, d, part.x), part.y) / UNPAINTED - 1.0;
    return select(itself * (1.0 + painted), itself + (1.0 - itself) * painted, painted > 0.0);
}

fn in_sight(at: vec3<f32>, radius: f32) -> bool {
    for (var i = 0; i < 6; i++) {
        if dot(cover.planes[i].xyz, at) + cover.planes[i].w < -radius {
            return false;
        }
    }
    return true;
}

@compute @workgroup_size(8, 8)
fn place(@builtin(global_invocation_id) id: vec3<u32>) {
    let cell = cover.first + vec2<i32>(id.xy);
    if any(cell < vec2<i32>(0)) {
        return;
    }
    let key = vec2<u32>(cell);
    let chance = random(vec3<u32>(key, cover.seed * 2u));
    let other = random(vec3<u32>(key, cover.seed * 2u + 1u));
    let over = (vec2<f32>(cell) + chance.xy) * cover.spacing;
    if any(over >= cover.size) {
        return;
    }

    // On the triangle the ground is drawn with there (`grid`, terrain/prep.rs).
    let at = over / cover.size * cover.cells;
    let corner = min(vec2<i32>(at), vec2<i32>(cover.cells) - 1);
    let part = at - vec2<f32>(corner);
    let right = sample_height(corner + vec2<i32>(1, 0));
    let below = sample_height(corner + vec2<i32>(0, 1));
    var high: f32;
    var rise: vec2<f32>;
    if part.x + part.y < 1.0 {
        let here = sample_height(corner);
        rise = vec2<f32>(right, below) - here;
        high = here + dot(part, rise);
    } else {
        let far = sample_height(corner + 1);
        rise = far - vec2<f32>(below, right);
        high = far - dot(1.0 - part, rise);
    }
    let foot = vec3<f32>(over.x - cover.size.x * 0.5, high, over.y - cover.size.y * 0.5);

    // Each has a distance of its own it's gone at, shrinking on the way there.
    let gone = cover.reach * mix(0.5, 1.0, other.x);
    let shown = saturate((gone - distance(foot, cover.eye)) / (cover.reach * 0.1));
    if shown <= 0.0 {
        return;
    }
    let normal = normalize(vec3<f32>(-rise * cover.cells / cover.size, 1.0).xzy);
    if normal.y < cover.level || chance.z >= much(at) {
        return;
    }
    let size = mix(cover.sizes.x, cover.sizes.y, other.y) * shown;
    let world = cover.model * vec4<f32>(foot, 1.0);
    if !in_sight(world.xyz, cover.radius * abs(size)) {
        return;
    }

    let turn = other.z * 6.2831853;
    let up = normalize(mix(vec3<f32>(0.0, 1.0, 0.0), normal, cover.lean));
    let side = normalize(cross(up, vec3<f32>(sin(turn), 0.0, cos(turn))));
    let front = cross(side, up);
    let model = cover.model * mat4x4<f32>(vec4<f32>(side * size, 0.0), vec4<f32>(up * size, 0.0), vec4<f32>(front * size, 0.0), vec4<f32>(foot, 1.0));

    let base = atomicAdd(&draw.instances, 1u) * WORDS;
    for (var column = 0u; column < 4u; column++) {
        let words = bitcast<vec4<u32>>(model[column]);
        for (var row = 0u; row < 4u; row++) {
            plants[base + column * 4u + row] = words[row];
        }
    }
    let color = bitcast<vec4<u32>>(cover.color);
    for (var i = 0u; i < 4u; i++) {
        plants[base + 16u + i] = color[i];
    }
    plants[base + 20u] = 0u;  // its parameters: the one there is
    plants[base + 21u] = cover.entity;
}
