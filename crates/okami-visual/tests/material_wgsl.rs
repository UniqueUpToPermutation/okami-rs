//! The material compiler's WGSL (docs/design/materials.md, step 3),
//! composed with each domain's real prelude and validated by naga: one
//! material per domain that uses every built-in op, every kind of slot, a
//! `for_each` over the lights, a `branch`, `interpolate`, and the domain's
//! own stage inputs.
//! The lights' contract (`OkamiLight`, `okami_light_count`, `okami_light`)
//! is the renderer's own, in `GLOBALS_WGSL`.

use okami_visual::{
    compose_shader,
    okami_asset::{
        ShaderKind,
        graph::{EngineOnly, Library, MaterialGraph, compile_material},
    },
    wgpu::naga,
};

const UNARY: &[&str] = &[
    "neg", "abs", "sign", "floor", "ceil", "round", "fract", "sqrt", "exp", "exp2", "log", "log2", "sin", "cos", "tan",
    "saturate",
];

/// A material of `domain` that uses everything the domain has.
fn everything(domain: ShaderKind) -> String {
    let mut nodes = Vec::<String>::new();
    let mut terms = Vec::<String>::new(); // f32 nodes, summed into the colour
    let mut term = |name: &str, node: String, nodes: &mut Vec<String>| {
        nodes.push(format!("{name} = {node}"));
        terms.push(name.to_owned());
    };
    for op in UNARY {
        term(&format!("u_{op}"), format!("{{ op = \"{op}\", x = \"rough\" }}"), &mut nodes);
    }
    for op in ["add", "sub", "mul", "div", "min", "max", "pow"] {
        // vec3 results, reduced to f32s
        nodes.push(format!("b_{op} = {{ op = \"{op}\", a = \"tint\", b = 0.5 }}"));
        term(&format!("r_{op}"), format!("{{ op = \"length\", x = \"b_{op}\" }}"), &mut nodes);
    }
    for (name, node) in [
        ("atan", "{ op = \"atan2\", y = \"rough\", x = 2.0 }"),
        ("step", "{ op = \"step\", edge = 0.5, x = \"rough\" }"),
        ("smooth", "{ op = \"smoothstep\", low = 0.0, high = 1.0, x = \"rough\" }"),
        ("clamp", "{ op = \"clamp\", x = \"rough\", low = 0.2, high = 0.8 }"),
        ("mix", "{ op = \"mix\", a = \"tint\", b = [0.0, 1.0, 0.0], t = \"rough\" }"),
        ("normalize", "{ op = \"normalize\", x = \"tint\" }"),
        ("reflect", "{ op = \"reflect\", incident = \"tint\", normal = [0.0, 1.0, 0.0] }"),
        ("cross", "{ op = \"cross\", a = \"tint\", b = [0.0, 0.0, 1.0] }"),
        ("v2", "{ op = \"vec2\", x = \"rough\", y = 1.0 }"),
        ("v4", "{ op = \"vec4\", x = \"rough\", y = 1.0, z = 0.0, w = -1.0 }"),
        ("app", "{ op = \"append\", a = \"tint\", b = \"rough\" }"),
        ("swz", "{ op = \"value\", x = \"tint.zyx\" }"),
        ("one", "{ op = \"value\", x = \"rough.xxxx\" }"),
    ] {
        nodes.push(format!("{name} = {node}"));
        term(&format!("len_{name}"), format!("{{ op = \"length\", x = \"{name}\" }}"), &mut nodes);
    }
    term("dot", "{ op = \"dot\", a = \"tint\", b = [1.0, 1.0, 1.0] }".into(), &mut nodes);
    term("dist", "{ op = \"distance\", a = \"tint\", b = [1.0, 1.0, 1.0] }".into(), &mut nodes);
    // Comparisons and logic, into bools, chosen between.
    for op in ["lt", "le", "gt", "ge", "eq", "ne"] {
        nodes.push(format!("c_{op} = {{ op = \"{op}\", a = \"rough\", b = 0.5 }}"));
    }
    nodes.push("logic = { op = \"or\", a = { op = \"and\", a = \"c_lt\", b = \"c_le\" }, b = { op = \"not\", x = { op = \"and\", a = \"c_gt\", b = { op = \"or\", a = \"c_ge\", b = { op = \"and\", a = \"c_eq\", b = \"c_ne\" } } } } }".into());
    term("sel", "{ op = \"select\", if = \"logic\", then = 1.0, else = -2.0 }".into(), &mut nodes);
    term(
        "br",
        "{ op = \"branch\", if = { op = \"and\", a = \"fancy\", b = \"logic\" }, then = { op = \"pow\", a = \"rough\", b = 2.2 }, else = \"rough\" }".into(),
        &mut nodes,
    );
    term(
        "texel",
        "{ op = \"length\", x = { op = \"sample\", texture = \"albedo\", uv = \"where\" } }".into(),
        &mut nodes,
    );
    term("inst", "{ op = \"mul\", a = \"pulse\", b = \"time\" }".into(), &mut nodes);
    term("dt", "{ op = \"value\", x = \"delta_time\" }".into(), &mut nodes);
    term("cam", "{ op = \"length\", x = \"camera_position\" }".into(), &mut nodes);

    // The domain's own stage inputs.
    let (where_uv, position, extra): (&str, &str, &[&str]) = match domain {
        ShaderKind::Mesh | ShaderKind::Skinned => (
            "uv",
            "world_position",
            &[
                "position",
                "normal",
                "world_normal",
                "world_tangent",
                "world_bitangent",
                "view_dir",
                "vertex_color",
                "screen_uv",
            ],
        ),
        ShaderKind::Sprite => ("uv", "world_position", &["world_normal", "view_dir", "vertex_color", "screen_uv"]),
        ShaderKind::Text => (
            "uv",
            "world_position",
            &[
                "world_normal",
                "view_dir",
                "vertex_color",
                "screen_uv",
                "text_coverage",
                "text_distance",
                "glyph_index",
                "text_reach",
            ],
        ),
        ShaderKind::Terrain => (
            "uv",
            "world_position",
            &["position", "world_normal", "world_tangent", "world_bitangent", "view_dir", "vertex_color", "screen_uv"],
        ),
        ShaderKind::Sky => ("screen_uv", "camera_position", &["sky_dir"]),
        ShaderKind::Post => ("uv", "world_position", &["screen_uv", "view_dir", "texture_size"]),
    };
    nodes.push(format!("where = {{ op = \"value\", x = \"{where_uv}\" }}"));
    for input in extra {
        term(&format!("in_{input}"), format!("{{ op = \"length\", x = \"{input}\" }}"), &mut nodes);
    }
    if domain == ShaderKind::Post {
        term("below", "{ op = \"length\", x = { op = \"picture\", uv = \"where\" } }".into(), &mut nodes);
        term("far", "{ op = \"picture_distance\", uv = \"where\" }".into(), &mut nodes);
    }
    if !domain.fullscreen() {
        term("front", "{ op = \"select\", if = \"front_facing\", then = 1.0, else = 0.0 }".into(), &mut nodes);
        term(
            "smooth_v",
            "{ op = \"interpolate\", value = { op = \"length\", x = { op = \"mul\", a = \"world_position\", b = \"rough\" } } }".into(),
            &mut nodes,
        );
    }

    let mut sum = terms[0].clone();
    for t in &terms[1..] {
        sum = format!(
            "{{ op = \"add\", a = {}, b = \"{t}\" }}",
            if sum.starts_with('{') { sum } else { format!("\"{sum}\"") }
        );
    }
    let mut text = format!(
        r#"
domain = "{domain}"
[parameters]
tint   = {{ type = "vec3", default = [1.0, 0.5, 0.25] }}
rough  = {{ type = "f32", default = 0.5 }}
fancy  = {{ type = "bool", default = true }}
albedo = {{ type = "texture" }}
pulse  = {{ type = "f32", default = 1.0{per} }}

[nodes]
{nodes}
total = {sum}
lit   = {{ op = "engine:functions/lambert", base_color = "tint", normal = [0.0, 1.0, 0.0], position = "{position}" }}

[nodes.glow]
op   = "for_each"
over = "lights"
init = 0.0
[nodes.glow.body]
d    = {{ op = "light_direction", light = "item", position = "{position}" }}
fade = {{ op = "light_attenuation", light = "item", position = "{position}" }}
next = {{ op = "add", a = "acc", b = {{ op = "mul", a = {{ op = "dot", a = "d", b = "item.color" }}, b = {{ op = "mul", a = "fade", b = "item.intensity" }} }} }}
[nodes.glow.output]
acc = "next"

[output]
color   = {{ op = "add", a = {{ op = "mul", a = "lit", b = "total" }}, b = "glow" }}
"#,
        per = if domain == ShaderKind::Sky { "" } else { ", per = \"instance\"" },
        nodes = nodes.join("\n"),
    );
    if !domain.fullscreen() {
        text.push_str("opacity = { op = \"saturate\", x = \"rough\" }\n");
        text.push_str("discard = { op = \"lt\", a = \"rough\", b = 0.1 }\n");
    }
    if matches!(domain, ShaderKind::Mesh | ShaderKind::Skinned) {
        // Sampled per vertex (the top mip), an instance value per vertex.
        text = text
            .replace("[nodes.glow]", "tap = { op = \"sample\", texture = \"albedo\", uv = \"uv\" }\n\n[nodes.glow]");
        text.push_str(
            "offset  = { op = \"mul\", a = \"normal\", b = { op = \"mul\", a = \"pulse\", b = \"tap.x\" } }\n",
        );
    }
    if domain == ShaderKind::Text {
        text.push_str("offset  = { op = \"mul\", a = [0.0, 1.0, 0.0], b = { op = \"sin\", x = \"glyph_index\" } }\n");
    }
    text
}

