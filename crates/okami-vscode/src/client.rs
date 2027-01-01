//! The connection to an inspection host, as **blocks** in two workstreams
//! (owner, 2026-12-05: "It is fine if main is not part of the blocks
//! system, but everything else should be"):
//!
//! ```text
//!  vscode-writer  (Phased; its own thread)
//!  ├─ begin     AwaitVsCode: waits for mail: snapshots, what the reader heard
//!  ├─ parallel  WriteVsCode: writes hello and snapshots
//!  └─ end       Repeat
//!  vscode-reader  (its own thread)
//!     ReadVsCode: connects, reads the host's lines ──mail──▶ vscode-writer
//! ```
//!
//! Reading from the socket blocks until the host says something, and a
//! thread blocked there can't be woken by mail (a new snapshot to write),
//! so reading is a workstream of its own: [`ReadVsCode`] connects (again
//! after [`ClientOptions::retry`]) and reads, blocked
//! ([`Io::blocking`]: stopping the workstream shuts the socket, which ends
//! the read), and mails each [`Host`] event to whoever writes. [`WriteVsCode`]
//! writes, with plain blocking writes ([`ClientOptions::write_timeout`] at
//! most: a host that takes nothing that long is shut out, the reader notices
//! and connects again).
//!
//! [`Inspection`] adds both to an engine and runs them: what a program
//! holds. Programs with a workstream of their own for the outside world
//! (the material preview's `vscode-link`) put [`WriteVsCode`] in it and link
//! [`ReadVsCode`] to it instead.

use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Duration,
};

use okami_block::{
    Phase, Block, Engine, EngineError, EngineSnapshot, In, Inbox, Io, MailSender, Message, Out, Outbox, Phased, Ports,
    Repeat, SHOULD_LOOP, Tag, Waited, Workstream, WorkstreamId, WorkstreamThread,
};

use okami_protocol::{ClientMessage, HostMessage, PROTOCOL_VERSION};

use crate::visualizers::{VISUALIZERS, Visualizers};

/// A host line longer than this is nonsense: disconnect.
const MAX_LINE: u64 = 1 << 20;

/// How the connection behaves.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Shown by the host.
    pub app: String,
    /// Wait between connection attempts.
    pub retry: Duration,
    /// Give up on one connection attempt after this long.
    pub connect_timeout: Duration,
    /// Drop the connection if the host stops reading for this long.
    pub write_timeout: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            app: "okami".to_owned(),
            retry: Duration::from_secs(2),
            connect_timeout: Duration::from_secs(1),
            write_timeout: Duration::from_secs(2),
        }
    }
}

/// Where the connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Trying to connect; the last attempt's error, if there was one.
    Connecting(Option<String>),
    Connected,
}

/// What the reader heard (mailed by [`ReadVsCode`] to [`WriteVsCode`]).
#[derive(Debug, Clone)]
pub enum Host {
    /// Connected: write to this. (An `Arc`, because mail is cloned and a
    /// socket isn't; `&TcpStream` writes, so a shared one will do.)
    Connected(Arc<TcpStream>),
    /// A line from the host.
    Heard(HostMessage),
    /// The connection is gone (it connects again in a while).
    Lost,
}

/// A snapshot to publish, numbered so [`Inspection::flush`] knows when
/// it's out.
#[derive(Debug, Clone)]
pub struct Published {
    pub snapshot: Arc<EngineSnapshot>,
    /// Counts up with each publish (0: nobody waits for it).
    pub generation: u64,
}

/// [`WriteVsCode`]'s inputs: the newest snapshot this step, if one came…
pub const SNAPSHOT: Tag<Option<Published>> = Tag::named("okami_vscode::snapshot");
/// …and what the reader heard.
pub const HOST: Tag<Vec<Host>> = Tag::named("okami_vscode::host");

/// The status both blocks keep, for the program to read
/// ([`Inspection::status`], [`Inspection::flush`]).
#[derive(Default)]
pub struct Watch {
    state: Mutex<WatchState>,
    changed: Condvar,
}

