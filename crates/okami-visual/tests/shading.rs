//! The engine's functions run on the GPU, by a compute shader calling them:
//! the shading models, written in WGSL, at points we know the answer for,
//! with lights of the test's own in place of the renderer's; and those
//! written in Rust, which must say the same there as on the CPU (what they
//! say: okami-asset's `tests/builtins.rs`).

use glam::{Vec2, Vec3, Vec4};
use okami_asset::{
    env_brdf, functions,
    graph::{
        EngineOnly, FunctionGraphs, LIGHT_HELPERS, Library, MaterialGraph, Type, Value, WgslFunction, view_variable,
    },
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
    let wgsl = Library::new(EngineOnly).function(&format!("engine:functions/{function}")).unwrap().wgsl.clone().unwrap();
    run_code(gpu, &wgsl, calls, scene)
}

fn run_code(gpu: &Gpu, wgsl: &WgslFunction, calls: &[&str], scene: &Scene) -> Vec<Vec3> {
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
    let calls: Vec<String> = calls.iter().map(|args| format!("vec4<f32>({}({args}).xyz, 0.0)", wgsl.name)).collect();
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
fn okami_sample(texture: u32, texture_sampler: u32, uv: vec2<f32>) -> vec4<f32> {{ return vec4<f32>(uv, f32(texture), 1.0); }}
{}
const UP: vec3<f32> = vec3<f32>(0.0, 1.0, 0.0);
const AT: vec3<f32> = vec3<f32>(0.0);
",
        scene.lights.len(),
        scene.ambient,
        scene.table.x,
        scene.table.y,
        // A texture here is its uv: numbers in its and its sampler's place.
        wgsl.text.replace("texture_2d<f32>", "u32").replace(": sampler", ": u32"),
    );
    compute(gpu, &source, &calls, 1, &[]).into_iter().map(|v| v.truncate()).collect()
}

/// `values`, expressions, each what they are on the GPU with `source` in
/// scope, and `given[i]`: `given`, which the shader's compiler can't see
/// (it would do the sums itself, and not as the GPU does). At each of
/// `points`, one after another: `point` in the expressions.
fn compute(gpu: &Gpu, source: &str, values: &[String], points: usize, given: &[Vec4]) -> Vec<Vec4> {
    let body: String = values.iter().enumerate().map(|(i, v)| format!("    out[first + {i}u] = {v};\n")).collect();
    let source = format!(
        "{source}
@group(0) @binding(0) var<storage, read_write> out: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> given: array<vec4<f32>>;
@compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let point = id.x;
    let first = point * {}u;
    out[first] = given[0];
{body}}}
",
        values.len()
    );
    let size = (values.len() * points) as u64 * 16;
    let buffer = |size, usage| gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let out = buffer(size, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer(size, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let input = buffer(given.len().max(1) as u64 * 16, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST);
    let bytes: Vec<u8> = given.iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes).collect();
    gpu.queue.write_buffer(&input, 0, &bytes);
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("functions"), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("functions"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: out.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: input.as_entire_binding() },
        ],
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(points as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out, 0, &read, 0, size);
    gpu.queue.submit([encoder.finish()]);
    read.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.expect("mapped"));
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU answers");
    let bytes = read.slice(..).get_mapped_range().expect("mapped").to_vec();
    let floats: Vec<f32> = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    floats.as_chunks().0.iter().map(|&v| Vec4::from_array(v)).collect()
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

    let blinn = run(&gpu, "blinn_phong", &[&format!("{WHITE}, vec3<f32>(0.5), 32.0, UP, AT, UP, 1.0")], &scene)[0];
    assert!(close(blinn, Vec3::splat(1.5)), "the full highlight on top: {blinn}");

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

    let blinn = run(&gpu, "blinn_phong", &[&format!("{WHITE}, vec3<f32>(0.5), 32.0, UP, AT, UP, 1.0")], &scene(0.5))[0];
    assert!(close(blinn, Vec3::splat(0.5)), "diffused, no highlight: {blinn}");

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

/// The texture's colour is its uv: which plane was sampled shows.
#[test]
fn triplanar_samples_along_the_axis_the_surface_faces() {
    let gpu = gpu();
    let facing = |normal: &str| format!("7u, 0u, 1.0, 8.0, vec3<f32>(1.0, 2.0, 3.0), {normal}");
    let calls = ["UP", "vec3<f32>(-1.0, 0.0, 0.0)", "vec3<f32>(0.0, 0.0, 1.0)", "normalize(vec3<f32>(1.0, 1.0, 0.0))"].map(facing);
    let sampled = run(&gpu, "triplanar", &calls.each_ref().map(String::as_str), &Scene::default());
    let planes = [(1.0, 3.0, "up: x and z"), (3.0, 2.0, "-x: z and y"), (1.0, 2.0, "z: x and y"), (2.0, 2.5, "between x and y: half of each")];
    for (sampled, (u, v, facing)) in sampled.into_iter().zip(planes) {
        assert!(close(sampled, Vec3::new(u, v, 7.0)), "facing {facing}: {sampled}");
    }
}

