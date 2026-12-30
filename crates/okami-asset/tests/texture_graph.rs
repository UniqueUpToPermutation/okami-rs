//! Baking textures (docs/design/asset-graphs.md): what a generator's
//! texture output splits into is a texture graph (domain `texture`), baked
//! on the CPU a texture at a time (every node a block making a texture, at
//! its own resolution), the same graph always the same texels and key,
//! whatever its names; whole-texture ops; what a texture can't read
//! refused. The graphs here are written as that split graph.

use okami_asset::{
    Texture, TextureFormat,
    graph::{BakePlan, Constant, EngineOnly, Field, FunctionGraphs, Library, MaterialGraph, Type, compile_material, plan_bake},
    import::{CompileContext, GeneratorImporter, GeneratorParams, Importer, LoadContext, TextureImporter, redirect},
};

/// A texture graph's text, parsed and planned (as a generator's texture
/// output is, split out).
fn plan_texture_graph(
    text: &str,
    functions: &dyn FunctionGraphs,
    values: &[(String, Constant)],
    pictures: &dyn Fn(&str) -> Result<Field, String>,
) -> Result<BakePlan, String> {
    let list = |errors: Vec<okami_asset::graph::GraphError>| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let graph = MaterialGraph::parse(text).map_err(list)?;
    plan_bake(&graph, functions, values, pictures).map_err(list)
}

/// `plan` baked: each texture (one level) and its texels.
fn bake_plan(plan: &BakePlan) -> Result<Vec<(Texture, Vec<u8>)>, String> {
    Ok(plan
        .textures()
        .iter()
        .zip(plan.bake()?)
        .map(|(planned, texels)| {
            let s = planned.settings;
            let format = if s.srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
            (Texture::d2(format, s.width, s.height, 1), texels)
        })
        .collect())
}

/// Black and white squares, `n` across.
fn checker(n: u32, names: (&str, &str)) -> String {
    let (cells, parity) = names;
    format!(
        r#"
domain = "texture"
size = 16
mips = false
srgb = false

[nodes]
{cells} = {{ op = "floor", x = {{ op = "mul", a = "uv", b = {n}.0 }} }}
{parity} = {{ op = "fract", x = {{ op = "mul", a = {{ op = "add", a = "{cells}.x", b = "{cells}.y" }}, b = 0.5 }} }}

[output]
color = {{ op = "vec3", x = {{ op = "mul", a = "{parity}", b = 2.0 }}, y = 0.0, z = 0.0 }}
"#
    )
}

fn texels(source: &str) -> (okami_asset::Texture, Vec<u8>) {
    let plan = plan_texture_graph(source, &Library::new(EngineOnly), &[], &|_| Err("none".into())).expect("it plans");
    bake_plan(&plan).expect("it bakes").remove(0)
}

#[test]
fn a_texture_graph_bakes_into_a_texture() {
    let (texture, pixels) = texels(&checker(2, ("cells", "parity")));
    assert_eq!((texture.width, texture.height, texture.mips), (16, 16, 1));
    assert_eq!(texture.format, TextureFormat::Rgba8Unorm, "srgb = false: data");
    let at = |x: usize, y: usize| &pixels[(y * 16 + x) * 4..][..4];
    // Two cells across: the top-left one black, the next red.
    assert_eq!(at(1, 1), [0, 0, 0, 255]);
    assert_eq!(at(12, 1), [255, 0, 0, 255]);
    assert_eq!(at(12, 12), [0, 0, 0, 255]);
}

#[test]
fn a_texture_is_keyed_by_what_it_computes_whatever_its_names() {
    let a = key(&checker(2, ("cells", "parity")));
    assert_eq!(a, key(&checker(2, ("squares", "odd"))), "names don't count");
    assert_ne!(a, key(&checker(4, ("cells", "parity"))), "another texture, another key");
}

/// The plan's key for `source` (no pictures), with `values`.
fn key_with(source: &str, values: &[(String, Constant)]) -> String {
    plan_texture_graph(source, &Library::new(EngineOnly), values, &|_| Err("none".into())).unwrap().textures()[0].key()
}

fn key(source: &str) -> String {
    key_with(source, &[])
}

