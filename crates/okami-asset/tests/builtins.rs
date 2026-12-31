//! The engine's built-in functions (docs/design/materials.md §7, step 5)
//! compute what they say: each called from a small material, compiled, and
//! run on the CPU ([`evaluate`]) at a point we know the answer for. Their
//! WGSL is validated in okami-visual's `tests/material_wgsl.rs`.


use okami_asset::graph::{
    EngineOnly, GraphError, Library, MaterialGraph, Point, PointLight, Value, compile_material, evaluate,
};
use glam::{Vec2, Vec3};

/// The `color` of a mesh material whose `[output] color = ...` is
/// `color`, with `nodes` (TOML lines) and `parameters`, at `point`.
fn color_at(parameters: &str, nodes: &str, color: &str, point: &Point<'_>) -> Value {
    let text = format!("domain = \"mesh\"\n[parameters]\n{parameters}\n[nodes]\n{nodes}\n[output]\ncolor = {color}\n");
    let material = MaterialGraph::parse(&text).unwrap_or_else(|e| panic!("{}\n{text}", show(&e)));
    let compiled =
        compile_material(&material, &Library::new(EngineOnly)).unwrap_or_else(|e| panic!("{}\n{text}", show(&e)));
    evaluate(&compiled, point)["color"]
}

fn show(errors: &[GraphError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

/// A call's output as the colour: `call` (`op = .., inputs`) in a node `f`.
fn call(call: &str, output: &str, point: &Point<'_>) -> Value {
    color_at("", &format!("f = {{ {call} }}"), &format!("\"f.{output}\""), point)
}

/// A call's vec2 output (a colour is a vec3: padded with 0).
fn call2(call: &str, output: &str, point: &Point<'_>) -> Vec2 {
    let padded = format!("{{ op = \"append\", a = \"f.{output}\", b = 0.0 }}");
    color_at("", &format!("f = {{ {call} }}"), &padded, point).as_vec2()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn close3(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-4
}

fn here() -> Point<'static> {
    Point::default()
}

/// A surface facing +Y at the origin, seen from straight above, lit from
/// straight above by one white light of intensity 1.
fn lit_from_above() -> Point<'static> {
    Point {
        lights: vec![PointLight {
            directional: true,
            position: Vec3::ZERO,
            color: Vec3::ONE,
            intensity: 1.0,
            direction: Vec3::NEG_Y,
            range: 10.0,
        }],
        ..Point::default()
    }
    .with("world_normal", Value::vec3(Vec3::Y))
    .with("view_dir", Value::vec3(Vec3::Y))
}

#[test]
fn fresnel_is_f0_head_on_and_one_at_a_grazing_angle() {
    let at = |cos: f32| {
        call(
            &format!("op = \"engine:functions/fresnel_schlick\", f0 = [0.04, 0.5, 1.0], cos_theta = {cos:?}"),
            "fresnel",
            &here(),
        )
        .as_vec3()
    };
    assert!(close3(at(1.0), Vec3::new(0.04, 0.5, 1.0)));
    assert!(close3(at(0.0), Vec3::ONE));
    assert!(at(0.5).x > 0.04 && at(0.5).x < at(0.2).x, "rising as the angle grazes");
}

#[test]
fn remap_rotate_uv_and_rim() {
    let remapped = call(
        "op = \"engine:functions/remap\", x = 0.25, from_low = 0.0, from_high = 1.0, to_low = 10.0, to_high = 20.0",
        "x",
        &here(),
    );
    assert!(close(remapped.as_f32(), 12.5), "{remapped:?}");

    // A quarter turn anticlockwise around the middle: the right edge's
    // middle goes to the top edge's (v grows down, so "top" is v = 1 here:
    // the maths is in uv's own axes).
    let point = here().with("uv", Value::vec2(Vec2::new(1.0, 0.5)));
    let turned = color_at(
        "",
        "f = { op = \"engine:functions/rotate_uv\", angle = 1.5707964 }",
        "{ op = \"vec3\", x = \"f.x\", y = \"f.y\", z = 0.0 }",
        &point,
    );
    assert!(close3(turned.as_vec3(), Vec3::new(0.5, 1.0, 0.0)), "the stage input `uv` by default: {turned:?}");

    let rim = |normal: Vec3| {
        let point = here().with("world_normal", Value::vec3(normal)).with("view_dir", Value::vec3(Vec3::Z));
        call("op = \"engine:functions/rim\", power = 2.0", "rim", &point).as_f32()
    };
    assert!(close(rim(Vec3::Z), 0.0), "facing the eye");
    assert!(close(rim(Vec3::X), 1.0), "at the silhouette");
    assert!(close(rim(Vec3::new(1.0, 0.0, 1.0).normalize()), (1.0 - 0.70710677f32).powi(2)));
}

#[test]
fn srgb_conversions_match_the_standard_and_undo_each_other() {
    let to_linear = |c: f32| {
        call(&format!("op = \"engine:functions/srgb_to_linear\", color = [{c:?}, {c:?}, {c:?}]"), "color", &here())
            .as_f32()
    };
    let to_srgb = |c: f32| {
        call(&format!("op = \"engine:functions/linear_to_srgb\", color = [{c:?}, {c:?}, {c:?}]"), "color", &here())
            .as_f32()
    };
    assert!(close(to_linear(0.5), 0.21404114), "{}", to_linear(0.5));
    assert!(close(to_linear(0.02), 0.02 / 12.92), "the straight part");
    assert!(close(to_linear(1.0), 1.0));
    for c in [0.0, 0.001, 0.02, 0.2, 0.5, 0.9, 1.0] {
        assert!((to_srgb(to_linear(c)) - c).abs() < 1e-3, "{c} → {} → {}", to_linear(c), to_srgb(to_linear(c)));
    }
}

#[test]
fn hash_and_noise_stay_in_range_and_meet_the_grid() {
    for i in 0..50 {
        let p = Vec2::new(i as f32 * 0.37 - 4.0, i as f32 * 0.81 + 1.3);
        let point = here().with("uv", Value::vec2(p));
        let hash = call("op = \"engine:functions/hash\", p = \"uv\"", "hash", &point).as_f32();
        assert!((0.0..1.0).contains(&hash), "{p}: {hash}");
        let value = call("op = \"engine:functions/noise\", p = \"uv\"", "value", &point).as_f32();
        assert!((0.0..=1.0).contains(&value), "{p}: {value}");
        let gradient = call("op = \"engine:functions/noise\", p = \"uv\"", "gradient", &point).as_f32();
        assert!((-1.0..=1.0).contains(&gradient), "{p}: {gradient}");
    }
    // At a grid corner: value noise is that corner's hash, gradient noise 0.
    let corner = here().with("uv", Value::vec2(Vec2::new(3.0, -2.0)));
    let hash = call("op = \"engine:functions/hash\", p = \"uv\"", "hash", &corner).as_f32();
    assert!(close(call("op = \"engine:functions/noise\", p = \"uv\"", "value", &corner).as_f32(), hash));
    assert!(close(call("op = \"engine:functions/noise\", p = \"uv\"", "gradient", &corner).as_f32(), 0.0));
}

/// Whole numbers, as noise's cells are, and points closer than 1: evenly over
/// 0..1, neighbours unrelated.
#[test]
fn a_hash_looks_random() {
    use okami_asset::functions::engine::hash2;
    const SIDE: usize = 128;
    for scale in [1.0, 1.0 / SIDE as f32] {
        let at = |i: usize| hash2((Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) - 64.0) * scale);
        let all: Vec<Vec2> = (0..SIDE * SIDE).map(at).collect();
        let related = |pairs: Vec<(f32, f32)>| {
            pairs.iter().map(|(a, b)| (a - 0.5) * (b - 0.5)).sum::<f32>() / pairs.len() as f32 * 12.0
        };
        for part in 0..2 {
            let mut tenths = [0; 10];
            all.iter().for_each(|h| tenths[(h[part] * 10.0) as usize] += 1);
            assert!(tenths.iter().all(|n| (1450..1830).contains(n)), "{scale}: {tenths:?}");
            for (step, way) in [(1, "across"), (SIDE, "down"), (SIDE + 1, "both")] {
                let by = related(all.iter().zip(&all[step..]).map(|(a, b)| (a[part], b[part])).collect());
                assert!(by.abs() < 0.04, "{scale}, {way}: {by}");
            }
        }
        let by = related(all.iter().map(|h| (h.x, h.y)).collect());
        assert!(by.abs() < 0.04, "{scale}, a pair: {by}");
    }
    assert_eq!(hash2(Vec2::new(-0.0, 3.0)), hash2(Vec2::new(0.0, 3.0)));
}