fn validate(domain: ShaderKind, label: &str, text: &str) -> String {
    let material = MaterialGraph::parse(text).unwrap_or_else(|e| panic!("{label}: {e:?}\n{text}"));
    let compiled = compile_material(&material, &Library::new(EngineOnly)).unwrap_or_else(|errors| {
        let list: Vec<String> = errors.iter().map(ToString::to_string).collect();
        panic!("{label}: {}\n{text}", list.join("\n"))
    });
    let composed = compose_shader(domain, &compiled.wgsl);
    let module = naga::front::wgsl::parse_str(&composed)
        .unwrap_or_else(|e| panic!("{label}: {}\n{}", e.emit_to_string(&composed), compiled.wgsl));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{label}: {}\n{}", e.emit_to_string(&composed), compiled.wgsl));
    let entries: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
    assert!(entries.contains(&"fs_main"), "{label}: {entries:?}");
    assert_eq!(entries.contains(&"vs_main"), !domain.fullscreen(), "{label}: {entries:?}");
    for variant in ["fs_coverage", "fs_id"] {
        assert_eq!(entries.contains(&variant), !domain.fullscreen(), "{label}: {entries:?}");
    }
    compiled.wgsl
}

/// The text of entry point `name` in `wgsl`.
fn function<'a>(wgsl: &'a str, name: &str) -> &'a str {
    let start = wgsl.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no {name}:\n{wgsl}"));
    let end = wgsl[start..].find("\n}\n").map_or(wgsl.len(), |e| start + e + 3);
    &wgsl[start..end]
}

