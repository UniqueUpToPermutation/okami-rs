//! The scene's components in scene files (docs/design/scenes.md §7).

use okami_ecs::{ComponentRegistry, PrefabImporter, PrefabParams};
use okami_visual::{
    Pose, SortOffset, TextString,
    okami_asset::{
        ContentPort, Font, Heightmap, Material, Mesh, Registry, Skeleton,
        import::{Importer, LoadContext},
    },
    glam::{Vec2, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::{Billboard, SpriteDraw},
    static_mesh::MeshDraw,
    TextureCollection, terrain::Terrain,
    text::{TextAlign, TextDraw},
};

const SCENE: &str = r##"
[[entity]]
name = "cube"
[entity.MeshDraw]
mesh = "assets.gen.toml#cube.mesh"
material = "assets.gen.toml#lit.material"
color = [1.0, 0.5, 0.0, 1.0]

[[entity]]
name = "tentacle"
[entity.SkinnedDraw]
mesh = "assets.gen.toml#tube.mesh"
skeleton = "skeletons/chain.skeleton.toml"
material = "assets.gen.toml#skin.material"
[entity.Pose]

[[entity]]
name = "tree"
[entity.SpriteDraw]
material = "assets.gen.toml#tree.material"
size = [0.5, 1.0]
anchor = [0.5, 0.0]
billboard = "upright"
[entity.SortOffset]
towards_camera = -5.0

[[entity]]
name = "land"
[entity.TextureCollection]
textures.height = { file = "hills.heightmap.png", use = "height" }
[entity.Terrain]
material = "assets.gen.toml#ground.material"
size = [500.0, 300.0]

[[entity]]
name = "badge"
[entity.SpriteDraw]
texture = "icons/badge.png"
size = [2.0, 1.0]

[[entity]]
name = "title"
[entity.TextDraw]
font = "fonts/noto.ttf"
material = "assets.gen.toml#title.material"
size = 1.6
align = "center"
[entity.TextString]
text = "okami"
"##;

#[test]
fn draws_read_from_a_scene_file() {
    okami_visual::register_components(&mut ComponentRegistry::global().write().unwrap()).unwrap();
    // Ports that never answer: the resources stay pending, which is enough here.
    let cx = LoadContext::new(Registry::new());
    cx.set_port(ContentPort::<Mesh>::from_fn(|_| {}));
    cx.set_port(ContentPort::<Material>::from_fn(|_| {}));
    cx.set_port(ContentPort::<Skeleton>::from_fn(|_| {}));
    cx.set_port(ContentPort::<Font>::from_fn(|_| {}));
    cx.set_port(ContentPort::<Heightmap>::from_fn(|_| {}));

    let compiled = PrefabImporter::compile(SCENE.as_bytes(), &PrefabParams::default()).unwrap();
    let (scene, data) = PrefabImporter::load(&compiled, &cx).unwrap();
    let id = |name: &str| data.entities().nth(scene.find(name).unwrap()).unwrap();

    let cube = data.get::<MeshDraw>(id("cube")).unwrap();
    assert_eq!((cube.mesh.path(), cube.color), ("assets.gen.toml#cube.mesh", Vec4::new(1.0, 0.5, 0.0, 1.0)));
    let tentacle = data.get::<SkinnedDraw>(id("tentacle")).unwrap();
    assert_eq!((tentacle.skeleton.path(), tentacle.color), ("skeletons/chain.skeleton.toml", Vec4::ONE));
    assert_eq!(data.get::<Pose>(id("tentacle")), Some(&Pose::default()));
    let tree = data.get::<SpriteDraw>(id("tree")).unwrap();
    assert_eq!(
        (tree.size, tree.anchor, tree.billboard, tree.spin),
        (Vec2::new(0.5, 1.0), Vec2::new(0.5, 0.0), Billboard::Upright, 0.0)
    );
    assert_eq!(data.get::<SortOffset>(id("tree")), Some(&SortOffset { towards_camera: -5.0 }));
    let land = data.get::<Terrain>(id("land")).unwrap();
    let heights = data.get::<TextureCollection>(id("land")).unwrap().height().unwrap();
    assert_eq!(
        (heights.file.path(), land.size, land.height, land.detail),
        ("hills.heightmap.png", Vec2::new(500.0, 300.0), 100.0, 1.0)
    );
    let badge = data.get::<SpriteDraw>(id("badge")).unwrap();
    assert_eq!((badge.material.path(), badge.size), ("engine:sprite/icons/badge.png", Vec2::new(2.0, 1.0)));
    let title = data.get::<TextDraw>(id("title")).unwrap();
    assert_eq!((title.size, title.align, title.color), (1.6, TextAlign::Center, Vec4::ONE));
    assert_eq!(data.get::<TextString>(id("title")), Some(&TextString::new("okami")));

    let typo = "[[entity]]\n[entity.MeshDraw]\nmesh = \"a.gen.toml#a.mesh\"\nmaterial = \"a.gen.toml#b.material\"\ncolour = [1.0, 1.0, 1.0, 1.0]\n";
    let compiled = PrefabImporter::compile(typo.as_bytes(), &PrefabParams::default()).unwrap();
    let err = PrefabImporter::load(&compiled, &cx).unwrap_err().to_string();
    assert!(err.contains("colour"), "{err}");

    let both = "[[entity]]\n[entity.SpriteDraw]\ntexture = \"a.png\"\nmaterial = \"a.gen.toml#b.material\"\n";
    let compiled = PrefabImporter::compile(both.as_bytes(), &PrefabParams::default()).unwrap();
    let err = PrefabImporter::load(&compiled, &cx).unwrap_err().to_string();
    assert!(err.contains("not both"), "{err}");
}