#[derive(Default)]
struct WatchState {
    status: Option<Status>,
    /// The newest generation published, and the newest written.
    published: u64,
    sent: u64,
    stopped: bool,
}

impl Watch {
    /// Never panics: a thread that panicked while holding the lock leaves
    /// plain data behind, still usable.
    fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn update(&self, change: impl FnOnce(&mut WatchState)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    pub fn status(&self) -> Status {
        self.lock().status.clone().unwrap_or(Status::Connecting(None))
    }
}

// ---- writing ----------------------------------------------------------------------

/// Sends this engine's graph to VS Code: what you're looking at now. Each
/// time the engine's blocks change, a new snapshot of them goes out, so
/// the sidebar and the graph view follow along.
///
/// Writes to the host: `hello` on
/// connecting, then the newest snapshot; a new snapshot, or
/// `request_snapshot`, the newest again. A write that fails shuts the
/// socket, so the reader says [`Host::Lost`] and connects again.
#[derive(Ports)]
pub struct WriteVsCode {
    /// The name shown by the host.
    app: String,
    watch: Arc<Watch>,
    stream: Option<Arc<TcpStream>>,
    /// The newest snapshot, as the host takes it, and its generation.
    newest: Option<(Arc<str>, u64)>,
    #[input(take, requests = SNAPSHOT)]
    pub snapshot: In<Option<Published>>,
    #[input(take, requests = HOST)]
    pub host: In<Vec<Host>>,
    /// The debug visualizers the host turned on, to the blocks that draw
    /// them: when they change, and again with each new snapshot (the engine
    /// changed: a block may be new, and not have heard). Said the step
    /// *after* the news: a link made while Begin waits for mail only takes
    /// effect at the next step, so the step that mail wakes would miss it.
    /// (So Begin mustn't wait in the step after one with news: [`AwaitVsCode`].)
    #[outbox(provides = VISUALIZERS)]
    pub visualizers: Outbox<Visualizers>,
    /// What the host last asked for.
    shown: Option<Visualizers>,
    /// To say `shown` in the next step.
    say_shown: bool,
}

impl WriteVsCode {
    pub fn new(app: impl Into<String>, watch: Arc<Watch>) -> Self {
        Self { app: app.into(), watch, stream: None, newest: None, snapshot: In::default(), host: In::default(), visualizers: Outbox::default(), shown: None, say_shown: false }
    }