/// The coverage and ID variants (render-passes.md §3) keep only what
/// decides whether a fragment is there: the everything material's colour
/// (its lights, its samples) is left out, its `discard` and `opacity`
/// kept; the ID variant then writes the entity.
#[test]
fn the_variants_keep_only_coverage() {
    for domain in ShaderKind::ALL.into_iter().filter(|d| !d.fullscreen()) {
        let wgsl = validate(domain, &format!("{domain}: everything"), &everything(domain));
        let main = function(&wgsl, "fs_main");
        assert!(main.contains("okami_light_count()"), "{domain}: the colour is lit:\n{main}");
        for name in ["fs_coverage", "fs_id"] {
            let variant = function(&wgsl, name);
            assert!(!variant.contains("okami_light"), "{domain}: {name} has no lighting:\n{variant}");
            assert!(variant.contains("discard;"), "{domain}: {name} discards:\n{variant}");
            assert!(variant.contains("< okami_cutoff"), "{domain}: {name} cuts opacity off:\n{variant}");
        }
        assert!(function(&wgsl, "fs_id").contains("return okami_entity(in.entity);"), "{domain}");
        // A material that can't leave anything out has empty variants.
        let plain = validate(domain, &format!("{domain}: plain"), &format!("domain = \"{domain}\"\n[output]\ncolor = [1.0, 0.0, 0.0]\n"));
        let fade = if domain == ShaderKind::Terrain { "" } else { "    okami_fade(in.clip, in.entity);\n" };
        assert_eq!(function(&plain, "fs_coverage"), format!("fn fs_coverage(in: VsOut) {{\n{fade}}}\n"), "{domain}");
        // Without an `opacity`, a vec4 colour's alpha is cut off.
        let alpha = validate(
            domain,
            &format!("{domain}: alpha"),
            &format!("domain = \"{domain}\"\n[output]\ncolor = {{ op = \"vec4\", x = 1.0, y = 0.0, z = 0.0, w = \"uv.x\" }}\n"),
        );
        let coverage = function(&alpha, "fs_coverage");
        assert!(coverage.contains(").w < okami_cutoff"), "{domain}: the colour's alpha:\n{coverage}");
    }
}

