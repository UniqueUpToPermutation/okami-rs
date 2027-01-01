//! [`Hello`]: what the editor says first, and the project-wide settings.

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_engine::{
    ENGINE_CONFIG, config_of,
    visualizers::{VISUALIZERS, Visualizers},
};
use okami_protocol::scene::{SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_visual::{RenderStack, runtime::{LiveRenderSettings, RENDER_SETTINGS, RenderSettings}};

use super::{COMMANDS, HELLO_EVENTS, SHOWN_VISUALIZERS};

/// Says `ready` on the first step (the components scene files can use,
/// their defaults, the live settings, the game's behaviour blocks, tags and
/// signals); hands `config` texts to who they're for (`config/render.toml` and its
/// profiles as edited to the renderer, as live settings), and `visualizers` (VS Code's Debugging tab) to
/// the renderer, the play and `visualize`. In Begin: it runs during Play
/// too (nothing of it touches the world).
#[derive(Ports)]
pub struct Hello {
    /// The settings the renderer was made with.
    render: RenderSettings,
    /// The stack of passes last told of: another isn't shown until the
    /// helper starts again.
    told: RenderStack,
    /// The project's settings files as they are now: of every module, each
    /// one's profiles too.
    configs: crate::EditorConfigs,
    /// The game's voxel brush types (the painting tool's), their icons and sets.
    voxel_kinds: super::VoxelKinds,
    greeted: bool,
    /// The collision layers last told of (`None`: those in `ready`).
    layers: Option<okami_protocol::scene::CollisionLayersInfo>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[output(provides = HELLO_EVENTS)]
    pub events: Out<Vec<TabEvent>>,
    /// The visualizers turned on now, for `visualize`.
    #[output(provides = SHOWN_VISUALIZERS)]
    pub shown: Out<Visualizers>,
    /// To the renderer's `Frame`.
    #[outbox(requests = RENDER_SETTINGS)]
    pub render_settings: Outbox<LiveRenderSettings>,
    /// The debug visualizers turned on, as a game's connection to VS Code
    /// says them: to the renderer and the play.
    #[outbox(provides = VISUALIZERS)]
    pub visualizers: Outbox<Visualizers>,
}

impl Hello {
    pub fn new(render: RenderSettings, configs: crate::EditorConfigs, voxel_kinds: super::VoxelKinds) -> Self {
        Self {
            told: render.stack.clone(),
            configs,
            render,
            voxel_kinds,
            greeted: false,
            layers: None,
            commands: In::default(),
            events: Out::default(),
            shown: Out::default(),
            render_settings: Outbox::default(),
            visualizers: Outbox::default(),
        }
    }
}

impl Hello {
    /// A module's settings file, or a profile's, is `text` now (`None`: gone):
    /// what Properties offers, and the render settings they all give now, if it's
    /// of the renderer's.
    fn config(&mut self, file: &str, text: Option<&str>) -> Result<(Option<SceneEvent>, Option<RenderSettings>), String> {
        let Some((kind, profile)) = config_of(file) else { return Ok((None, None)) };
        let table = text.map(|text| text.parse::<toml::Table>().map_err(|err| format!("{file}: {err}"))).transpose()?;
        let before = self.configs.clone();
        let files = self.configs.files.entry(kind.to_owned()).or_default();
        match profile {
            None => files.settings = table.unwrap_or_default(),
            Some(name) => match table {
                Some(table) => _ = files.profiles.insert(name.to_owned(), table),
                None => _ = files.profiles.remove(name),
            },
        }
        let settings = match (kind == "render").then(|| self.configs.render()).transpose() {
            Ok(settings) => settings,
            Err(message) => {
                self.configs = before;
                return Err(message);
            }
        };
        // (The layers offered are still those being drawn.)
        let offered = |configs| (crate::choices(&self.render, configs), crate::choice_icons(configs));
        let now = offered(&self.configs);
        let choices = (now != offered(&before)).then_some(now).map(|(choices, choice_icons)| SceneEvent::Choices { choices, choice_icons });
        Ok((choices, settings))
    }
}

#[okami_block::block]
impl Block for Hello {
    fn process(&mut self, io: &Io) {
        let mut said = Vec::new();
        let events = &mut said;
        if !std::mem::replace(&mut self.greeted, true) {
            events.push(SceneEvent::Ready {
                components: crate::components(),
                choices: crate::choices(&self.render, &self.configs),
                choice_icons: crate::choice_icons(&self.configs),
                defaults: crate::defaults(),
                tool_fields: crate::tool_fields(),
                field_marks: crate::field_marks(),
                component_icons: crate::component_icons(),
                voxel_kinds: self.voxel_kinds.kinds.clone(),
                voxel_icons: self.voxel_kinds.icons.clone(),
                voxel_sets: self.voxel_kinds.sets.clone(),
                settings: self.configs.sections.clone(),
                configs: self.configs.pages.clone(),
                behaviour_blocks: crate::behaviour_blocks(),
                tags: okami_ecs::declared_tags(),
                signals: crate::signals(),
                rust_behaviours: crate::rust_behaviours(),
                game_enums: crate::game_enums(),
                collision_layers: self.layers.get_or_insert_with(crate::collision_layers).clone(),
                layer_fields: crate::layer_fields(),
            });
        }
        for command in io.read(self.commands).iter() {
            match &command.command {
                SceneCommand::Config { file, text } if file == ENGINE_CONFIG => {
                    // The layers Properties offers (a change only).
                    match crate::declare_collision_layers(text.as_deref().unwrap_or_default()) {
                        Ok(layers) if self.layers.as_ref() != Some(&layers) => {
                            self.layers = Some(layers.clone());
                            events.push(SceneEvent::CollisionLayers { collision_layers: layers });
                        }
                        Ok(_) => {}
                        Err(message) => events.push(SceneEvent::Error { message: format!("{ENGINE_CONFIG}: {message}") }),
                    }
                }
                // A text that doesn't read (half typed) changes nothing.
                SceneCommand::Config { file, text } => match self.config(file, text.as_deref()) {
                    Ok((choices, settings)) => {
                        events.extend(choices);
                        let Some(settings) = settings else { continue };
                        io.send(self.render_settings, settings.live());
                        // A block each, made at start (a world being drawn can't be
                        // built on again): said once for each stack.
                        if settings.stack != self.told {
                            if settings.stack != self.render.stack {
                                let message = "config/render.toml: the render passes changed: close and reopen the project's scenes to see them".into();
                                events.push(SceneEvent::Error { message });
                            }
                            self.told = settings.stack;
                        }
                    }
                    Err(message) => events.push(SceneEvent::Error { message }),
                },
                SceneCommand::Visualizers { shown } => {
                    let shown: Visualizers = shown.iter().cloned().collect();
                    *io.write(self.shown) = shown.clone();
                    io.send(self.visualizers, shown);
                }
                _ => {}
            }
        }
        io.write(self.events).extend(said.into_iter().map(TabEvent::global));
    }
}