#[test]
fn a_normal_map_tilts_the_normal_along_the_tangents() {
    // A quad facing +Z, u growing along +X and v along -Y (image rows run
    // down), as MeshData::quad's tangents say.
    let point = here()
        .with("world_normal", Value::vec3(Vec3::Z))
        .with("world_tangent", Value::vec3(Vec3::X))
        .with("world_bitangent", Value::vec3(Vec3::NEG_Y));
    let normal = |texel: Vec3, strength: f32| {
        let t = format!("[{:?}, {:?}, {:?}]", texel.x, texel.y, texel.z);
        call(
            &format!("op = \"engine:functions/normal_from_map\", texel = {t}, strength = {strength:?}"),
            "normal",
            &point,
        )
        .as_vec3()
    };
    assert!(close3(normal(Vec3::new(0.5, 0.5, 1.0), 1.0), Vec3::Z), "flat");
    assert!(close3(normal(Vec3::new(1.0, 0.5, 0.5), 1.0), Vec3::X), "red: toward +u");
    assert!(close3(normal(Vec3::new(0.5, 1.0, 0.5), 1.0), Vec3::Y), "green: toward the image's top");
    assert!(close3(normal(Vec3::new(1.0, 0.5, 0.5), 0.0), Vec3::Z), "strength 0: flat");
}