    /// Whether it has a connection to write to.
    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// `line`, written whole (waiting for the socket); if it can't be, shut
    /// the connection, so the reader says it's lost.
    fn send(&mut self, line: &str) -> bool {
        let Some(stream) = &self.stream else { return false };
        match (&**stream).write_all(line.as_bytes()) {
            Ok(()) => true,
            Err(err) => {
                log::debug!("okami-vscode: writing: {err}");
                shut(stream);
                self.stream = None;
                false
            }
        }
    }
}

#[okami_block::block]
impl Block for WriteVsCode {
    fn process(&mut self, io: &Io) {
        if std::mem::take(&mut self.say_shown) && let Some(shown) = &self.shown {
            io.send(self.visualizers, shown.clone());
        }
        let mut send_newest = false;
        if let Some(published) = io.take(self.snapshot) {
            let line = line(&ClientMessage::Snapshot { engine: crate::graph(&published.snapshot) });
            self.newest = Some((line.into(), published.generation));
            send_newest = true;
            self.say_shown = true;
        }
        for host in io.take(self.host) {
            match host {
                Host::Connected(stream) => {
                    self.stream = Some(stream);
                    let hello = ClientMessage::Hello {
                        protocol: PROTOCOL_VERSION,
                        app: self.app.clone(),
                        pid: std::process::id(),
                    };
                    self.send(&line(&hello));
                    send_newest = true;
                }
                Host::Heard(HostMessage::RequestSnapshot) => send_newest = true,
                Host::Heard(HostMessage::Visualizers { shown }) => {
                    self.shown = Some(shown.into_iter().collect());
                    self.say_shown = true;
                }
                // A newer host: ignore it, keep the connection.
                Host::Heard(HostMessage::Unknown) => {}
                Host::Lost => self.stream = None,
            }
        }
        if send_newest && let Some((newest, generation)) = self.newest.clone() && self.send(&newest) {
            self.watch.update(|w| w.sent = w.sent.max(generation));
        }
    }
}

/// A message as one line of JSON.
fn line(message: &ClientMessage) -> String {
    let mut line = serde_json::to_string(message).unwrap_or_default();
    line.push('\n');
    line
}

// ---- reading ----------------------------------------------------------------------

/// The connection to VS Code: finds the extension, keeps the connection
/// open (trying again a moment after it drops) and listens to what VS Code
/// says, such as a request for a fresh snapshot.
///
/// A workstream of its own because reading the socket blocks the thread
/// until VS Code says something; writing is done by [`WriteVsCode`], in the
/// `vscode-writer` workstream, so a slow read never delays a snapshot.
///
/// The `vscode-reader` workstream's root:
/// connects to the host (waiting before trying again), reads its lines,
/// and mails each event, as an `M`, to whoever writes ([`WriteVsCode`]'s
/// workstream). One step: one attempt to connect, or one line read.
#[derive(Ports)]
pub struct ReadVsCode<M: Message + From<Host>> {
    address: String,
    options: ClientOptions,
    watch: Arc<Watch>,
    /// The connection: shut it to end a read; and what reads from it.
    connection: Option<(Arc<TcpStream>, BufReader<TcpStream>)>,
    #[outbox]
    pub heard: Outbox<M>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl<M: Message + From<Host>> ReadVsCode<M> {
    pub fn new(address: impl Into<String>, options: ClientOptions, watch: Arc<Watch>) -> Self {
        Self { address: address.into(), options, watch, connection: None, heard: Outbox::default(), again: Out::default() }
    }

    fn connect(&mut self, io: &Io) {
        // Connecting can't be cancelled: it takes `connect_timeout` at most.
        let Some(result) = io.blocking(|| {}, || open(&self.address, &self.options)) else { return };
        match result {
            Ok((stream, reader)) => {
                log::info!("okami-vscode: connected to {}", self.address);
                let stream = Arc::new(stream);
                self.connection = Some((stream.clone(), reader));
                self.watch.update(|w| w.status = Some(Status::Connected));
                io.send(self.heard, Host::Connected(stream).into());
            }
            Err(err) => {
                log::debug!("okami-vscode: {} not reachable: {err}", self.address);
                self.watch.update(|w| w.status = Some(Status::Connecting(Some(err))));
                io.sleep(self.options.retry);
            }
        }
    }

    fn read(&mut self, io: &Io) {
        let Some((stream, reader)) = &mut self.connection else { return };
        let stream = stream.clone();
        let cancel = move || shut(&stream);
        let Some(read) = io.blocking(cancel, || read_line(reader)) else { return };
        match read {
            Ok(Some(message)) => io.send(self.heard, Host::Heard(message).into()),
            // A broken line: ignored.
            Ok(None) => {}
            Err(reason) => {
                if !io.is_interrupted() {
                    log::info!("okami-vscode: disconnected from {} ({reason})", self.address);
                }
                self.connection = None;
                self.watch.update(|w| w.status = Some(Status::Connecting(Some(reason))));
                io.send(self.heard, Host::Lost.into());
                io.sleep(self.options.retry);
            }
        }
    }
}

#[okami_block::block]
impl<M: Message + From<Host>> Block for ReadVsCode<M> {
    fn process(&mut self, io: &Io) {
        if self.connection.is_some() {
            self.read(io);
        } else {
            self.connect(io);
        }
        *io.write(self.again) = !io.is_interrupted();
    }
}

/// A connection to `address` (waiting `connect_timeout` at most for each
/// of its addresses) and a reader for it, or why not.
fn open(address: &str, options: &ClientOptions) -> Result<(TcpStream, BufReader<TcpStream>), String> {
    let addresses = address.to_socket_addrs().map_err(|e| format!("bad address {address:?}: {e}"))?;
    let mut last = format!("{address:?} resolves to nothing");
    for addr in addresses {
        match TcpStream::connect_timeout(&addr, options.connect_timeout) {
            Ok(stream) => {
                let setup = (|| {
                    stream.set_nodelay(true)?;
                    stream.set_write_timeout(Some(options.write_timeout))?;
                    stream.try_clone()
                })();
                return match setup {
                    Ok(reader) => Ok((stream, BufReader::new(reader))),
                    Err(err) => Err(err.to_string()),
                };
            }
            Err(err) => last = err.to_string(),
        }
    }
    Err(last)
}

/// Shut `stream`, ending a read blocked on it in another thread.
///
/// On Windows, shutting a socket doesn't end a read already waiting: that
/// returns only once the host closes its end too, or after the 2 minutes
/// Windows gives it. So the read is cancelled as well; one starting after
/// the shutdown fails by itself.
fn shut(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
    #[cfg(windows)]
    {
        use std::{ffi::c_void, os::windows::io::AsRawSocket, ptr};

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CancelIoEx(file: *mut c_void, overlapped: *mut c_void) -> i32;
        }
        // SAFETY: the socket is open (`stream` is borrowed), and a null
        // `overlapped` means all of its I/O. Fails if there's none: fine.
        unsafe { CancelIoEx(stream.as_raw_socket() as *mut c_void, ptr::null_mut()) };
    }
}

/// The host's next line: `Ok(None)` if it isn't one we can read; `Err`
/// (why) once the host is gone.
fn read_line(reader: &mut BufReader<TcpStream>) -> Result<Option<HostMessage>, String> {
    let mut line = Vec::new();
    loop {
        // At most `MAX_LINE` (a host sending no newline can't fill memory).
        match reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) => return Err("closed by the host".to_owned()),
            Ok(_) if line.last() != Some(&b'\n') => return Err("a line from the host too long (or cut off)".to_owned()),
            Ok(_) => return Ok(serde_json::from_slice(&line).ok()),
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => return Err(err.to_string()),
        }
    }
}

