//! The **vscode-link** workstream (owner, 2026-12-05: "move everything related
//! to networking into a networking workstream with blocks"): everything
//! the preview says to and hears from the outside, as blocks, so it shows
//! under VS Code's Workstreams. And the **stdin** workstream that feeds it
//! (owner, 2026-12-05: "everything else should be" part of the blocks
//! system).
//!
//! ```text
//!  vscode-link (Phased)
//!  ├── begin     AwaitMessages: waits for messages (one inbox), sorts them
//!  ├── parallel  HandleMessages
//!  │   ├── parse commands   ParseCommands: stdin's lines → commands, mailed to the program
//!  │   ├── describe engine  DescribeEngine: the engine's structure → lines, once asked
//!  │   └── write stdout     WriteStdout: events, errors and those lines → stdout
//!  └── end       Repeat
//!  stdin            ReadStdin: one line per step ──mail──▶ vscode-link
//! ```
//!
//! **VS Code's Workstreams view is fed through the same pipes** (owner,
//! 2026-12-05, over a socket of its own): the extension started this
//! process, so it writes `request_snapshot` to its stdin, and the link
//! answers on stdout with the inspection protocol's `hello` and
//! `snapshot` lines (okami-protocol's `ClientMessage`), among the events,
//! then a snapshot whenever the engine changes. Not asked (run by hand),
//! it writes none.
//!
//! Shared by the material preview and the scene editor's helper
//! (okami-editor): what each reads from stdin is its own [`Commands`] type;
//! what it writes goes through here as JSON lines already made
//! ([`VsCodeMail::event`]), so only the reader is generic.
//!
//! Everything comes in through **one inbox** ([`VsCodeMail`]), because a
//! block waits on one inbox at a time (`Io::wait`): lines read from stdin,
//! events to write (frames from the encoder, the preview's own), engine
//! snapshots to publish, and what VS Code said. Reading stdin or the VS
//! Code socket waits for the other end, and a step waiting there couldn't
//! be woken for anything else, so each is read by a workstream of its own
//! that mails here. Begin waits for mail with no time limit: the thread
//! sleeps until there's something to do.

use std::{
    io::{BufRead, Write},
    sync::{Arc, Mutex},
};

use okami_block::{
    Block, Child, Engine, EngineSnapshot, In, Inbox, Io, LinkError, Linker, MailReceiver, MailSender, Out, Outbox,
    Phased, Ports, Repeat, SHOULD_LOOP, Tag, Workstream, WorkstreamId, WorkstreamThread,
};
use okami_protocol::preview::TabPreview;
use okami_vscode::protocol::{ClientMessage, PROTOCOL_VERSION};
use serde::{Serialize, de::DeserializeOwned};

/// What a program reads from stdin: one JSON object per line.
pub trait Commands: DeserializeOwned + Clone + Send + std::fmt::Debug + 'static {
    /// What to do when stdin closes: stop.
    fn quit() -> Self;

    /// Itself, or the inspector's preview's command it wraps: mailed to the
    /// previews instead (their acknowledging each frame wakes nobody else).
    fn route(self) -> Result<Self, TabPreview> {
        Ok(self)
    }
}

impl Commands for okami_protocol::scene::SceneCommand {
    fn quit() -> Self {
        Self::Quit
    }
}

impl Commands for okami_protocol::scene::TabCommand {
    fn quit() -> Self {
        Self::default_tab(okami_protocol::scene::SceneCommand::Quit)
    }

    fn route(self) -> Result<Self, TabPreview> {
        match self.command {
            okami_protocol::scene::SceneCommand::Preview { command } => Err(TabPreview { tab: self.tab, command }),
            command => Ok(Self { tab: self.tab, command }),
        }
    }
}

/// What goes through the vscode-link workstream.
#[derive(Debug, Clone)]
pub enum VsCodeMail {
    /// A line read from stdin (a command, as JSON).
    Line(String),
    /// Stdin closed: the inspector is gone.
    Closed,
    /// A line to write to stdout: an event, as JSON ([`VsCodeMail::event`]).
    Send(String),
    /// The engine's structure, for VS Code (written once it has asked).
    Publish(Arc<EngineSnapshot>),
}

impl VsCodeMail {
    /// `event` (one of the program's events), to be written as a line.
    pub fn event(event: &impl Serialize) -> Self {
        match serde_json::to_string(event) {
            Ok(line) => Self::Send(line),
            Err(err) => Self::error(format!("an event that can't be written: {err}")),
        }
    }

