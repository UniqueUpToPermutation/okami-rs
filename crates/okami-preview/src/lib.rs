//! **The generator preview** (owner, 2026-12-04; every kind 2026-12-07):
//! one output of a generator file (`.gen.toml`) drawn by the real renderer
//! on a stand-in scene, for the VS Code inspector: a material on its
//! domain's (a ball, a swaying tube, a sprite, text, the sky), a texture on
//! a card, a mesh standing in clay. It runs in the project's
//! helper, the one process the scene editor's tabs share too (okami-editor),
//! which streams frames (JPEG) as JSON lines and takes commands
//! ([`Command`], [`Event`]), each naming its inspector's tab.
//!
//! Everything runs as blocks ([`blocks`]): the helper's `preview`
//! workstream keeps every open preview's scene in a world of its own
//! ([`Previews`]), and what changes in them is mailed as a `RenderDelta` to
//! the helper's `render` workstream, which draws each into a target of its
//! own ([`viewport`]) beside the editor's tabs. The output is built from the project's content folder
//! (`okami_asset::import::GeneratorBuild`: the textures it reads baked
//! first) and mailed again when its file, a function file or another
//! generator file changes: **hot reload**, a new shader too when its
//! structure changed (another domain: another scene).
//!
//! A texture is baked, a mesh built (as content would); the values set in
//! Bindings make it again, at once. A node ([`Command::Show`]) is shown as
//! the output that reads it would show it: a material drawn with it as its
//! colour, a texture's node baked on its own, a mesh's primitive built on
//! its own (a number node: the mesh it sizes).
//!
//! Parameter values set in the inspector's Bindings ([`Command::Set`]) are
//! the preview's only: a material's on the scene's `MaterialValues`, a
//! per-instance one on the drawn things' `InstanceValues`. Nothing is
//! written to the file.

mod assets;
pub mod blocks;
pub mod encode;
pub mod icons;
mod jpeg;
pub mod vscode_link;
mod stage;
pub mod thumbnails;
mod tree;
pub mod viewport;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use okami_ecs::{Ecs, Entity, Parent, World, WorldTransform};
use okami_visual::{
    InstanceValues, MaterialValues, Param, RenderDelta, RenderSceneGlobals, TextString, TimeFrom,
    Transform, View,
    okami_asset::{
        Font, Material, ParticleSystem, Registry, Resource, ShaderKind,
        graph::{Domain, GeneratorFile, Library, Made, Part, Split, inline_call, is_variable, view_node, view_variable},
        import::{CompileContext, ContentError, GeneratorBuild, ParticlesImporter, UnsavedFolder},
        mesh::MeshGeometry,
    },
    sprite::SpriteDraw,
    text::{TextAlign, TextDraw},
    glam::{Vec2, Vec3, Vec4},
};
use serde::Serialize;

use assets::{Assets, NamedTexture};
pub use assets::{AssetMail, Mail, Post, mail};
pub use blocks::{AwaitPreviews, PreviewHandles, Previews, add_previews};
pub use okami_protocol::preview::PreviewCommand as Command;
pub use stage::Orbit;
use stage::{Model, Props, Stage};

/// The preview's own content: its generators (`materials/`: the
/// backdrop, floor, cards, clay), its font.
pub fn own_content() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("content")
}

/// What the preview says (stdout, one JSON object per line).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The file was (re)built: `output` shown (drawn as `domain`:
    /// `texture` for a texture), and every output it makes, as it writes
    /// them.
    Loaded { domain: String, output: String, outputs: Vec<Output> },
    /// A frame: `jpeg`, base64.
    Frame { width: u32, height: u32, jpeg: String },
    /// Something went wrong; the last good version keeps being drawn.
    Error { message: String },
    /// Baking or compiling started (a node or output to show, a
    /// texture's values, a file changed): the inspector shows a spinner until
    /// `done`, `loaded` or `error`.
    Working,
    /// What `working` began is shown (no error).
    Done,
}

/// Rendered pixels: RGBA8, sRGB, rows top-down; the target they were
/// drawn into (`None`: the main one).
#[derive(Debug, Clone, Default)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub target: Option<String>,
    /// It would be another a moment later, though nothing in its scene
    /// changes (`okami_visual::Animated`).
    pub animated: bool,
}

