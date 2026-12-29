//! Small blocks: [`CollectEvents`], [`Say`], [`FrameDrawing`], [`SendFrame`], [`ViewportSize`].

use std::{collections::HashMap, sync::Arc};

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_preview::{vscode_link::VsCodeMail, viewport::Viewport};
use okami_protocol::scene::{SceneCommand, TabCommand, TabEvent};
use okami_visual::{DebugDraw, OffscreenTarget, TARGETS, TargetMail};

use super::{BEGIN_EVENTS, COMMANDS, DRAWN_FRAME, EDIT_EVENTS, FRAME_DRAW, FRAME_DUE, HELLO_EVENTS, PLAY_EVENTS, SIZE, TOOLS_DID, tab_of_target, target_name};
use crate::{Image, MAX_SIZE};

/// The Parallel blocks' events, in the order they ran, for [`Say`].
#[derive(Ports, Default)]
pub struct CollectEvents {
    /// Every block's (linked by the Parallel phase).
    #[input(merge = Drain)]
    pub events: In<Vec<TabEvent>>,
    #[output(provides = EDIT_EVENTS)]
    pub collected: Out<Vec<TabEvent>>,
    /// Those that say what a tool did to the scene, for `tool edits`.
    #[output(provides = TOOLS_DID)]
    pub tools: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for CollectEvents {
    fn process(&mut self, io: &Io) {
        // Drained into it each step: read, not taken.
        let events = io.read(self.events);
        // (Read, not taken: this step's alone.)
        *io.write(self.tools) = events.iter().filter(|e| super::tool_edits::is_edit(&e.event)).cloned().collect();
        io.write(self.collected).extend(events.iter().cloned());
    }
}

/// Mails the step's events to the link, for the scene editor: Begin's
/// (`hello`'s, Play's phases, the view during Play), then the Parallel blocks'.
/// In End: it runs whether the Parallel phase does or not.
#[derive(Ports, Default)]
pub struct Say {
    #[input(take, requests = BEGIN_EVENTS)]
    pub begin: In<Vec<TabEvent>>,
    #[input(take, requests = HELLO_EVENTS)]
    pub hello: In<Vec<TabEvent>>,
    #[input(take, requests = PLAY_EVENTS)]
    pub play: In<Vec<TabEvent>>,
    #[input(take, requests = EDIT_EVENTS)]
    pub edit: In<Vec<TabEvent>>,
    /// To the link.
    #[outbox]
    pub mail: Outbox<VsCodeMail>,
}

#[okami_block::block]
impl Block for Say {
    fn process(&mut self, io: &Io) {
        let (begin, hello) = (io.take(self.begin), io.take(self.hello));
        let (play, edit) = (io.take(self.play), io.take(self.edit));
        for event in hello.iter().chain(&begin).chain(&play).chain(&edit) {
            io.send(self.mail, VsCodeMail::event(event));
        }
    }
}

/// The step's debug drawing, every block's (the gizmo's, the outline's,
/// the visualizers', and the sim blocks' that run in the editor), for the
/// frame.
#[derive(Ports, Default)]
pub struct FrameDrawing {
    #[input(merge = Drain)]
    pub draws: In<DebugDraw>,
    /// The drawing of the sim blocks that run in the editor (left unlinked:
    /// `sim drawing links` links every one of theirs here).
    #[input(merge = Drain)]
    pub sim_draws: In<DebugDraw>,
    #[output(provides = FRAME_DRAW)]
    pub draw: Out<DebugDraw>,
}

#[okami_block::block]
impl Block for FrameDrawing {
    fn process(&mut self, io: &Io) {
        let mut draws = io.read(self.draws).clone();
        io.write(self.draw).append(&mut draws);
        let mut sim = io.read(self.sim_draws).clone();
        io.write(self.draw).append(&mut sim);
    }
}

/// Sends each tab's frame the renderer drew to be encoded (in End: during
/// Play too), naming its tab (the `frame` event's `tab`; none for `""`).
#[derive(Ports, Default)]
pub struct SendFrame {
    #[input(take, requests = DRAWN_FRAME)]
    pub frame: In<Vec<Image>>,
    /// To the encoder.
    #[outbox]
    pub frames: Outbox<Image>,
}

#[okami_block::block]
impl Block for SendFrame {
    fn process(&mut self, io: &Io) {
        for mut frame in io.take(self.frame) {
            let tab = frame.target.as_deref().and_then(tab_of_target).filter(|tab| !tab.is_empty()).map(str::to_owned);
            frame.target = tab;
            io.send(self.frames, frame);
        }
    }
}

/// Each tab's picture: `open` makes it (an offscreen target, added to
/// the renderer by the tab's name: its camera's `View` draws into it),
/// `close` takes it away; `resize` asks for another size, drawn from the
/// next frame on (a frame being drawn keeps its size). In Begin: during
/// Play too.
#[derive(Ports)]
pub struct ViewportSize {
    viewport: Viewport,
    /// Each tab's picture, by its id.
    pictures: HashMap<String, Arc<OffscreenTarget>>,
    /// Asked for: the size from the next frame on, by tab.
    resize: HashMap<String, (u32, u32)>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[output(provides = SIZE)]
    pub size: Out<HashMap<String, (u32, u32)>>,
    /// To the renderer's `Target`.
    #[outbox(requests = TARGETS)]
    pub targets: Outbox<TargetMail>,
}

impl ViewportSize {
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            pictures: HashMap::new(),
            resize: HashMap::new(),
            commands: In::default(),
            frame_due: In::default(),
            size: Out::default(),
            targets: Outbox::default(),
        }
    }
}

#[okami_block::block]
impl Block for ViewportSize {
    fn process(&mut self, io: &Io) {
        for command in io.read(self.commands).iter() {
            let tab = &command.tab;
            match command.command {
                SceneCommand::Open { .. } if !self.pictures.contains_key(tab) => {
                    let (width, height) = crate::module::SIZE;
                    let format = self.viewport.offscreen.format();
                    let texture = Arc::new(OffscreenTarget::new(&self.viewport.gpu, width, height, format));
                    io.send(self.targets, TargetMail::Add { name: target_name(tab), texture: texture.clone(), on_demand: true });
                    self.pictures.insert(tab.clone(), texture);
                }
                SceneCommand::Close => {
                    if self.pictures.remove(tab).is_some() {
                        io.send(self.targets, TargetMail::Remove { name: target_name(tab) });
                    }
                    self.resize.remove(tab);
                }
                SceneCommand::Resize { width, height } => {
                    self.resize.insert(tab.clone(), (width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE)));
                }
                _ => {}
            }
        }
        if *io.read(self.frame_due) {
            for (tab, (width, height)) in self.resize.drain() {
                if let Some(picture) = self.pictures.get(&tab) {
                    picture.resize(&self.viewport.gpu, width, height);
                }
            }
        }
        let mut size = io.write(self.size);
        size.clear();
        size.extend(self.pictures.iter().map(|(tab, picture)| (tab.clone(), picture.size())));
    }
}