    /// An `error` event: `{"type":"error","message":...}`, which every
    /// program's events have.
    pub fn error(message: impl Into<String>) -> Self {
        Self::event(&ErrorEvent { message: message.into() })
    }
}

/// `{"type":"error","message":...}` (a struct, not `json!`, so `type`
/// comes first, as in the programs' own events).
#[derive(Serialize)]
#[serde(tag = "type", rename = "error")]
struct ErrorEvent {
    message: String,
}

const LINES: Tag<Vec<String>> = Tag::named("okami_preview::lines");
const CLOSED: Tag<bool> = Tag::named("okami_preview::stdin_closed");
const EVENTS: Tag<Vec<String>> = Tag::named("okami_preview::events");
const SNAPSHOT: Tag<Option<Arc<EngineSnapshot>>> = Tag::named("okami_preview::snapshot");

/// The preview's mail room: sleeps until something comes in (a line from
/// the extension on stdin, an event to send back, a snapshot of the
/// preview's engine), then sorts it for
/// the blocks that handle each kind.
///
/// The `vscode-link` workstream's Begin phase. Everything reaches it through
/// its one `messages` inbox, so a single wait covers them all.
#[derive(Ports, Default)]
pub struct AwaitMessages {
    #[inbox]
    pub messages: Inbox<VsCodeMail>,
    /// Lines read from stdin this step.
    #[output(provides = LINES)]
    pub received_lines: Out<Vec<String>>,
    /// Once stdin has closed (and from then on).
    #[output(provides = CLOSED)]
    pub stdin_closed: Out<bool>,
    /// Events to write (already JSON lines).
    #[output(provides = EVENTS)]
    pub lines_to_write: Out<Vec<String>>,
    /// The newest snapshot this step, if one came.
    #[output(provides = SNAPSHOT)]
    pub newest_snapshot: Out<Option<Arc<EngineSnapshot>>>,
}

#[okami_block::block]
impl Block for AwaitMessages {
    fn process(&mut self, io: &Io) {
        if io.wait(self.messages, None) == okami_block::Waited::Interrupted {
            return;
        }
        // The readers take what they read: these start empty.
        let (mut lines, mut events) = (io.write(self.received_lines), io.write(self.lines_to_write));
        for mail in io.receive(self.messages) {
            match mail {
                VsCodeMail::Line(line) => lines.push(line),
                VsCodeMail::Closed => *io.write(self.stdin_closed) = true,
                VsCodeMail::Send(event) => events.push(event),
                VsCodeMail::Publish(snapshot) => *io.write(self.newest_snapshot) = Some(snapshot),
            }
        }
    }
}

/// Understands what the editor asks the program to do (the material
/// preview: show a material, change a parameter, quit, …).
///
/// Stdin's lines, read as `C`s and mailed to the program; a line it can't
/// read is said as an error. Stdin closed: [`Commands::quit`]. VS Code's
/// `request_snapshot` isn't a command: it goes to [`DescribeEngine`].

#[derive(Ports)]
pub struct ParseCommands<C: Commands> {
    #[input(take, requests = LINES)]
    pub received_lines: In<Vec<String>>,
    #[input(requests = CLOSED)]
    pub stdin_closed: In<bool>,
    #[outbox]
    pub commands: Outbox<C>,
    /// The inspector's previews' ([`Commands::route`]).
    #[outbox]
    pub previews: Outbox<TabPreview>,
    /// Lines it couldn't read, said (by [`WriteStdout`]).
    #[output]
    pub error_lines: Out<Vec<String>>,
    /// VS Code asked for the engine's structure this step.
    #[output]
    pub snapshot_requested: Out<bool>,
    /// Whether `Quit` was sent.
    quit: bool,
}

impl<C: Commands> Default for ParseCommands<C> {
    fn default() -> Self {
        Self {
            received_lines: In::default(),
            stdin_closed: In::default(),
            commands: Outbox::default(),
            previews: Outbox::default(),
            error_lines: Out::default(),
            snapshot_requested: Out::default(),
            quit: false,
        }
    }
}