impl Image {
    /// As a JPEG (no alpha).
    pub fn jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        jpeg::encode(&self.pixels, self.width, self.height, quality)
    }
}

/// A texture output (or a node's textures) on cards facing the camera,
/// in a grid with its name under each when there are several.
struct Cards {
    /// The card's material, without the texture.
    card: Material,
    /// The names' material, and font.
    label: Resource<Material>,
    font: Resource<Font>,
    /// How many times it was baked (each bake is textures of its own).
    bakes: u32,
    /// As last baked: each texture's name, texture, settings (none when
    /// what's shown isn't a texture).
    baked: Vec<NamedTexture>,
    /// Baked since the cards were last put in the world.
    changed: bool,
    shown: Vec<Card>,
}

impl Cards {
    fn new(assets: &Assets) -> Result<Self, String> {
        let own = own_content();
        Ok(Cards {
            card: stage::own_material(assets, &own, "card.material")?,
            label: assets.insert_material("label", stage::own_material(assets, &own, "label.material")?),
            font: assets.font("NotoSans-Regular.ttf"),
            bakes: 0,
            baked: Vec::new(),
            changed: false,
            shown: Vec::new(),
        })
    }

    /// Nothing on them (what's shown isn't a texture).
    fn clear(&mut self) {
        if !self.baked.is_empty() {
            self.baked.clear();
            self.changed = true;
        }
    }
}

/// One output's card in the world.
struct Card {
    material: Resource<Material>,
    srgb: bool,
    card: Entity,
    label: Entity,
}

impl Cards {
    /// The cards in `world` as last baked and asked for: made, changed or
    /// taken away.
    fn show(&mut self, assets: &Assets, world: &mut World, scene: Entity) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        let chosen = self.baked.clone();
        while self.shown.len() > chosen.len() {
            let gone = self.shown.pop().expect("more shown than baked");
            world.despawn(gone.card);
            world.despawn(gone.label);
        }
        let n = chosen.len();
        let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
        let rows = n.div_ceil(cols).max(1);
        // Every card in a square cell; the grid as big as one card alone.
        let cell = stage::CARDS / cols.max(rows) as f32;
        for (k, (name, texture, settings)) in chosen.iter().enumerate() {
            let material = self.card.clone().with_texture_named("image", texture.clone());
            let (col, row) = ((k % cols) as f32, (k / cols) as f32);
            let centre = Vec3::new(
                (col - (cols - 1) as f32 / 2.0) * cell,
                0.75 + ((rows - 1) as f32 / 2.0 - row) * cell,
                0.0,
            );
            // Room for the name under it when there are several.
            let (scale, lift) = if n > 1 { (0.8, 0.07) } else { (1.0, 0.0) };
            let size = stage::card_size(settings.width, settings.height) * cell / stage::CARDS * scale;
            if k == self.shown.len() {
                let material = assets.insert_material(&format!("card-{}-{k}", self.bakes), material);
                let card = world.spawn();
                world.insert(card, Parent::new(scene));
                world.insert(card, stage::sprite(&material, 1.0, Vec4::ONE));
                let label = world.spawn();
                world.insert(label, Parent::new(scene));
                let draw = TextDraw::new(self.font.clone(), self.label.clone())
                    .with_color(Vec4::new(0.85, 0.87, 0.9, 1.0))
                    .with_align(TextAlign::Center);
                world.insert(label, draw);
                self.shown.push(Card { material, srgb: settings.srgb, card, label });
            } else {
                assets.replace_material(&self.shown[k].material, &material);
            }
            let shown = &mut self.shown[k];
            shown.srgb = settings.srgb;
            world.insert(shown.card, Transform::from_translation(centre + Vec3::Y * lift * cell));
            if let Some(draw) = world.get::<SpriteDraw>(shown.card).cloned() {
                world.insert(shown.card, SpriteDraw { size, ..draw });
            }
            world.insert(shown.label, Transform::from_translation(centre - Vec3::Y * 0.47 * cell));
            world.insert(shown.label, TextString::new(if n > 1 { name.as_str() } else { "" }));
            if let Some(draw) = world.get::<TextDraw>(shown.label).cloned() {
                world.insert(shown.label, draw.with_size(0.1 * cell));
            }
        }
    }
}