#[test]
fn every_domains_generated_shader_validates() {
    for domain in ShaderKind::ALL {
        validate(domain, &format!("{domain}: everything"), &everything(domain));
    }
}

#[test]
fn the_smallest_materials_validate() {
    for domain in ShaderKind::ALL {
        validate(
            domain,
            &format!("{domain}: a constant"),
            &format!("domain = \"{domain}\"\n[output]\ncolor = [1.0, 0.0, 1.0]\n"),
        );
    }
}

/// The fields of the `struct VsOut` in `wgsl`, in order.
fn vs_out_fields(wgsl: &str) -> Vec<String> {
    let start = wgsl.find("struct VsOut {").expect("a VsOut");
    let body = &wgsl[start..start + wgsl[start..].find("};").unwrap()];
    body.lines().skip(1).map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect()
}

/// A material without a vertex graph draws with the renderer's default
/// vertex stage (the owner, 2026-12-04); one with a vertex graph gets a
/// generated `vs_main` whose `VsOut` starts with the same fields, so a
/// fragment stage reads the same either way.
#[test]
fn without_a_vertex_graph_the_renderers_vertex_stage_is_used() {
    use okami_visual::{skinned_mesh, sprite, static_mesh, text};
    let defaults = [
        (ShaderKind::Mesh, static_mesh::DEFAULT_VERTEX),
        (ShaderKind::Skinned, skinned_mesh::DEFAULT_VERTEX),
        (ShaderKind::Sprite, sprite::DEFAULT_VERTEX),
        (ShaderKind::Text, text::DEFAULT_VERTEX),
    ];
    for (domain, default) in defaults {
        let plain = validate(
            domain,
            &format!("{domain}: plain"),
            &format!("domain = \"{domain}\"\n[output]\ncolor = \"vertex_color\"\n"),
        );
        assert!(
            !plain.contains("vs_main") && !plain.contains("VsOut {"),
            "{domain}: no vertex stage of its own:\n{plain}"
        );
        let moved = validate(
            domain,
            &format!("{domain}: interpolated"),
            &format!("domain = \"{domain}\"\n[output]\ncolor = {{ op = \"interpolate\", value = \"vertex_color\" }}\n"),
        );
        let fixed = vs_out_fields(default);
        let generated = vs_out_fields(&moved);
        assert_eq!(generated[..fixed.len()], fixed[..], "{domain}: the generated VsOut starts as the default's");
        assert_eq!(generated.len(), fixed.len() + 1, "{domain}: then the varying");
    }
}

