//! A scene's file: read by [`SceneFiles`], written by [`SaveScene`]
//! (docs/design/scene-session.md §7). Apart, so what's saved has the edits
//! that came with the `save`.

use okami_visual::okami_asset::{Resource, Weights};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_protocol::scene::{SceneCommand, SceneEvent, TabCommand, TabEvent};

use super::{COMMANDS, EditorTab, PerTab, SAVED_PICTURES, SCENE_READ, SCENE_SAID, SceneRead, SceneSaid, commands_for};
use crate::pictures::{self, Picture, SavedPictures};
use crate::scene::{SceneId, SceneModel, file};

/// Each tab's file, on the tab. None of its text is kept: which entity
/// each of its is, and a hash, to know it when it's read again.
#[derive(Debug, Clone, Default)]
pub struct SceneFileState {
    file: Option<String>,
    path: Option<String>,
    ids: Vec<SceneId>,
    hash: u64,
}

impl okami_ecs::Component for SceneFileState {}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn read(file: &str) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|err| format!("{file}: {err}"))
}

/// Reads scenes: `load_file`, and `reload` when VS Code sees the file
/// change on disk (one the editor just wrote is known by its hash, and left
/// alone). `apply edits` does the rest.
#[derive(Ports)]
pub struct SceneFiles {
    content: PathBuf,
    /// Paint a backup has and the content folder doesn't yet.
    unsaved: Vec<Resource<Weights>>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<SceneFileState>)>>,
    #[output(provides = SCENE_READ)]
    pub read: Out<PerTab<SceneRead>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl SceneFiles {
    /// `content`: the project's content folder.
    pub fn new(content: PathBuf) -> Self {
        Self { content, unsaved: Vec::new(), commands: In::default(), tabs: In::default(), read: Out::default(), events: Out::default() }
    }

    /// The scene in `file`, and with the edits of its `backup`.
    fn open(&mut self, file: &str, backup: Option<&str>) -> Result<(SceneModel, Option<SceneModel>), String> {
        let mut scene = file::read(&read(file)?)?;
        let Some(backup) = backup else { return Ok((scene, None)) };
        let mut unsaved = file::read(&read(backup)?)?;
        (scene.pictures, unsaved.pictures) = pictures::restore(&self.content, backup)?;
        for (file, picture) in &scene.pictures {
            if let Picture::Weights(weights) = picture && !self.content.join(file).exists() {
                self.unsaved.push(pictures::unsaved(file, weights.clone()));
            }
        }
        Ok((scene, Some(unsaved)))
    }
}

#[okami_block::block]
impl Block for SceneFiles {
    fn process(&mut self, io: &Io) {
        let (commands, tabs) = (io.read(self.commands), io.read(self.tabs));
        let mut found = PerTab::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            for command in commands_for(&commands, id) {
                let scene = match command {
                    SceneCommand::LoadFile { file, path, backup } => self
                        .open(file, backup.as_deref())
                        .map(|(scene, unsaved)| Some(SceneRead { path: path.clone(), scene, unsaved, reload: false })),
                    SceneCommand::Reload => match state.and_then(|s| Some((s.file.as_deref()?, s))) {
                        None => continue,
                        Some((file, state)) => read(file).and_then(|text| {
                            if hash(&text) == state.hash {
                                return Ok(None);
                            }
                            Ok(Some(SceneRead { path: state.path.clone(), scene: file::read(&text)?, unsaved: None, reload: true }))
                        }),
                    },
                    _ => continue,
                };
                match scene {
                    Ok(Some(scene)) => _ = found.insert(tab, scene),
                    Ok(None) => {}
                    Err(message) => io.write(self.events).push(TabEvent::new(id.clone(), SceneEvent::Error { message })),
                }
            }
        }
        *io.write(self.read) = found;
    }
}

