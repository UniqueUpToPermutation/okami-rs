//! [`Hello`]: what the editor says first, and the project-wide settings.

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_engine::{
    ENGINE_CONFIG, RENDER_CONFIG,
    visualizers::{VISUALIZERS, Visualizers},
};
use okami_protocol::scene::{SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_visual::{RenderStack, runtime::{LiveRenderSettings, RENDER_SETTINGS, RenderSettings}};

use super::{COMMANDS, HELLO_EVENTS, SHOWN_VISUALIZERS};

/// Says `ready` on the first step (the components scene files can use,
/// their defaults, the live settings, the game's behaviour blocks, tags and
/// signals); hands `config` texts to who they're for (`config/render.toml` as edited to the
/// renderer, as live settings), and `visualizers` (VS Code's Debugging tab) to
/// the renderer, the play and `visualize`. In Begin: it runs during Play
/// too (nothing of it touches the world).
#[derive(Ports)]
pub struct Hello {
    /// The settings the renderer was made with.
    render: RenderSettings,
    /// The stack of passes last told of: another isn't shown until the
    /// helper starts again.
    told: RenderStack,
    /// The profiles last told of, for Properties' drop-down.
    profiles: okami_visual::Profiles,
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
    pub fn new(render: RenderSettings, voxel_kinds: super::VoxelKinds) -> Self {
        Self {
            told: render.stack.clone(),
            profiles: render.profiles.clone(),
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

#[okami_block::block]
impl Block for Hello {
    fn process(&mut self, io: &Io) {
        let mut said = Vec::new();
        let events = &mut said;
        if !std::mem::replace(&mut self.greeted, true) {
            events.push(SceneEvent::Ready {
                components: crate::components(),
                choices: crate::choices(&self.render),
                defaults: crate::defaults(),
                tool_fields: crate::tool_fields(),
                field_marks: crate::field_marks(),
                component_icons: crate::component_icons(),
                voxel_kinds: self.voxel_kinds.kinds.clone(),
                voxel_icons: self.voxel_kinds.icons.clone(),
                voxel_sets: self.voxel_kinds.sets.clone(),
                settings: crate::live_settings(),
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
                // A text that doesn't read (half typed) changes nothing.
                SceneCommand::Config { file, text } if file == RENDER_CONFIG => {
                    match crate::render_settings(text) {
                        Ok(settings) => {
                            io.send(self.render_settings, settings.live());
                            let now = settings.profiles.clone();
                            if !std::mem::replace(&mut self.profiles, now).names().eq(self.profiles.names()) {
                                // (The layers offered are still those being drawn.)
                                let shown = RenderSettings { profiles: self.profiles.clone(), ..self.render.clone() };
                                events.push(SceneEvent::Choices { choices: crate::choices(&shown) });
                            }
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
                        Err(message) => events.push(SceneEvent::Error { message: format!("{RENDER_CONFIG}: {message}") }),
                    }
                }
                SceneCommand::Config { file, text } if file == ENGINE_CONFIG => {
                    // The layers Properties offers (a change only).
                    match crate::declare_collision_layers(text) {
                        Ok(layers) if self.layers.as_ref() != Some(&layers) => {
                            self.layers = Some(layers.clone());
                            events.push(SceneEvent::CollisionLayers { collision_layers: layers });
                        }
                        Ok(_) => {}
                        Err(message) => events.push(SceneEvent::Error { message: format!("{ENGINE_CONFIG}: {message}") }),
                    }
                }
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
