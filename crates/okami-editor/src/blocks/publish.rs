//! [`PublishFrame`]: the editor workstream's End.

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, SHOULD_LOOP};
use okami_ecs::Ecs;
use okami_sim::play::{PLAY, PlayFrame, PlayMail};
use okami_visual::{
    DEBUG_DRAW, DEPTH, DebugDraw, DepthRequest, PICK, PickRequest, RenderDelta, TARGETS, TargetMail,
    runtime::{DRAWN, FRAME_DELTA},
};

use super::{DEPTH_REQUEST, DUMP_PLAY, FRAME_DRAW, FRAME_DUE, FRAME_TABS, PANES, Panes, PICK_REQUEST, PLAY_PHASE, PLAY_VIEW, PLAYED_FRAMES, Play, PlayPhase, STEP_PLAY};
use okami_sim::play::EditorView;

/// Emptied deltas kept to be filled again, at most.
const POOL: usize = 8;

/// When a frame is due, mails the renderer the step's debug drawing (not
/// while playing: the play mails its own), a pick or a depth if one is asked (all
/// first: the renderer's step for the delta takes them), and what changed
/// since the last frame: the editor's steps' deltas (database store's),
/// and the play's steps' (none is skipped). Deltas the renderer is done
/// with come back to be filled again.
///
/// Play's mail goes from here, after the step's database store (the play
/// may take the world then): `start` once the play's scene is in the
/// world (the world's changes start again for the play: it sees it
/// whole), the view when Begin's `play view` changes it, `dump` when
/// Begin asks (before the step it comes back with), a step when
/// Begin asks for one (with a frame), `stop`. Keeps the workstream looping.
#[derive(Ports)]
pub struct PublishFrame {
    ecs: Ecs,
    /// Deltas back from the renderer, emptied.
    pool: Vec<RenderDelta>,
    /// What changed since the last frame.
    pending: RenderDelta,
    /// This step's changes. Unlinked: database store fills it.
    #[input(take)]
    pub render_changes: In<RenderDelta>,
    #[input(requests = FRAME_DUE)]
    pub frame_due: In<bool>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = STEP_PLAY)]
    pub step_play: In<bool>,
    #[input(requests = DUMP_PLAY)]
    pub dump_play: In<bool>,
    #[input(requests = FRAME_TABS)]
    pub frame_tabs: In<Vec<String>>,
    #[input(requests = PANES)]
    pub panes: In<std::collections::HashMap<String, Panes>>,
    #[input(requests = PLAY_VIEW)]
    pub play_view: In<Option<EditorView>>,
    #[input(take, requests = PLAYED_FRAMES)]
    pub played: In<Vec<PlayFrame>>,
    #[input(take, requests = PICK_REQUEST)]
    pub pick_request: In<Vec<PickRequest>>,
    #[input(take, requests = DEPTH_REQUEST)]
    pub depth_request: In<Vec<DepthRequest>>,
    #[input(take, requests = FRAME_DRAW)]
    pub frame_draw: In<DebugDraw>,
    #[inbox(provides = DRAWN)]
    pub returned: Inbox<RenderDelta>,
    #[outbox(requests = FRAME_DELTA)]
    pub delta: Outbox<RenderDelta>,
    /// To the renderer's `Target`: the tabs to draw.
    #[outbox(requests = TARGETS)]
    pub targets: Outbox<TargetMail>,
    #[outbox(requests = PICK)]
    pub pick: Outbox<PickRequest>,
    #[outbox(requests = DEPTH)]
    pub depth: Outbox<DepthRequest>,
    #[outbox(requests = DEBUG_DRAW)]
    pub debug: Outbox<DebugDraw>,
    /// To the play workstream (the sim's, paused until Play).
    #[outbox(requests = PLAY)]
    pub play: Outbox<PlayMail>,
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

impl PublishFrame {
    /// `ecs`: the world the editor and the play share.
    pub fn new(ecs: Ecs) -> Self {
        Self {
            ecs,
            pool: Vec::new(),
            pending: RenderDelta::default(),
            render_changes: In::default(),
            frame_due: In::default(),
            phase: In::default(),
            step_play: In::default(),
            dump_play: In::default(),
            frame_tabs: In::default(),
            panes: In::default(),
            play_view: In::default(),
            played: In::default(),
            pick_request: In::default(),
            depth_request: In::default(),
            frame_draw: In::default(),
            returned: Inbox::default(),
            delta: Outbox::default(),
            targets: Outbox::default(),
            pick: Outbox::default(),
            depth: Outbox::default(),
            debug: Outbox::default(),
            play: Outbox::default(),
            should_loop: Out::default(),
        }
    }
}

#[okami_block::block]
impl Block for PublishFrame {
    fn process(&mut self, io: &Io) {
        let phase = io.read(self.phase).phase;
        self.pool.extend(io.receive(self.returned));
        // Database store fills an emptied one next step.
        let fill = self.pool.pop().unwrap_or_default();
        let mut changes = io.replace(self.render_changes, fill);
        self.pending.append(&mut changes);
        self.pool.push(changes);
        for mut frame in io.take(self.played) {
            self.pending.append(&mut frame.delta);
            self.pool.push(frame.delta);
        }
        self.pool.truncate(POOL);
        match phase {
            PlayPhase::Handing => {
                // The world is the play's from now: it sees it whole, but
                // for the other tabs (left alone, kept when it stops).
                let tab = io.read(self.phase).tab.clone().unwrap_or_default();
                let exclude = super::other_tabs(&self.ecs.world(), &tab);
                self.ecs.world_mut().restart_changes();
                io.send(self.play, PlayMail::Start { exclude });
            }
            PlayPhase::StopAsked => io.send(self.play, PlayMail::Stop),
            _ => {}
        }
        if let Some(view) = *io.read(self.play_view) {
            io.send(self.play, PlayMail::View(view));
        }
        if *io.read(self.dump_play) {
            io.send(self.play, PlayMail::Dump);
        }
        let draw = io.take(self.frame_draw);
        let (pick, depth) = (io.take(self.pick_request), io.take(self.depth_request));
        if !*io.read(self.frame_due) {
            return;
        }
        // While the play has the world it draws its own.
        if !phase.away() {
            io.send(self.debug, draw);
        }
        // The due tabs, and one a click picks in (its picture not due yet).
        let panes = io.read(self.panes);
        let targets = |tab: &String| panes.get(tab).copied().unwrap_or_default().targets(tab);
        let mut names: Vec<String> = io.read(self.frame_tabs).iter().flat_map(targets).collect();
        names.extend(pick.iter().filter_map(|pick| pick.target.clone()));
        names.extend(depth.iter().filter_map(|depth| depth.target.clone()));
        io.send(self.targets, TargetMail::Draw { names });
        // Before the delta: the renderer's step this delta wakes takes it
        // if it came before that step began, else the next one does.
        for pick in pick {
            io.send(self.pick, pick);
        }
        for depth in depth {
            io.send(self.depth, depth);
        }
        let empty = self.pool.pop().unwrap_or_default();
        io.send(self.delta, std::mem::replace(&mut self.pending, empty));
        if *io.read(self.step_play) {
            io.send(self.play, PlayMail::Step(self.pool.pop()));
        }
    }
}