/// What a build reads: the file, and what the inspector chose and set.
struct Source {
    content: PathBuf,
    /// The generator file, in `content`.
    path: String,
    /// The output shown (`rock.albedo`); `None`, or one the file doesn't
    /// make: its first.
    output: Option<String>,
    /// The node previewed (`Command::Show`), if one is: a material's drawn
    /// as its colour, a texture's baked on its own (on the fly: only it
    /// and what it reads).
    viewing: Option<String>,
    /// Values set in the inspector, by parameter name.
    values: BTreeMap<String, Vec<f32>>,
}

/// One of the file's outputs, as [`Event::Loaded`] lists them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Output {
    /// `<generator>.<output>`.
    pub name: String,
    /// `texture`, `material`, `mesh`, `brushes` or `particles`.
    pub kind: String,
}

/// What a build made to draw.
struct Drawn {
    material: Material,
    domain: Domain,
    model: Option<Model>,
    /// A particles output, compiled.
    effect: Option<Vec<u8>>,
    /// The output shown, its kind, and every output of the file.
    output: String,
    kind: &'static str,
    outputs: Vec<Output>,
}

/// The preview of one generator file's output: its stand-in scene, in a
/// world of its own, and what the inspector set. Each
/// [`frame`](Self::frame) is what changed in it, for the renderer. Owned
/// by [`Previews`].
pub struct Preview {
    source: Source,
    assets: Assets,
    sim: Ecs,
    /// The scene's root, with what belongs to all of it: every other
    /// entity is under it, so a renderer drawing other scenes too keeps
    /// them apart.
    scene: Entity,
    /// Its camera, drawn into the preview's target.
    camera: Entity,
    props: Props,
    cards: Cards,
    material: Resource<Material>,
    /// The material as last compiled (holds its shader and textures; the
    /// resource keeps the first).
    current: Material,
    stage: Stage,
    /// The effect, when that's what is shown.
    effect: Option<Resource<ParticleSystem>>,
    /// The stage stands a mesh output (built again with it).
    modelled: bool,
    orbit: Orbit,
    /// As last built: the output shown, its kind, the file's outputs.
    output: String,
    kind: &'static str,
    outputs: Vec<Output>,
    /// The files whose change builds it again, as last seen.
    watched: Vec<(PathBuf, Option<SystemTime>)>,
    /// Asked to build it again (values baked in, a node to view, another
    /// output): done by [`bake_if_asked`](Self::bake_if_asked).
    again: bool,
}

impl Preview {
    /// Preview the generator file `path` of the content folder `content`
    /// (`#<generator>.<output>` after it: that output first, else the
    /// file's first), its assets mailed to the renderer through `mail`.
    pub fn new(mail: AssetMail, content: &Path, path: &str) -> Result<Self, String> {
        Self::new_in(Registry::new(), mail, content, path)
    }

    /// [`new`](Self::new), its assets in `registry`: previews made one
    /// after another for one renderer share one (thumbnails), so their
    /// assets' keys never meet.
    pub fn new_in(registry: Registry, mail: AssetMail, content: &Path, path: &str) -> Result<Self, String> {
        Self::make(Assets::new_in(registry, mail, content, &own_content(), true), content, path, View::default(), TimeFrom::Scene)
    }

    /// [`new`](Self::new) beside other scenes: its assets in the project's
    /// registry (content announces what's dropped), drawn into the
    /// renderer's target named `target`, playing by the renderer's clock.
    /// `unsaved`: files as their editor has them ([`Command::Unsaved`]).
    pub fn new_beside(
        mail: AssetMail,
        content: &Path,
        path: &str,
        target: String,
        unsaved: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let registry = okami_visual::okami_asset::registry().clone();
        let assets = Assets::new_in(registry, mail, content, &own_content(), false);
        assets.unsaved().set(content, unsaved);
        Self::make(assets, content, path, View { target, ..View::default() }, TimeFrom::Renderer)
    }

