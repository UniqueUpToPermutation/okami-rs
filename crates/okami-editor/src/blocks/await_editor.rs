//! [`AwaitEditor`]: the editor workstream's Begin.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use okami_block::{Block, In, Inbox, Io, Out, Ports, RUN_PARALLEL, Waited};
use okami_ecs::Ecs;
use okami_protocol::scene::{SceneCommand, SceneEvent};
use okami_sim::play::{PLAYED, PlayFrame};

use super::{
    BEGIN_EVENTS, COMMANDS, DRAWN_FRAME, DUMP_PLAY, FRAME_DUE, PLAY_PHASE, PLAYED_CAMERA, PLAYED_FRAMES, PlayPhase,
    STEP_PLAY,
};
use crate::Image;

/// At most this many frames a second (and only while fewer than
/// [`IN_FLIGHT`] wait to be shown).
const FPS: f64 = 60.0;
/// Frames drawn and not yet shown, at most.
const IN_FLIGHT: u32 = 2;
/// After a change, frames keep coming this long (what it named may still
/// be loading); then only every [`IDLE`].
const SETTLE: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_millis(500);
/// A frame that hasn't come back by then won't (it couldn't be read):
/// ask for the next.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);
/// By hand, waiting for the stop's step: this long a step.
const STOP_POLL: Duration = Duration::from_millis(20);

/// How the editor is stepped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// By its own thread: it sleeps until there's something to do.
    Live,
    /// By hand (tests): it never waits; a frame is due when asked
    /// ([`AwaitEditor::ask_frame`]).
    ByHand,
}

/// Keeps the editor asleep until there's something to do: a command from
/// the scene editor, a frame back from the renderer, a step back from the
/// play, or the next frame due. Decides when a frame is due (see the
/// [module docs](super)), and where Play is ([`PlayPhase`]): ▶ starts it
/// if there's a play to start (the helper's sim, `play`), ■ stops it,
/// the play's last step ends it.
///
/// While the play has the world ([`PlayPhase::away`]: from the step after
/// it's told to start until its stop's step has come back), the
/// workstream's Parallel phase is skipped (`RUN_PARALLEL`: the world is
/// one thread's at a time), and only what Begin's blocks take goes on
/// (the pointer, keys, `through`, `resize`, `visualizers`, `config`);
/// other commands wait until
/// the world is the editor's again. A play step is asked for with each
/// frame ([`STEP_PLAY`], mailed by End), one at a time.
///
/// `dump` writes the world as a scene file (`dumped`): here and now while
/// the world is the editor's (Begin runs alone); while the play has it,
/// End mails the play to ([`DUMP_PLAY`]), and the dump comes back with
/// its next step.
///
/// `quit` (or stdin closing) sets the flag the helper's main thread
/// watches, and stops the frames.
#[derive(Ports)]
pub struct AwaitEditor {
    quit: Arc<AtomicBool>,
    pace: Pace,
    ecs: Ecs,
    can_play: bool,
    /// From the network (its `ParseCommands`).
    #[inbox]
    pub commands: Inbox<SceneCommand>,
    /// From the render workstream (its `Readback`).
    #[inbox]
    pub frames: Inbox<Image>,
    /// From the encoder: frames it couldn't encode (as good as shown).
    #[inbox]
    pub unsent: Inbox<()>,
    /// The play's steps.
    #[inbox(provides = PLAYED)]
    pub played: Inbox<PlayFrame>,
    /// By hand ([`Pace::ByHand`]): ask for a frame this step.
    #[input(take)]
    pub ask_frame: In<bool>,
    #[output(provides = COMMANDS)]
    pub received: Out<Vec<SceneCommand>>,
    #[output(provides = FRAME_DUE)]
    pub frame_due: Out<bool>,
    #[output(provides = DRAWN_FRAME)]
    pub drawn: Out<Option<Image>>,
    #[output(provides = PLAY_PHASE)]
    pub phase: Out<PlayPhase>,
    #[output(provides = PLAYED_FRAMES)]
    pub played_frames: Out<Vec<PlayFrame>>,
    /// The scene's camera, if the play's steps this step said where it is.
    #[output(provides = PLAYED_CAMERA)]
    pub played_camera: Out<Option<okami_visual::PlacedCamera>>,
    /// Whether this step's Parallel phase runs: not while the world is the play's.
    #[output(initial = true, provides = RUN_PARALLEL)]
    pub run_parallel: Out<bool>,
    #[output(provides = BEGIN_EVENTS)]
    pub events: Out<Vec<SceneEvent>>,
    /// Ask the play for a step this step.
    #[output(provides = STEP_PLAY)]
    pub step_play: Out<bool>,
    /// Ask the play for a dump of its world this step.
    #[output(provides = DUMP_PLAY)]
    pub dump_play: Out<bool>,
    next_frame: Instant,
    busy_until: Instant,
    /// Frames sent to be shown, not yet shown.
    in_flight: u32,
    /// When the frame being drawn was asked for, if one is.
    rendering: Option<Instant>,
    quitting: bool,
    play: PlayPhase,
    /// A step asked of the play, not back yet: the next waits.
    stepping: bool,
    /// The stop's step has come back: the world is the editor's again.
    stop_back: bool,
    /// Commands for the Parallel phase that came while it was skipped.
    held: Vec<SceneCommand>,
}