/// Each of the engine's functions in a mesh material, validated: their
/// values are tested in okami-asset (`tests/builtins.rs`), their WGSL here.
#[test]
fn every_built_in_function_validates() {
    let calls = [
        ("lambert", "f.color", "base_color = \"tint\""),
        ("blinn_phong", "f.color", "base_color = \"tint\", shininess = \"rough\""),
        ("cook_torrance", "f.color", "base_color = \"tint\", metallic = 0.5, roughness = \"rough\""),
        ("unlit", "f.color", "color = \"tint\""),
        ("fresnel_schlick", "f.fresnel", "f0 = \"tint\", cos_theta = \"rough\""),
        ("normal_from_map", "f.normal", "texel = { op = \"sample\", texture = \"map\", uv = \"uv\" }.rgb"),
        ("rim", "f.rim", ""),
        ("triplanar", "f.color.rgb", "texture = \"map\", scale = 2.0"),
        ("sample_inside", "f.color.rgb", "texture = \"map\""),
        ("remap", "f.x", "x = \"rough\", to_low = -1.0"),
        ("rotate_uv", "f.uv.x", "angle = \"time\""),
        ("hash", "f.hash", "p = \"uv\""),
        ("noise", "f.gradient", "p = { op = \"mul\", a = \"uv\", b = 8.0 }"),
        ("hash2", "f.hash.x", "p = \"uv\""),
        ("fbm", "f.value", "p = { op = \"mul\", a = \"uv\", b = 4.0 }, gain = \"rough\""),
        ("voronoi", "f.edge", "p = { op = \"mul\", a = \"uv\", b = 6.0 }"),
        ("checker", "f.value", ""),
        ("tile", "f.cell.y", "count = [3.0, 5.0]"),
        ("bricks", "f.brick", "mortar = \"rough\""),
        ("disc", "f.value", "radius = \"rough\""),
        ("srgb_to_linear", "f.color", "color = \"tint\""),
        ("linear_to_srgb", "f.color", "color = \"tint\""),
    ];
    for (name, output, inputs) in calls {
        // A sampled input can't be written inline with a swizzle: name it.
        let (nodes, inputs) = match inputs.strip_suffix(".rgb") {
            Some(sample) => {
                let (key, node) = sample.split_once(" = ").unwrap();
                (format!("texel = {node}\n"), format!("{key} = \"texel.rgb\""))
            }
            None => (String::new(), inputs.to_owned()),
        };
        let text = format!(
            r#"
domain = "mesh"
[parameters]
tint  = {{ type = "vec3", default = [0.8, 0.5, 0.2] }}
rough = {{ type = "f32", default = 0.5 }}
map   = {{ type = "texture" }}
[nodes]
{nodes}f = {{ op = "engine:functions/{name}", {inputs} }}
[output]
color = "{output}"
"#
        );
        let text = text.replace("{ op = \"engine:functions/rim\",  }", "{ op = \"engine:functions/rim\" }");
        validate(ShaderKind::Mesh, name, &text);
        // A function that samples: per vertex too, moving them.
        if name == "triplanar" {
            validate(ShaderKind::Mesh, "triplanar, per vertex", &text.replace("[output]\n", "[output]\noffset = \"f.color.rgb\"\n"));
        }
    }
}