    fn make(assets: Assets, content: &Path, path: &str, view: View, time_from: TimeFrom) -> Result<Self, String> {
        let props = Props::new(&assets, &own_content())?;
        let mut cards = Cards::new(&assets)?;
        let (file, output) = match path.split_once('#') {
            Some((file, output)) => (file, Some(output.to_owned())),
            None => (path, None),
        };
        let source = Source {
            content: content.to_owned(),
            path: file.to_owned(),
            output,
            viewing: None,
            values: BTreeMap::new(),
        };
        let drawn = drawn(&source, &assets, &props, &mut cards)?;
        let material = assets.insert_material("material", drawn.material.clone());

        let effect = drawn.effect.as_deref().map(|compiled| assets.effect(compiled, &material, None)).transpose()?;

        let sim = Ecs::new();
        let (scene, camera, stage) = {
            let mut world = sim.world_mut();
            let scene = world.spawn();
            world.insert(scene, RenderSceneGlobals { time_from, ..Default::default() });
            world.insert(scene, MaterialValues::default());
            let camera = world.spawn();
            world.insert(camera, Parent::new(scene));
            world.insert(camera, view);
            let stage = Stage::new(drawn.domain, &material, drawn.model.as_ref(), effect.as_ref(), &props, &assets, &mut world, scene)?;
            (scene, camera, stage)
        };
        Ok(Self {
            watched: watch(content, &source.path),
            source,
            assets,
            sim,
            scene,
            camera,
            props,
            cards,
            material,
            current: drawn.material,
            stage,
            effect,
            modelled: drawn.model.is_some(),
            orbit: Orbit::home(drawn.domain),
            output: drawn.output,
            kind: drawn.kind,
            outputs: drawn.outputs,
            again: false,
        })
    }

    /// What was built, for the inspector: the domain it's drawn as, the
    /// output shown and every output of the file.
    pub fn loaded(&self) -> Event {
        Event::Loaded {
            domain: domain_name(self.stage.domain),
            output: self.output.clone(),
            outputs: self.outputs.clone(),
        }
    }

    /// What it is: the domain it's drawn as, or a texture.
    pub fn domain(&self) -> Domain {
        self.stage.domain
    }

    pub fn orbit(&self) -> Orbit {
        self.orbit
    }

    /// Do what the inspector asked (not [`Command::Frame`]: the caller's).
    pub fn command(&mut self, command: Command) {
        // A texture's and a mesh's values are built in: build again.
        if matches!(command, Command::Set { .. } | Command::Reset { .. }) && matches!(self.kind, "texture" | "mesh") {
            self.again = true;
        }
        let values = &mut self.source.values;
        match command {
            Command::Set { name, value } if (1..=4).contains(&value.len()) => {
                values.insert(name, value);
            }
            Command::Reset { name: Some(name) } => {
                values.remove(&name);
            }
            Command::Reset { name: None } => values.clear(),
            Command::Orbit { yaw, pitch } => self.orbit.turn(yaw, pitch),
            Command::Home => self.orbit = Orbit::home(self.stage.domain),
            Command::Show { output, node } => {
                // Another output, or a node (or none again): built now.
                if output.is_some() && output != self.source.output {
                    self.source.output = output;
                    self.again = true;
                }
                if self.source.viewing != node {
                    self.source.viewing = node;
                    self.again = true;
                }
            }
            // (Only if it's to a file this one reads.)
            Command::Unsaved { files } => self.again |= self.assets.unsaved().set(&self.source.content, files),
            Command::Set { .. } | Command::Pose { .. } | Command::Open { .. } | Command::Close | Command::Frame | Command::Size { .. } | Command::Unknown => {}
        }
    }

    /// For how many seconds it's to play before a picture of it says what
    /// it is: an effect, until it's in full flow (a burst: well out).
    pub fn plays_for(&self) -> f64 {
        let Some(effect) = self.effect.as_ref().and_then(Resource::get) else { return 0.0 };
        let life = f64::from(effect.lifetime[0].max(effect.lifetime[1]).clamp(0.0, 3.0));
        if effect.rate > 0.0 { life } else { life * 0.4 }
    }

    /// An effect that's only a burst: how long it lasts, in seconds.
    pub fn burst(&self) -> Option<f64> {
        let effect = self.effect.as_ref().and_then(Resource::get)?;
        (effect.rate <= 0.0).then(|| f64::from(effect.lifetime[0].max(effect.lifetime[1]).clamp(0.0, 3.0)))
    }

    /// Whether [`bake_if_asked`](Self::bake_if_asked) has work to do.
    pub fn asked(&self) -> bool {
        self.again
    }

