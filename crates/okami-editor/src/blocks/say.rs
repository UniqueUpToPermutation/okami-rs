//! Small blocks: [`CollectEvents`], [`Say`], [`FrameDrawing`], [`SendFrame`], [`ViewportSize`].

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_preview::{network::NetworkMail, viewport::Viewport};
use okami_protocol::scene::{SceneCommand, SceneEvent};
use okami_visual::DebugDraw;

use super::{BEGIN_EVENTS, COMMANDS, DRAWN_FRAME, EDIT_EVENTS, FRAME_DRAW, FRAME_DUE, HELLO_EVENTS, PLAY_EVENTS, SIZE};
use crate::{Image, MAX_SIZE};

/// The Parallel blocks' events, in the order they ran, for [`Say`].
#[derive(Ports, Default)]
pub struct CollectEvents {
    /// Every block's (linked by the Parallel phase).
    #[input(merge = Drain)]
    pub events: In<Vec<SceneEvent>>,
    #[output(provides = EDIT_EVENTS)]
    pub collected: Out<Vec<SceneEvent>>,
}

#[okami_block::block]
impl Block for CollectEvents {
    fn process(&mut self, io: &Io) {
        // Drained into it each step: read, not taken.
        io.write(self.collected).extend(io.read(self.events).iter().cloned());
    }
}

/// Mails the step's events to the network, for the scene editor: Begin's
/// (`hello`'s, Play's phases, the view during Play), then the Parallel blocks'.
/// In End: it runs whether the Parallel phase does or not.
#[derive(Ports, Default)]
pub struct Say {
    #[input(take, requests = BEGIN_EVENTS)]
    pub begin: In<Vec<SceneEvent>>,
    #[input(take, requests = HELLO_EVENTS)]
    pub hello: In<Vec<SceneEvent>>,
    #[input(take, requests = PLAY_EVENTS)]
    pub play: In<Vec<SceneEvent>>,
    #[input(take, requests = EDIT_EVENTS)]
    pub edit: In<Vec<SceneEvent>>,
    /// To the network.
    #[outbox]
    pub mail: Outbox<NetworkMail>,
}

#[okami_block::block]
impl Block for Say {
    fn process(&mut self, io: &Io) {
        let (begin, hello) = (io.take(self.begin), io.take(self.hello));
        let (play, edit) = (io.take(self.play), io.take(self.edit));
        for event in hello.iter().chain(&begin).chain(&play).chain(&edit) {
            io.send(self.mail, NetworkMail::event(event));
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

/// Sends each frame the renderer drew to be encoded (in End: during Play too).
#[derive(Ports, Default)]
pub struct SendFrame {
    #[input(take, requests = DRAWN_FRAME)]
    pub frame: In<Option<Image>>,
    /// To the encoder.
    #[outbox]
    pub frames: Outbox<Image>,
}

#[okami_block::block]
impl Block for SendFrame {
    fn process(&mut self, io: &Io) {
        if let Some(frame) = io.take(self.frame) {
            io.send(self.frames, frame);
        }
    }
}

/// The frames' size: `resize` asks for another, drawn from the next frame
/// on (a frame being drawn keeps its size).
#[derive(Ports)]
pub struct ViewportSize {
    viewport: Viewport,
    /// Asked for: the size from the next frame on.
    resize: Option<(u32, u32)>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[output(provides = SIZE)]
    pub size: Out<(u32, u32)>,
}

impl ViewportSize {
    pub fn new(viewport: Viewport) -> Self {
        Self { viewport, resize: None, commands: In::default(), frame_due: In::default(), size: Out::default() }
    }
}

#[okami_block::block]
impl Block for ViewportSize {
    fn process(&mut self, io: &Io) {
        for command in io.read(self.commands).iter() {
            if let SceneCommand::Resize { width, height } = *command {
                self.resize = Some((width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE)));
            }
        }
        if *io.read(self.frame_due)
            && let Some((width, height)) = self.resize.take()
        {
            self.viewport.resize(width, height);
        }
        *io.write(self.size) = self.viewport.size();
    }
}
