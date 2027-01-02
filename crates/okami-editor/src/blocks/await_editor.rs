//! [`AwaitEditor`]: the editor workstream's Begin.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use okami_block::{Block, In, Inbox, Io, Out, Ports, RUN_PARALLEL, Waited};
use okami_ecs::Ecs;
use okami_protocol::scene::{Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_sim::play::{PLAYED, PlayFrame};

use super::{
    BEGIN_EVENTS, COMMANDS, DRAWN_FRAME, DUMP_PLAY, FRAME_DUE, FRAME_TABS, MADE_AGAIN, MadeAgain, PANES, PaneRouter, Panes, PLAY_PHASE, PLAYED_CAMERA, PLAYED_FRAMES, Play, PlayPhase,
    STEP_PLAY, tab_of_target,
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
/// How often a stroke on its way back is looked for, while commands wait for it.
const STROKE_POLL: Duration = Duration::from_millis(50);
const IDLE: Duration = Duration::from_millis(500);
/// A frame that hasn't come back by then won't (it couldn't be read):
/// ask for the next.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);
/// By hand, waiting for the stop's step: this long a step.
const STOP_POLL: Duration = Duration::from_millis(20);
/// By hand, waiting for a step asked of the play to come back, at most.
const STEP_TIMEOUT: Duration = Duration::from_secs(2);

/// How the editor is stepped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// By its own thread: it sleeps until there's something to do.
    Live,
    /// By hand (tests): a frame is due when asked
    /// ([`AwaitEditor::ask_frame`]); it waits for nothing but the play: the
    /// step after one that stepped it waits until that has come back, so
    /// the world is still when whoever steps by hand reads it.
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
///
/// **Tabs.** Every command names its tab ([`TabCommand`]). Each tab is
/// paced on its own ([`TabPace`]: busy after its changes, while brushes still make things, and while its
/// picture changes by itself (particles, materials reading the time: what
/// the renderer says with it) or its view flies, idle every [`IDLE`], at most [`IN_FLIGHT`] frames not yet shown, none while
/// hidden); a render step is due when any tab's frame is, and draws the
/// due tabs (their targets are drawn on demand: `publish frame` asks for
/// them), one a click picks in too, but only the due tabs' pictures go
/// on. A tab's `open` is passed on at once (Begin's `viewport size` makes
/// its picture, `tabs` its entity) and again with the tab's other commands
/// of that step on the next, once its entity is in the world. ▶ plays
/// the tab that sent it, one tab at a time.
///
/// **Strokes.** What edits, undoes or saves a scene waits while a stroke
/// sculpting its terrain is on its way back from the renderer (one still
/// pulled is let go): it's an edit of the scene's before them.
///
/// **Panes.** How each tab's scene is shown (`view`) is kept here, and said
/// every step ([`PANES`]); the tab that plays is in one free view. Split into
/// four, the pointer's place is its pane's ([`PaneRouter`]). In another pane
/// than the last, the tab's view moves there first: that command, and the
/// tab's after it, wait for the next step, which comes at once.
#[derive(Ports)]
pub struct AwaitEditor {
    quit: Arc<AtomicBool>,
    pace: Pace,
    ecs: Ecs,
    can_play: bool,
    /// From the link (its `ParseCommands`).
    #[inbox]
    pub commands: Inbox<TabCommand>,
    /// From the render workstream (its `Readback`'s `views`: each drawn
    /// target's picture, named `tab:<id>`).
    #[inbox]
    pub frames: Inbox<Vec<Image>>,
    /// From the encoder: frames it couldn't encode (as good as shown),
    /// by their tab.
    #[inbox]
    pub unsent: Inbox<Option<String>>,
    /// The play's steps.
    #[inbox(provides = PLAYED)]
    pub played: Inbox<PlayFrame>,
    /// What generators made again from the scenes being edited.
    #[inbox]
    pub generated: Inbox<MadeAgain>,
    /// By hand ([`Pace::ByHand`]): ask for a frame this step.
    #[input(take)]
    pub ask_frame: In<bool>,
    #[output(provides = COMMANDS)]
    pub received: Out<Vec<TabCommand>>,
    /// (Kept for once the play's over, while the world is its.)
    #[output(provides = MADE_AGAIN)]
    pub made_again: Out<Vec<MadeAgain>>,
    #[output(provides = FRAME_DUE)]
    pub frame_due: Out<bool>,
    #[output(provides = FRAME_TABS)]
    pub frame_tabs: Out<Vec<String>>,
    /// Each tab's view.
    #[output(provides = PANES)]
    pub panes_out: Out<HashMap<String, Panes>>,
    #[output(provides = DRAWN_FRAME)]
    pub drawn: Out<Vec<Image>>,
    #[output(provides = PLAY_PHASE)]
    pub phase: Out<Play>,
    #[output(provides = PLAYED_FRAMES)]
    pub played_frames: Out<Vec<PlayFrame>>,
    /// The scene's camera, if the play's steps this step said where it is.
    #[output(provides = PLAYED_CAMERA)]
    pub played_camera: Out<Option<okami_visual::PlacedCamera>>,
    /// Whether this step's Parallel phase runs: not while the world is the play's.
    #[output(initial = true, provides = RUN_PARALLEL)]
    pub run_parallel: Out<bool>,
    #[output(provides = BEGIN_EVENTS)]
    pub events: Out<Vec<TabEvent>>,
    /// Ask the play for a step this step.
    #[output(provides = STEP_PLAY)]
    pub step_play: Out<bool>,
    /// Ask the play for a dump of its world this step.
    #[output(provides = DUMP_PLAY)]
    pub dump_play: Out<bool>,
    /// Each open tab's pacing, by its id.
    tabs: HashMap<String, TabPace>,
    /// Each open tab's view, by its id.
    panes: HashMap<String, PaneRouter>,
    /// Some of `next` waits for a tab's view to have moved to another pane:
    /// the step for it at once.
    crossing: bool,
    /// The tabs whose frames the render step being drawn is for.
    asked: HashSet<String>,
    /// When the frame being drawn was asked for, if one is.
    rendering: Option<Instant>,
    quitting: bool,
    play: PlayPhase,
    /// The tab that plays.
    playing: Option<String>,
    /// Commands for tabs opened last step, for this one (their entities
    /// are in the world now).
    next: Vec<TabCommand>,
    /// Commands that wait for a stroke to be in the scene.
    waiting: Vec<TabCommand>,
    /// A step asked of the play, not back yet: the next waits.
    stepping: bool,
    /// The stop's step has come back: the world is the editor's again.
    stop_back: bool,
    /// Commands for the Parallel phase that came while it was skipped.
    held: Vec<TabCommand>,
    /// What generators made while it was.
    held_made: Vec<MadeAgain>,
}

/// A tab's pacing.
#[derive(Debug, Clone, Copy)]
pub struct TabPace {
    next_frame: Instant,
    busy_until: Instant,
    /// Frames sent to be shown, not yet shown.
    in_flight: u32,
    /// Shown in VS Code (a hidden tab's frames aren't drawn).
    visible: bool,
    /// Its picture changes by itself (particles, materials reading the
    /// time): drawn on.
    animated: bool,
    /// Its view flies somewhere (a key held says nothing more until it's
    /// let go): drawn on.
    flying: bool,
    /// A terrain's brush is pulled there, or held still, which says nothing either.
    sculpting: bool,
    /// Whether its entity is in the world yet.
    spawn: Spawn,
}

/// A tab's entity: made by `tabs` in a step whose Parallel phase runs
/// (not during Play), there from the next. Until then its commands wait
/// (but for its picture's: `open`, `resize`, `frame`, `close`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spawn {
    /// Not asked yet (opened during Play).
    No,
    /// Its `open` went to the Parallel phase this step.
    Asked,
    /// In the world.
    Yes,
}

impl TabPace {
    fn new(now: Instant) -> Self {
        Self { next_frame: now, busy_until: now + SETTLE, in_flight: 0, visible: true, animated: false, flying: false, sculpting: false, spawn: Spawn::No }
    }

    /// Whether its next frame may be asked for at `now`.
    fn due(&self, now: Instant) -> bool {
        self.visible && self.in_flight < IN_FLIGHT && now >= self.next_frame
    }

    /// When it could next want a frame, if it can.
    fn wants(&self) -> Option<Instant> {
        (self.visible && self.in_flight < IN_FLIGHT).then_some(self.next_frame)
    }
}

impl AwaitEditor {
    /// `quit`: set when the scene editor says `quit` (or stdin closes).
    /// `ecs`: the world, whose changes start again when the play gives it
    /// back. `can_play`: there's a play workstream to start. `open`: a
    /// scene to open in the default tab (`""`) first (`OKAMI_EDITOR`'s).
    pub fn new(quit: Arc<AtomicBool>, pace: Pace, ecs: Ecs, can_play: bool, open: Option<String>) -> Self {
        let commands = Inbox::default();
        Self {
            quit,
            pace,
            ecs,
            can_play,
            commands,
            frames: Inbox::default(),
            unsent: Inbox::default(),
            played: Inbox::default(),
            generated: Inbox::default(),
            ask_frame: In::default(),
            received: Out::default(),
            made_again: Out::default(),
            frame_due: Out::default(),
            frame_tabs: Out::default(),
            panes_out: Out::default(),
            drawn: Out::default(),
            phase: Out::default(),
            played_frames: Out::default(),
            played_camera: Out::default(),
            run_parallel: Out::default(),
            events: Out::default(),
            step_play: Out::default(),
            dump_play: Out::default(),
            tabs: HashMap::new(),
            panes: HashMap::new(),
            crossing: false,
            asked: HashSet::new(),
            rendering: None,
            quitting: false,
            play: PlayPhase::Off,
            playing: None,
            next: open.into_iter().map(|path| TabCommand::default_tab(SceneCommand::Open { path: Some(path) })).collect(),
            waiting: Vec::new(),
            stepping: false,
            stop_back: false,
            held: Vec::new(),
            held_made: Vec::new(),
        }
    }

    /// Whether the render step for a frame may be asked for at `now`.
    fn frame_wanted(&self, now: Instant) -> bool {
        self.rendering.is_none() && !self.quitting && self.tabs.values().any(|tab| tab.due(now))
    }

    fn wait(&self, io: &Io) -> Waited {
        let now = Instant::now();
        let timeout = match (self.rendering, self.play) {
            _ if self.crossing => Some(Duration::ZERO),
            (Some(asked), _) => Some((asked + RENDER_TIMEOUT).saturating_duration_since(now)),
            // A phase moves on by itself: a step at once.
            (None, PlayPhase::Starting | PlayPhase::Handing | PlayPhase::StopAsked | PlayPhase::Stopped) => {
                Some(Duration::ZERO)
            }
            (None, PlayPhase::Stopping) if self.stop_back => Some(Duration::ZERO),
            // A tab's entity asked for: the step that sees it at once.
            (None, _) if self.tabs.values().any(|pace| pace.spawn == Spawn::Asked) => Some(Duration::ZERO),
            (None, _) if !self.quitting => self.tabs.values().filter_map(TabPace::wants).min().map(|at| at.saturating_duration_since(now)),
            (None, _) => None, // nothing to do until something comes
        };
        // (A hidden tab draws no frame that would bring its stroke back.)
        let timeout = if self.waiting.is_empty() { timeout } else { Some(timeout.map_or(STROKE_POLL, |t| t.min(STROKE_POLL))) };
        io.wait_any(&[self.commands.into(), self.frames.into(), self.unsent.into(), self.played.into(), self.generated.into()], timeout)
    }
}

/// Whether `command` is about the scene as it is once a stroke is in it.
///
/// While one is still `pulled`, a save or a backup is of the scene without it: VS Code asks
/// for them by itself, a second after the edit before (the stroke, an edit too, is in the
/// next). They don't end it under the hand.
fn waits_for_a_stroke(command: &SceneCommand, pulled: bool) -> bool {
    !(pulled && matches!(command, SceneCommand::Save { .. } | SceneCommand::Backup { .. }))
        && matches!(
        command,
        SceneCommand::Edit { .. }
            | SceneCommand::Paste { .. }
            | SceneCommand::Undo
            | SceneCommand::Redo
            | SceneCommand::Save { .. }
            | SceneCommand::Backup { .. }
            | SceneCommand::Reload
            | SceneCommand::LoadFile { .. }
            | SceneCommand::Play { on: true }
    )
}

#[okami_block::block]
impl Block for AwaitEditor {
    fn process(&mut self, io: &Io) {
        *io.write(self.frame_due) = false;
        *io.write(self.step_play) = false;
        *io.write(self.dump_play) = false;
        io.write(self.received).clear(); // read by many, taken by none
        io.write(self.drawn).clear();
        io.write(self.made_again).clear();
        if self.pace == Pace::Live && self.wait(io) == Waited::Interrupted {
            return; // shutting down
        }
        if self.pace == Pace::ByHand
            && self.stepping
            && io.wait(self.played, Some(STEP_TIMEOUT)) == Waited::Interrupted
        {
            return;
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
        let mut events: Vec<TabEvent> = Vec::new();
        // The played tab's.
        let played_tab = self.playing.clone().unwrap_or_default();
        for dump in played.iter_mut().filter_map(|frame| frame.dump.take()) {
            events.push(TabEvent::new(played_tab.clone(), SceneEvent::Dumped { text: dump.text, warnings: dump.warnings }));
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
            // Tabs whose entity was asked for last step have it now: their
            // waiting commands (their `open` again, for `apply edits`) go on.
            if !self.play.away() {
                for pace in self.tabs.values_mut().filter(|pace| pace.spawn == Spawn::Asked) {
                    pace.spawn = Spawn::Yes;
                }
            }
            let mut incoming: Vec<TabCommand> = std::mem::take(&mut self.waiting);
            incoming.append(&mut self.next);
            // Strokes on a terrain: whether each is still being pulled.
            let sculpting: HashMap<String, bool> = if self.play.away() {
                HashMap::new()
            } else {
                let world = self.ecs.world();
                let tabs = world.storage::<super::EditorTab>();
                let tabs = tabs.iter().flat_map(|tabs| tabs.iter());
                let strokes = tabs.filter_map(|(tab, super::EditorTab { id })| Some((id, world.get::<super::SculptState>(tab)?)));
                strokes.filter(|(_, s)| s.is_busy()).map(|(id, s)| (id.clone(), s.is_pulled())).collect()
            };
            // (One held still goes on, with nothing said.)
            for (tab, pace) in &mut self.tabs {
                pace.sculpting = sculpting.contains_key(tab);
            }
            // (Many trees are made a few a step: no frames, no steps.)
            if !self.play.away() && okami_sim::brush::is_making(&self.ecs.world()) {
                self.tabs.values_mut().for_each(|pace| pace.busy_until = now + SETTLE);
            }
            incoming.extend(io.receive(self.commands));
            // The tabs whose view moved to another pane: the rest is for the next step.
            let mut crossed: HashSet<String> = HashSet::new();
            for TabCommand { tab, mut command } in incoming {
                let global = matches!(
                    command,
                    SceneCommand::Quit | SceneCommand::Unknown | SceneCommand::Preview { .. } | SceneCommand::Config { .. } | SceneCommand::Visualizers { .. }
                );
                if !global && crossed.contains(&tab) {
                    self.next.push(TabCommand { tab, command });
                    continue;
                }
                if let Some(&pulled) = sculpting.get(&tab) && waits_for_a_stroke(&command, pulled) {
                    let (kind, button) = (PointerKind::Leave, PointerButton::default());
                    let pointer = Pointer { kind, x: 0.0, y: 0.0, button, shift: false, ctrl: false, space: false, alt: false, delta: 0.0 };
                    received.push(TabCommand { tab: tab.clone(), command: SceneCommand::Pointer(pointer) });
                    self.waiting.push(TabCommand { tab, command });
                    continue;
                }
                if let SceneCommand::Resize { width, height } = command {
                    self.panes.entry(tab.clone()).or_default().size = (width.clamp(1, crate::MAX_SIZE), height.clamp(1, crate::MAX_SIZE));
                }
                let spawn = self.tabs.get(&tab).map(|pace| pace.spawn);
                if !global && spawn != Some(Spawn::Yes) {
                    match command {
                        // Its picture now; its entity once a Parallel phase runs.
                        SceneCommand::Open { path } => {
                            let away = self.play.away();
                            let pace = self.tabs.entry(tab.clone()).or_insert_with(|| TabPace::new(now));
                            let command = TabCommand { tab, command: SceneCommand::Open { path } };
                            if pace.spawn == Spawn::No && !away {
                                pace.spawn = Spawn::Asked;
                            }
                            received.push(command.clone());
                            self.next.push(command);
                        }
                        SceneCommand::Close => {
                            self.tabs.remove(&tab);
                            self.panes.remove(&tab);
                            self.asked.remove(&tab);
                            self.next.retain(|c| c.tab != tab);
                            received.push(TabCommand { tab, command: SceneCommand::Close });
                        }
                        SceneCommand::Frame => {
                            if let Some(pace) = self.tabs.get_mut(&tab) {
                                pace.in_flight = pace.in_flight.saturating_sub(1);
                            }
                        }
                        command @ SceneCommand::Resize { .. } => received.push(TabCommand { tab, command }),
                        // Waits for its entity (none for a tab never opened).
                        command if spawn.is_some() => self.next.push(TabCommand { tab, command }),
                        _ => {}
                    }
                    continue;
                }
                let busy = |tabs: &mut HashMap<String, TabPace>, tab: &str| {
                    if let Some(pace) = tabs.get_mut(tab) {
                        pace.busy_until = now + SETTLE;
                    }
                };
                // The played tab's picture is one view.
                let played = self.play != PlayPhase::Off && self.playing.as_deref() == Some(&tab);
                if let Some(panes) = self.panes.get_mut(&tab).filter(|_| !played)
                    && !panes.route(&mut command)
                {
                    crossed.insert(tab.clone());
                    self.next.push(TabCommand { tab, command });
                    continue;
                }
                match command {
                    SceneCommand::View { side, split, wireframe } => {
                        busy(&mut self.tabs, &tab);
                        if self.panes.entry(tab.clone()).or_default().look(side, split, wireframe) {
                            crossed.insert(tab);
                        }
                    }
                    SceneCommand::Frame => {
                        if let Some(pace) = self.tabs.get_mut(&tab) {
                            pace.in_flight = pace.in_flight.saturating_sub(1);
                        }
                    }
                    SceneCommand::Quit => {
                        self.quitting = true;
                        self.quit.store(true, Ordering::SeqCst);
                    }
                    // (The link mails a preview's to the previews.)
                    SceneCommand::Unknown | SceneCommand::Preview { .. } => {}
                    SceneCommand::Open { path } => {
                        let command = TabCommand { tab: tab.clone(), command: SceneCommand::Open { path } };
                        if self.play.away() {
                            self.held.push(command);
                        } else {
                            busy(&mut self.tabs, &tab);
                            received.push(command);
                        }
                    }
                    SceneCommand::Close => {
                        self.tabs.remove(&tab);
                        self.panes.remove(&tab);
                        self.asked.remove(&tab);
                        if self.playing.as_deref() == Some(&tab) && self.play == PlayPhase::On {
                            self.play = PlayPhase::StopAsked;
                        }
                        // Its picture now; its entity and scene once the
                        // world is the editor's again.
                        let command = TabCommand { tab, command: SceneCommand::Close };
                        if self.play.away() {
                            self.held.push(command.clone());
                        }
                        received.push(command);
                    }
                    SceneCommand::Visible { on } => {
                        if let Some(pace) = self.tabs.get_mut(&tab) {
                            pace.visible = on;
                            pace.flying &= on;
                            pace.busy_until = now + SETTLE;
                            pace.next_frame = now;
                        }
                        // `apply edits` disables its scene: not while played.
                        let command = TabCommand { tab, command: SceneCommand::Visible { on } };
                        match self.play.away() {
                            true => self.held.push(command),
                            false => received.push(command),
                        }
                    }
                    SceneCommand::Dump => match self.play {
                        // The played world, as its next step begins.
                        PlayPhase::On if self.playing.as_deref() == Some(&tab) => *io.write(self.dump_play) = true,
                        // Another tab's, or stopping: once the world is
                        // the editor's again (the edited scene back).
                        phase if phase.away() => self.held.push(TabCommand { tab, command: SceneCommand::Dump }),
                        // Begin runs alone: the world is still. The tab's
                        // scene (none yet: nothing).
                        _ => {
                            let world = self.ecs.world();
                            let dump = match super::tab_scene(&world, &tab) {
                                Some(root) => okami_sim::play::dump_scene(&world, Some(root)),
                                None => okami_ecs::Dump::default(),
                            };
                            events.push(TabEvent::new(tab, SceneEvent::Dumped { text: dump.text, warnings: dump.warnings }));
                        }
                    },
                    SceneCommand::Play { on: true } => {
                        busy(&mut self.tabs, &tab);
                        if self.play != PlayPhase::Off {
                            // One tab plays at a time: said, not silently refused.
                            if self.playing.as_deref() != Some(&tab) {
                                let message = "another scene is playing: stop it first".into();
                                events.push(TabEvent::new(tab, SceneEvent::Error { message }));
                            }
                            continue;
                        }
                        if self.can_play {
                            if let Some(pace) = self.tabs.get_mut(&tab) {
                                pace.flying = false;
                            }
                            self.play = PlayPhase::Starting;
                            self.playing = Some(tab.clone());
                            events.push(TabEvent::new(tab, SceneEvent::Playing { on: true }));
                        } else {
                            let message = "can't play: this program has no game to play".into();
                            events.push(TabEvent::new(tab.clone(), SceneEvent::Error { message }));
                            events.push(TabEvent::new(tab, SceneEvent::Playing { on: false }));
                        }
                    }
                    SceneCommand::Play { on: false } => {
                        busy(&mut self.tabs, &tab);
                        if self.play == PlayPhase::On && self.playing.as_deref() == Some(&tab) {
                            self.play = PlayPhase::StopAsked;
                        }
                    }
                    // (Not held during Play: it'd fly off once that's over.)
                    SceneCommand::Fly(_) if self.play.away() => {}
                    SceneCommand::Fly(flight) => {
                        busy(&mut self.tabs, &tab);
                        if let Some(pace) = self.tabs.get_mut(&tab) {
                            pace.flying = flight.moves();
                        }
                        received.push(TabCommand { tab, command: SceneCommand::Fly(flight) });
                    }
                    // What Begin's blocks take, during Play too.
                    command @ (SceneCommand::Pointer(_)
                    | SceneCommand::Key { .. }
                    | SceneCommand::Motion { .. }
                    | SceneCommand::Through { .. }
                    | SceneCommand::Resize { .. }) => {
                        busy(&mut self.tabs, &tab);
                        received.push(TabCommand { tab, command });
                    }
                    // Every tab's.
                    command @ (SceneCommand::Visualizers { .. } | SceneCommand::Config { .. }) => {
                        for pace in self.tabs.values_mut() {
                            pace.busy_until = now + SETTLE;
                        }
                        received.push(TabCommand { tab, command });
                    }
                    command if self.play.away() => self.held.push(TabCommand { tab, command }),
                    command => {
                        busy(&mut self.tabs, &tab);
                        received.push(TabCommand { tab, command });
                    }
                }
            }
            self.crossing = !crossed.is_empty();
        }
        for made in io.receive(self.generated) {
            self.held_made.push(made);
            self.tabs.values_mut().for_each(|pace| pace.busy_until = now + SETTLE);
        }
        if !self.play.away() {
            io.write(self.made_again).append(&mut self.held_made);
        }
        *io.write(self.played_camera) = played.iter().rev().find_map(|frame| frame.scene_camera);
        io.write(self.played_frames).extend(played);
        if self.play == PlayPhase::Stopped {
            // The world is the editor's again: its blocks see it whole,
            // every tab's scene.
            let mut world = self.ecs.world_mut();
            world.exclude_scenes([]);
            world.restart_changes();
            drop(world);
            self.stepping = false;
            if let Some(tab) = self.playing.clone() {
                events.push(TabEvent::new(tab, SceneEvent::Playing { on: false }));
            }
        }
        if self.play == PlayPhase::Off {
            self.playing = None;
        }
        {
            let playing = self.playing.as_deref();
            let panes = self.panes.iter().map(|(tab, panes)| {
                let now = panes.now();
                let one = Panes { wireframe: now.wireframe, ..Panes::default() };
                (tab.clone(), if playing == Some(tab) { one } else { now })
            });
            let mut out = io.write(self.panes_out);
            out.clear();
            out.extend(panes);
        }
        *io.write(self.phase) = Play { phase: self.play, tab: self.playing.clone() };
        *io.write(self.run_parallel) = !self.play.away();
        io.write(self.events).extend(events);

        for tab in io.receive(self.unsent) {
            let tab = tab.unwrap_or_default();
            if let Some(pace) = self.tabs.get_mut(&tab) {
                pace.in_flight = pace.in_flight.saturating_sub(1);
            }
        }
        for frames in io.receive(self.frames) {
            // Only the answer to the frame asked for, the due tabs'.
            let answer = self.rendering.take().is_some();
            // (A picture in panes comes in several, and is shown as one.)
            let mut counted: HashSet<String> = HashSet::new();
            for frame in frames {
                let Some(tab) = frame.target.as_deref().and_then(tab_of_target).map(str::to_owned) else { continue };
                let wanted = match self.pace {
                    Pace::ByHand => true,
                    Pace::Live => answer && self.asked.contains(&tab),
                };
                if let Some(pace) = self.tabs.get_mut(&tab).filter(|_| wanted) {
                    let first = counted.insert(tab);
                    pace.in_flight += u32::from(first);
                    if frame.animated && !pace.animated {
                        pace.next_frame = pace.next_frame.min(now);
                    }
                    pace.animated = frame.animated || !first && pace.animated;
                    io.write(self.drawn).push(frame);
                }
            }
        }
        let due = match self.pace {
            Pace::ByHand => io.take(self.ask_frame),
            Pace::Live => {
                if self.rendering.is_some_and(|asked| now >= asked + RENDER_TIMEOUT) {
                    self.rendering = None;
                }
                let due = self.frame_wanted(now);
                if due {
                    self.rendering = Some(now);
                    self.asked.clear();
                    for (tab, pace) in self.tabs.iter_mut().filter(|(_, pace)| pace.due(now)) {
                        let played = self.play.playing() && self.playing.as_ref() == Some(tab);
                        let fast = now < pace.busy_until || pace.animated || pace.flying || pace.sculpting || played;
                        let period = if fast { Duration::from_secs_f64(1.0 / FPS) } else { IDLE };
                        // A frame behind: from now, not a burst.
                        pace.next_frame = (pace.next_frame + period).max(now);
                        self.asked.insert(tab.clone());
                    }
                }
                due
            }
        };
        *io.write(self.frame_due) = due;
        {
            let mut tabs = io.write(self.frame_tabs);
            tabs.clear();
            if due {
                tabs.extend(match self.pace {
                    Pace::ByHand => self.tabs.keys().cloned().collect::<Vec<_>>(),
                    Pace::Live => self.asked.iter().cloned().collect(),
                });
            }
        }
        // A step of the play with each frame, one at a time.
        let step = self.play == PlayPhase::On && due && !self.stepping;
        *io.write(self.step_play) = step;
        self.stepping |= step;
    }
}