impl AwaitEditor {
    /// `quit`: set when the scene editor says `quit` (or stdin closes).
    /// `ecs`: the world, whose changes start again when the play gives it
    /// back. `can_play`: there's a play workstream to start.
    pub fn new(quit: Arc<AtomicBool>, pace: Pace, ecs: Ecs, can_play: bool) -> Self {
        let now = Instant::now();
        Self {
            quit,
            pace,
            ecs,
            can_play,
            commands: Inbox::default(),
            frames: Inbox::default(),
            unsent: Inbox::default(),
            played: Inbox::default(),
            ask_frame: In::default(),
            received: Out::default(),
            frame_due: Out::default(),
            drawn: Out::default(),
            phase: Out::default(),
            played_frames: Out::default(),
            played_camera: Out::default(),
            run_parallel: Out::default(),
            events: Out::default(),
            step_play: Out::default(),
            dump_play: Out::default(),
            next_frame: now,
            busy_until: now + SETTLE,
            in_flight: 0,
            rendering: None,
            quitting: false,
            play: PlayPhase::Off,
            stepping: false,
            stop_back: false,
            held: Vec::new(),
        }
    }

    fn wait(&self, io: &Io) -> Waited {
        let now = Instant::now();
        let timeout = match (self.rendering, self.play) {
            (Some(asked), _) => Some((asked + RENDER_TIMEOUT).saturating_duration_since(now)),
            // A phase moves on by itself: a step at once.
            (None, PlayPhase::Starting | PlayPhase::Handing | PlayPhase::StopAsked | PlayPhase::Stopped) => {
                Some(Duration::ZERO)
            }
            (None, PlayPhase::Stopping) if self.stop_back => Some(Duration::ZERO),
            (None, _) if self.in_flight < IN_FLIGHT && !self.quitting => Some(self.next_frame.saturating_duration_since(now)),
            (None, _) => None, // nothing to do until something comes
        };
        io.wait_any(&[self.commands.into(), self.frames.into(), self.unsent.into(), self.played.into()], timeout)
    }
}

