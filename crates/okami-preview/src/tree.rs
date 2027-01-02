//! An **animation tree** previewed (docs/design/third-person.md §6): the
//! character its clips come from, posed as the editor's sliders say. The
//! editor moves the tree on, as it draws what plays, and sends where it is
//! ([`Command::Pose`]); here that's made a pose. The character stays in
//! the middle, and the floor goes by under it as fast as the tree thinks it
//! goes: feet that don't match their clip's speed are seen to slide.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use okami_animation::tree::{Measured, Tree, TreeFile, TreeState};
use okami_ecs::{Entity, Parent, PrefabImporter, World, propagate_transforms};
use okami_sim::TreePoser;
use okami_visual::{
    Camera, MaterialValues, Param, PlacedCamera, RenderDelta, RenderSceneGlobals, TimeFrom, View,
    glam::{Vec2, Vec3},
    okami_asset::{
        AnimationTree, Dependency, Resource, Skeleton,
        import::{LoadContext, Unsaved},
    },
    skinned_mesh::SkinnedDraw,
};

use crate::{
    AssetMail, Command, Event, Orbit, assets::Assets, blocks::Drawing, clear_world, own_content,
    stage::{MESH_FOV, Props, studio}, thumbnails::scene::loading, watch,
};

/// Halfway up a person, and from how far all of them is seen.
const FOCUS: Vec3 = Vec3::new(0.0, 0.9, 0.0);
const DISTANCE: f32 = 3.4;
/// How long to wait for a clip someone else is loading.
const LOADING: Duration = Duration::from_secs(10);

/// Whether `path` is an animation tree's.
pub(crate) fn is_tree(path: &str) -> bool {
    path.ends_with(".animation.toml")
}

/// The preview of an animation tree: see the [module docs](self).
pub struct TreePreview {
    content: PathBuf,
    /// The tree's file, in `content`.
    path: String,
    /// The compiled content, where the character's are.
    out: PathBuf,
    unsaved: Unsaved,
    assets: Assets,
    load: LoadContext,
    props: Props,
    world: World,
    scene: Entity,
    camera: Entity,
    orbit: Orbit,
    /// The file the character's from, and what of it is posed.
    model: String,
    placed: Vec<Entity>,
    character: Option<(Entity, Resource<Skeleton>)>,
    tree: AnimationTree,
    /// Made once the clips and the skeleton are there.
    poser: Option<TreePoser>,
    /// Where the editor says it is; `None`: as it starts.
    place: Option<TreeState>,
    posed: Option<TreeState>,
    /// How far the floor went by: to the character's right, and behind it.
    went: Vec2,
    watched: Vec<(PathBuf, Option<SystemTime>)>,
    again: bool,
}

impl TreePreview {
    /// The tree at `path` in the content folder `content`, its character
    /// loaded from the compiled content `out`, drawn into the renderer's
    /// target `target`. `unsaved`: the files as their editors have them.
    pub fn new(mail: AssetMail, content: &Path, out: &Path, path: &str, target: String, unsaved: BTreeMap<String, String>) -> Result<Self, String> {
        // The project's registry: a scene open beside it may draw the same
        // character (content announces what's dropped).
        let registry = okami_visual::okami_asset::registry().clone();
        let (load, _) = loading(&registry, &mail, out);
        let assets = Assets::new_in(registry, mail, content, &own_content(), false);
        assets.unsaved().set(content, unsaved);
        let unsaved = assets.unsaved().clone();
        let props = Props::new(&assets, &own_content())?;
        let watched = watch(content, path);
        let file = read(&unsaved, content, path)?;
        let tree = tree_of(&file, &load)?;

        let mut world = World::new();
        let scene = world.spawn();
        world.insert(scene, RenderSceneGlobals { time_from: TimeFrom::Renderer, ..Default::default() });
        studio(&props, &mut world, scene, 1.0);
        props.floor(&mut world, scene);
        let camera = world.spawn();
        world.insert(camera, Parent::new(scene));
        world.insert(camera, View { target, ..View::default() });
        let mut preview = Self {
            content: content.to_owned(),
            path: path.to_owned(),
            out: out.to_owned(),
            unsaved,
            assets,
            load,
            props,
            world,
            scene,
            camera,
            orbit: HOME,
            model: String::new(),
            placed: Vec::new(),
            character: None,
            poser: None,
            place: None,
            posed: None,
            went: Vec2::ZERO,
            tree,
            watched,
            again: false,
        };
        preview.stand(model_of(&file, &preview.tree.tree))?;
        Ok(preview)
    }

