//! Material functions written in WGSL (docs/design/materials.md §2.4): what
//! their files say, and what calling them compiles to. That the shaders are
//! right is okami-visual's to check (`tests/shading.rs`).

use std::collections::BTreeMap;

use okami_asset::graph::{
    CompiledMaterial, Constant, FunctionGraph, FunctionGraphs, InputDefault, Library, MaterialGraph, Type, VARIABLE, compile_material, view_node, view_variable,
};

const GLOW: &str = "\
// Brighter where it faces up.
struct Glow {
    color: vec3<f32>,  // a field named as a helper is
    amount: f32,
};
const LIFT: f32 = 0.5;
fn color(c: vec3<f32>) -> vec3<f32> { return c * LIFT; }
fn glow(
    tint: vec3<f32>,
    up: vec3<f32>,           //= world_normal
    strength: f32,           //= 0.25
    scale: vec2<f32>,        //= [1.0, 2.0]
) -> Glow {
    return Glow(color(tint) * scale.x, strength * up.y * scale.y);
}
";

fn parse(text: &str) -> Result<FunctionGraph, String> {
    FunctionGraph::parse_wgsl("functions/glow", text)
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

fn library(files: &[(&str, &str)]) -> Library<BTreeMap<String, String>> {
    Library::new(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
}

fn compile(text: &str, files: &[(&str, &str)]) -> Result<CompiledMaterial, String> {
    let material = MaterialGraph::parse(text).unwrap();
    compile_material(&material, &library(files))
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

/// One reading the picture so far works in an effect, nowhere else.
#[test]
fn a_function_reading_the_picture_is_an_effects() {
    let soft = ("functions/soft.wgsl", "fn soft(uv: vec2<f32>) -> vec3<f32> { return okami_picture(uv + 1.0 / okami_picture_size()).rgb; }");
    let text = |domain: &str| format!("domain = \"{domain}\"\n[output]\ncolor = {{ op = \"functions/soft\", uv = \"screen_uv\" }}\n");
    assert!(compile(&text("post"), &[soft]).unwrap().wgsl.contains("okami_picture("));
    let error = compile(&text("mesh"), &[soft]).unwrap_err();
    assert!(error.contains("`okami_picture` reads the picture so far"), "{error}");
}

#[test]
fn a_files_signature_is_the_nodes_inputs_and_outputs() {
    let glow = parse(GLOW).unwrap();
    let inputs: Vec<_> = glow.inputs.iter().map(|i| (i.name.as_str(), i.ty)).collect();
    assert_eq!(inputs, [("tint", Type::Vec3), ("up", Type::Vec3), ("strength", Type::F32), ("scale", Type::Vec2)]);
    assert_eq!(glow.inputs[0].default, None);
    assert_eq!(glow.inputs[1].default, Some(InputDefault::Stage("world_normal".into())));
    assert_eq!(glow.inputs[2].default, Some(InputDefault::Value(Constant::F32(0.25))));
    assert_eq!(glow.outputs, [("color".to_owned(), Type::Vec3), ("amount".to_owned(), Type::F32)]);

    let one = parse("fn glow(a: f32) -> f32 { return a; }").unwrap();
    assert_eq!(one.outputs, [("out".to_owned(), Type::F32)]);
    let named = parse("fn glow(a: f32) -> f32 {  //= light\n    return a;  //= not this\n}").unwrap();
    assert_eq!(named.outputs, [("light".to_owned(), Type::F32)]);
}

#[test]
fn what_a_file_cant_be_is_said_with_its_line() {
    let error = |text: &str| parse(text).expect_err(text);
    assert!(error("fn glow(a: f32) -> f32 {\n    return b;\n}").starts_with("line 2: "), "{}", error("fn glow(a: f32) -> f32 {\n    return b;\n}"));
    let types = error("fn glow(a: f32) -> f32 {\n    let v = vec3<f32>(a);\n    return v;\n}");
    assert!(types.starts_with("line "), "{types}");
    assert!(error("fn other(a: f32) -> f32 { return a; }").contains("no `fn glow`"));
    assert!(error("\nvar<private> x: f32;\nfn glow() -> f32 { return x; }").starts_with("line 2: `var`"));
    assert!(error("fn glow() -> f32 { discard; }").contains("`discard`"));
    assert!(error("@fragment fn glow() -> @location(0) vec4<f32> { return vec4<f32>(); }").contains("isn't a stage"));
    assert!(error("fn glow(t: texture_cube<f32>) -> f32 { return 1.0; }").contains("input `t`"));
    assert!(error("fn glow(n: vec3<f32>) { }").contains("returns nothing"));
    assert!(error("fn glow(n: vec3<f32>,  //= 0.5\n) -> f32 { return n.x; }").contains("isn't a vec3"));
    assert!(error("fn glow(n: vec3<f32>,  //= uv\n) -> f32 { return n.x; }").contains("isn't a vec3"));
}

#[test]
fn a_call_is_one_instruction_and_its_code_comes_with_it() {
    let text = "domain = \"mesh\"\n[parameters]\ntint = { type = \"vec3\", default = [1.0, 0.0, 0.0] }\n[nodes]\ng = { op = \"functions/glow\", tint = 0.5, strength = 2.0 }\n[output]\ncolor = { op = \"mul\", a = \"g.color\", b = \"tint\" }\nopacity = \"g.amount\"\n";
    let m = compile(text, &[("functions/glow.wgsl", GLOW)]).unwrap();
    assert_eq!(m.functions.len(), 1);
    let fs = &m.wgsl[m.wgsl.find("fn fs_main").unwrap()..m.wgsl.find("okami_cutoff").unwrap()];
    assert_eq!(fs.matches("= glow_").count(), 1, "both outputs of one call:\n{fs}");
    assert!(fs.contains("v0.color") && fs.contains("v0.amount"), "{fs}");
    // `scale` was left to its default: a slot (M18); `strength` is code (M9).
    assert_eq!(m.uniforms.iter().filter_map(|s| s.default_of.as_deref()).collect::<Vec<_>>(), ["g/scale"]);
    // A number for a vec3 is widened to it.
    assert!(fs.contains("(vec3<f32>(0.5), ") && fs.contains(", 2.0, "), "{fs}");
    // The file's names have its suffix; a field named as one doesn't.
    let code = &m.functions[0].wgsl.as_ref().unwrap().text;
    assert!(code.contains("fn color_") && code.contains("    color: vec3<f32>") && code.contains("Glow_"), "{code}");
    assert!(m.wgsl.contains(code.trim()));
}

#[test]
fn the_code_is_part_of_what_a_shader_is() {
    let text = "domain = \"mesh\"\n[output]\ncolor = { op = \"functions/glow\", a = \"world_normal\" }\n";
    let key = |code: &str| compile(text, &[("functions/glow.wgsl", code)]).unwrap().key;
    let half = "fn glow(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }";
    assert_eq!(key(half), key(half));
    assert_ne!(key(half), key(&half.replace("0.5", "0.6")));
}

#[test]
fn two_files_helpers_dont_clash() {
    let one = "fn half(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }\nfn glow(a: vec3<f32>) -> vec3<f32> { return half(a); }";
    let two = "fn half(a: vec3<f32>) -> vec3<f32> { return a / 2.0; }\nfn dim(a: vec3<f32>) -> vec3<f32> { return half(a); }";
    let text = "domain = \"mesh\"\n[output]\ncolor = { op = \"functions/glow\", a = { op = \"functions/dim\", a = \"world_normal\" } }\n";
    let m = compile(text, &[("functions/glow.wgsl", one), ("functions/dim.wgsl", two)]).unwrap();
    assert_eq!(m.wgsl.matches("fn half_").count(), 2);
}

#[test]
fn a_graph_function_can_call_one_and_a_texture_cant() {
    let glow = "fn glow(a: vec3<f32>) -> vec3<f32> { return a * 0.5; }";
    let twice = "[inputs]\na = \"vec3\"\n[outputs]\nv = \"vec3\"\n[output]\nv = { op = \"functions/glow\", a = { op = \"functions/glow\", a = \"a\" } }\n";
    let files = [("functions/glow.wgsl", glow), ("functions/twice", twice)];
    let m = compile("domain = \"mesh\"\n[output]\ncolor = { op = \"functions/twice\", a = \"world_normal\" }\n", &files).unwrap();
    assert_eq!(m.functions.len(), 1);
    let texture = compile("domain = \"texture\"\n[nodes]\ng = { op = \"functions/glow\", a = [1.0, 0.0, 0.0] }\n[output]\nout = \"g\"\n", &files);
    let error = texture.unwrap_err();
    assert!(error.contains("node `g`") && error.contains("baked on the CPU"), "{error}");
}

#[test]
fn derivatives_are_per_pixel_only_and_never_in_a_branch() {
    let edge = "fn glow(a: f32) -> f32 { return fwidth(a); }";
    let files = [("functions/glow.wgsl", edge)];
    let vertex = "domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", a = \"uv.x\" }\n[output]\ncolor = [1.0, 1.0, 1.0]\noffset = { op = \"vec3\", x = \"g\", y = 0.0, z = 0.0 }\n";
    assert!(compile(vertex, &files).unwrap_err().contains("per vertex"));
    let branch = "domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", a = \"uv.x\" }\nb = { op = \"branch\", if = { op = \"gt\", a = \"uv.y\", b = 0.5 }, then = \"g\", else = 0.0 }\n[output]\ncolor = { op = \"vec3\", x = \"b\", y = 0.0, z = 0.0 }\n";
    let m = compile(branch, &files).unwrap();
    assert!(m.wgsl.find("= glow_").unwrap() < m.wgsl.find("if ").unwrap(), "{}", m.wgsl);
}

#[test]
fn a_calls_output_is_seen_but_nothing_inside() {
    let material =
        MaterialGraph::parse("domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", tint = [1.0, 0.0, 0.0] }\n[output]\ncolor = \"g.color\"\n")
            .unwrap();
    let functions = library(&[("functions/glow.wgsl", GLOW)]);
    let seen = view_node(&material, &functions, "g", Some("amount")).unwrap();
    assert!(compile_material(&seen, &functions).unwrap().wgsl.contains(".amount"));
    assert!(view_node(&material, &functions, "g/lifted", None).unwrap_err().contains("written in code"));
}

/// A texture's a function's input: sampled per pixel, and per vertex by a
/// copy without derivatives; not in a branch.
#[test]
fn a_function_reads_a_texture() {
    let glow = "fn part(m: texture_2d<f32>, at: vec2<f32>) -> f32 { return okami_sample(m, at).r; }\nfn glow(map: texture_2d<f32>, at: vec2<f32>) -> f32 { return part(map, at); }";
    let files = [("functions/glow.wgsl", glow)];
    assert_eq!(parse(glow).unwrap().inputs[0].ty, Type::Texture);
    let material = |output: &str| {
        let text = format!("domain = \"mesh\"\n[parameters]\nm = {{ type = \"texture\" }}\n[nodes]\ng = {{ op = \"functions/glow\", map = \"m\", at = \"uv\" }}\ncolor3 = {{ op = \"vec3\", x = \"g\", y = 0.0, z = 0.0 }}\nb = {{ op = \"branch\", if = {{ op = \"gt\", a = \"uv.y\", b = 0.5 }}, then = \"color3\", else = [0.0, 0.0, 0.0] }}\n[output]\n{output}\n");
        compile(&text, &files).unwrap().wgsl
    };
    let pixel = material("color = \"color3\"");
    assert!(pixel.contains("(texture0, sampler0, in.uv)") && !pixel.contains("_vertex("), "{pixel}");
    let both = material("color = \"color3\"\noffset = \"color3\"");
    let vertex = &both[both.find("fn vs_main").unwrap()..both.find("fn fs_main").unwrap()];
    assert!(vertex.contains("_vertex(texture0") && both.matches("_vertex(").count() == 4, "two, called once each: {both}");
    let branch = material("color = \"b\"");
    let main = &branch[branch.find("fn fs_main").unwrap()..];
    assert!(main.find("= glow_").unwrap() < main.find("if ").unwrap(), "{branch}");
}

/// Code with every kind of statement, and what's in each place found.
#[test]
fn variables_are_found_where_they_can_be_seen() {
    let code = "\
const LIFT: f32 = 0.5;
struct Pair { a: f32, glow: vec2<f32> };
fn half(x: f32) -> f32 { return x * LIFT; } // x
fn glow(tint: vec3<f32>, on: bool) -> vec3<f32> {
    var pair = Pair(1.0, tint.xy);
    pair.a += half(tint.x);
    if on { return tint; } else if pair.a > 2.0 { let deep = pair.glow; pair.a = deep.x; }
    for (var i = 0u; i < 3u; i++) {
        switch i { case 1u: { continue; } default: { pair.glow.x = f32(i); } }
        var n = 2;
        loop { if n == 0 { break; } n--; continuing { let late = n; } }
        while n < 2 { n += 1; }
    }
    /* tint */ let v = vec4<f32>(tint, pair.a);
    return v.xyz;
}
";
    let glow = parse(code).unwrap();
    let wgsl = glow.wgsl.as_ref().unwrap();
    let found = wgsl.variables();
    let ids: Vec<&str> = found.iter().map(|v| v.id.as_str()).collect();
    for v in &found {
        let what = v.id.split_once(':').unwrap().1.split('#').next().unwrap();
        assert_eq!(&code[v.start..v.end], what.rsplit('.').next().unwrap(), "{}", v.id);
    }
    for id in ["half:x#1", "half:LIFT#0", "glow:tint#0", "glow:on#1", "glow:pair.glow.x#0", "glow:late#0", "glow:i#3", "glow:v.xyz#0"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    assert!(!ids.iter().any(|id| id.contains("Pair") || id.contains(":half") || id.contains("vec")), "{ids:?}");
    let repeats = |id: &str| found.iter().find(|v| v.id == id).unwrap().repeats;
    assert!(repeats("half:x#1") && repeats("glow:n#0") && repeats("glow:i#0") && !repeats("glow:v#0") && !repeats("glow:deep#0"));

    // Each compiles, but for what isn't a colour.
    let material = MaterialGraph::parse(
        "domain = \"mesh\"\n[nodes]\ng = { op = \"functions/glow\", tint = [1.0, 0.0, 0.0], on = true }\n[output]\ncolor = \"g\"\noffset = \"g\"\n",
    )
    .unwrap();
    let files = [("functions/glow.wgsl", code)];
    let mut refused = Vec::new();
    for id in &ids {
        match view_variable(&material, &library(&files), &format!("g/{id}@1")) {
            Ok((graph, function)) => {
                let made = compile_material(&graph, &library(&files).with(VARIABLE, function)).unwrap();
                assert!(made.wgsl.contains("okami_view_left = 1;"), "{id}");
            }
            Err(e) => {
                assert!(e.contains("isn't a number"), "{id}: {e}");
                refused.push(*id);
            }
        }
    }
    assert!(!refused.is_empty() && refused.iter().all(|id| id.starts_with("glow:pair#")), "{refused:?}");
    let gone = view_variable(&material, &library(&files), "g/glow:nope#0").unwrap_err();
    assert!(gone.contains("`nope` isn't in the code any more"), "{gone}");
}

/// A sprite's shape stays round a variable of its colour, not round one of
/// what makes that shape.
#[test]
fn a_variable_of_a_sprites_opacity_is_seen_all_over() {
    let files = [("functions/glow.wgsl", "fn glow(a: f32) -> f32 { let b = a * 2.0; return b; }")];
    let opacity = |opacity: &str| {
        let text = format!(
            "domain = \"sprite\"\n[nodes]\ng = {{ op = \"functions/glow\", a = \"uv.x\" }}\nhalf = {{ op = \"mul\", a = \"g\", b = 0.5 }}\n[output]\ncolor = [1.0, 1.0, 1.0]\nopacity = \"{opacity}\"\n"
        );
        let (view, _) = view_variable(&MaterialGraph::parse(&text).unwrap(), &library(&files), "g/glow:b#0").unwrap();
        view.graph.output.iter().any(|(out, _)| out == "opacity")
    };
    assert!(opacity("uv.y"));
    assert!(!opacity("g") && !opacity("half"));
}

/// Every place offered in the engine's functions can be seen.
#[test]
fn the_engines_variables_are_seen() {
    let functions = library(&[]);
    for path in okami_asset::graph::engine_functions() {
        let function = functions.function(&path).unwrap();
        let Some(code) = &function.wgsl else { continue };
        let given: String = function
            .inputs
            .iter()
            .filter(|i| i.default.is_none())
            .map(|i| {
                let value = i.ty.width().map_or("\"map\"", |w| ["", "0.5", "[0.5, 0.5]", "[0.5, 0.5, 0.5]"][w]);
                format!(", {} = {value}", i.name)
            })
            .collect();
        let material =
            MaterialGraph::parse(&format!("domain = \"mesh\"\n[parameters]\nmap = {{ type = \"texture\" }}\n[nodes]\nf = {{ op = \"{path}\"{given} }}\n[output]\ncolor = [1.0, 1.0, 1.0]\n")).unwrap();
        let variables = code.variables();
        assert!(!variables.is_empty(), "{path}");
        for v in &variables {
            match view_variable(&material, &functions, &format!("f/{}", v.id)) {
                Ok(_) => {}
                // A light, or a struct of the function's.
                Err(e) => assert!(e.contains("isn't a number"), "{path} {}: {e}", v.id),
            }
        }
        // Rust and its WGSL count the same: nothing's missing but numbers
        // written in (`TAU`).
        let inputs = function.inputs.iter().filter(|i| variables.iter().any(|v| v.id.ends_with(&format!(":{}#0", i.name)))).count();
        assert_eq!(inputs, function.inputs.iter().filter(|i| i.ty != Type::Texture).count(), "{path}");
        let sets = code.source.matches("let ").count();
        let set = |v: &&okami_asset::graph::Variable| ["let ", "let mut "].iter().any(|l| code.source[..v.start].ends_with(l));
        assert_eq!(variables.iter().filter(set).count(), sets, "{path}: every `let`");
    }
}

/// Each texture goes with its own slot's sampler: through the file's own
/// functions, whatever the layout, and to WGSL's `textureSample`.
#[test]
fn a_functions_textures_each_have_their_sampler() {
    let mix = "// `pick(map, at)` in a comment is only words.
fn mix2(a: texture_2d<f32>, // one
        b: texture_2d<f32>, //= nothing to do with it
        at: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(b));
    return pick(b, max(at, 1.0 / size)) + pick( a /* the first */ , at) + textureSample(a, material_sampler, at).rgb;
}
fn pick(map: texture_2d<f32>, at: vec2<f32>,) -> vec3<f32> { return okami_sample(map, at).rgb; }
fn last(at: vec2<f32>, map: texture_2d<f32>) -> vec3<f32> { return pick(map, at); }
";
    let mix = mix.replace(" //= nothing to do with it", "");
    let files = [("functions/mix2.wgsl", mix.as_str())];
    let text = "domain = \"mesh\"\n[parameters]\nx = { type = \"texture\" }\ny = { type = \"texture\", filter = \"nearest\" }\n[output]\ncolor = { op = \"functions/mix2\", a = \"y\", b = \"x\", at = \"uv\" }\n";
    let made = compile(text, &files).unwrap();
    let wgsl = &made.wgsl;
    let slot = |name: &str| made.textures.iter().position(|t| t.parameter == name).unwrap();
    let (x, y) = (slot("x"), slot("y"));
    assert!(wgsl.contains(&format!("(texture{y}, sampler{y}, texture{x}, sampler{x}, in.uv)")), "{wgsl}");
    for given in ["(b, okami_sampler_b, max(", "( a, okami_sampler_a /*", "textureSample(a, okami_sampler_a, at)", "textureDimensions(b)", "map: texture_2d<f32>, okami_sampler_map: sampler) ->"] {
        assert!(wgsl.contains(given), "{given}: {wgsl}");
    }
    assert!(!wgsl.contains("material_sampler"), "{wgsl}");
    assert_eq!((made.textures[x].filter, made.textures[y].filter), (okami_asset::TextureFilter::Linear, okami_asset::TextureFilter::Nearest));

    let sampler_alone = "fn glow(map: texture_2d<f32>, at: vec2<f32>) -> f32 { return part(material_sampler, map, at); }\nfn part(s: sampler, m: texture_2d<f32>, at: vec2<f32>) -> f32 { return textureSample(m, s, at).r; }";
    let err = parse(sampler_alone).unwrap_err();
    assert!(format!("{err:?}").contains("right after a texture"), "{err:?}");
}
