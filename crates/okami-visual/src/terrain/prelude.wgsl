// ---- okami terrain contract ----
//
// Prepended to every terrain shader (after the globals and the material
// declarations). The ground is drawn in patches (docs/design/terrain.md):
// each instance is one, a flat grid of 32 x 32 quads that the vertex stage
// lays over the heightmap, `level` saying how far apart its vertices are.
// Your shader must define:
//
//   @vertex   fn vs_main(@builtin(vertex_index) vertex: u32, patch_in: PatchIn) -> <your output>
//   @fragment fn fs_main(<your output>) -> @location(0) vec4<f32>
//
// and may declare `struct Material { .. }` / `struct Instance { .. }` as for
// meshes. `terrain_point(vertex, patch_in)` is where a vertex goes;
// `terrain_normal(uv)` the ground's normal, per pixel; `okami_ground(uv,
// normal, contrast)` the material's layers as they're painted there.

struct PatchIn {
    @location(0) origin: vec2<u32>,  // its first vertex, in vertices of its level
    @location(1) level: u32,         // its vertices are 2^level cells apart
    @location(2) eye: vec3<f32>,     // the camera: cells across, how far over the ground (in cells), cells down
    @location(3) morph: vec2<f32>,   // how far (in cells) it begins to turn into the next level, and has
    @location(4) param_slot: u32,
    @location(5) entity: u32,
};

struct OkamiTerrain {
    model: mat4x4<f32>,
    normals: mat4x4<f32>,  // the model's, for normals
    cells: vec2<f32>,      // cells across and down
    cell: vec2<f32>,       // a cell's size, before `model`
    height: f32,           // the highest a height can be, before `model`
};

@group(2) @binding(0) var<uniform> okami_terrain: OkamiTerrain;
@group(2) @binding(1) var okami_heights: texture_2d<u32>;  // a level of detail per mip
@group(2) @binding(2) var okami_slopes: texture_2d<f32>;   // the height's change per cell, across and down
@group(2) @binding(3) var okami_slope_sampler: sampler;
// The layers painted (docs/design/terrain-brushes.md): each section of 32 x
// 32 cells has four, `okami_numbers` says which (a texel a section), and
// `okami_weights` how much of each: 33 x 33 samples a section, its own.
@group(2) @binding(4) var okami_numbers: texture_2d<u32>;
@group(2) @binding(5) var okami_weights: texture_2d<f32>;
@group(2) @binding(6) var okami_layer_sampler: sampler;
@group(2) @binding(7) var okami_layer_colors: texture_2d_array<f32>;
@group(2) @binding(8) var okami_layer_normals: texture_2d_array<f32>;
@group(2) @binding(9) var okami_layer_surfaces: texture_2d_array<f32>;
@group(2) @binding(10) var<uniform> okami_layer_scales: array<vec4<f32>, 8>;
@group(3) @binding(0) var<storage, read> instances: array<Instance>;

fn instance_data(patch_in: PatchIn) -> Instance {
    return instances[patch_in.param_slot];
}

struct TerrainPoint {
    position: vec3<f32>,  // in the terrain's space
    world_position: vec3<f32>,
    world_normal: vec3<f32>,
    world_tangent: vec4<f32>,
    uv: vec2<f32>,  // 0..1 over the terrain
};

const OKAMI_PATCH: u32 = 32u;

// The height (0..1) of vertex `at` of `level`; past the edge, the edge's.
fn okami_height(at: vec2<u32>, level: u32) -> f32 {
    let mip = min(level, textureNumLevels(okami_heights) - 1u);
    let last = textureDimensions(okami_heights, mip) - 1u;
    return f32(textureLoad(okami_heights, min(at, last), mip).x) / 65535.0;
}

// Where vertex `at` of `level` is, in cells; none is past the edge.
fn okami_cell(at: vec2<u32>, level: u32) -> vec2<f32> {
    return min(vec2<f32>(at << vec2<u32>(level)), okami_terrain.cells);
}

fn okami_slope_uv(cells: vec2<f32>) -> vec2<f32> {
    return (cells + 0.5) / (okami_terrain.cells + 1.0);
}

fn okami_world_normal(slope: vec2<f32>) -> vec3<f32> {
    let rise = slope * okami_terrain.height / okami_terrain.cell;
    return normalize((okami_terrain.normals * vec4<f32>(-rise.x, 1.0, -rise.y, 0.0)).xyz);
}

// The ground's normal in world space at `uv`: per pixel, from the full
// heightmap, however coarse the patch.
fn terrain_normal(uv: vec2<f32>) -> vec3<f32> {
    return okami_world_normal(textureSample(okami_slopes, okami_slope_sampler, okami_slope_uv(uv * okami_terrain.cells)).xy);
}