// ---- both, in an engine ------------------------------------------------------------

/// What the `vscode-writer` workstream's inbox takes.
#[derive(Debug, Clone)]
pub enum ToVsCode {
    Publish(Published),
    Host(Host),
}

impl From<Host> for ToVsCode {
    fn from(host: Host) -> Self {
        Self::Host(host)
    }
}

/// Keeps the `vscode-writer` workstream asleep until there's something to send
/// VS Code: a new snapshot of the engine, or news from the connection.
///
/// The `vscode-writer` workstream's Begin: waits for mail (with no time limit:
/// the thread sleeps until there's something to write), then hands the
/// newest snapshot and what the reader heard to [`WriteVsCode`]. The step
/// after one with mail doesn't wait: [`WriteVsCode`] says the visualizers
/// in it, once links made during the wait are in effect.
#[derive(Ports, Default)]
pub struct AwaitVsCode {
    #[inbox]
    pub mail: Inbox<ToVsCode>,
    #[output(provides = SNAPSHOT)]
    pub snapshot: Out<Option<Published>>,
    #[output(provides = HOST)]
    pub host: Out<Vec<Host>>,
    /// The last step had mail.
    had_mail: bool,
}

#[okami_block::block]
impl Block for AwaitVsCode {
    fn process(&mut self, io: &Io) {
        if !std::mem::take(&mut self.had_mail) && io.wait(self.mail, None) == Waited::Interrupted {
            return;
        }
        let mut host = io.write(self.host);
        for mail in io.receive(self.mail) {
            self.had_mail = true;
            match mail {
                ToVsCode::Publish(published) => *io.write(self.snapshot) = Some(published),
                ToVsCode::Host(heard) => host.push(heard),
            }
        }
    }
}

type Writer = Phased<AwaitVsCode, WriteVsCode, Repeat>;

