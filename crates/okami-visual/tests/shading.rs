//! The engine's shading functions written in WGSL, run on the GPU at points
//! we know the answer for: a compute shader calling them, with lights of
//! its own in place of the renderer's. (Those that are graphs are run on
//! the CPU: okami-asset's `tests/builtins.rs`.)

use glam::{Vec2, Vec3};
use okami_asset::{
    env_brdf,
    graph::{EngineOnly, FunctionGraphs, LIGHT_HELPERS, Library},
};
use okami_visual::Gpu;

/// A light, as `OkamiLight`.
#[derive(Clone, Copy)]
struct Light {
    point: bool,
    position: Vec3,
    color: Vec3,
    direction: Vec3,
    range: f32,
}

const ABOVE: Light =
    Light { point: false, position: Vec3::ZERO, color: Vec3::ONE, direction: Vec3::NEG_Y, range: 10.0 };

/// What lights the surface: lights of intensity 1, the ambient light, and
/// what the environment BRDF table says (at the one place a test reads it).
#[derive(Default)]
struct Scene {
    lights: Vec<Light>,
    ambient: f32,
    table: Vec2,
}

fn vec3(v: Vec3) -> String {
    format!("vec3<f32>({:?}, {:?}, {:?})", v.x, v.y, v.z)
}

/// What `function` returns, a surface facing +Y at the origin seen from
/// straight above, for each of `calls` (its arguments).
fn run(gpu: &Gpu, function: &str, calls: &[&str], scene: &Scene) -> Vec<Vec3> {
    // Read from an array, as the renderer's are: with an `if i == 0u` per
    // light, Metal's compiler (macOS 27) gave every round of the loop the last.
    let lights: String = scene
        .lights
        .iter()
        .enumerate()
        .map(|(i, l)| {
            format!(
                "    lights[{i}] = OkamiLight({}, {}u, {}, 1.0, {}, {:?}, 0u);\n",
                vec3(l.position),
                u32::from(l.point),
                vec3(l.color),
                vec3(l.direction),
                l.range
            )
        })
        .collect();
    let wgsl = Library::new(EngineOnly).function(&format!("engine:functions/{function}")).unwrap().wgsl.clone().unwrap();
    let calls_text: String =
        calls.iter().enumerate().map(|(i, args)| format!("    out[{i}] = vec4<f32>({}({args}), 0.0);\n", wgsl.name)).collect();
    let source = format!(
        "struct OkamiLight {{ position: vec3<f32>, kind: u32, color: vec3<f32>, intensity: f32, direction: vec3<f32>, range: f32, shadow: u32 }}
fn okami_light_count() -> u32 {{ return {}u; }}
fn okami_light(i: u32) -> OkamiLight {{
    var lights: array<OkamiLight, 4>;
{lights}    return lights[i];
}}
fn okami_ambient() -> vec3<f32> {{ return vec3<f32>({:?}); }}
fn okami_env_brdf(n_dot_v: f32, roughness: f32) -> vec2<f32> {{ return vec2<f32>({:?}, {:?}); }}
fn okami_shadow(position: vec3<f32>) -> f32 {{ return 1.0; }}
{LIGHT_HELPERS}
{}
const UP: vec3<f32> = vec3<f32>(0.0, 1.0, 0.0);
const AT: vec3<f32> = vec3<f32>(0.0);
@group(0) @binding(0) var<storage, read_write> out: array<vec4<f32>>;
@compute @workgroup_size(1) fn main() {{
{calls_text}}}
",
        scene.lights.len(),
        scene.ambient,
        scene.table.x,
        scene.table.y,
        wgsl.text,
    );
    let size = calls.len() as u64 * 16;
    let buffer = |usage| gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let out = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(function), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(function),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: out.as_entire_binding() }],
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out, 0, &read, 0, size);
    gpu.queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.expect("mapped"));
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU answers");
    let bytes = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let floats: Vec<f32> = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    floats.as_chunks().0.iter().map(|&[x, y, z, _]| Vec3::new(x, y, z)).collect()
}

fn gpu() -> Gpu {
    Gpu::new_blocking(Gpu::create_instance(), None).expect("a GPU")
}

fn close(a: Vec3, b: Vec3) -> bool {
    (a - b).abs().max_element() < 1e-3
}

const WHITE: &str = "vec3<f32>(1.0)";