#[okami_block::block]
impl<C: Commands> Block for ParseCommands<C> {
    fn process(&mut self, io: &Io) {
        let mut errors = io.write(self.error_lines);
        errors.clear();
        let mut asked = io.write(self.snapshot_requested);
        *asked = false;
        for line in io.take(self.received_lines) {
            if line.trim().is_empty() {
                continue;
            }
            if is_request_snapshot(&line) {
                *asked = true;
                continue;
            }
            match serde_json::from_str::<C>(&line) {
                Ok(command) => match command.route() {
                    Ok(command) => io.send(self.commands, command),
                    Err(preview) => io.send(self.previews, preview),
                },
                Err(err) => {
                    if let VsCodeMail::Send(line) = VsCodeMail::error(format!("a command that can't be read: {err}")) {
                        errors.push(line);
                    }
                }
            }
        }
        if *io.read(self.stdin_closed) && !self.quit {
            self.quit = true;
            io.send(self.commands, C::quit());
        }
    }
}

/// Whether `line` is the inspection protocol's `request_snapshot`.
fn is_request_snapshot(line: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Typed<'a> {
        #[serde(rename = "type", borrow)]
        kind: std::borrow::Cow<'a, str>,
    }
    serde_json::from_str::<Typed>(line).is_ok_and(|typed| typed.kind == "request_snapshot")
}

/// Tells VS Code what this program's engine looks like, for its
/// Workstreams view: the inspection protocol's `hello`, then `snapshot`s,
/// as lines among the events ([`WriteStdout`] writes them).
///
/// Quiet until VS Code first asks (`request_snapshot` on stdin, which the
/// extension writes when it starts the program), so a program run by hand
/// prints no snapshots. Then: the newest snapshot whenever a new one comes
/// and whenever asked again.
#[derive(Ports)]
pub struct DescribeEngine {
    /// The name VS Code shows.
    app: String,
    /// The newest snapshot, as a line.
    newest: Option<String>,
    /// Asked once: `hello` said.
    asked_once: bool,
    #[input(take, requests = SNAPSHOT)]
    pub newest_snapshot: In<Option<Arc<EngineSnapshot>>>,
    /// From [`ParseCommands`] (linked by [`HandleMessages`]).
    #[input]
    pub snapshot_requested: In<bool>,
    /// `hello` and `snapshot` lines, for [`WriteStdout`].
    #[output]
    pub protocol_lines: Out<Vec<String>>,
}

impl DescribeEngine {
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            newest: None,
            asked_once: false,
            newest_snapshot: In::default(),
            snapshot_requested: In::default(),
            protocol_lines: Out::default(),
        }
    }
}

#[okami_block::block]
impl Block for DescribeEngine {
    fn process(&mut self, io: &Io) {
        let mut lines = io.write(self.protocol_lines);
        lines.clear();
        let mut send_newest = false;
        if let Some(snapshot) = io.take(self.newest_snapshot) {
            self.newest = serde_json::to_string(&ClientMessage::Snapshot { engine: okami_vscode::graph(&snapshot) }).ok();
            send_newest = self.asked_once;
        }
        if *io.read(self.snapshot_requested) {
            if !self.asked_once {
                self.asked_once = true;
                let hello =
                    ClientMessage::Hello { protocol: PROTOCOL_VERSION, app: self.app.clone(), pid: std::process::id() };
                lines.extend(serde_json::to_string(&hello).ok());
            }
            send_newest = true;
        }
        if send_newest && let Some(newest) = &self.newest {
            lines.push(newest.clone());
        }
    }
}

/// Answers the editor: rendered frames, errors and status, as JSON lines
/// on stdout (or the writer it's given), which the extension reads.
#[derive(Ports)]
pub struct WriteStdout {
    out: Box<dyn Write + Send>,
    /// Events from the program and its encoder.
    #[input(take, requests = EVENTS)]
    pub lines_to_write: In<Vec<String>>,
    /// [`ParseCommands`]' errors (linked by [`HandleMessages`]).
    #[input(take)]
    pub error_lines: In<Vec<String>>,
    /// [`DescribeEngine`]'s lines (linked by [`HandleMessages`]).
    #[input(take)]
    pub protocol_lines: In<Vec<String>>,
}

impl WriteStdout {
    pub fn new(out: Box<dyn Write + Send>) -> Self {
        Self { out, lines_to_write: In::default(), error_lines: In::default(), protocol_lines: In::default() }
    }
}

#[okami_block::block]
impl Block for WriteStdout {
    fn process(&mut self, io: &Io) {
        let (events, errors, inspection) =
            (io.take(self.lines_to_write), io.take(self.error_lines), io.take(self.protocol_lines));
        if events.is_empty() && errors.is_empty() && inspection.is_empty() {
            return;
        }
        for line in errors.iter().chain(&inspection).chain(&events) {
            // The editor gone: nothing to tell.
            let _ = writeln!(self.out, "{line}");
        }
        let _ = self.out.flush();
    }
}