/// Variables of the engine's functions, seen as the inspector does: what
/// each is, where it's written, which time round.
#[test]
fn a_variable_is_seen_as_the_code_computes_it() {
    let gpu = gpu();
    let magenta = Vec3::new(1.0, 0.0, 1.0);
    let of = |function: &str, inputs: &str, variable: &str, args: &str, scene: &Scene| {
        let text = format!(
            "domain = \"mesh\"\n[nodes]\nf = {{ op = \"engine:functions/{function}\", {inputs} }}\n[output]\ncolor = [1.0, 1.0, 1.0]\n"
        );
        let material = MaterialGraph::parse(&text).unwrap();
        let (_, seeing) = view_variable(&material, &Library::new(EngineOnly), &format!("f/{function}:{variable}"))
            .unwrap_or_else(|e| panic!("{function}:{variable}: {e}"));
        run_code(&gpu, seeing.wgsl.as_ref().unwrap(), &[args], scene)[0]
    };

    // Two lights: from above, white; turned 60 degrees, red.
    let red = Light { color: Vec3::X, direction: Vec3::new(0.0, -0.5, 0.866_025_4), ..ABOVE };
    let scene = Scene { lights: vec![ABOVE, red], ambient: 0.25, table: Vec2::new(0.9, 0.1) };
    let cook = |variable: &str| {
        of("cook_torrance", "base_color = [1.0, 0.5, 0.0]", variable, "vec3<f32>(1.0, 0.5, 0.0), 0.0, 0.5, UP, AT, UP, 1.0", &scene)
    };
    for (variable, is) in [
        ("base_color#0", Vec3::new(1.0, 0.5, 0.0)),        // an input
        ("rough#0", Vec3::splat(0.5)),                     // a number: grey
        ("table#0", Vec3::new(0.9, 0.1, 0.0)),             // a vec2
        ("table.y#0", Vec3::splat(0.1)),                   // part of it
        ("n_dot_l#0@0", Vec3::splat(1.0)),                 // by light
        ("n_dot_l#0@1", Vec3::splat(0.5)),
        ("n_dot_l#0@2", magenta),                          // there are two
        ("item.color#0@1", Vec3::X),                       // a struct's field
        ("light#0", Vec3::ZERO),                           // as it's declared
        ("i#0@1", Vec3::splat(1.0)),                       // a loop's own
    ] {
        let seen = cook(variable);
        assert!(close(seen, is), "{variable}: {seen}, not {is}");
    }
    // Where it's added to, after; where it's returned, all of it.
    let (first, both) = (cook("light#1@0"), cook("light#1@1"));
    assert!(first.x > 0.5 && both.x > first.x && close(both.with_x(0.0), first.with_x(0.0)), "{first}, then red's: {both}");
    assert!(close(cook("light#2"), both));

    // A function in Rust: the same by its Rust's names, a fixed loop by step.
    let fbm = |variable: &str| of("fbm", "p = \"uv\"", variable, "vec2<f32>(0.3, 0.6), 0.5, 2.0", &Scene::default());
    for (step, is) in [1.5, 1.75].into_iter().enumerate() {
        assert!(close(fbm(&format!("weight#1@{}", step + 1)), Vec3::splat(is)), "after octave {}", step + 1);
    }
    assert!(close(fbm("amplitude#2@1"), Vec3::splat(0.5)), "read by the second octave");
    assert!(close(fbm("weight#1@5"), magenta), "there are five");
}

