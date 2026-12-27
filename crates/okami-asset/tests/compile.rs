//! The material compiler (docs/design/materials.md, step 3): canonical
//! lowering, slots, stages, blocks, and the WGSL it writes. The WGSL is
//! validated against the real preludes in okami-visual's tests.

use okami_asset::graph::{
    Base, CompiledMaterial, EngineOnly, GraphError, InstrKind, Library, MaterialGraph, Stage, Type, compile_material,
};

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

fn compile(text: &str) -> Result<CompiledMaterial, Vec<String>> {
    let material = MaterialGraph::parse(text).unwrap_or_else(|e| panic!("{}", show(&e)));
    compile_material(&material, &Library::new(EngineOnly)).map_err(|e| e.iter().map(ToString::to_string).collect())
}

fn compiled(text: &str) -> CompiledMaterial {
    compile(text).unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

#[test]
fn materials_computing_the_same_thing_share_a_shader() {
    let a = compiled(
        r#"
domain = "mesh"
[parameters]
tint   = { type = "vec3", default = [1.0, 0.0, 0.0] }
albedo = { type = "texture" }
[nodes]
texel = { op = "sample", texture = "albedo", uv = "uv" }
lit   = { op = "engine:functions/lambert", base_color = { op = "mul", a = "texel.rgb", b = "tint" }, normal = "world_normal" }
[output]
color = "lit.color"
"#,
    );
    // Other names, other values, nodes in another order, written inline.
    let b = compiled(
        r#"
domain = "mesh"
[parameters]
diffuse = { type = "texture", default = "textures/brick.png" }
colour  = { type = "vec3", default = [0.2, 0.4, 0.6] }
[nodes]
shade = { op = "engine:functions/lambert", normal = "world_normal", base_color = "base" }
base  = { op = "mul", a = "t.rgb", b = "colour" }
t     = { op = "sample", texture = "diffuse", uv = "uv" }
[output]
color = "shade"
"#,
    );
    assert_eq!(a.text, b.text);
    assert_eq!(a.key, b.key);
    assert_eq!(a.key.len(), 16);
    assert_eq!(a.uniforms[0].parameter.as_deref(), Some("tint"));
    assert_eq!(b.uniforms[0].parameter.as_deref(), Some("colour"), "same slot, its own parameter and value");
    assert_ne!(a.uniforms[0].value, b.uniforms[0].value);
    assert_eq!(b.textures[0].default.as_deref(), Some("textures/brick.png"));

    let c = compiled(
        r#"
domain = "mesh"
[parameters]
tint = { type = "vec3", default = [1.0, 0.0, 0.0] }
[output]
color = { op = "add", a = "tint", b = 0.5 }
"#,
    );
    assert_ne!(a.key, c.key, "different graphs, different shaders");

    // M9 (the owner, 2026-12-04): a number written in a material is code,
    // so materials that write different numbers have different shaders.
    let d = compiled(&c_text().replace("b = 0.5", "b = 0.25"));
    assert_ne!(c.key, d.key, "a number is part of the shader");
    assert!(c.uniforms.iter().all(|s| s.parameter.is_some()), "only parameters are slots: {:?}", c.uniforms);
    assert!(c.wgsl.contains("0.5"), "{}", c.wgsl);
}

fn c_text() -> String {
    "domain = \"mesh\"\n[parameters]\ntint = { type = \"vec3\", default = [1.0, 0.0, 0.0] }\n[output]\ncolor = { op = \"add\", a = \"tint\", b = 0.5 }\n".to_owned()
}

#[test]
fn slots_are_numbered_as_met_and_numbers_are_code() {
    let m = compiled(
        r#"
domain = "sprite"
[parameters]
zeta  = { type = "f32", default = 2.0 }
alpha = { type = "f32", default = 1.0, per = "instance" }
on    = { type = "bool", default = true }
[output]
color   = { op = "mul", a = [0.5, 0.5, 0.5], b = "zeta" }
opacity = { op = "select", if = "on", then = "alpha", else = 0.25 }
"#,
    );
    let uniforms: Vec<(&str, Type, Option<&str>)> =
        m.uniforms.iter().map(|s| (s.field.as_str(), s.ty, s.parameter.as_deref())).collect();
    assert_eq!(
        uniforms,
        [("s0", Type::F32, Some("zeta")), ("s1", Type::Bool, Some("on"))],
        "color first (its inputs in order), then opacity; numbers aren't slots (M9)"
    );
    assert_eq!(m.instance.len(), 1);
    assert_eq!((m.instance[0].field.as_str(), m.instance[0].parameter.as_deref()), ("i0", Some("alpha")));
    assert!(m.wgsl.contains("struct Material {\n    s0: f32,\n    s1: f32,\n"), "{}", m.wgsl);
    assert!(m.wgsl.contains("(material.s1 != 0.0)"), "a bool is read from its f32: {}", m.wgsl);
    assert!(m.wgsl.contains("vec3<f32>(0.5, 0.5, 0.5)"), "a number in the code: {}", m.wgsl);
    assert!(m.wgsl.contains("0.25"), "{}", m.wgsl);
    assert!(m.wgsl.contains("instances[in.param_slot]"), "{}", m.wgsl);
}

#[test]
fn numbers_given_to_a_call_are_written_into_the_code() {
    let m = compiled(
        r#"
domain = "mesh"
[output]
color = { op = "engine:functions/lambert", base_color = [1.0, 1.0, 1.0], normal = "world_normal", occlusion = 1.0 }
"#,
    );
    assert!(m.uniforms.is_empty(), "the call's base_color and lambert's own numbers are code: {:?}", m.uniforms);
}

/// M18 (the owner, 2026-12-04): an input a material leaves to its
/// default is a slot. A number given instead is code (M9, revised the
/// same day). Defaults of calls inside a function stay that function's
/// code.
#[test]
fn a_default_a_material_leaves_out_is_a_slot() {
    let rim = |power: &str| {
        compiled(&format!("domain = \"mesh\"\n[output]\ncolor = {{ op = \"engine:functions/rim\"{power} }}\n"))
    };
    let (left_out, given) = (rim(""), rim(", power = 8.0"));
    assert_eq!(left_out.uniforms.len(), 1, "power, a slot: {:?}", left_out.uniforms);
    assert!(given.uniforms.is_empty(), "8.0 is code: {:?}", given.uniforms);
    assert_eq!(left_out.uniforms[0].value, okami_asset::graph::Constant::F32(3.0), "its default");

    // blinn_phong's inputs left out are slots; the one given and what its
    // body computes aren't.
    let blinn = compiled(
        "domain = \"mesh\"\n[output]\ncolor = { op = \"engine:functions/blinn_phong\", base_color = [1.0, 1.0, 1.0] }\n",
    );
    assert_eq!(blinn.uniforms.len(), 3, "specular, shininess, occlusion (base_color is given): {:?}", blinn.uniforms);
}

#[test]
fn interpolate_moves_work_to_the_vertex_stage() {
    let m = compiled(
        r#"
domain = "mesh"
[parameters]
height = { type = "f32", default = 0.1 }
[nodes]
wave = { op = "sin", x = { op = "mul", a = "time", b = 3.0 } }
[output]
color  = { op = "interpolate", value = { op = "vec3", x = "wave", y = 0.0, z = 1.0 } }
offset = { op = "mul", a = "normal", b = { op = "mul", a = "wave", b = "height" } }
"#,
    );
    assert_eq!(m.varyings, [Type::Vec3]);
    let fragment_ops: Vec<_> = m.fragment.block.iter().collect();
    assert!(fragment_ops.is_empty(), "the fragment stage only reads the varying: {fragment_ops:?}");
    assert!(matches!(m.fragment.outputs[0].1.base, Base::Varying(0)));
    let vertex = m.vertex.as_ref().expect("a vertex stage");
    let outputs: Vec<&str> = vertex.outputs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(outputs, ["offset", "varying0"]);
    let sins = vertex.block.iter().filter(|i| matches!(&i.kind, InstrKind::Op { op, .. } if op == "sin")).count();
    assert_eq!(sins, 1, "`wave`, used twice, computed once");
    assert!(m.wgsl.contains("out.var0 = "), "{}", m.wgsl);
    assert!(m.wgsl.contains("in.var0"), "{}", m.wgsl);

    let none = compiled("domain = \"mesh\"\n[output]\ncolor = [1.0, 0.0, 0.0]\n");
    assert!(none.vertex.is_none(), "nothing per vertex: the domain's default vertex stage");
    assert!(!none.wgsl.contains("fn vs_main"), "the renderer's, not generated: {}", none.wgsl);
}

#[test]
fn a_branch_computes_only_the_side_taken() {
    let m = compiled(
        r#"
domain = "mesh"
[parameters]
fancy = { type = "bool", default = false }
tex   = { type = "texture" }
[nodes]
texel = { op = "sample", texture = "tex", uv = "uv" }
cheap = { op = "mul", a = "vertex_color.rgb", b = 0.5 }
dear  = { op = "pow", a = { op = "mul", a = "texel.rgb", b = "world_normal" }, b = [2.2, 2.2, 2.2] }
[output]
color = { op = "branch", if = "fancy", then = "dear", else = "cheap" }
"#,
    );
    let top = &m.fragment.block;
    let branch = top.iter().find_map(|i| match &i.kind {
        InstrKind::Branch { then, otherwise, .. } => Some((then, otherwise)),
        _ => None,
    });
    let (then, otherwise) = branch.expect("a branch");
    let ops = |b: &[okami_asset::graph::Instr]| -> Vec<String> {
        b.iter().filter_map(|i| if let InstrKind::Op { op, .. } = &i.kind { Some(op.clone()) } else { None }).collect()
    };
    assert_eq!(ops(then), ["mul", "pow"], "the expensive side, inside");
    assert_eq!(ops(otherwise), ["mul"]);
    assert!(ops(top).contains(&"sample".to_owned()), "a sample stays out of the branch (derivatives): {:?}", ops(top));
    assert!(m.wgsl.contains("} else {"), "{}", m.wgsl);
}

#[test]
fn a_for_each_folds_over_the_lights() {
    let text =
        r#"
domain = "mesh"
[output]
color = { op = "functions/blinn_phong", base_color = [0.8, 0.8, 0.8], normal = "world_normal" }
"#;
    let functions = std::collections::BTreeMap::from([(
        "functions/blinn_phong".to_owned(),
        include_str!("files/blinn_phong.function.toml").to_owned(),
    )]);
    let m = compile_material(&MaterialGraph::parse(text).unwrap(), &Library::new(functions)).unwrap();
    let for_each = m.fragment.block.iter().find(|i| matches!(i.kind, InstrKind::ForEach { .. }));
    let Some(InstrKind::ForEach { body, .. }) = for_each.map(|i| &i.kind) else { panic!("{}", m.text) };
    assert!(!body.is_empty());
    assert!(m.wgsl.contains("okami_light_count()"), "{}", m.wgsl);
    assert!(m.wgsl.contains("fn okami_light_direction"), "{}", m.wgsl);
}

#[test]
fn stage_inputs_a_domain_lacks_are_errors() {
    let errors =
        compile("domain = \"sky\"\n[output]\ncolor = { op = \"vec3\", x = \"uv.x\", y = 0.0, z = 0.0 }\n").unwrap_err();
    assert!(errors.iter().any(|e| e.contains("uv")), "{errors:?}");
    let errors =
        compile("domain = \"mesh\"\n[output]\ncolor = { op = \"vec3\", x = \"text_coverage\", y = 0.0, z = 0.0 }\n")
            .unwrap_err();
    assert!(errors.iter().any(|e| e.contains("text_coverage")), "{errors:?}");
}

#[test]
fn too_many_textures_is_an_error() {
    let mut text = String::from("domain = \"mesh\"\n[parameters]\n");
    for n in 0..5 {
        text.push_str(&format!("t{n} = {{ type = \"texture\" }}\n"));
    }
    text.push_str("[output]\ncolor = { op = \"add\", a = { op = \"add\", a = \"s0.rgb\", b = \"s1.rgb\" }, b = { op = \"add\", a = \"s2.rgb\", b = { op = \"add\", a = \"s3.rgb\", b = \"s4.rgb\" } } }\n[nodes]\n");
    for n in 0..5 {
        text.push_str(&format!("s{n} = {{ op = \"sample\", texture = \"t{n}\", uv = \"uv\" }}\n"));
    }
    let errors = compile(&text).unwrap_err();
    assert_eq!(errors, ["5 textures: a material has at most 4"]);
}

#[test]
fn the_stages_are_listed_in_order() {
    let m = compiled("domain = \"mesh\"\n[output]\noffset = [0.0, 1.0, 0.0]\ncolor = [1.0, 1.0, 1.0]\n");
    let stages: Vec<Stage> = m.stages().map(|(s, _)| s).collect();
    assert_eq!(stages, [Stage::Vertex, Stage::Fragment]);
}