/// The program's talk with the outside: commands in, frames and events
/// out, and its own graph to VS Code's Workstreams view.
///
/// The `vscode-link` workstream's Parallel phase: [`ParseCommands`],
/// [`DescribeEngine`] and [`WriteStdout`].
#[derive(Ports)]
pub struct HandleMessages<C: Commands> {
    out: Option<Box<dyn Write + Send>>,
    /// The name shown in VS Code.
    app: String,
    #[child(name = "parse commands", init = ParseCommands::default())]
    pub parse: Child<ParseCommands<C>>,
    #[child(name = "describe engine", init = DescribeEngine::new(std::mem::take(&mut self.app)))]
    pub describe: Child<DescribeEngine>,
    #[child(name = "write stdout", init = WriteStdout::new(self.out.take().unwrap_or_else(|| Box::new(std::io::stdout()))))]
    pub write: Child<WriteStdout>,
}

#[okami_block::block]
impl<C: Commands> Block for HandleMessages<C> {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.parse].error_lines, l[self.write].error_lines)?;
        l.connect(l[self.parse].snapshot_requested, l[self.describe].snapshot_requested)?;
        l.connect(l[self.describe].protocol_lines, l[self.write].protocol_lines)
    }
}

/// Listens to the material inspector: the extension started this process
/// and writes its commands to the process's standard input, one per line.
///
/// The `stdin` workstream's root: reads one line per step (blocked until
/// it comes) and mails it to the link; once stdin closes, mails
/// [`VsCodeMail::Closed`] and stops asking for steps.
///
/// Reading stdin can't be interrupted on every platform, so stopping the
/// preview doesn't wait for this one: it ends with the process (or
/// sooner, with stdin).
///
/// It reads the process's stdin, or any other source of lines it's given
/// ([`ReadStdin::from`]: tests).
#[derive(Ports)]
pub struct ReadStdin {
    source: Box<dyn BufRead + Send>,
    #[outbox]
    pub lines: Outbox<VsCodeMail>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl Default for ReadStdin {
    fn default() -> Self {
        Self::from(Box::new(std::io::BufReader::new(std::io::stdin())))
    }
}

impl ReadStdin {
    /// Reading `source` in stdin's place.
    pub fn from(source: Box<dyn BufRead + Send>) -> Self {
        Self { source, lines: Outbox::default(), again: Out::default() }
    }
}

#[okami_block::block]
impl Block for ReadStdin {
    fn process(&mut self, io: &Io) {
        let mut line = String::new();
        match self.source.read_line(&mut line) {
            Ok(0) | Err(_) => {
                io.send(self.lines, VsCodeMail::Closed);
                *io.write(self.again) = false;
            }
            Ok(_) => {
                let line = line.trim_end_matches(['\n', '\r']).to_owned();
                io.send(self.lines, VsCodeMail::Line(line));
                *io.write(self.again) = true;
            }
        }
    }
}

type Root<C> = Phased<AwaitMessages, HandleMessages<C>, Repeat>;

/// The vscode-link workstream, added to an engine: how to reach it.
pub struct VsCodeLink<C: Commands> {
    pub id: WorkstreamId,
    /// Its one inbox.
    pub inbox: Inbox<VsCodeMail>,
    /// For a program's main thread to post to it: the engine's snapshots,
    /// logged errors.
    pub mail: MailSender<VsCodeMail>,
    /// The outbox the commands it reads go out of: link it to a block's
    /// inbox (or, in tests, [`listen`](Self::listen)).
    pub commands: Outbox<C>,
    /// The same, of the commands that are the inspector's previews'.
    pub previews: Outbox<TabPreview>,
}

impl<C: Commands> VsCodeLink<C> {
    /// The commands it reads, outside the engine (tests: a program links
    /// them to a block).
    pub fn listen(&self, engine: &mut Engine) -> Result<MailReceiver<C>, String> {
        engine.listen(self.commands, okami_block::Delivery::default()).map_err(|err| err.to_string())
    }
}

/// Add the vscode-link workstream to `engine`: commands read as `C`s, events
/// written to `out`, and once VS Code asks, the engine's structure too
/// (shown there as `app`).
pub fn add_vscode_link<C: Commands>(
    engine: &mut Engine,
    out: Box<dyn Write + Send>,
    app: impl Into<String>,
) -> Result<VsCodeLink<C>, String> {
    let app = app.into();
    let work = HandleMessages::<C> {
        out: Some(out),
        app,
        parse: Child::default(),
        describe: Child::default(),
        write: Child::default(),
    };
    let root = Phased::new(AwaitMessages::default(), work, Repeat::default());
    let id = engine.add("vscode-link", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "globe").map_err(|err| err.to_string())?;
    let root = engine.root::<Root<C>>(id).map_err(|err| err.to_string())?;
    let inbox = engine.get(root.begin).map_err(|err| err.to_string())?.messages;
    let read = engine.get(root.parallel).map_err(|err| err.to_string())?.parse;
    let parse = engine.get(read).map_err(|err| err.to_string())?;
    let (commands, previews) = (parse.commands, parse.previews);
    let mail = engine.sender(inbox).map_err(|err| err.to_string())?;
    Ok(VsCodeLink { id, inbox, mail, commands, previews })
}

/// Add the `stdin` workstream (see [`ReadStdin`]: the process's stdin,
/// or [`ReadStdin::from`] another source), mailing the link (`inbox`).
pub fn add_reader(engine: &mut Engine, inbox: Inbox<VsCodeMail>, reader: ReadStdin) -> Result<WorkstreamId, String> {
    let id = engine.add("stdin", Workstream::build(reader).map_err(|err| err.to_string())?);
    engine.set_icon(id, "terminal").map_err(|err| err.to_string())?;
    let lines = engine.root::<ReadStdin>(id).map_err(|err| err.to_string())?.lines;
    engine.connect_mail(lines, inbox).map_err(|err| err.to_string())?;
    Ok(id)
}

/// Workstreams stepped on threads of their own, as okami-engine's runtime
/// does: step while asked, until stopped.
#[derive(Default)]
pub struct Threads {
    /// Each with whether to wait for it when stopping.
    threads: Vec<(WorkstreamThread, bool)>,
}

impl Threads {
    /// Take `id` out of `engine` and step it on a thread of its own (named
    /// `<program>:<label>`); `join`: wait for it to end when stopping (false
    /// for one that may be stuck where an interrupt can't reach, reading
    /// stdin: it ends with the process).
    pub fn start(&mut self, engine: &mut Engine, program: &str, id: WorkstreamId, join: bool) {
        let label = engine.workstreams().find(|(w, _)| *w == id).map_or("?", |(_, label)| label).to_owned();
        let Some(workstream) = engine.take(id) else { return };
        match WorkstreamThread::spawn(label.clone(), format!("{program}:{label}"), workstream) {
            Ok(thread) => self.threads.push((thread, join)),
            Err(err) => eprintln!("error: no thread for {label}: {err}"),
        }
    }