#[okami_block::block]
impl Block for AwaitEditor {
    fn process(&mut self, io: &Io) {
        *io.write(self.frame_due) = false;
        *io.write(self.step_play) = false;
        *io.write(self.dump_play) = false;
        io.write(self.received).clear(); // read by many, taken by none
        if self.pace == Pace::Live && self.wait(io) == Waited::Interrupted {
            return; // shutting down
        }
        if self.pace == Pace::ByHand
            && self.play == PlayPhase::Stopping
            && !self.stop_back
            && io.wait(self.played, Some(STOP_POLL)) == Waited::Interrupted
        {
            return;
        }
        let mut played: Vec<PlayFrame> = io.receive(self.played).collect();
        if !played.is_empty() {
            self.stepping = false;
        }
        self.stop_back |= played.iter().any(|frame| frame.stopped);
        let now = Instant::now();
        let mut events = io.write(self.events);
        for dump in played.iter_mut().filter_map(|frame| frame.dump.take()) {
            events.push(SceneEvent::Dumped { text: dump.text, warnings: dump.warnings });
        }
        // A phase lasts one step, but for playing and stopping.
        self.play = match self.play {
            PlayPhase::Starting => PlayPhase::Handing,
            PlayPhase::Handing => PlayPhase::On,
            PlayPhase::StopAsked => PlayPhase::Stopping,
            PlayPhase::Stopping if std::mem::take(&mut self.stop_back) => PlayPhase::Stopped,
            PlayPhase::Stopped => PlayPhase::Off,
            phase => phase,
        };
        {
            let mut received = io.write(self.received);
            if !self.play.away() {
                received.append(&mut self.held);
            }
            for command in io.receive(self.commands) {
                match command {
                    SceneCommand::Frame => self.in_flight = self.in_flight.saturating_sub(1),
                    SceneCommand::Quit => {
                        self.quitting = true;
                        self.quit.store(true, Ordering::SeqCst);
                    }
                    SceneCommand::Unknown => {}
                    SceneCommand::Dump => match self.play {
                        // The play's world, as its next step begins.
                        PlayPhase::On => *io.write(self.dump_play) = true,
                        // Stopping: after, the scene made again.
                        phase if phase.away() => self.held.push(SceneCommand::Dump),
                        // Begin runs alone: the world is still.
                        _ => {
                            let dump = okami_sim::play::dump_scene(&self.ecs.world());
                            events.push(SceneEvent::Dumped { text: dump.text, warnings: dump.warnings });
                        }
                    },
                    SceneCommand::Play { on: true } => {
                        self.busy_until = now + SETTLE;
                        if self.play != PlayPhase::Off {
                            continue;
                        }
                        if self.can_play {
                            self.play = PlayPhase::Starting;
                            events.push(SceneEvent::Playing { on: true });
                        } else {
                            events.push(SceneEvent::Error { message: "can't play: this program has no game to play".into() });
                            events.push(SceneEvent::Playing { on: false });
                        }
                    }
                    SceneCommand::Play { on: false } => {
                        self.busy_until = now + SETTLE;
                        if self.play == PlayPhase::On {
                            self.play = PlayPhase::StopAsked;
                        }
                    }
                    // What Begin's blocks take, during Play too.
                    command @ (SceneCommand::Pointer(_)
                    | SceneCommand::Key { .. }
                    | SceneCommand::Through { .. }
                    | SceneCommand::Resize { .. }
                    | SceneCommand::Visualizers { .. }
                    | SceneCommand::Config { .. }) => {
                        self.busy_until = now + SETTLE;
                        received.push(command);
                    }
                    command if self.play.away() => self.held.push(command),
                    command => {
                        self.busy_until = now + SETTLE;
                        received.push(command);
                    }
                }
            }
        }
        *io.write(self.played_camera) = played.iter().rev().find_map(|frame| frame.scene_camera);
        io.write(self.played_frames).extend(played);
        if self.play == PlayPhase::Stopped {
            // The world is the editor's again: its blocks see it whole.
            self.ecs.world_mut().restart_changes();
            self.stepping = false;
            events.push(SceneEvent::Playing { on: false });
        }
        *io.write(self.phase) = self.play;
        *io.write(self.run_parallel) = !self.play.away();

        for () in io.receive(self.unsent) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        for frame in io.receive(self.frames) {
            // Only the answer to the frame asked for.
            if self.rendering.take().is_some() || self.pace == Pace::ByHand {
                self.in_flight += 1;
                *io.write(self.drawn) = Some(frame);
            }
        }
        let due = match self.pace {
            Pace::ByHand => io.take(self.ask_frame),
            Pace::Live => {
                if self.rendering.is_some_and(|asked| now >= asked + RENDER_TIMEOUT) {
                    self.rendering = None;
                }
                let due =
                    self.rendering.is_none() && self.in_flight < IN_FLIGHT && !self.quitting && now >= self.next_frame;
                if due {
                    self.rendering = Some(now);
                    let fast = now < self.busy_until || self.play.playing();
                    let period = if fast { Duration::from_secs_f64(1.0 / FPS) } else { IDLE };
                    // A frame behind: from now, not a burst.
                    self.next_frame = (self.next_frame + period).max(now);
                }
                due
            }
        };
        *io.write(self.frame_due) = due;
        // A step of the play with each frame, one at a time.
        let step = self.play == PlayPhase::On && due && !self.stepping;
        *io.write(self.step_play) = step;
        self.stepping |= step;
    }
}
