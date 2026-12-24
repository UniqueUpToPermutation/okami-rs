//! [`SceneText`]: the scene file's text, as a scene in the world.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use okami_block::{Block, In, Io, Out, Ports};
use okami_content::Importer;
use okami_visual::{RenderSceneGlobals, View};
use okami_ecs::{AssetStore, Despawn, PrefabInstance, Query, Prefab, PrefabBackend, PrefabImporter, Spawn, Store};
use okami_protocol::scene::{SceneCommand, SceneEvent};
use okami_visual::okami_asset::{ContentPort, Resource, import::LoadContext};

use super::{COMMANDS, EDITED, Edited, PLAY_PHASE, PlayPhase};

/// A registry hands out a path's first asset: each text its own path.
static TEXTS: AtomicU64 = AtomicU64::new(0);

/// Makes the scene editor's text (`scene`) a scene asset of its own, read
/// as the content importer reads the file, and places it in the world with
/// a [`PrefabInstance`] on a root entity of its own: database store expands it, as
/// the game's scenes are (nested scenes too, once content has loaded
/// them), each entity knowing its place in the file (`PrefabIndex`). A new
/// text makes a new root (the old one despawned the same step); a text that
/// doesn't load isn't placed (the last good one stays): says `loaded`, or
/// the error. The same text again changes nothing.
///
/// On ▶, and when the play stops, it makes the scene again from the text
/// (the play's world is thrown away); texts that come while playing wait
/// until then.
#[derive(Ports)]
pub struct SceneText {
    load: LoadContext,
    /// The scene's path in the content folder: its `#gen.out` names its
    /// own generators' outputs.
    path: Option<String>,
    text: Option<String>,
    /// The scene placed now, and its file's entity count.
    scene: Option<Resource<Prefab>>,
    entities: usize,
    generation: u64,
    /// The edited scene, as this step left it.
    edited: Edited,
    /// Scenes placed before, their roots despawned (or about to be): their
    /// data in the world goes once the roots have.
    retired: VecDeque<Resource<Prefab>>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    /// The roots: entities placing a scene.
    #[input]
    pub roots: In<Query<(PrefabInstance,)>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub prefabs: Out<Store<PrefabInstance>>,
    /// The root's globals: it's the edited scene's root (docs/design/scene-forest.md).
    #[output]
    pub globals: Out<Store<RenderSceneGlobals>>,
    clear_color: glam::Vec4,
    /// The editor's camera, outside every scene: shown the edited one.
    #[output]
    pub shows: Out<Store<View>>,
    camera: okami_ecs::Entity,
    /// The tab isn't visible: the edited scene's root is
    /// [`Disabled`](okami_ecs::Disabled), its view not drawn.
    #[output]
    pub disabled: Out<Store<okami_ecs::Disabled>>,
    hidden: bool,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub backends: Out<AssetStore<PrefabBackend>>,
    #[output(provides = EDITED)]
    pub edited_out: Out<Edited>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

impl SceneText {
    pub fn new(load: LoadContext, path: Option<String>, clear_color: glam::Vec4, camera: okami_ecs::Entity) -> Self {
        Self {
            load,
            path,
            text: None,
            scene: None,
            entities: 0,
            generation: 0,
            edited: Edited::default(),
            retired: VecDeque::new(),
            commands: In::default(),
            phase: In::default(),
            roots: In::default(),
            spawn: Out::default(),
            prefabs: Out::default(),
            globals: Out::default(),
            clear_color,
            shows: Out::default(),
            camera,
            disabled: Out::default(),
            hidden: false,
            despawn: Out::default(),
            backends: Out::default(),
            edited_out: Out::default(),
            events: Out::default(),
        }
    }

    /// `text` read as the content importer reads a scene file: its front
    /// end and its entities' data.
    fn read(&self, text: &str) -> Result<(Prefab, okami_ecs::DynamicDelta), String> {
        let load = || PrefabImporter::load(text.as_bytes(), &self.load);
        let loaded = match &self.path {
            Some(path) => self.load.within(path, load),
            None => load(),
        };
        loaded.map_err(|err| err.to_string())
    }