#[test]
fn shading_models_agree_on_a_surface_lit_head_on() {
    let gpu = gpu();
    let scene = Scene { lights: vec![ABOVE], ..Scene::default() };
    let lambert = run(&gpu, "lambert", &[&format!("{WHITE}, UP, AT, 1.0")], &scene)[0];
    assert!(close(lambert, Vec3::ONE), "{lambert}");

    let of = |metallic: f32, roughness: f32| format!("{WHITE}, {metallic:?}, {roughness:?}, UP, AT, UP, 1.0");
    let [rough, metal, smooth] = run(&gpu, "cook_torrance", &[&of(0.0, 1.0), &of(1.0, 1.0), &of(0.0, 0.2)], &scene)[..] else {
        panic!("three calls")
    };
    // Rough plastic: 96% diffused, a little reflected (D = 1/pi, G = 1,
    // F = 0.04), scaled by pi: about lambert.
    assert!(close(rough, Vec3::splat(0.96 + 0.04 / 4.0001)), "{rough}");
    // A metal diffuses nothing: what's left is its highlight.
    assert!(close(metal, Vec3::splat(0.25)), "{metal}");
    // A smoother surface concentrates the highlight where it points.
    assert!(smooth.x > rough.x, "{smooth} vs {rough}");
}

/// Ambient light only (docs/design/ambient.md): lambert diffuses it; a
/// smooth metal reflects all of it (a mirror of a world the same
/// everywhere); a non-metal diffuses what its highlight doesn't reflect,
/// as the environment BRDF table says; occlusion takes it away.
#[test]
fn ambient_light_is_diffused_and_reflected() {
    let gpu = gpu();
    let scene = |roughness: f32| Scene { ambient: 0.5, table: env_brdf::lookup(1.0, roughness), ..Scene::default() };
    let lambert = run(&gpu, "lambert", &["vec3<f32>(1.0, 0.5, 0.0), UP, AT, 1.0"], &scene(0.5))[0];
    assert!(close(lambert, Vec3::new(0.5, 0.25, 0.0)), "{lambert}");

    let mirror = run(&gpu, "cook_torrance", &[&format!("{WHITE}, 1.0, 0.0, UP, AT, UP, 1.0")], &scene(0.045))[0];
    assert!((mirror - Vec3::splat(0.5)).abs().max_element() < 0.01, "{mirror}");

    let half = scene(0.5);
    let reflected = 0.04 * half.table.x + half.table.y;
    let calls = ["vec3<f32>(1.0, 0.0, 0.0), 0.0, 0.5, UP, AT, UP, 1.0", &format!("{WHITE}, 0.0, 0.5, UP, AT, UP, 0.0")];
    let [plastic, hidden] = run(&gpu, "cook_torrance", &calls, &half)[..] else { panic!("two calls") };
    // Red also reflects by its own colour: f0 is 0.04 for a non-metal.
    let expected = Vec3::new(1.0 - reflected + reflected, reflected, reflected) * 0.5;
    assert!(close(plastic, expected), "{plastic} vs {expected}");
    assert!(close(hidden, Vec3::ZERO), "{hidden}");
}

#[test]
fn shading_follows_the_lights() {
    let gpu = gpu();
    let lambert = |lights: Vec<Light>| {
        run(&gpu, "lambert", &[&format!("{WHITE}, UP, AT, 1.0")], &Scene { lights, ..Scene::default() })[0]
    };
    // Turned 60 degrees away: half as bright.
    let turned = Light { direction: Vec3::new(0.0, -0.5, 0.866_025_4), ..ABOVE };
    assert!(close(lambert(vec![turned]), Vec3::splat(0.5)));
    // From below: dark. A second, red light from above adds its colour.
    let (below, red) = (Light { direction: Vec3::Y, ..ABOVE }, Light { color: Vec3::X, ..ABOVE });
    let both = lambert(vec![below, red]);
    assert!(close(both, Vec3::X), "{both}");
    // A point light right above, in range: attenuated by distance.
    let lamp = Light { point: true, position: Vec3::new(0.0, 2.0, 0.0), range: 4.0, ..ABOVE };
    let fade = (1.0 - (2.0f32 / 4.0).powi(4)).powi(2) / (4.0 + 1.0);
    assert!(close(lambert(vec![lamp]), Vec3::splat(fade)));
    assert!(close(lambert(vec![Light { range: 1.0, ..lamp }]), Vec3::ZERO), "out of range");
}