#[test]
fn settings_resolutions_and_parameter_values_are_part_of_the_key() {
    let with = |size: u32, gain: f32| {
        format!(
            "domain = \"texture\"\nsize = {size}\n[parameters]\ngain = {{ type = \"f32\", default = {gain} }}\n[nodes]\nramp = {{ op = \"mul\", a = \"uv.x\", b = \"gain\" }}\n[output]\ncolor = \"ramp\"\n"
        )
    };
    assert_eq!(key(&with(16, 1.0)), key(&with(16, 1.0)));
    assert_ne!(key(&with(16, 1.0)), key(&with(32, 1.0)), "the size");
    assert_ne!(key(&with(16, 1.0)), key(&with(16, 0.5)), "a parameter's value");
    assert_eq!(key_with(&with(16, 1.0), &[("gain".into(), Constant::F32(0.5))]), key(&with(16, 0.5)), "a value given");
    let small = with(16, 1.0).replace("b = \"gain\" }", "b = \"gain\", resolution = 4 }");
    assert_ne!(key(&with(16, 1.0)), key(&small), "a node's resolution");
}

#[test]
fn what_a_texture_has_no_value_for_is_refused() {
    let plan = |source: &str| plan_texture_graph(source, &Library::new(EngineOnly), &[], &|_| Err("none".into()));
    let refused = |output: &str| {
        let source = format!("domain = \"texture\"\n[output]\ncolor = {output}\n");
        plan(&source).err().expect("refused").to_string()
    };
    assert!(refused("\"world_normal\"").contains("isn't available in a texture graph"), "{}", refused("\"world_normal\""));
    assert!(refused("\"time\"").contains("isn't available in a texture graph"));
    let blend = plan("domain = \"texture\"\nblend = \"alpha\"\n[output]\ncolor = \"uv.x\"\n");
    assert!(blend.err().expect("refused").to_string().contains("`blend` is a material's"));
}

/// How long a 512² texture of four octaves of noise takes (run by hand:
/// `cargo test -p okami-asset --test texture_graph -- --ignored --nocapture`).
#[test]
#[ignore]
fn baking_speed() {
    let octave = |n: u32, scale: f32| format!("o{n} = {{ op = \"engine:functions/noise\", p = {{ op = \"mul\", a = \"uv\", b = {scale} }} }}\n");
    let source = format!(
        "domain = \"texture\"\nsize = 512\n[nodes]\n{}{}{}{}[output]\ncolor = {{ op = \"add\", a = {{ op = \"add\", a = \"o0.value\", b = {{ op = \"mul\", a = \"o1.value\", b = 0.5 }} }}, b = {{ op = \"add\", a = {{ op = \"mul\", a = \"o2.value\", b = 0.25 }}, b = {{ op = \"mul\", a = \"o3.value\", b = 0.125 }} }} }}\n",
        octave(0, 4.0), octave(1, 8.0), octave(2, 16.0), octave(3, 32.0)
    );
    let began = std::time::Instant::now();
    texels(&source);
    eprintln!("512² fbm: {:?}", began.elapsed());
}

/// The texels of `source`, as floats 0..1 (red only), `width` across.
fn reds(source: &str) -> (u32, Vec<f32>) {
    let (texture, pixels) = texels(source);
    (texture.width, pixels.chunks(4).map(|p| p[0] as f32 / 255.0).collect())
}

/// A data texture 8 × 1 whose red is `color` (after `nodes`).
fn row(nodes: &str, color: &str) -> Vec<f32> {
    reds(&format!("domain = \"texture\"\nsize = [8, 1]\nsrgb = false\nmips = false\n[nodes]\n{nodes}\n[output]\ncolor = {color}\n")).1
}

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