    /// The character of the glTF file `model` put where the last was.
    fn stand(&mut self, model: Option<String>) -> Result<(), String> {
        let model = model.ok_or("the tree plays no clips yet: name the character's file (`clips`)")?;
        if model == self.model {
            return Ok(());
        }
        let (_, scene) = okami_content::load::<PrefabImporter>(&self.out, &model, &self.load).map_err(|err| err.to_string())?;
        for entity in std::mem::take(&mut self.placed) {
            self.world.despawn(entity);
        }
        self.placed = scene.spawn_into(&mut self.world);
        for &entity in &self.placed {
            if self.world.get::<Parent>(entity).is_none() {
                self.world.insert(entity, Parent::new(self.scene));
            }
        }
        // (A file's skinned meshes all have the same joints.)
        let mut skinned = self.placed.iter().filter_map(|&e| Some((e, self.world.get::<SkinnedDraw>(e)?.skeleton.clone())));
        self.character = Some(skinned.next().ok_or_else(|| format!("{model} has no skinned mesh to pose"))?);
        self.model = model;
        Ok(())
    }

    /// The tree read again: its file changed, or its editor's text of it.
    fn reload(&mut self) -> Result<(), String> {
        let file = read(&self.unsaved, &self.content, &self.path)?;
        let tree = tree_of(&file, &self.load)?;
        self.stand(model_of(&file, &tree.tree))?;
        self.tree = tree;
        self.poser = None;
        self.posed = None;
        Ok(())
    }

    /// The character posed where the tree is, and the floor as far as it went since.
    fn pose(&mut self) {
        let Some((_, skeleton)) = &self.character else { return };
        let Some(skeleton) = skeleton.get() else { return };
        if self.poser.is_none() {
            self.poser = TreePoser::new(&self.tree, skeleton);
        }
        let Some(poser) = &mut self.poser else { return };
        let tree = &self.tree.tree;
        // (One sent before the last edit may be another tree's.)
        let sent = self.place.as_ref().filter(|place| tree.fits(place));
        let place = sent.cloned().unwrap_or_else(|| tree.start(&tree.parameters.iter().map(|p| p.value).collect::<Vec<_>>()));
        if self.posed.as_ref() == Some(&place) {
            return;
        }
        let pose = poser.pose(&self.tree, skeleton, &place);
        for &entity in &self.placed {
            if self.world.get::<SkinnedDraw>(entity).is_some() {
                self.world.insert(entity, pose.clone());
            }
        }
        // By the tree's time, so it stands while the editor's paused.
        let since = self.posed.as_ref().map_or(0.0, |before| place.time - before.time);
        if (0.0..0.5).contains(&since) {
            self.went += velocity(tree, &place) * since as f32;
            // (Its squares are the same again each metre.)
            self.went = Vec2::new(self.went.x.rem_euclid(1.0), self.went.y.rem_euclid(1.0));
            let mut values = MaterialValues::new();
            // Its right is -X, ahead of it +Z.
            values.set(self.props.floor_material(), Param::<Vec2>::new("went"), Vec2::new(-self.went.x, self.went.y));
            self.world.insert(self.scene, values);
        }
        self.posed = Some(place);
    }
}

/// From ahead of it and to its left, a little above.
const HOME: Orbit = Orbit { yaw: 0.7, pitch: 0.2 };