    /// Whether the file, a function file or another generator file changed
    /// since last built ([`reload_if_changed`](Self::reload_if_changed)
    /// would build it again).
    pub fn files_changed(&self) -> bool {
        watch(&self.source.content, &self.source.path) != self.watched
    }

    /// If the file, a function file or another generator file changed
    /// since last asked: built again and mailed (a scene of another domain
    /// if it changed domain). `None`: nothing changed.
    pub fn reload_if_changed(&mut self) -> Option<Result<(), String>> {
        let now = watch(&self.source.content, &self.source.path);
        if now == self.watched {
            return None;
        }
        self.watched = now;
        Some(self.reload())
    }

    /// Built again if asked since (values set for a texture, a node to
    /// view, another output). `None`: nothing to do.
    pub fn bake_if_asked(&mut self) -> Option<Result<(), String>> {
        if !std::mem::take(&mut self.again) {
            return None;
        }
        Some(self.reload())
    }

    /// The output built again, and drawn (a broken one isn't: the last
    /// good one stays).
    pub fn reload(&mut self) -> Result<(), String> {
        let read = self.assets.unsaved().start();
        let drawn = drawn(&self.source, &self.assets, &self.props, &mut self.cards)
            .inspect_err(|_| self.assets.unsaved().also_read(read))?;
        self.assets.replace_material(&self.material, &drawn.material);
        self.current = drawn.material;
        let before = self.effect.take();
        self.effect =
            drawn.effect.as_deref().map(|compiled| self.assets.effect(compiled, &self.material, before.as_ref())).transpose()?;
        let turned = drawn.domain != self.stage.domain || drawn.output != self.output;
        if drawn.domain != self.stage.domain || drawn.model.is_some() || self.modelled {
            let mut world = self.sim.world_mut();
            let stage =
                Stage::new(drawn.domain, &self.material, drawn.model.as_ref(), self.effect.as_ref(), &self.props, &self.assets, &mut world, self.scene)?;
            std::mem::replace(&mut self.stage, stage).remove(&mut world);
            self.modelled = drawn.model.is_some();
        }
        if turned {
            self.orbit = Orbit::home(drawn.domain);
        }
        (self.output, self.kind, self.outputs) = (drawn.output, drawn.kind, drawn.outputs);
        Ok(())
    }

