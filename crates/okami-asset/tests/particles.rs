//! Particle systems (docs/design/particles.md): a generator's `particles`
//! output, compiled and loaded without a content build.

use std::path::{Path, PathBuf};

use okami_asset::{
    ContentPort, ParamValue, ParticleSystem, Registry,
    graph::{GeneratorFile, Part},
    import::{LoadContext, MaterialImporter, ParticlesImporter, ShaderImporter, TextureImporter},
};

/// One generator, two outputs, `heat` read by both.
const EMBERS: &str = r#"
[generators.embers.parameters]
heat  = { type = "f32", default = 2.0 }
drag  = { type = "f32", default = 0.5 }
tint  = { type = "vec3", default = [1.0, 0.6, 0.2] }

[generators.embers.outputs.particles]
op = "particles"
rate = 90.0
lifetime = [1.5, 3.0]
update = "fx/rise"
material = "material"

[generators.embers.outputs.material]
op = "material"
domain = "sprite"
blend = "additive"
color = { op = "mul", a = "tint", b = "heat" }
opacity = "vertex_color.a"
"#;

const RISE: &str = "fn rise(p: Particle, dt: f32, heat: f32, drag: f32) -> Particle {
    var q = p;
    q.velocity = (q.velocity + okami_swirl(q.position, heat) * dt) * exp(-drag * dt);
    q.position += q.velocity * dt;
    return q;
}
";

/// A content folder with `embers` as `fx/embers.particles.toml` and `rise`
/// as `fx/rise.wgsl`, and the effect loaded.
fn load(name: &str, embers: &str, rise: &str) -> Result<ParticleSystem, String> {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("particles").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("fx")).unwrap();
    let write = |path: &str, text: &str| std::fs::write(Path::new(&root).join(path), text).unwrap();
    write("fx/embers.particles.toml", embers);
    write("fx/rise.wgsl", rise);
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::direct_in::<ShaderImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<TextureImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<MaterialImporter>(&root, &cx, |_| {}));
    cx.set_port(ContentPort::direct_in::<ParticlesImporter>(&root, &cx, |_| {}));
    let effect = cx.load::<ParticleSystem>("fx/embers.particles.toml").map_err(|e| e.to_string())?;
    match effect.get() {
        Some(system) => {
            assert!(system.material.get().is_some(), "its material: {:?}", system.material.error());
            Ok(ParticleSystem::clone(system))
        }
        None => Err(effect.error().map(|e| e.to_string()).unwrap_or_default()),
    }
}

#[test]
fn an_effect_loads_by_its_files_path_with_its_material() {
    let system = load("loads", EMBERS, RISE).unwrap();
    assert_eq!((system.rate, system.burst, system.lifetime), (90.0, 0, [1.5, 3.0]));
    // Its functions' settings, the engine's `start`'s too: the generator's
    // parameters are the defaults of those named alike.
    let of = |name: &str| system.values.iter().find(|(n, ..)| n == name).map(|(_, _, v)| *v);
    assert_eq!((of("heat"), of("drag"), of("spread")), (Some(ParamValue::F32(2.0)), Some(ParamValue::F32(0.5)), Some(ParamValue::F32(20.0))));
    assert_eq!(of("tint"), None, "only the material reads it");
    // The material's, each emitter's own.
    let material = system.material.get().unwrap();
    let own = |name: &str| {
        let field = material.parameters.iter().find(|(n, _)| n == name).map_or(name, |(_, field)| field);
        material.instance_defaults.iter().any(|(n, _)| n == field)
    };
    assert!(own("heat") && own("tint"), "{:?} {:?}", material.parameters, material.instance_defaults);
}

/// Its keys reach the asset, by way of the built file; two effects that
/// differ only by them are two files.
#[test]
fn an_effects_tracks_load_with_it() {
    let rise = "fn rise(p: Particle, dt: f32, size: TrackF32) -> Particle {
    var q = p;
    q.size = okami_track_f32(size, okami_life(p));
    return q;
}
";
    let tracks = |end: &str| {
        let keys = format!("[generators.embers.outputs.particles.tracks]\nsize = [{{ time = 0, value = 0.5, interpolation = \"linear\" }}, {{ time = 1, value = {end} }}]\n\n");
        let text = EMBERS.replace("drag  = { type = \"f32\", default = 0.5 }\n", "");
        text.replace("[generators.embers.outputs.material]", &format!("{keys}[generators.embers.outputs.material]"))
    };
    let system = load("tracks", &tracks("2.5"), rise).unwrap();
    // A piece is its start, then its four terms.
    assert_eq!((system.tracks.len(), system.tracks[1][0], system.tracks[2][0], system.tracks[5][0]), (10, 0.5, 2.0, 1.0));
    assert!(!system.values.iter().any(|(name, ..)| name == "size"), "not a setting of an emitter's");
    assert_ne!(load("tracks-other", &tracks("3.5"), rise).unwrap().tracks, system.tracks);
}

#[test]
fn a_files_path_names_what_its_other_outputs_dont_use() {
    let main = |text: &str| GeneratorFile::parse(text).unwrap().main_output();
    assert_eq!(main(EMBERS), Some(Part::here("embers", "particles")));
    // Drawn with another file's: its own material stands alone too.
    let apart = EMBERS.replace("material = \"material\"", "material = \"fx/glow.material.toml\"");
    assert_eq!(main(&apart), None);
}

#[test]
fn what_is_wrong_is_said() {
    let says = |name: &str, embers: &str, rise: &str, what: &str| {
        let error = load(name, embers, rise).unwrap_err();
        assert!(error.contains(what), "{error}\n(not: {what})");
    };
    // A setting nothing reads: misspelt.
    says("unread", &EMBERS.replace("drag  =", "darg  ="), RISE, "input `drag`: nothing gives it");
    says("spare", &EMBERS.replace("drag  =", "spred = { type = \"f32\", default = 1.0 }\ndrag  ="), RISE, "parameter `spred`: nothing reads it");
    says("domain", &EMBERS.replace("\"sprite\"", "\"mesh\""), RISE, "particles are drawn as sprites");
    says("none", &EMBERS.replace("material = \"material\"\n", ""), RISE, "no `material`");
    says("missing", &EMBERS.replace("material = \"material\"", "material = \"matreial\""), RISE, "no generator makes it");
    says("key", &EMBERS.replace("rate =", "speed ="), RISE, "unknown key `speed`");
    says("lifetime", &EMBERS.replace("[1.5, 3.0]", "\"long\""), RISE, "`lifetime`");
    // The line in the function's own file.
    says("wgsl", EMBERS, &RISE.replace("q.position +=", "q.place +="), "`fx/rise`: line 4");
}