// Where a patch's vertex goes. Near the end of its level's reach, every
// other vertex slides onto its neighbour, and each to that one's height a
// level up: the patch is then exactly the coarser one beside it, so they
// meet without a crack and nothing pops. How far it has slid depends on
// where the vertex is alone, so patches of one level agree on their edges.
fn terrain_point(vertex: u32, patch_in: PatchIn) -> TerrainPoint {
    let side = OKAMI_PATCH + 1u;
    let at = patch_in.origin + vec2<u32>(vertex % side, vertex / side);
    let fine = okami_cell(at, patch_in.level);
    let away = vec3<f32>(fine.x - patch_in.eye.x, patch_in.eye.y, fine.y - patch_in.eye.z);
    let slid = saturate((length(away) - patch_in.morph.x) / (patch_in.morph.y - patch_in.morph.x));
    let onto = at / 2u;
    let coarse = okami_cell(onto, patch_in.level + 1u);
    let cells = fine * (1.0 - slid) + coarse * slid;
    let height = okami_height(at, patch_in.level) * (1.0 - slid) + okami_height(onto, patch_in.level + 1u) * slid;

    var out: TerrainPoint;
    let flat_position = (cells - okami_terrain.cells * 0.5) * okami_terrain.cell;
    out.position = vec3<f32>(flat_position.x, height * okami_terrain.height, flat_position.y);
    out.world_position = (okami_terrain.model * vec4<f32>(out.position, 1.0)).xyz;
    out.uv = cells / okami_terrain.cells;
    out.world_normal = okami_world_normal(textureSampleLevel(okami_slopes, okami_slope_sampler, okami_slope_uv(cells), f32(patch_in.level)).xy);
    out.world_tangent = vec4<f32>((okami_terrain.model * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz, 1.0);
    return out;
}

struct OkamiGround {
    color: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    occlusion: f32,
};

// The layers painted at `uv`, blended: the higher over the lower as
// `contrast` says (0: just by weight). `normal`: the ground's, which theirs
// are on. Only what a layer weighs and is decides, never its place among its
// section's four: two sections with other fours meet without a seam.
fn okami_ground(uv: vec2<f32>, normal: vec3<f32>, contrast: f32) -> OkamiGround {
    let cells = uv * okami_terrain.cells;
    let metres = cells * okami_terrain.cell;
    let across = dpdx(metres);
    let down = dpdy(metres);
    let section = min(vec2<u32>(max(cells, vec2<f32>(0.0)) / 32.0), textureDimensions(okami_numbers) - 1u);
    let numbers = textureLoad(okami_numbers, section, 0);
    let corner = vec2<f32>(section);
    let at = (corner * 33.0 + 0.5 + cells - corner * 32.0) / vec2<f32>(textureDimensions(okami_weights));
    let weights = textureSampleLevel(okami_weights, okami_slope_sampler, at, 0.0);

    var surfaces: array<vec4<f32>, 4>;
    var above: array<f32, 4>;
    var highest = 0.0001;
    for (var i = 0u; i < 4u; i += 1u) {
        if weights[i] > 0.0 {
            let n = numbers[i];
            let scale = okami_layer_scales[n / 4u][n % 4u];
            surfaces[i] = textureSampleGrad(okami_layer_surfaces, okami_layer_sampler, metres / scale, n, across / scale, down / scale);
            above[i] = weights[i] * (surfaces[i].z + 0.1);
            highest = max(highest, above[i]);
        }
    }
    var color = vec3<f32>(0.0);
    var bump = vec3<f32>(0.0);
    var surface = vec2<f32>(0.0);
    var sum = 0.0;
    for (var i = 0u; i < 4u; i += 1u) {
        if weights[i] > 0.0 {
            let n = numbers[i];
            let scale = okami_layer_scales[n / 4u][n % 4u];
            let part = weights[i] * pow(above[i] / highest, max(contrast, 0.0));
            color += part * textureSampleGrad(okami_layer_colors, okami_layer_sampler, metres / scale, n, across / scale, down / scale).xyz;
            bump += part * (textureSampleGrad(okami_layer_normals, okami_layer_sampler, metres / scale, n, across / scale, down / scale).xyz * 2.0 - 1.0);
            surface += part * surfaces[i].xy;
            sum += part;
        }
    }
    sum = max(sum, 0.0001);
    let along = (okami_terrain.model * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz;
    let tangent = normalize(along - normal * dot(normal, along));
    let world = tangent * bump.x + cross(normal, tangent) * bump.y + normal * max(bump.z, 0.0001);
    return OkamiGround(color / sum, normalize(world), surface.x / sum, surface.y / sum);
}