    /// The scene at `time` (seconds): what changed in it since the last
    /// frame, into `delta` (for the renderer), and what was dropped
    /// released.
    pub fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        self.frame_swaying(time, time, delta);
    }

    /// [`frame`](Self::frame), a skinned material's tube as it sways at
    /// `sway`: standing still, only what's previewed itself moves.
    pub fn frame_swaying(&mut self, time: f64, sway: f64, delta: &mut RenderDelta) {
        {
            let mut world = self.sim.world_mut();
            let (material_values, instance_values) = self.values();
            if world.get::<MaterialValues>(self.scene) != Some(&material_values) {
                world.insert(self.scene, material_values);
            }
            self.cards.show(&self.assets, &mut world, self.scene);
            self.stage.update(&mut world, self.camera, sway, self.orbit, &instance_values);
            world.get_mut::<RenderSceneGlobals>(self.scene).expect("made with it").time = time;
            world_transforms(&mut world);
            world.collect(delta);
        }
        self.assets.release_dropped();
    }

    /// A mesh output alone before `clear`, for a picture of it cut out ([`thumbnails`]). `false`: it shows something else.
    pub(crate) fn stand_alone(&mut self, clear: Vec4) -> bool {
        self.stage.stand_alone(&mut self.sim.world_mut(), self.scene, clear)
    }

    /// Everything it put in the scene taken away, into `delta`: the
    /// renderer keeps what deltas made, so a preview that's done with
    /// (thumbnails draw one after another) says so before it's dropped.
    pub fn clear(&mut self, delta: &mut RenderDelta) {
        clear_world(&mut self.sim.world_mut(), delta);
    }

    /// The values set in the inspector, as the renderer takes them: the
    /// material's (`MaterialValues`), and the per-instance ones for what
    /// draws it (a parameter whose field is `i..`).
    fn values(&self) -> (MaterialValues, InstanceValues) {
        let mut material = MaterialValues::new();
        let mut instance = InstanceValues::new();
        if self.kind == "particles" {
            // Its functions' settings, and its material's parameters: the
            // emitter's own.
            for (name, value) in &self.source.values {
                match *value.as_slice() {
                    [x] => instance.set(Param::<f32>::new(name), x),
                    [x, y] => instance.set(Param::<Vec2>::new(name), Vec2::new(x, y)),
                    [x, y, z] => instance.set(Param::<Vec3>::new(name), Vec3::new(x, y, z)),
                    [x, y, z, w] => instance.set(Param::<Vec4>::new(name), Vec4::new(x, y, z, w)),
                    _ => {}
                }
            }
            return (material, instance);
        }
        if self.kind != "material" {
            // A texture's values went into the bake; a card shows data as
            // it is. (A mesh has none.)
            for card in &self.cards.shown {
                material.set(&card.material, Param::<f32>::new("raw"), if card.srgb { 0.0 } else { 1.0 });
            }
            return (material, instance);
        }
        for (name, value) in &self.source.values {
            let per_instance = self.current.parameters.iter().any(|(p, field)| p == name && field.starts_with('i'))
                || self.current.instance_defaults.iter().any(|(p, _)| p == name);
            match (value.as_slice(), per_instance) {
                (&[x], false) => material.set(&self.material, Param::<f32>::new(name), x),
                (&[x, y], false) => material.set(&self.material, Param::<Vec2>::new(name), Vec2::new(x, y)),
                (&[x, y, z], false) => material.set(&self.material, Param::<Vec3>::new(name), Vec3::new(x, y, z)),
                (&[x, y, z, w], false) => material.set(&self.material, Param::<Vec4>::new(name), Vec4::new(x, y, z, w)),
                (&[x], true) => instance.set(Param::<f32>::new(name), x),
                (&[x, y], true) => instance.set(Param::<Vec2>::new(name), Vec2::new(x, y)),
                (&[x, y, z], true) => instance.set(Param::<Vec3>::new(name), Vec3::new(x, y, z)),
                (&[x, y, z, w], true) => instance.set(Param::<Vec4>::new(name), Vec4::new(x, y, z, w)),
                _ => {}
            }
        }
        (material, instance)
    }
}

/// The files whose change builds the generator file `path` of `content`
/// again, and when each last changed: it, and every function and
/// generator file of the content folder (what it reads is the build's to
/// know; they're few and small).
pub fn watch(content: &Path, path: &str) -> Vec<(PathBuf, Option<SystemTime>)> {
    let path = path.split_once('#').map_or(path, |(file, _)| file);
    let mut files = vec![content.join(path)];
    if !tree::is_tree(path) {
        graph_files(content, &mut files);
    }
    files.sort();
    files.dedup();
    files.into_iter().map(|file| (file.clone(), modified(&file))).collect()
}