/// The connection to an inspection host at `address` (`host:port`), as the
/// `vscode-writer` and `vscode-reader` workstreams of an engine (see the
/// [crate docs](crate)). Publish snapshots with
/// [`publish`](Self::publish); they're sent when (and whenever) the host
/// is there. Dropping it stops both workstreams.
pub struct Inspection {
    address: String,
    watch: Arc<Watch>,
    mail: MailSender<ToVsCode>,
    writer: WorkstreamId,
    reader: WorkstreamId,
    threads: Vec<WorkstreamThread>,
}

impl Inspection {
    /// Add the two workstreams to `engine`, linked. Nothing runs until
    /// [`run`](Self::run) (or until a test steps them).
    pub fn add(engine: &mut Engine, address: impl Into<String>, options: ClientOptions) -> Result<Self, EngineError> {
        let address = address.into();
        let watch = Arc::new(Watch::default());
        watch.update(|w| w.status = Some(Status::Connecting(None)));
        let writer = Phased::new(AwaitVsCode::default(), WriteVsCode::new(&options.app, watch.clone()), Repeat::default())
            .named(Phase::Begin, "await mail")
            .named(Phase::Parallel, "write to vs code");
        let writer = engine.add("vscode-writer", Workstream::build(writer)?);
        engine.set_icon(writer, "vscode")?;
        let reader = ReadVsCode::<ToVsCode>::new(&address, options, watch.clone());
        let reader = engine.add("vscode-reader", Workstream::build(reader)?);
        engine.set_icon(reader, "plug")?;
        let inbox = engine.get(engine.root::<Writer>(writer)?.begin)?.mail;
        let outbox = engine.root::<ReadVsCode<ToVsCode>>(reader)?.heard;
        engine.connect_mail(outbox, inbox)?;
        let mail = engine.sender(inbox)?;
        Ok(Self { address, watch, mail, writer, reader, threads: Vec::new() })
    }

    /// Run both on threads of their own (until dropped).
    pub fn run(&mut self, engine: &mut Engine) {
        for (id, label) in [(self.writer, "vscode-writer"), (self.reader, "vscode-reader")] {
            let Some(workstream) = engine.take(id) else { continue };
            match WorkstreamThread::spawn(label, format!("okami:{label}"), workstream) {
                Ok(thread) => self.threads.push(thread),
                // Not fatal: the program runs on without inspection.
                Err(err) => log::error!("okami-vscode: no thread for {label}: {err}"),
            }
        }
    }

    /// The writer's and the reader's workstreams.
    pub fn workstreams(&self) -> [WorkstreamId; 2] {
        [self.writer, self.reader]
    }

    /// Make `snapshot` the one the host sees (sent now if connected,
    /// otherwise on connecting). To avoid building snapshots needlessly,
    /// check `Engine::revision` first.
    pub fn publish(&self, snapshot: EngineSnapshot) {
        let mut generation = 0;
        self.watch.update(|w| {
            w.published += 1;
            generation = w.published;
        });
        self.mail.send(ToVsCode::Publish(Published { snapshot: Arc::new(snapshot), generation }));
    }

    pub fn status(&self) -> Status {
        self.watch.status()
    }

    pub fn is_connected(&self) -> bool {
        self.status() == Status::Connected
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Wait (at most `timeout`) until the latest snapshot has reached the
    /// host, for a program that's about to exit (a build tool); an app never
    /// needs this. Returns at once, false, if the host isn't there (the last
    /// attempt to connect failed), so a missing VS Code costs nothing.
    pub fn flush(&self, timeout: Duration) -> bool {
        let state = self.watch.lock();
        let (state, _) = self
            .watch
            .changed
            .wait_timeout_while(state, timeout, |w| {
                let unreachable = matches!(w.status, Some(Status::Connecting(Some(_))));
                w.sent < w.published && !unreachable && !w.stopped
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.sent >= state.published
    }
}

impl Drop for Inspection {
    fn drop(&mut self) {
        // Halt both first, so neither waits for the other's join.
        for thread in &self.threads {
            thread.halt();
        }
        for thread in self.threads.drain(..) {
            let label = thread.label().to_owned();
            if thread.stop().is_err() {
                log::error!("okami-vscode: the {label} thread panicked");
            }
        }
        self.watch.update(|w| w.stopped = true);
    }
}
