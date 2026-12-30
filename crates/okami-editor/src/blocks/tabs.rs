//! The editor's tabs (docs/design/scene-forest.md step 3): one helper
//! serves every scene tab of a VS Code window, each tab an editor-only
//! entity of the world ([`EditorTab`]) that is its camera and holds its
//! state as components (the blocks' `…State`s), its scene a root of its
//! own.

use std::collections::HashMap;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Despawn, Disabled, EditorOnly, Entity, Parent, Query, Spawn, Store};
use okami_protocol::scene::{SceneCommand, TabCommand};
use okami_visual::{Camera, PlacedCamera, Transform, View, glam::Mat4};

use super::{COMMANDS, PlayPhase};

/// An editor tab: its id (the protocol's `tab`; `""` the one the helper
/// was started on). On the tab's entity, which is the tab's camera: its
/// [`View`] draws into the target named [`target_name`], showing the tab's
/// root. The tab's state is on it too, a component per block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorTab {
    pub id: String,
}

impl okami_ecs::Component for EditorTab {}

/// Every tab.
pub type Tabs = Query<(EditorTab,)>;

/// Something of each tab's, by its entity.
pub type PerTab<T> = HashMap<Entity, T>;

/// The renderer's target a tab draws into.
pub fn target_name(tab: &str) -> String {
    format!("tab:{tab}")
}

/// The tab a target is of (see [`target_name`]).
pub fn tab_of_target(target: &str) -> Option<&str> {
    target.strip_prefix("tab:")
}

/// This step's commands for the tab `id`.
pub fn commands_for<'a>(commands: &'a [TabCommand], id: &'a str) -> impl Iterator<Item = &'a SceneCommand> + 'a {
    commands.iter().filter(move |c| c.tab == id || c.is_global()).map(|c| &c.command)
}

/// Where Play is ([`PlayPhase`]) and which tab plays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Play {
    pub phase: PlayPhase,
    /// The tab that plays (or is about to, or stopping).
    pub tab: Option<String>,
}

impl Play {
    /// Where Play is for the tab `id`: the played tab's phase; while
    /// another plays, [`PlayPhase::On`] (read only, nothing made again).
    pub fn of(&self, id: &str) -> PlayPhase {
        match (&self.tab, self.phase) {
            (_, PlayPhase::Off) => PlayPhase::Off,
            (Some(tab), phase) if tab == id => phase,
            _ => PlayPhase::On,
        }
    }

    /// Whether the world is the play's this step (see [`PlayPhase::away`]).
    pub fn away(&self) -> bool {
        self.phase.away()
    }

    /// Whether anything plays, or is about to.
    pub fn playing(&self) -> bool {
        self.phase.playing()
    }
}

/// Where tab `tab` sees from: its camera, as the step began.
pub fn tab_view(cameras: &okami_visual::CameraQuery, tab: Entity) -> PlacedCamera {
    let cameras = cameras.view();
    match cameras.get(tab) {
        Some((camera, world, ..)) => PlacedCamera::new(*camera, world.map_or(Mat4::IDENTITY, |w| w.matrix())),
        None => PlacedCamera::default(),
    }
}

/// Whether `entity` is in the scene whose root is `root`.
pub fn in_scene(parents: &Query<(Parent,)>, entity: Entity, root: Option<Entity>) -> bool {
    root.is_some_and(|root| parents.view().scene_of(entity) == root)
}

/// Opens and closes tabs: `open` makes the tab's entity (editor-only, a
/// camera with a [`View`] into the tab's target, [`Disabled`] itself so
/// it draws nothing until it shows its scene: `apply edits` gives it one);
/// `close` despawns it (its scene goes with `apply edits`'s).
#[derive(Ports, Default)]
pub struct TabsBlock {
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input]
    pub tabs: In<Tabs>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub marks: Out<Store<EditorTab>>,
    #[output]
    pub editor_only: Out<Store<EditorOnly>>,
    #[output]
    pub cameras: Out<Store<Camera>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub views: Out<Store<View>>,
    #[output]
    pub disabled: Out<Store<Disabled>>,
}

#[okami_block::block]
impl Block for TabsBlock {
    fn process(&mut self, io: &Io) {
        let tabs = io.read(self.tabs);
        let tabs = tabs.view();
        let find = |id: &str| tabs.iter().find(|(_, (tab,))| tab.id == id).map(|(e, _)| e);
        let mut opened: Vec<String> = Vec::new();
        for command in io.read(self.commands).iter() {
            match &command.command {
                SceneCommand::Open { .. } if find(&command.tab).is_none() && !opened.contains(&command.tab) => {
                    let tab = io.write(self.spawn).spawn();
                    io.write(self.marks).set(tab, EditorTab { id: command.tab.clone() });
                    io.write(self.editor_only).set(tab, EditorOnly);
                    io.write(self.cameras).set(tab, Camera::default());
                    io.write(self.transforms).set(tab, Transform::default());
                    io.write(self.views).set(tab, View { target: target_name(&command.tab), shows: None });
                    io.write(self.disabled).set(tab, Disabled {});
                    opened.push(command.tab.clone());
                }
                SceneCommand::Close => {
                    if let Some(tab) = find(&command.tab) {
                        io.write(self.despawn).despawn(tab);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The scene tab `id` shows, by its root, in `world` (as the step began).
pub fn tab_scene(world: &okami_ecs::World, id: &str) -> Option<Entity> {
    let tab = world.storage::<EditorTab>()?.iter().find(|(_, tab)| tab.id == id).map(|(e, _)| e)?;
    world.get::<super::EditedSceneState>(tab)?.edited().root
}

/// What a play of tab `playing` leaves alone: every other tab, its entity
/// and its scene (by their roots: a tab's entity is a root of its own), and
/// the played tab's own scene, which stands aside while a copy of it plays.
pub fn other_tabs(world: &okami_ecs::World, playing: &str) -> Vec<Entity> {
    let Some(tabs) = world.storage::<EditorTab>() else { return Vec::new() };
    let others = tabs.iter().filter(|(_, tab)| tab.id != playing).map(|(e, _)| e);
    let played = tab_scene(world, playing);
    let roots = world.storage::<super::EditedRoot>();
    let scenes = roots.iter().flat_map(|roots| roots.iter()).map(|(e, _)| e).filter(|&root| Some(root) != played);
    others.chain(scenes).collect()
}