/// The output `source` shows, built: a material compiled, a texture baked
/// for the cards (the material: the card, bare; the cards are
/// [`Cards::show`]'s), a mesh made to stand in clay; or the node viewed.
fn drawn(source: &Source, assets: &Assets, props: &Props, cards: &mut Cards) -> Result<Drawn, String> {
    let unsaved = assets.unsaved();
    let text = unsaved.read(&source.content, &source.path).map_err(|err| err.to_string())?;
    let text = String::from_utf8(text).map_err(|err| format!("{}: not UTF-8: {err}", source.path))?;
    let (outputs, main) = outputs_of(&text)?;
    let shown = source.output.as_ref().filter(|o| outputs.iter().any(|x| &x.name == *o)).or(main.as_ref()).or(outputs.first().map(|o| &o.name));
    let Some(output) = shown.cloned() else {
        return Err(format!("{}: it makes nothing (no generator has an output)", source.path));
    };
    let kind_of_output = |output: &str| match outputs.iter().find(|o| o.name == output).map(|o| o.kind.as_str()) {
        Some("texture") => "texture",
        Some("mesh") => "mesh",
        Some("particles") => "particles",
        _ => "material",
    };
    let kind = kind_of_output(&output);
    let text_error = |err: ContentError| err.to_string();
    let mut build =
        GeneratorBuild::new(&text, CompileContext::new(&source.content).with_unsaved(unsaved.clone()), assets::constants(&source.values))
            .map_err(text_error)?;
    let (generator, name) = output.split_once('.').expect("outputs are named <generator>.<output>");
    let mut part = Part::here(generator, name);
    let viewing = source.viewing.as_deref();
    // (A variable of an effect's functions is in no graph.)
    if let Some(node) = viewing.filter(|node| kind != "particles" || !is_variable(node)) {
        part = reading(&build, &part, node);
    }
    let folder = || UnsavedFolder { content: source.content.clone(), unsaved: unsaved.clone() };
    let functions = Library::new(folder());
    let done = |material: Material, domain: Domain, model: Option<Model>| Drawn {
        material,
        domain,
        model,
        effect: None,
        output: output.clone(),
        kind,
        outputs: outputs.clone(),
    };
    match build.made(&part).map_err(text_error)? {
        Split::Material(graph) => {
            cards.clear();
            assets.add_shared(build.shared());
            let (graph, variable) = match viewing {
                Some(path) if is_variable(path) => {
                    let (graph, function) = view_variable(&graph, &functions, path)?;
                    (graph, Some(function))
                }
                Some(node) => (view_node(&graph, &functions, node, None)?, None),
                None => (graph, None),
            };
            let material = assets.material(&source.content, &graph, variable)?;
            let domain = kind_of(&material)?.into();
            Ok(done(material, domain, None))
        }
        Split::Texture(graph) => {
            cards.bakes += 1;
            let name = format!("texture-{}", cards.bakes);
            cards.baked = match viewing {
                Some(node) => {
                    // A node inside a function (`call/node`): baked as that
                    // call makes it (the call inlined first).
                    let (graph, id) =
                        if node.contains('/') { inline_call(&graph, &functions, node)? } else { (graph, node.to_owned()) };
                    let plan = build.plan(&part, &graph).map_err(text_error)?;
                    let baked = plan.bake_node(&id)?;
                    let one = baked.outputs.len() == 1;
                    baked
                        .outputs
                        .iter()
                        .map(|(out, field)| {
                            let (texture, settings) = assets.node_texture(&format!("{name}-{node}-{out}"), field);
                            (if one { node.to_owned() } else { format!("{node}.{out}") }, texture, settings)
                        })
                        .collect()
                }
                None => {
                    let built = build.build(&part).map_err(text_error)?;
                    assets.add_shared(build.shared());
                    let (texture, settings) = assets.built_texture(&built.path, &name)?;
                    vec![(part.output.clone(), texture, settings)]
                }
            };
            cards.changed = true;
            Ok(done(cards.card.clone(), Domain::Texture, None))
        }
        Split::Mesh(graph) => {
            cards.clear();
            // Built by its blocks; a node viewed: the mesh it makes (a
            // number node: the output's, which it sizes).
            let plan = build.mesh_plan(&graph).map_err(text_error)?;
            let geometry = match viewing.map(|node| plan.build_node(node)) {
                Some(Ok(Made::Mesh(mesh))) => Arc::unwrap_or_clone(mesh),
                Some(Ok(Made::Failed(message))) | Some(Err(message)) => return Err(message),
                Some(Ok(Made::Value(_) | Made::Prefab(_) | Made::Lines(_))) | None => plan.build()?,
            };
            let skinned = matches!(geometry, MeshGeometry::Skinned(_));
            let color = GeneratorFile::parse(&text).ok().and_then(|file| file.generator(generator)?.preview_color(name));
            let model = Model::new(assets, "model", geometry, color);
            let (material, kind) =
                if skinned { (props.clay_skinned.clone(), ShaderKind::Skinned) } else { (props.clay.clone(), ShaderKind::Mesh) };
            Ok(done(material, kind.into(), Some(model)))
        }
        Split::Particles { graph, particles, .. } => {
            cards.clear();
            // Built as content builds it (which checks it), then drawn with
            // its material compiled here, so an edit to either shows.
            let built = build.build(&part).map_err(text_error)?;
            let shared = build.shared();
            let compiled = shared.iter().find(|(path, _)| *path == built.path).map(|(_, bytes)| bytes.clone());
            assets.add_shared(shared);
            // A variable of its functions: each particle a dot of its value.
            if let Some(seen) = viewing.filter(|node| is_variable(node)) {
                let compiled = compiled.ok_or("it isn't built")?;
                let seeing = ParticlesImporter::seeing(&compiled, &particles, &graph.parameters, &folder(), seen);
                return Ok(Drawn { effect: Some(seeing.map_err(text_error)?), ..done(props.value.clone(), Domain::Particles, None) });
            }
            let named = particles.material.as_deref().ok_or("it has no `material`")?;
            let material = match Part::parse(named) {
                Ok(here) if here.file.is_none() => match build.made(&here).map_err(text_error)? {
                    Split::Material(graph) => assets.material(&source.content, &graph, None)?,
                    _ => return Err(format!("`{named}` isn't a material")),
                },
                _ => assets.compile(&source.content, named)?,
            };
            Ok(Drawn { effect: compiled, ..done(material, Domain::Particles, None) })
        }
        // Its tiles are shown in the Properties view, the tileset node's
        // tile grid (docs/design/content-brushes.md §5).
        Split::Brushes(_) => Err("a brush set isn't drawn here: select its `tileset` node to see its tiles".into()),
        // Its components are the game's to know: the scene editor's to draw.
        Split::Prefab(_) => Err("a prefab isn't drawn here: place it in a scene to see it".into()),
    }
}