/// Lights in a graph, here (the engine's shading models are written in
/// WGSL: okami-visual's `tests/shading.rs` runs them, on the GPU).
#[test]
fn a_shading_model_that_is_a_graph_follows_the_lights() {
    let functions = std::collections::BTreeMap::from([(
        "functions/blinn_phong".to_owned(),
        include_str!("files/blinn_phong.function.toml").to_owned(),
    )]);
    let library = Library::new(functions);
    let model = |call: &str, point: &Point<'_>| {
        let text = format!("domain = \"mesh\"\n[output]\ncolor = {{ {call} }}\n");
        let compiled = compile_material(&MaterialGraph::parse(&text).unwrap(), &library).unwrap_or_else(|e| panic!("{}", show(&e)));
        evaluate(&compiled, point)["color"].as_vec3()
    };
    let call = "op = \"functions/blinn_phong\", base_color = [1.0, 1.0, 1.0], specular = [0.5, 0.5, 0.5]";
    let lit = model(call, &lit_from_above());
    assert!(close(lit.x, 1.5), "the full highlight on top: {lit}");
    let ambient = Point::default()
        .with("world_normal", Value::vec3(Vec3::Y))
        .with("view_dir", Value::vec3(Vec3::Y))
        .with("ambient", Value::vec3(Vec3::splat(0.5)));
    let diffused = model("op = \"functions/blinn_phong\", base_color = [1.0, 1.0, 1.0]", &ambient);
    assert!(close3(diffused, Vec3::splat(0.5)), "diffused, no highlight: {diffused}");
    // Lights are followed: turned 60 degrees away, half as bright.
    let mut turned = lit_from_above();
    turned.lights[0].direction = Vec3::new(0.0, -0.5, 0.8660254);
    let turned = model("op = \"functions/blinn_phong\", base_color = [1.0, 1.0, 1.0], specular = [0.0, 0.0, 0.0]", &turned);
    assert!(close(turned.x, 0.5), "{turned}");
}

/// `uv` at `x`, `y`.
fn at(x: f32, y: f32) -> Point<'static> {
    here().with("uv", Value::vec2(Vec2::new(x, y)))
}