#[test]
fn a_node_has_its_own_resolution_and_is_read_smoothly_at_another() {
    // Left half 0, right half 1, made 2 texels wide: read at 8 it's a
    // smooth ramp between the two texels' centres (wrapping).
    let half = "half = { op = \"step\", edge = 0.5, x = \"uv.x\", resolution = [2, 1] }";
    let got = row(half, "{ op = \"vec3\", x = \"half\", y = 0.0, z = 0.0 }");
    assert!(close(&got, &[0.375, 0.125, 0.125, 0.375, 0.625, 0.875, 0.875, 0.625]), "{got:?}");
    // At the graph's size (its default: its input's, or the graph's), sharp.
    let sharp = row("half = { op = \"step\", edge = 0.5, x = \"uv.x\" }", "{ op = \"vec3\", x = \"half\", y = 0.0, z = 0.0 }");
    assert_eq!(sharp, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    let plan = plan_texture_graph(
        &format!("domain = \"texture\"\nsize = [8, 1]\n[nodes]\n{half}\nsmall = {{ op = \"mul\", a = \"half\", b = 2.0, resolution = \"input/2\" }}\n[output]\ncolor = {{ op = \"vec3\", x = \"small\", y = 0.0, z = 0.0 }}\n"),
        &Library::new(EngineOnly),
        &[],
        &|_| Err("none".into()),
    )
    .unwrap();
    assert!(plan.textures()[0].text().contains("= step 2x1"), "{}", plan.textures()[0].text());
    assert!(plan.textures()[0].text().contains("= mul 1x1"), "half its input's: {}", plan.textures()[0].text());
}

#[test]
fn lookup_reads_a_texture_anywhere() {
    // The halves swapped: each texel reads half a width along.
    let nodes = "half = { op = \"step\", edge = 0.5, x = \"uv.x\" }\nmoved = { op = \"lookup\", x = \"half\", uv = { op = \"add\", a = \"uv\", b = [0.5, 0.0] } }";
    let got = row(nodes, "{ op = \"vec3\", x = \"moved\", y = 0.0, z = 0.0 }");
    assert_eq!(got, [1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
}

#[test]
fn blur_autolevels_and_height_normal_work_on_whole_textures() {
    let spike = "spike = { op = \"step\", edge = 0.875, x = \"uv.x\" }";
    let blurred = row(&format!("{spike}\nsoft = {{ op = \"blur\", x = \"spike\", radius = 0.25 }}"), "{ op = \"vec3\", x = \"soft\", y = 0.0, z = 0.0 }");
    assert!(blurred[7] < 0.9 && blurred[6] > 0.05 && blurred[0] > 0.05, "spread, wrapping: {blurred:?}");
    assert!((blurred.iter().sum::<f32>() - 1.0).abs() < 0.05, "the same total: {blurred:?}");

    let dim = "dim = { op = \"mul\", a = \"uv.x\", b = 0.5 }\nfull = { op = \"autolevels\", x = \"dim\" }";
    let levelled = row(dim, "{ op = \"vec3\", x = \"full\", y = 0.0, z = 0.0 }");
    assert!(levelled[0].abs() < 0.01 && (levelled[7] - 1.0).abs() < 0.01, "{levelled:?}");

    // Flat: straight up (0.5, 0.5, 1). A slope down to the right: tilted
    // towards +x (red over 0.5).
    let flat = row("n = { op = \"height_normal\", height = 0.3, strength = 1.0 }", "\"n\"");
    assert!(close(&flat, &[0.5; 8]), "{flat:?}");
    let slope = row(
        "h = { op = \"sub\", a = 1.0, b = { op = \"abs\", x = { op = \"sub\", a = { op = \"mul\", a = \"uv.x\", b = 2.0 }, b = 1.0 } } }\nn = { op = \"height_normal\", height = \"h\", strength = 0.2 }",
        "\"n\"",
    );
    assert!(slope[2] < 0.5 && slope[5] > 0.5, "up the slope leans back, down it forward: {slope:?}");
}

#[test]
fn functions_run_once_per_texel() {
    let by_function = row(
        "board = { op = \"engine:functions/checker\", cells = [4.0, 1.0] }",
        "{ op = \"vec3\", x = \"board.value\", y = 0.0, z = 0.0 }",
    );
    assert_eq!(by_function, [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
    // Its inputs may be textures: the texel's values.
    let fed = row(
        "scale = { op = \"step\", edge = 0.5, x = \"uv.x\" }\nboard = { op = \"engine:functions/checker\", cells = { op = \"mul\", a = [8.0, 1.0], b = \"scale\" } }",
        "{ op = \"vec3\", x = \"board.value\", y = 0.0, z = 0.0 }",
    );
    assert_eq!(fed, [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], "the left half with 0 cells, the right with 8");
}

#[test]
fn a_picture_is_an_input() {
    let source = "domain = \"texture\"\nsize = [4, 1]\nsrgb = false\nmips = false\n[parameters]\nphoto = { type = \"texture\", default = \"photo.png\" }\n[output]\ncolor = { op = \"sample\", texture = \"photo\", uv = \"uv\" }\n";
    let picture = |path: &str| {
        assert_eq!(path, "photo.png");
        Ok(Field { ty: Type::Vec4, width: 4, height: 1, data: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0].into() })
    };
    let plan = plan_texture_graph(source, &Library::new(EngineOnly), &[], &picture).unwrap();
    let texels = plan.bake().unwrap().remove(0);
    assert_eq!(texels.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), [0, 0, 255, 255]);
    assert!(plan.textures()[0].text().contains("picture 4x1"), "the picture is part of the key: {}", plan.textures()[0].text());
}

#[test]
fn whole_texture_ops_are_refused_in_a_material() {
    let material = MaterialGraph::parse(
        "domain = \"mesh\"\n[nodes]\nsoft = { op = \"blur\", x = \"uv.x\", radius = 0.1 }\n[output]\ncolor = { op = \"vec3\", x = \"soft\", y = 0.0, z = 0.0 }\n",
    )
    .unwrap();
    let errors = compile_material(&material, &Library::new(EngineOnly)).unwrap_err();
    assert!(errors[0].to_string().contains("works on whole textures"), "{errors:?}");
    let resolution = MaterialGraph::parse("domain = \"mesh\"\n[nodes]\nn = { op = \"mul\", a = 1.0, b = 2.0, resolution = 4 }\n[output]\ncolor = [1.0, 1.0, 1.0]\n");
    assert!(resolution.unwrap_err()[0].to_string().contains("only a texture graph's nodes have a resolution"));
}

/// Only an effect has a picture under it to read.
#[test]
fn reading_the_picture_is_refused_outside_post() {
    let text = |domain: &str| format!("domain = \"{domain}\"\n[nodes]\np = {{ op = \"picture\", uv = \"screen_uv\" }}\n[output]\ncolor = \"p.rgb\"\n");
    let compile = |domain: &str| compile_material(&MaterialGraph::parse(&text(domain)).unwrap(), &Library::new(EngineOnly));
    assert!(compile("post").unwrap().wgsl.contains("okami_picture("));
    let errors = compile("mesh").unwrap_err();
    assert!(errors[0].to_string().contains("only a material of the `post` domain"), "{errors:?}");
    let texture = "domain = \"texture\"\nsize = 4\n[nodes]\nd = { op = \"picture_distance\", uv = \"uv\" }\n[output]\nout = \"d\"\n";
    let errors = plan_texture_graph(texture, &Library::new(EngineOnly), &[], &|_| Err("none".into())).err().unwrap();
    assert!(errors.contains("only a material of the `post` domain"), "{errors:?}");
}

/// A rock's albedo, normal and roughness from one height: each output a
/// texture of its own, with its own settings.
const ROCK: &str = r#"
domain = "texture"
size = 8
mips = false

[nodes]
height = { op = "step", edge = 0.5, x = "uv.x" }

[output]
albedo    = { op = "mix", a = [0.2, 0.2, 0.2], b = [0.6, 0.5, 0.4], t = "height" }
normal    = { op = "height_normal", height = "height", strength = 0.5 }
roughness = { op = "sub", a = 1.0, b = "height" }

[textures]
normal    = { srgb = false }
roughness = { srgb = false, size = [4, 2] }
"#;

#[test]
fn a_texture_graph_makes_a_texture_per_output() {
    let plan = plan_texture_graph(ROCK, &Library::new(EngineOnly), &[], &|_| Err("none".into())).unwrap();
    let names: Vec<_> = plan.textures().iter().map(|t| (t.name.as_str(), t.settings.srgb, t.settings.width, t.settings.height)).collect();
    assert_eq!(names, [("albedo", true, 8, 8), ("normal", false, 8, 8), ("roughness", false, 4, 2)]);
    let keys: Vec<_> = plan.textures().iter().map(|t| t.key()).collect();
    assert!(keys[0] != keys[1] && keys[1] != keys[2], "{keys:?}");
    let baked = plan.bake().unwrap();
    assert_eq!(baked[2].len(), 4 * 2 * 4, "its own size");
    // Rough where the height is 0 (left), smooth where it's 1: grey, raw.
    assert_eq!((baked[2][0], baked[2][3 * 4]), (255, 0));

    // A texture is what it computes: the same roughness alone, by another
    // name, is the same file.
    let alone = "domain = \"texture\"\nsize = 8\nmips = false\n[nodes]\nh = { op = \"step\", edge = 0.5, x = \"uv.x\" }\n[output]\nrough = { op = \"sub\", a = 1.0, b = \"h\" }\n[textures]\nrough = { srgb = false, size = [4, 2] }\n";
    assert_eq!(key(alone), keys[2]);
}

/// [`ROCK`] as a generator file's generator `rock`.
const ROCK_GENERATOR: &str = r#"
[generators.rock]
size = 8
mips = false
[generators.rock.nodes]
h = { op = "step", edge = 0.5, x = "uv.x" }
[generators.rock.outputs.albedo]
kind = "texture"
value = { op = "mix", a = [0.1, 0.1, 0.1], b = [0.5, 0.4, 0.3], t = "h" }
[generators.rock.outputs.normal]
kind = "texture"
srgb = false
value = { op = "height_normal", height = "h", strength = 0.5 }
[generators.rock.outputs.roughness]
kind = "texture"
srgb = false
size = [4, 2]
value = { op = "sub", a = 1.0, b = "h" }
"#;

#[test]
fn an_output_is_loaded_by_its_part() {
    let cx = CompileContext::detached();
    let own = GeneratorImporter::compile_in(ROCK_GENERATOR.as_bytes(), &GeneratorParams::default(), &cx).unwrap();
    let shared = cx.finish().shared;
    assert_eq!(shared.len(), 3);
    let normal = redirect(&own, Some("rock.normal")).unwrap().unwrap();
    assert_ne!(normal, redirect(&own, Some("rock.albedo")).unwrap().unwrap());
    // Its own name doesn't say which.
    let err = redirect(&own, None).unwrap_err().to_string();
    assert!(err.contains("`#rock.albedo`") && err.contains("`#rock.roughness`"), "{err}");
    let err = redirect(&own, Some("rock.metal")).unwrap_err().to_string();
    assert!(err.contains("no part `#rock.metal`"), "{err}");

    let load = |part| {
        let path = redirect(&own, Some(part)).unwrap().unwrap();
        let bytes = &shared.iter().find(|(p, _)| *p == path).unwrap().1;
        TextureImporter::load(bytes, &LoadContext::default()).unwrap().0
    };
    assert_eq!(load("rock.normal").format, TextureFormat::Rgba8Unorm, "data");
    assert_eq!((load("rock.roughness").width, load("rock.roughness").height), (4, 2));
    assert_eq!(load("rock.albedo").format, TextureFormat::Rgba8UnormSrgb);
    // A picture has no parts.
    assert!(redirect(b"\x89PNG", Some("normal")).is_err());
    // The same roughness as the texture graph's: one file.
    let plan = plan_texture_graph(ROCK, &Library::new(EngineOnly), &[], &|_| Err("none".into())).unwrap();
    let roughness = redirect(&own, Some("rock.roughness")).unwrap().unwrap();
    assert_eq!(roughness, format!("@textures/{}.ktx2", plan.textures()[2].key()));
}

#[test]
fn texture_settings_name_outputs_it_has() {
    let bad = |extra: &str| {
        let source = format!("domain = \"texture\"\n[output]\nalbedo = [1.0, 0.0, 0.0]\n{extra}");
        MaterialGraph::parse(&source).err().map(|e| e.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
    };
    assert!(bad("[textures]\nalbedo = { srgb = true }").is_none());
    assert!(bad("[textures]\nnormal = { srgb = false }").unwrap().contains("isn't one of the `[output]`s"));
    assert!(bad("[textures]\nalbedo = { tint = 1 }").unwrap().contains("unknown texture setting `tint`"));
    let material = MaterialGraph::parse("domain = \"mesh\"\n[output]\ncolor = [1.0, 0.0, 0.0]\n[textures]\ncolor = { srgb = false }\n");
    assert!(material.err().unwrap()[0].to_string().contains("`[textures]` is a texture's"));
    // Nothing made: an error.
    let none = plan_texture_graph("domain = \"texture\"\n", &Library::new(EngineOnly), &[], &|_| Err("none".into()));
    assert!(none.err().unwrap().to_string().contains("no `[output]`"));
}

#[test]
fn one_node_is_baked_on_its_own() {
    let plan = plan_texture_graph(ROCK, &Library::new(EngineOnly), &[], &|_| Err("none".into())).unwrap();
    let height = plan.bake_node("height").unwrap();
    assert_eq!(height.outputs.len(), 1);
    let (name, field) = &height.outputs[0];
    assert_eq!((name.as_str(), field.width, field.height), ("out", 8, 8));
    // Left half 0, right half 1: the step, as the outputs read it.
    assert_eq!((field.at(0, 0).as_f32(), field.at(7, 0).as_f32()), (0.0, 1.0));
    let err = plan.bake_node("nope").err().unwrap();
    assert!(err.contains("no texture of its own"), "{err}");
}