impl Drawing for TreePreview {
    fn command(&mut self, command: Command) {
        match command {
            Command::Pose { state } => self.place = Some(state),
            Command::Orbit { yaw, pitch } => self.orbit.turn(yaw, pitch),
            Command::Home => self.orbit = HOME,
            Command::Unsaved { files } => self.again |= self.unsaved.set(&self.content, files),
            _ => {}
        }
    }

    fn clear(&mut self, delta: &mut RenderDelta) {
        clear_world(&mut self.world, delta);
    }

    fn loaded(&self) -> Event {
        Event::Loaded { domain: "mesh".into(), output: String::new(), outputs: Vec::new() }
    }

    fn asked(&self) -> bool {
        false // (it's read in no time: nothing to wait for)
    }

    fn bake_if_asked(&mut self) -> Option<Result<(), String>> {
        std::mem::take(&mut self.again).then(|| self.reload())
    }

    fn files_changed(&self) -> bool {
        watch(&self.content, &self.path) != self.watched
    }

    fn reload_if_changed(&mut self) -> Option<Result<(), String>> {
        let now = watch(&self.content, &self.path);
        if now == self.watched {
            return None;
        }
        self.watched = now;
        Some(self.reload())
    }

    fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        self.pose();
        let seen = PlacedCamera::looking_at(Camera { fov_y: MESH_FOV, ..Camera::default() }, FOCUS + self.orbit.back() * DISTANCE, FOCUS);
        self.world.insert(self.camera, seen.camera);
        self.world.insert(self.camera, seen.transform());
        if let Some(globals) = self.world.get_mut::<RenderSceneGlobals>(self.scene) {
            globals.time = time;
        }
        propagate_transforms(&mut self.world);
        self.world.collect(delta);
        self.assets.release_dropped();
    }
}

/// The tree's file as its editor has it, else as it's saved.
fn read(unsaved: &Unsaved, content: &Path, path: &str) -> Result<TreeFile, String> {
    let text = unsaved.read(content, path).map_err(|err| err.to_string())?;
    let text = String::from_utf8(text).map_err(|err| format!("{path}: not UTF-8: {err}"))?;
    toml::from_str(&text).map_err(|err| err.to_string())
}

/// The tree `file` describes, its clips loaded.
fn tree_of(file: &TreeFile, load: &LoadContext) -> Result<AnimationTree, String> {
    let tree = file.build()?;
    let (clips, named) = LoadContext::recording(|| tree.clips.iter().map(|used| load.load(&used.path)).collect::<Result<Vec<_>, _>>());
    let clips: Vec<Resource<_>> = clips.map_err(|err| err.to_string())?;
    // (Content may be loading one of them, for a scene that's open.)
    let until = Instant::now() + LOADING;
    while !named.iter().all(Dependency::is_settled) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    if let Some((clip, error)) = clips.iter().find_map(|clip| Some((clip, clip.error()?))) {
        return Err(format!("{}: {error}", clip.path()));
    }
    Ok(AnimationTree { tree, clips })
}

/// The glTF file with the character: the one the tree's clips are from.
fn model_of(file: &TreeFile, tree: &Tree) -> Option<String> {
    let first = || Some(tree.clips.first()?.path.split('#').next()?.to_owned());
    file.clips.clone().or_else(first)
}