    /// Place `text`'s scene: a new root, the old one away.
    fn place(&mut self, io: &Io, text: &str) -> Result<usize, String> {
        let (front, data) = self.read(text)?;
        let n = TEXTS.fetch_add(1, Ordering::Relaxed);
        let path = format!("editor:scene/{n}");
        let entities = front.entities.len();
        let scene = okami_visual::okami_asset::registry().insert(&ContentPort::made_in_code(|_| {}), &path, front, data.clone());
        io.write(self.backends).set(scene.key(), PrefabBackend::Loaded(Arc::new(data)));
        let root = io.write(self.spawn).spawn();
        io.write(self.prefabs).set(root, PrefabInstance::new(scene.clone()));
        io.write(self.globals).set(root, RenderSceneGlobals { time: 0.0, clear_color: self.clear_color });
        io.write(self.shows).set(self.camera, View::showing(root));
        if self.hidden {
            io.write(self.disabled).set(root, okami_ecs::Disabled);
        }
        if let Some(old) = self.scene.replace(scene) {
            self.retired.push_back(old);
        }
        self.entities = entities;
        self.generation += 1;
        Ok(entities)
    }
}

impl SceneText {
    /// The edited scene, as the last step left it.
    pub fn edited_now(&self) -> Edited {
        self.edited
    }
}

#[okami_block::block]
impl Block for SceneText {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        let mut events = Vec::new();
        for command in io.read(self.commands).iter() {
            if let SceneCommand::Visible { on } = *command {
                self.hidden = !on;
                if let Some(root) = self.edited.root {
                    match on {
                        true => io.write(self.disabled).remove(root),
                        false => io.write(self.disabled).set(root, okami_ecs::Disabled),
                    }
                }
                continue;
            }
            let SceneCommand::Scene { text, path } = command else { continue };
            // Another file: its own generators' outputs, and made anew.
            if let Some(path) = path
                && self.path.as_ref() != Some(path)
            {
                self.path = Some(path.clone());
                self.text = None;
            }
            if self.text.as_deref() == Some(text.as_str()) {
                events.push(SceneEvent::Loaded { entities: self.entities });
                continue;
            }
            if phase.playing() {
                // Kept for when the play stops (edits are locked meanwhile).
                match self.read(text) {
                    Ok((front, _)) => {
                        self.text = Some(text.clone());
                        events.push(SceneEvent::Loaded { entities: front.entities.len() });
                    }
                    Err(message) => events.push(SceneEvent::Error { message }),
                }
                continue;
            }
            match self.place(io, text) {
                Ok(entities) => {
                    self.text = Some(text.clone());
                    events.push(SceneEvent::Loaded { entities });
                }
                Err(message) => events.push(SceneEvent::Error { message }),
            }
        }
        // Made again: on ▶ (what plays is the file's), and once the play stops.
        if matches!(phase, PlayPhase::Starting | PlayPhase::Stopped)
            && let Some(text) = self.text.clone()
            && let Err(message) = self.place(io, &text)
        {
            events.push(SceneEvent::Error { message });
        }
        io.write(self.events).extend(events);

        // The roots of scenes placed before: despawned, then their data.
        let roots = io.read(self.roots);
        let roots = roots.view();
        let mut root = None;
        let mut despawn = io.write(self.despawn);
        let mut backends = io.write(self.backends);
        let mut kept = VecDeque::new();
        for old in self.retired.drain(..) {
            let placed: Vec<_> = roots.iter().filter(|(_, (p,))| p.prefab == old).map(|(e, _)| e).collect();
            if placed.is_empty() {
                backends.remove(old.key());
            } else {
                placed.into_iter().for_each(|e| despawn.despawn(e));
                kept.push_back(old);
            }
        }
        self.retired = kept;
        if let Some(scene) = &self.scene {
            root = roots.iter().find(|(_, (p,))| &p.prefab == scene).map(|(e, _)| e);
        }
        self.edited = Edited { root, entities: self.entities, generation: self.generation };
        *io.write(self.edited_out) = self.edited;
    }
}