/// The file's outputs, in the order it writes them, and its main one (what
/// its path alone names), if it has one.
fn outputs_of(text: &str) -> Result<(Vec<Output>, Option<String>), String> {
    let file = GeneratorFile::parse(text).map_err(|errors| list(&errors))?;
    let main = file.main_output().map(|part| format!("{}.{}", part.generator, part.output));
    let outputs = file
        .generators
        .iter()
        .flat_map(|g| g.outputs.iter().map(|o| Output { name: format!("{}.{}", g.name, o.name), kind: o.kind.name().to_owned() }))
        .collect();
    Ok((outputs, main))
}

/// The output a node is viewed in: `part`, if what makes it has the node;
/// else the first of its generator's that does (a node feeds some of its
/// generator's outputs, not every one); none does: `part` (which says
/// what's wrong).
fn reading(build: &GeneratorBuild, part: &Part, node: &str) -> Part {
    let id = node.split('/').next().unwrap_or(node);
    let has = |part: &Part| match build.output(part).map(|o| &o.made) {
        Some(Split::Texture(graph) | Split::Material(graph)) => graph.graph.nodes.iter().any(|n| n.id == id),
        _ => false,
    };
    let others = build.outputs().into_iter().map(|(p, _)| p).filter(|p| p.generator == part.generator);
    std::iter::once(part.clone())
        .chain(others)
        .find(has)
        .unwrap_or_else(|| part.clone())
}

/// Every error, a line each.
fn list(errors: &[impl ToString]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

/// Which pass draws `material`: its shader's kind.
fn kind_of(material: &Material) -> Result<ShaderKind, String> {
    material.shader.get().map(|s| s.kind).ok_or_else(|| "its shader didn't load".to_owned())
}

/// Every function file, scene and generator library under `dir`.
fn graph_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            graph_files(&path, out);
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| [".function.toml", ".wgsl", ".rs"].iter().any(|end| n.ends_with(end)) || GeneratorFile::holds(n))
        {
            out.push(path);
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What a sim's `PropagateTransforms` does, for a scene whose entities are
/// all right under its root, which isn't moved: each `Transform` as a `WorldTransform`, written only when it
/// changed, so deltas carry only what moved.
fn world_transforms(world: &mut World) {
    let Some(transforms) = world.storage::<Transform>() else { return };
    let moved: Vec<_> = transforms
        .iter()
        .map(|(e, t)| (e, t.to_matrix()))
        .filter(|&(e, m)| world.get::<WorldTransform>(e).map(|w| w.matrix()) != Some(m))
        .collect();
    for (entity, matrix) in moved {
        world.insert(entity, WorldTransform(matrix));
    }
}

/// Every entity of `world` despawned, into `delta`.
pub(crate) fn clear_world(world: &mut World, delta: &mut RenderDelta) {
    let all: Vec<Entity> = world.entities().collect();
    for entity in all {
        world.despawn(entity);
    }
    world.collect(delta);
}

/// The name of a domain, as graph files write it.
pub fn domain_name(domain: Domain) -> String {
    domain.name().to_owned()
}