/// How fast the tree has it going, m/s to its right and ahead.
fn velocity(tree: &Tree, place: &TreeState) -> Vec2 {
    let measured = || tree.parameters.iter().position(|p| p.from == Some(Measured::Velocity));
    let by = tree.stride.as_ref().map(|s| s.by).or_else(measured);
    match by.and_then(|by| place.values.get(by)).map(|v| v.as_slice()) {
        Some(&[x, y]) if x.is_finite() && y.is_finite() => Vec2::new(x, y),
        _ => Vec2::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use okami_animation::tree::TreeState;
    use okami_block::{Delivery, Engine};
    use okami_content::{BuildOptions, Importers, build};
    use okami_visual::runtime::{FRAME_DELTA, RenderSettings};

    use super::*;
    use crate::{Image, viewport::{Viewport, add_render}};

    /// Where `tree` is, as the editor's sliders set it.
    fn place(tree: &Tree, velocity: [f32; 2], stride: f32) -> TreeState {
        let values: Vec<_> = tree.parameters.iter().map(|p| if p.name == "velocity" { okami_ecs::Value::vector(&velocity).unwrap() } else { p.value }).collect();
        TreeState { stride, time: 1.0, ..tree.start(&values) }
    }

    /// How many pixels differ.
    fn apart(a: &Image, b: &Image) -> usize {
        a.pixels.chunks(4).zip(b.pixels.chunks(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24)).count()
    }

    #[test]
    fn a_trees_character_does_what_the_sliders_say() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let content = root.join("../okami-examples/projects/third_person/content");
        let out = root.join("../../target/tmp/tree-preview");
        build(&content, &out, &Importers::builtin(), &BuildOptions::default()).unwrap();

        // (The sim's module does, in the helper.)
        okami_visual::register_components(&mut okami_ecs::ComponentRegistry::global().write().unwrap()).unwrap();

        let mut engine = Engine::new();
        let viewport = Viewport::new((512, 512)).unwrap();
        let (render, readback) = add_render(&mut engine, &viewport, &RenderSettings::default()).unwrap();
        let deltas = engine.sender_tag(FRAME_DELTA).unwrap();
        let frames = engine.listen(readback, Delivery::default()).unwrap();
        let mail = AssetMail::to_uploader(&engine, render).unwrap();
        let path = "person.animation.toml";
        let mut preview = TreePreview::new(mail, &content, &out, path, View::default().target, BTreeMap::new()).unwrap();
        let mut draw = |preview: &mut TreePreview, name: &str| {
            let mut image = None;
            for _ in 0..4 {
                let mut delta = RenderDelta::default();
                preview.frame(1.0, &mut delta);
                deltas.send(delta);
                engine.workstream_mut(render).unwrap().step();
                engine.collect_garbage();
                image = frames.drain().last();
            }
            let image = image.expect("a frame back");
            if let Some(dir) = std::env::var_os("OKAMI_PREVIEW_OUT") {
                let file = Path::new(&dir).join(format!("tree-{name}.png"));
                image::save_buffer(file, &image.pixels, image.width, image.height, image::ExtendedColorType::Rgba8).unwrap();
            }
            image
        };
        let stands = draw(&mut preview, "stands");
        let tree = preview.tree.tree.clone();
        preview.command(Command::Pose { state: place(&tree, [0.0, 5.7], 0.25) });
        let runs = draw(&mut preview, "runs");
        assert!(apart(&stands, &runs) > 2000, "{}", apart(&stands, &runs));

        // The floor goes by, by the tree's time.
        let before = preview.went;
        preview.command(Command::Pose { state: TreeState { time: 1.1, ..place(&tree, [0.0, 5.7], 0.25) } });
        draw(&mut preview, "later");
        assert!((preview.went.y - before.y).abs() > 0.1);

        // Its text as its editor has it; one that's broken leaves it as it was.
        let text = std::fs::read_to_string(content.join(path)).unwrap();
        let edited = |text: String| Command::Unsaved { files: BTreeMap::from([(path.to_owned(), text)]) };
        preview.command(edited(text.replace("Jog_Fwd_Loop", "No_Such_Clip")));
        let said = preview.bake_if_asked().expect("asked").unwrap_err();
        assert!(said.contains("No_Such_Clip"), "{said}");
        assert_eq!(preview.tree.tree, tree);
        preview.command(edited(text.replace("root = \"body\"", "root = \"ahead\"")));
        preview.bake_if_asked().expect("asked").unwrap();
        assert_ne!(preview.tree.tree.root, tree.root);
        assert!(preview.bake_if_asked().is_none());
    }
}