    /// Halt them all (waking any waiting for mail, cancelling blocked
    /// reads) and wait until those that can have.
    pub fn stop(&mut self) {
        for (thread, _) in &self.threads {
            thread.halt();
        }
        for (thread, join) in self.threads.drain(..) {
            if join {
                let _ = thread.stop();
            }
        }
    }
}

/// Errors logged (by the renderer: a shader that doesn't build), said as
/// `error` events through the vscode-link workstream once [`ErrorLog::connect`]ed;
/// warnings (and errors before then) to stderr, the extension's log.
///
/// ```ignore
/// static ERRORS: ErrorLog = ErrorLog::new();
/// log::set_logger(&ERRORS).ok();
/// log::set_max_level(log::LevelFilter::Warn);
/// // ... once the link is up:
/// ERRORS.connect(link.mail.clone());
/// ```
pub struct ErrorLog {
    mail: Mutex<Option<MailSender<VsCodeMail>>>,
}

impl ErrorLog {
    pub const fn new() -> Self {
        Self { mail: Mutex::new(None) }
    }

    pub fn connect(&self, mail: MailSender<VsCodeMail>) {
        *self.mail.lock().unwrap_or_else(|e| e.into_inner()) = Some(mail);
    }
}

impl Default for ErrorLog {
    fn default() -> Self {
        Self::new()
    }
}

impl log::Log for ErrorLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if record.level() == log::Level::Error {
            let mail = self.mail.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mail) = mail.as_ref() {
                mail.send(VsCodeMail::error(record.args().to_string()));
                return;
            }
        }
        eprintln!("{}: {}", record.level(), record.args());
    }

    fn flush(&self) {}
}

