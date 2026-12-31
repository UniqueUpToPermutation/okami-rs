//! Small blocks: [`CollectEvents`], [`Say`], [`FrameDrawing`], [`SendFrame`], [`ViewportSize`].

use std::{collections::HashMap, sync::Arc};

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_preview::{vscode_link::VsCodeMail, viewport::Viewport};
use okami_protocol::scene::{SceneCommand, TabCommand, TabEvent};
use okami_visual::{DebugDraw, OffscreenTarget, TARGETS, TargetMail};

use super::{BEGIN_EVENTS, PANES, PLAY_EVENTS, Panes, SIDES, compose, layout, pane_target, COMMANDS, DRAWN_FRAME, EDIT_EVENTS, FRAME_DRAW, FRAME_DUE, HELLO_EVENTS, SIZE, TOOLS_DID};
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
/// Play too), naming its tab (the `frame` event's `tab`; none for `""`): one
/// split into panes, those put together ([`compose`]).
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
        for frame in compose(io.take(self.frame)) {
            io.send(self.frames, frame);
        }
    }
}

/// Each tab's picture: `open` makes it (an offscreen target, added to
/// the renderer by the tab's name: its camera's `View` draws into it),
/// `close` takes it away; `resize` asks for another size, drawn from the
/// next frame on (a frame being drawn keeps its size). Split into panes
/// ([`Panes`]), a picture for each. `size` is that of the tab's view (the pane
/// the pointer is in). In Begin: during Play too.
#[derive(Ports)]
pub struct ViewportSize {
    viewport: Viewport,
    /// Each tab's picture, by its id.
    pictures: HashMap<String, TabPicture>,
    #[input(requests = PANES)]
    pub panes: In<HashMap<String, Panes>>,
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

/// A tab's picture.
struct TabPicture {
    /// Asked for: how big it is from the next frame on.
    size: (u32, u32),
    /// Its panes' targets: the first's alone while it isn't split.
    panes: [Option<Arc<OffscreenTarget>>; 4],
}

impl ViewportSize {
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            pictures: HashMap::new(),
            panes: In::default(),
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
                    let mut picture = TabPicture { size: crate::module::SIZE, panes: Default::default() };
                    self.fit(io, tab, &mut picture, Panes::default());
                    self.pictures.insert(tab.clone(), picture);
                }
                SceneCommand::Close => {
                    let picture = self.pictures.remove(tab);
                    for (side, _) in SIDES.into_iter().zip(picture.iter().flat_map(|p| &p.panes)).filter(|(_, pane)| pane.is_some()) {
                        io.send(self.targets, TargetMail::Remove { name: pane_target(tab, side) });
                    }
                }
                SceneCommand::Resize { width, height } => {
                    if let Some(picture) = self.pictures.get_mut(tab) {
                        picture.size = (width.clamp(1, MAX_SIZE), height.clamp(1, MAX_SIZE));
                    }
                }
                _ => {}
            }
        }
        let panes = io.read(self.panes);
        let panes_of = |tab: &str| panes.get(tab).copied().unwrap_or_default();
        if *io.read(self.frame_due) {
            let mut pictures = std::mem::take(&mut self.pictures);
            for (tab, picture) in &mut pictures {
                self.fit(io, tab, picture, panes_of(tab));
            }
            self.pictures = pictures;
        }
        let mut size = io.write(self.size);
        size.clear();
        size.extend(self.pictures.iter().filter_map(|(tab, picture)| {
            let panes = panes_of(tab);
            let seen = picture.panes[if panes.split { panes.side.index() } else { 0 }].as_ref();
            Some((tab.clone(), seen.or(picture.panes[0].as_ref())?.size()))
        }));
    }
}

impl ViewportSize {
    /// The targets `panes` needs, as big as they should be: made, resized,
    /// taken away.
    fn fit(&self, io: &Io, tab: &str, picture: &mut TabPicture, panes: Panes) {
        let sizes = match panes.split {
            true => layout(picture.size).map(|pane| Some((pane.width, pane.height))),
            false => [Some(picture.size), None, None, None],
        };
        for ((side, target), size) in SIDES.into_iter().zip(&mut picture.panes).zip(sizes) {
            let name = || pane_target(tab, side);
            match (size, &*target) {
                (Some((width, height)), Some(target)) => {
                    if target.size() != (width, height) {
                        target.resize(&self.viewport.gpu, width, height);
                    }
                }
                (Some((width, height)), None) => {
                    let format = self.viewport.offscreen.format();
                    let texture = Arc::new(OffscreenTarget::new(&self.viewport.gpu, width, height, format));
                    io.send(self.targets, TargetMail::Add { name: name(), texture: texture.clone(), on_demand: true });
                    *target = Some(texture);
                }
                (None, Some(_)) => {
                    io.send(self.targets, TargetMail::Remove { name: name() });
                    *target = None;
                }
                (None, None) => {}
            }
        }
    }
}
