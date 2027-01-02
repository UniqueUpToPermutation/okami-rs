//! A project's material functions written in Rust (docs/design/materials.md
//! §2.7): read from a file, run here for a texture, in WGSL for a material.
//! That the same text says the same on the GPU is okami-visual's to check
//! (`tests/shading.rs`).

use std::{collections::BTreeMap, time::Instant};

use glam::{Vec2, Vec3, Vec4};
use okami_asset::{
    functions,
    graph::{BakePlan, CompiledMaterial, Constant, FunctionGraph, InputDefault, Library, MaterialGraph, Type, Value, compile_material, plan_bake, view_variable},
};

const STRIPES: &str = "\
use okami_asset::functions::math::*;

pub struct Stripes {
    pub value: f32,
    /// Which stripe.
    pub stripe: f32,
}

/// Soft stripes across `uv`.
pub fn stripes(
    #[default(uv)] uv: Vec2,
    #[default(4.0)] count: f32,
    #[default([1.0, 0.0])] along: Vec2,
) -> Stripes {
    let at = dot(uv, along) * count;
    Stripes { stripe: floor(at), value: step(0.5, fract(at)) }
}
";

fn parse(name: &str, text: &str) -> Result<FunctionGraph, String> {
    FunctionGraph::parse_rust(name, text).map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

/// What the function `f` of `text` gives for `inputs`.
fn run(text: &str, inputs: &[Value]) -> Vec<Value> {
    let function = parse("f", text).unwrap();
    function.wgsl.unwrap().cpu.as_ref().unwrap().run(inputs)
}

fn library(files: &[(&str, &str)]) -> Library<BTreeMap<String, String>> {
    Library::new(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
}

fn bake(graph: &str, files: &[(&str, &str)]) -> Result<BakePlan, String> {
    let graph = MaterialGraph::parse(graph).unwrap();
    plan_bake(&graph, &library(files), &[], &|_| Err("none".into()))
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

fn material(graph: &str, files: &[(&str, &str)]) -> Result<CompiledMaterial, String> {
    compile_material(&MaterialGraph::parse(graph).unwrap(), &library(files))
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

#[test]
fn a_files_signature_is_the_nodes_inputs_and_outputs() {
    let stripes = parse("functions/stripes", STRIPES).unwrap();
    let inputs: Vec<_> = stripes.inputs.iter().map(|i| (i.name.as_str(), i.ty, i.default.clone())).collect();
    let value = |c| Some(InputDefault::Value(c));
    assert_eq!(
        inputs,
        [
            ("uv", Type::Vec2, Some(InputDefault::Stage("uv".into()))),
            ("count", Type::F32, value(Constant::F32(4.0))),
            ("along", Type::Vec2, value(Constant::Vec2(Vec2::X))),
        ]
    );
    assert_eq!(stripes.outputs, [("value".to_owned(), Type::F32), ("stripe".to_owned(), Type::F32)]);
    assert_eq!(stripes.wgsl.unwrap().source, STRIPES, "shown as it's written");
}

const TEXTURE: &str = "domain = \"texture\"\nsize = [8, 1]\nmips = false\nsrgb = false\n[nodes]\ns = { op = \"functions/stripes\", count = 2.0 }\n\
                       [output]\ncolor = { op = \"vec3\", x = \"s.value\", y = \"s.stripe\", z = 0.0 }\n";

#[test]
fn a_texture_calls_it() {
    let plan = bake(TEXTURE, &[("functions/stripes.rs", STRIPES)]).unwrap();
    let texels = plan.bake().unwrap().remove(0);
    let part = |k: usize| texels.chunks(4).map(|p| p[k]).collect::<Vec<_>>();
    assert_eq!(part(0), [0, 0, 255, 255, 0, 0, 255, 255]);
    assert_eq!(part(1), [0, 0, 0, 0, 255, 255, 255, 255]);

    let other = STRIPES.replace("step(0.5", "step(0.25");
    let changed = bake(TEXTURE, &[("functions/stripes.rs", &other)]).unwrap();
    assert_ne!(plan.textures()[0].key(), changed.textures()[0].key(), "another function, another texture");
}

#[test]
fn a_material_calls_the_same_file() {
    let graph = "domain = \"mesh\"\n[nodes]\ns = { op = \"functions/stripes\" }\n[output]\ncolor = { op = \"vec3\", x = \"s.value\", y = \"s.stripe\", z = 0.0 }\n";
    let files = [("functions/stripes.rs", STRIPES)];
    let wgsl = material(graph, &files).unwrap().wgsl;
    assert!(wgsl.contains("let at = dot(uv, along) * count;"), "{wgsl}");

    // And its variables can be looked at.
    let function = parse("stripes", STRIPES).unwrap();
    let variables = function.wgsl.unwrap().variables();
    let at = variables.iter().find(|v| v.id == "stripes:at#0").expect("`at`, where it's set");
    assert_eq!(&STRIPES[at.start..at.end], "at");
    view_variable(&MaterialGraph::parse(graph).unwrap(), &library(&files), &format!("s/{}", at.id)).unwrap();
}

#[test]
fn whats_wrong_has_the_files_line() {
    let error = |text: &str| parse("f", text).unwrap_err();
    let e = error("fn f(x: f32) -> f32 {\n    let y = x;\n    y.sin()\n}\n");
    assert!(e.contains("line 3: ") && e.contains("maths is WGSL's"), "{e}");
    // What only naga sees, in the WGSL made: after a helper, a loop's steps written out.
    let e = error("fn g(x: f32) -> f32 {\n    x\n}\nfn f(x: f32, v: Vec3) -> f32 {\n    let mut y = g(x);\n    for i in 0..3 {\n        y += i as f32;\n    }\n    y +\n        v\n}\n");
    assert!(e.contains("line 9: ") && e.contains("return"), "{e}");
    assert!(error("fn f(x: f32) -> f32 {\n").contains("line "), "not Rust");
    assert!(error("fn g(x: f32) -> f32 { x }").contains("no `fn f`"));
    assert!(error("fn f(#[default(world_normal)] x: f32) -> f32 { x }").contains("isn't a f32"));
    assert!(error("fn f(x: f32) -> f32 { f(x) }").contains("recursive"));
}

#[test]
fn a_path_is_one_file() {
    let dir = std::env::temp_dir().join(format!("okami-rust-functions-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("functions")).unwrap();
    std::fs::write(dir.join("functions/stripes.rs"), STRIPES).unwrap();
    std::fs::write(dir.join("functions/stripes.wgsl"), "").unwrap();
    let read = okami_asset::graph::FunctionSource::read(&okami_asset::graph::Folder(dir.clone()), "functions/stripes");
    std::fs::remove_dir_all(&dir).ok();
    assert!(read.unwrap_err().contains("rename one"));
}

#[test]
fn what_runs_is_what_rust_says() {
    let f32 = Value::f32;
    // A value of a `let mut` read before it changes stays what it was.
    let text = "fn f(x: f32) -> f32 { let mut a = x; let b = a; a += 1.0; if b > 1.0 { a = 0.0; } else if b > 0.5 { a *= 10.0; } a + b * 100.0 }";
    assert_eq!(run(text, &[f32(2.0)]), [f32(200.0)]);
    assert_eq!(run(text, &[f32(0.75)]), [f32(92.5)]);
    assert_eq!(run(text, &[f32(0.0)]), [f32(1.0)]);
    // An early `return`, in a helper called twice.
    let text = "fn g(x: f32) -> f32 { if x < 0.0 { return 0.0; } let mut y = 0.0; y += x; y * 2.0 } fn f(x: f32) -> f32 { g(x) + g(-x) }";
    assert_eq!(run(text, &[f32(3.0)]), [f32(6.0)]);
    assert_eq!(run(text, &[f32(-3.0)]), [f32(6.0)]);
    // Structs, their fields and a vector's parts changed; a struct in a struct.
    let text = "struct In { v: Vec3, k: f32 } struct Out { a: Vec3, b: bool, c: Vec2 }
        struct Two { one: In, other: In }
        fn make(v: Vec3) -> Two { Two { other: In { v: v * 2.0, k: 7.0 }, one: In { v, k: 1.0 } } }
        fn f(v: Vec3) -> Out {
            let mut two = make(v);
            two.other.v.y = 9.0;
            two.one.k += two.other.k;
            Out { c: two.other.v.zx(), b: two.one.k == 8.0, a: two.one.v + two.other.v }
        }";
    assert_eq!(
        run(text, &[Value::vec3(Vec3::new(1.0, 2.0, 3.0))]),
        [Value::vec3(Vec3::new(3.0, 11.0, 9.0)), Value::Bool(true), Value::vec2(Vec2::new(6.0, 2.0))]
    );
    // Whole numbers: they wrap, and nothing stops at a division by 0.
    let text = "fn f(x: f32) -> Vec4 { let n = x as i32; let z = n - n; vec4((7 / (n + z)) as f32, (-7 % n) as f32, (n / z) as f32, (bits(x).wrapping_mul(3u32) >> 31u32) as f32) }";
    let bit = (2.0f32.to_bits().wrapping_mul(3) >> 31) as f32;
    assert_eq!(run(text, &[f32(2.0)]), [Value::vec4(Vec4::new(3.0, -1.0, 2.0, bit))]);
    // Constants, of every kind, and both sides of an `if` reading one.
    let text = "const K: Vec3 = Vec3::splat(0.5); const L: Vec2 = vec2(1.0, 2.0); fn f(x: f32) -> Vec3 { if x > 0.0 { return K * L.y; } K + vec3(L.x, L.y, 2.0) }";
    assert_eq!(run(text, &[f32(1.0)]), [Value::vec3(Vec3::ONE)]);
    assert_eq!(run(text, &[f32(-1.0)]), [Value::vec3(Vec3::new(1.5, 2.5, 2.5))]);
}

/// The engine's functions, read from their Rust as a project's file is,
/// give what rustc makes of them.
#[test]
fn the_engines_functions_give_the_same_either_way() {
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32 * 2.5 - 0.3
    };
    for function in functions::engine::FUNCTIONS {
        let read = parse(function.name, function.source).unwrap_or_else(|e| panic!("{}: {e}", function.name));
        let code = read.wgsl.as_ref().unwrap();
        for _ in 0..200 {
            let inputs: Vec<Value> =
                read.inputs.iter().map(|i| Value::Float { v: Vec4::from_array([(); 4].map(|_| random())), width: i.ty.width().unwrap() }).collect();
            let (here, compiled) = (code.cpu.as_ref().unwrap().run(&inputs), (function.run)(&inputs));
            assert_eq!(here.len(), compiled.len());
            for (here, compiled) in here.iter().zip(&compiled) {
                assert_eq!(here.floats().len(), compiled.floats().len());
                for (a, b) in here.floats().iter().zip(compiled.floats()) {
                    let same = a == b || (a - b).abs() <= 1e-5 * b.abs().max(1.0) || a.is_nan() && b.is_nan();
                    assert!(same, "{} gives {here:?}, compiled {compiled:?}, from {inputs:?}", function.name);
                }
            }
        }
    }
}

/// How long a 512² texture of five octaves of noise takes, in a file and
/// as the engine's own (by hand: `-- --ignored --nocapture`, in release).
#[test]
#[ignore]
fn baking_speed() {
    let fbm = functions::engine::FUNCTIONS.iter().find(|f| f.name == "fbm").unwrap();
    for path in ["functions/fbm", "engine:functions/fbm"] {
        let graph = format!("domain = \"texture\"\nsize = 512\n[nodes]\nn = {{ op = \"{path}\", p = {{ op = \"mul\", a = \"uv\", b = 8.0 }} }}\n[output]\ncolor = {{ op = \"vec3\", x = \"n.value\", y = 0.0, z = 0.0 }}\n");
        let plan = bake(&graph, &[("functions/fbm.rs", fbm.source)]).unwrap();
        let began = Instant::now();
        plan.bake().unwrap();
        eprintln!("{path}: {:?}", began.elapsed());
    }
}