/// A writer tests can read afterwards (what the link wrote).
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct Written(Arc<std::sync::Mutex<Vec<u8>>>);

#[cfg(test)]
impl Written {
    pub(crate) fn lines(&self) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap().lines().map(str::to_owned).collect()
    }
}

#[cfg(test)]
impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Event};
    use okami_protocol::scene::{SceneCommand, TabCommand};

    #[test]
    fn lines_become_commands_and_events_lines() {
        let out = Written::default();
        let mut engine = Engine::new();
        let link = add_vscode_link::<TabCommand>(&mut engine, Box::new(out.clone()), "test").unwrap();
        let commands = link.listen(&mut engine).unwrap();
        let previews = engine.listen(link.previews, okami_block::Delivery::default()).unwrap();
        link.mail.send(VsCodeMail::Line(r#"{"type":"visible","on":true,"tab":"t1"}"#.into()));
        // An inspector's preview's: to the previews only.
        link.mail.send(VsCodeMail::Line(r#"{"type":"preview","tab":"t2","command":{"type":"home"}}"#.into()));
        link.mail.send(VsCodeMail::Line("nonsense".into()));
        link.mail.send(VsCodeMail::event(&Event::Loaded { domain: "mesh".into(), output: "ball.material".into(), outputs: Vec::new() }));
        engine.step_all();
        assert_eq!(commands.drain().collect::<Vec<_>>(), [TabCommand { tab: "t1".into(), command: SceneCommand::Visible { on: true } }]);
        assert_eq!(previews.drain().collect::<Vec<_>>(), [TabPreview { tab: "t2".into(), command: Command::Home }]);
        let lines = out.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with(r#"{"type":"error","message":"a command that can't be read"#), "{lines:?}");
        assert_eq!(lines[1], r#"{"type":"loaded","domain":"mesh","output":"ball.material","outputs":[]}"#);

        // Stdin closed: `quit`, once.
        link.mail.send(VsCodeMail::Closed);
        engine.step_all();
        link.mail.send(VsCodeMail::Line(r#"{"type":"home"}"#.into()));
        engine.step_all();
        assert_eq!(commands.drain().collect::<Vec<_>>(), [SceneCommand::Quit, SceneCommand::Home].map(TabCommand::default_tab));
        assert!(engine.workstream(link.id).unwrap().failures().is_empty());
    }

    #[test]
    fn the_engine_goes_out_on_stdout_once_vscode_asks() {
        let out = Written::default();
        let mut engine = Engine::new();
        let link = add_vscode_link::<TabCommand>(&mut engine, Box::new(out.clone()), "material preview · test").unwrap();
        let commands = link.listen(&mut engine).unwrap();
        let parsed = |out: &Written| -> Vec<serde_json::Value> {
            out.lines().iter().map(|line| serde_json::from_str(line).unwrap()).collect()
        };

        // Not asked (run by hand): no snapshots.
        link.mail.send(VsCodeMail::Publish(Arc::new(engine.snapshot())));
        engine.step_all();
        assert!(out.lines().is_empty(), "{:?}", out.lines());

        // Asked: hello, then the newest snapshot; not a command.
        link.mail.send(VsCodeMail::Line(r#"{"type":"request_snapshot"}"#.into()));
        engine.step_all();
        let lines = parsed(&out);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!((lines[0]["type"].as_str(), lines[0]["app"].as_str()), (Some("hello"), Some("material preview · test")));
        assert_eq!(lines[1]["type"], "snapshot");
        let labels: Vec<&str> =
            lines[1]["engine"]["workstreams"].as_array().unwrap().iter().map(|w| w["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["vscode-link"], "no reader workstream");
        assert!(commands.drain().next().is_none(), "request_snapshot isn't a command");

        // A new snapshot: out at once; asked again: again (no second hello).
        link.mail.send(VsCodeMail::Publish(Arc::new(engine.snapshot())));
        engine.step_all();
        link.mail.send(VsCodeMail::Line(r#"{"type":"request_snapshot"}"#.into()));
        engine.step_all();
        let types: Vec<String> = parsed(&out).iter().map(|l| l["type"].as_str().unwrap().to_owned()).collect();
        assert_eq!(types, ["hello", "snapshot", "snapshot", "snapshot"]);
        assert!(engine.workstream(link.id).unwrap().failures().is_empty());
    }
}