#[test]
fn checker_tile_and_disc_divide_the_square() {
    let checker = |x, y| call("op = \"engine:functions/checker\", cells = [2.0, 2.0]", "value", &at(x, y)).as_f32();
    assert_eq!([checker(0.1, 0.1), checker(0.6, 0.1), checker(0.6, 0.6), checker(0.1, 0.6)], [0.0, 1.0, 0.0, 1.0]);

    let tile = |output| call2("op = \"engine:functions/tile\", count = [4.0, 2.0]", output, &at(0.3, 0.75));
    assert!((tile("uv") - Vec2::new(0.2, 0.5)).length() < 1e-4, "{:?}", tile("uv"));
    assert_eq!(tile("cell"), Vec2::new(1.0, 1.0));

    let disc = |x, y| call("op = \"engine:functions/disc\", radius = 0.25", "value", &at(x, y)).as_f32();
    assert!(close(disc(0.5, 0.5), 1.0) && close(disc(0.6, 0.5), 1.0));
    assert!(close(disc(0.9, 0.5), 0.0) && close(disc(0.0, 0.0), 0.0));
    assert!(close(disc(0.75, 0.5), 0.5), "half way at the edge: {}", disc(0.75, 0.5));
}

#[test]
fn bricks_have_mortar_between_them_and_every_other_row_shifted() {
    // 4 across, 8 down: a brick is 0.25 × 0.125 of uv.
    let wall = |output, x, y| call("op = \"engine:functions/bricks\", softness = 0.0001", output, &at(x, y));
    let cell = |x, y| call2("op = \"engine:functions/bricks\"", "cell", &at(x, y));
    assert!(close(wall("brick", 0.125, 0.06).as_f32(), 1.0), "a brick's middle");
    assert!(close(wall("brick", 0.25, 0.06).as_f32(), 0.0), "between two in a row");
    assert!(close(wall("brick", 0.125, 0.125).as_f32(), 0.0), "between two rows");
    // The second row is shifted half a brick: x 0.25 is a brick's middle.
    assert!(close(wall("brick", 0.25, 0.19).as_f32(), 1.0), "shifted");
    assert_eq!(cell(0.3, 0.06), Vec2::new(1.0, 0.0));
    assert_eq!(cell(0.3, 0.19), Vec2::new(1.0, 1.0), "0.3 × 4 + 0.5");
}

#[test]
fn fbm_and_voronoi_stay_in_range() {
    for i in 0..50 {
        let point = at(i as f32 * 0.37 - 4.0, i as f32 * 0.81 + 1.3);
        let fbm = |output| call("op = \"engine:functions/fbm\", p = \"uv\"", output, &point).as_f32();
        assert!((0.0..=1.0).contains(&fbm("value")), "{}", fbm("value"));
        assert!((-1.0..=1.0).contains(&fbm("gradient")), "{}", fbm("gradient"));
        let cells = |output| call("op = \"engine:functions/voronoi\", p = \"uv\"", output, &point);
        let (distance, edge) = (cells("distance").as_f32(), cells("edge").as_f32());
        assert!((0.0..1.5).contains(&distance) && edge >= 0.0, "{distance} {edge}");
        let id = call2("op = \"engine:functions/voronoi\", p = \"uv\"", "id", &point);
        assert!((0.0..1.0).contains(&id.x) && (0.0..1.0).contains(&id.y), "{id}");
    }
}

#[test]
fn voronoi_without_jitter_is_a_grid_of_centres() {
    let cells = |output, x, y| call("op = \"engine:functions/voronoi\", p = \"uv\", jitter = 0.0", output, &at(x, y)).as_f32();
    assert!(close(cells("distance", 2.5, 3.5), 0.0), "at a centre");
    assert!(close(cells("distance", 2.5, 3.0), 0.5), "half way between two");
    assert!(close(cells("edge", 2.5, 3.0), 0.0), "on the border");
    assert!(close(cells("edge", 2.5, 3.5), 1.0), "at a centre: the next is a cell away");
    // The nearest cell's id: the same anywhere in it, another in the next.
    let id = |x, y| call2("op = \"engine:functions/voronoi\", p = \"uv\", jitter = 0.0", "id", &at(x, y));
    assert_eq!(id(2.2, 3.3), id(2.8, 3.7));
    assert_ne!(id(2.2, 3.3), id(3.2, 3.3));
}