/// Each function written in Rust, at 64 points: what its WGSL makes on the
/// GPU is what the Rust makes here.
#[test]
fn functions_in_rust_say_the_same_on_the_gpu() {
    const POINTS: usize = 64;
    /// The table of hashes: cells from -1, across and down.
    const CELLS: usize = 128;
    /// What a hash's point is dotted with, then its sine taken.
    const SINES: [Vec2; 2] = [Vec2::new(127.1, 311.7), Vec2::new(269.5, 183.3)];
    let gpu = gpu();
    let library = Library::new(EngineOnly);
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32
    };
    let swizzle = |ty: Type| match ty {
        Type::F32 => ".x",
        Type::Vec2 => ".xy",
        Type::Vec3 => ".xyz",
        _ => "",
    };
    for function in functions::engine::FUNCTIONS {
        let name = function.name;
        let read = library.function(&format!("engine:functions/{name}")).unwrap();
        let wgsl = read.wgsl.as_ref().unwrap();
        // A hash multiplies a sine by 43758: a last bit that differs is
        // another number, and GPUs' sines do differ (Direct3D lets one be
        // 0.0008 off). So one is checked against the GPU's own sine, and
        // what uses one gets it from a table made here.
        let is_hash = name.starts_with("hash");
        let scale = if is_hash { 0.002 } else { 1.9 };

        let mut given: Vec<Vec4> = (0..POINTS * read.inputs.len()).map(|_| Vec4::from_array([(); 4].map(|_| random() * scale))).collect();
        // One call in the shader, run at each point, as a material has: of
        // 192 `voronoi`s in one, Windows' software renderer got some wrong.
        let given_at = |i: usize| format!("given[point * {}u + {i}u]", read.inputs.len());
        let args: Vec<String> = read.inputs.iter().enumerate().map(|(i, input)| format!("{}{}", given_at(i), swizzle(input.ty))).collect();
        let call = format!("{}({})", wgsl.name, args.join(", "));
        let mut values: Vec<String> = (read.outputs.iter())
            .map(|(output, ty)| {
                let field = if wgsl.returns_struct { format!(".{output}") } else { String::new() };
                format!("vec4<f32>({call}{field}{})", ", 0.0".repeat(4 - ty.width().unwrap()))
            })
            .collect();
        if is_hash {
            // The sines it's made of, after it.
            let [a, b] = SINES.map(|by| format!("sin(dot({}.xy, vec2<f32>({:?}, {:?})))", given_at(0), by.x, by.y));
            values.push(format!("vec4<f32>({a}, {b}, 0.0, 0.0)"));
        }
        let inputs: Vec<Vec4> = given.clone();
        let here = |point: usize| -> Vec<Value> {
            let at = &inputs[point * read.inputs.len()..];
            let args: Vec<Value> =
                read.inputs.iter().zip(at).map(|(input, v)| Value::Float { v: *v, width: input.ty.width().unwrap() }).collect();
            (function.run)(&args)
        };
        let mut text = wgsl.text.clone();
        for (hash, swizzle) in [("hash", ".x"), ("hash2", ".xy")] {
            let Some(start) = text.find(&format!("fn {hash}_")).filter(|_| !is_hash) else { continue };
            let body = start + text[start..].find(" {").unwrap() + 2;
            let end = body + text[body..].find("\n}").unwrap();
            let lookup = format!(" return given[{}u + u32(p.x + 1.0) + u32(p.y + 1.0) * {CELLS}u]{swizzle};", given.len());
            text.replace_range(body..end, &lookup);
            let run = functions::engine::FUNCTIONS.iter().find(|f| f.name == hash).unwrap().run;
            let cell = |i: usize| Vec2::new((i % CELLS) as f32, (i / CELLS) as f32) - 1.0;
            given.extend((0..CELLS * CELLS).map(|i| run(&[Value::vec2(cell(i))])[0].floats().iter().zip(0..).fold(Vec4::ZERO, |mut v, (x, k)| {
                v[k] = *x;
                v
            })));
        }
        let there = compute(&gpu, &text, &values, POINTS, &given);
        for (point, there) in there.chunks(values.len()).enumerate() {
            let here = here(point);
            if is_hash {
                let (sines, p) = (there[1], inputs[point].truncate().truncate());
                for (k, here) in here[0].floats().iter().enumerate() {
                    let (gpus, ours) = (sines[k], p.dot(SINES[k]).sin());
                    assert!((gpus - ours).abs() < 1e-3, "{name}: the GPU's sine is {gpus}, not {ours}");
                    for (hash, sine, whose) in [(there[0][k], gpus, "the GPU's"), (*here, ours, "Rust's")] {
                        // A fraction wraps round: 0.999 is next to 0.001.
                        let apart = (hash - sine * 43758.547).rem_euclid(1.0);
                        assert!(apart.min(1.0 - apart) < 0.05, "{name}: {whose} is {hash}, of a sine of {sine}");
                    }
                }
                continue;
            }
            for (((output, _), there), here) in read.outputs.iter().zip(there).zip(&here) {
                for (k, here) in here.floats().iter().enumerate() {
                    // (Not NaN either.)
                    let near = (there[k] - here).abs() / here.abs().max(1.0) < 1e-3;
                    let from = &inputs[point * read.inputs.len()..][..read.inputs.len()];
                    assert!(near, "{name}'s {output}[{k}] is {} on the GPU, {here} in Rust, from {from:?}", there[k]);
                }
            }
        }
    }
}