/// Writes scenes: `save` into the scene's file (or another: `file`),
/// changing there only the values that differ; `backup`, the same into a
/// file of VS Code's own, the scene still unsaved. The heightmaps the
/// scene changed go with it: into their own files in the content folder, and
/// beside the backup.
#[derive(Ports)]
pub struct SaveScene {
    pictures: SavedPictures,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = SCENE_READ)]
    pub read: In<PerTab<SceneRead>>,
    #[input(requests = SCENE_SAID)]
    pub scenes: In<PerTab<SceneSaid>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<SceneFileState>)>>,
    #[output]
    pub states: Out<Store<SceneFileState>>,
    /// Shown by scenes that haven't changed them: content has them as they were.
    #[output(provides = SAVED_PICTURES)]
    pub saved: Out<HashMap<String, Picture>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl SaveScene {
    /// `content`: the project's content folder.
    pub fn new(content: PathBuf) -> Self {
        Self {
            pictures: SavedPictures::new(content),
            commands: In::default(),
            read: In::default(),
            scenes: In::default(),
            tabs: In::default(),
            states: Out::default(),
            saved: Out::default(),
            events: Out::default(),
        }
    }

    /// `scene` as the text of its file, from what the file has now.
    fn text(state: &SceneFileState, scene: &SceneModel) -> Result<String, String> {
        let Some(Ok(text)) = state.file.as_deref().map(read) else { return file::write("", &[], scene) };
        if hash(&text) == state.hash {
            return file::write(&text, &state.ids, scene);
        }
        // Changed since: its entities are known by their names.
        match file::read(&text) {
            Ok(there) => file::write(&text, &scene.recognize(&there).order, scene),
            Err(_) => file::write("", &[], scene),
        }
    }
}

#[okami_block::block]
impl Block for SaveScene {
    fn process(&mut self, io: &Io) {
        let (commands, tabs, scenes, opened) = (io.read(self.commands), io.read(self.tabs), io.read(self.scenes), io.read(self.read));
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let Some(SceneSaid { scene, opened: is_opened, .. }) = scenes.get(&tab) else { continue };
            let mut state = state.cloned().unwrap_or_default();
            // What was read: its entities are the ids it was read with.
            let known = |state: &mut SceneFileState, there: &SceneModel, text: &str| {
                state.hash = hash(text);
                state.ids.clone_from(&there.order);
            };
            let mut changed = false;
            for command in commands_for(&commands, id) {
                let event = match command {
                    SceneCommand::LoadFile { file, path, .. } if *is_opened => {
                        (state.file, state.path) = (Some(file.clone()), path.clone());
                        if let (Some(read_scene), Ok(text)) = (opened.get(&tab), read(file)) {
                            known(&mut state, &read_scene.scene, &text);
                        }
                        changed = true;
                        continue;
                    }
                    SceneCommand::Reload => {
                        if opened.contains_key(&tab)
                            && let Some(Ok(text)) = state.file.as_deref().map(read)
                            && let Ok(there) = file::read(&text)
                        {
                            known(&mut state, &scene.recognize(&there), &text);
                            changed = true;
                        }
                        continue;
                    }
                    SceneCommand::Save { file } => {
                        let to = file.clone().or_else(|| state.file.clone());
                        let written = to.ok_or_else(|| "the scene has no file".to_owned()).and_then(|to| {
                            let text = Self::text(&state, scene)?;
                            self.pictures.save(&scene.pictures)?;
                            std::fs::write(&to, &text).map_err(|err| format!("{to}: {err}"))?;
                            Ok((to, text))
                        });
                        match written {
                            Ok((to, text)) => {
                                known(&mut state, scene, &text);
                                state.file = Some(to.clone());
                                changed = true;
                                SceneEvent::Saved { file: to, backup: false }
                            }
                            Err(message) => SceneEvent::SaveFailed { message },
                        }
                    }
                    SceneCommand::Backup { file, save_as } => {
                        let written = Self::text(&state, scene).and_then(|text| std::fs::write(file, text).map_err(|err| format!("{file}: {err}")))
                            .and_then(|()| match save_as {
                                true => self.pictures.save(&scene.pictures),
                                false => pictures::back_up(file, &scene.pictures),
                            });
                        match written {
                            Ok(()) => SceneEvent::Saved { file: file.clone(), backup: true },
                            Err(message) => SceneEvent::SaveFailed { message },
                        }
                    }
                    _ => continue,
                };
                io.write(self.events).push(TabEvent::new(id.clone(), event));
            }
            if changed {
                io.write(self.states).set(tab, state);
            }
        }
        *io.write(self.saved) = self.pictures.written();
    }
}
