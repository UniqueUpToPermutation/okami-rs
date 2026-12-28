//! [`Engine`]: the workstreams of a process, the mailbox links between
//! them, and changes to them while they run.

use std::any::TypeId;

use crate::{
    AccessError, Block, BuildError, Child, Delivery, EngineSnapshot, In, Inbox, InterfaceId, InterfaceKind,
    MailReceiver, MailSender, Message, Outbox, PortHandle, Tag, TagId, UnresolvedTag, Workstream, WorkstreamId,
    build::join,
    control::Control,
    snapshot,
    graph::Layout,
    mail::{Mailbox, receiver},
};

/// Engine failures. Paths in messages are display labels.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("no workstream {0:?} in this engine")]
    UnknownWorkstream(WorkstreamId),
    #[error("the handle's workstream isn't in this engine")]
    ForeignHandle,
    #[error("no workstream in this engine exposes {0:?}")]
    UnknownInterface(InterfaceId),
    #[error("the workstream has been taken out to be stepped elsewhere; get handles before `take`")]
    Taken,
    #[error(transparent)]
    Access(#[from] AccessError),
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error("{0:?} must be an outbox")]
    NotAnOutbox(String),
    #[error("{0:?} must be an inbox")]
    NotAnInbox(String),
    #[error("{from:?} sends {from_type}, but {to:?} receives {to_type}")]
    TypeMismatch { from: String, from_type: &'static str, to: String, to_type: &'static str },
    #[error(
        "{path:?} sends {type_name} from a real-time workstream; dropping it may free memory \
         (use a message type that owns no memory)"
    )]
    NotRealtimeSafe { path: String, type_name: &'static str },
    #[error("no workstream exposes a mailbox providing tag {0:?}")]
    UnknownTag(&'static str),
    #[error("tag {tag:?} is provided by more than one workstream: {}", .candidates.join(", "))]
    AmbiguousTag { tag: &'static str, candidates: Vec<String> },
}

struct Entry {
    label: String,
    /// A Codicon name, for display (see [`Engine::set_icon`]).
    icon: Option<String>,
    /// Has a compute-heavy thread of its own (see [`Engine::set_heavy_thread`]).
    heavy_thread: bool,
    /// The control side: always here.
    control: Control,
    /// The stepping side, until it's taken to its own thread.
    runner: Option<Workstream>,
}

/// The workstreams of a process, the mailbox links between them, and
/// changes to them while they run.
///
/// ```ignore
/// let mut engine = Engine::new();
/// let audio = engine.add("audio", Workstream::build_realtime(AudioRoot::default())?);
/// let render = engine.add("render", Workstream::build(RenderRoot::default())?);
///
/// let meter = engine.get(engine.root::<AudioRoot>(audio)?.meter)?;
/// let visuals = engine.get(engine.root::<RenderRoot>(render)?.visuals)?;
/// engine.connect_mail(meter.level, visuals.level)?;      // typed handles
/// let commands = engine.sender(meter.commands)?;          // for a thread outside the engine
/// let audio_runner = engine.take(audio).unwrap();         // move to its thread
///
/// // Later, while it runs:
/// engine.rebuild(audio, AudioRoot::with_more_voices())?;  // swapped in at its next step
/// engine.set(meter.gain, 0.5)?;                           // a knob, from here
/// engine.collect_garbage();                               // free what it swapped out
/// ```
///
/// The engine keeps each workstream's **control side** even after the
/// stepping side is taken to another thread: rebuilding, connecting
/// mailboxes and setting knobs all work at any time. Changes travel through
/// a lock-free queue and apply at the start of the workstream's next step;
/// what they replace comes back to be freed by
/// [`collect_garbage`](Self::collect_garbage) (called by every method).
///
/// Handles know their workstream, so connecting needs nothing else, and they
/// stay valid across rebuilds. Data (patch files, the editor) uses
/// [`InterfaceId`]s instead (`*_ids` methods). Only mailboxes connect
/// workstreams (decision 5).
#[derive(Default)]
pub struct Engine {
    entries: Vec<Entry>,
    /// Bumped whenever the engine's structure changes (see
    /// [`revision`](Self::revision)).
    revision: u64,
    /// Mailbox links the engine made by tag, (outbox, inbox), so they're
    /// made once and shown as such.
    tag_links: Vec<(InterfaceId, InterfaceId)>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a built workstream (the engine takes over its control side).
    /// `label` names it, and its root block, for display only (`audio`,
    /// `ui`): a workstream is shown as its root.
    pub fn add(&mut self, label: &str, mut workstream: Workstream) -> WorkstreamId {
        let control = workstream.take_control().expect("a fresh workstream has its control side");
        let id = WorkstreamId(control.layout.tree);
        self.entries.push(Entry { label: label.to_owned(), icon: None, heavy_thread: false, control, runner: Some(workstream) });
        self.revision += 1;
        self.resolve_tags();
        id
    }

    /// Give a workstream an icon for inspection tools: the name of a
    /// [Codicon](https://microsoft.github.io/vscode-codicons/dist/codicon.html),
    /// VS Code's icon set (`"globe"`, `"unmute"`). Display only, like the
    /// label. Without one, tools show a generic workstream icon.
    pub fn set_icon(&mut self, id: WorkstreamId, icon: &str) -> Result<(), EngineError> {
        self.entry_mut(id)?.icon = Some(icon.to_owned());
        self.revision += 1;
        Ok(())
    }

    /// Declare that a workstream has a **compute-heavy thread of its own**
    /// (the audio workstream: the sound card's callback). The parallel
    /// pool, unless `[engine] workers` sizes it, leaves a core for each
    /// (see [`heavy_threads`](Self::heavy_threads),
    /// [`default_parallel_threads`](crate::default_parallel_threads)).
    pub fn set_heavy_thread(&mut self, id: WorkstreamId, heavy: bool) -> Result<(), EngineError> {
        self.entry_mut(id)?.heavy_thread = heavy;
        Ok(())
    }

    /// How many workstreams declared a compute-heavy thread of their own
    /// ([`set_heavy_thread`](Self::set_heavy_thread)).
    pub fn heavy_threads(&self) -> usize {
        self.entries.iter().filter(|e| e.heavy_thread).count()
    }

    /// Replace a workstream's tree with one built from `root`, while it runs.
    /// Built here; swapped in at the workstream's next step. Blocks that
    /// still exist with the same type and interfaces keep running with their
    /// state; knobs, outputs, inbox mailboxes and engine-made links carry
    /// over; handles stay valid.
    pub fn rebuild<R: Block>(&mut self, id: WorkstreamId, root: R) -> Result<(), EngineError> {
        self.collect_garbage();
        let entry = self.entry_mut(id)?;
        entry.control.rebuild(Box::new(root), std::any::type_name::<R>())?;
        self.revision += 1;
        self.resolve_tags();
        Ok(())
    }

    /// Set a knob (an unconnected input), from here, while the workstream
    /// runs anywhere. Applies at its next step.
    pub fn set<T: Send + Sync + 'static>(&mut self, input: In<T>, value: T) -> Result<(), EngineError> {
        self.collect_garbage();
        let (index, port) = self.locate(&input)?;
        let control = &mut self.entries[index].control;
        control.layout.check_type::<T>(port)?;
        let slot = control.layout.knob_slot(port)?;
        control.set(slot, Box::new(value))?;
        Ok(())
    }

    /// Like [`set`](Self::set), by ID: for tools working from data (an
    /// editor of a data-defined composite).
    pub fn set_id<T: Send + Sync + 'static>(&mut self, input: InterfaceId, value: T) -> Result<(), EngineError> {
        self.collect_garbage();
        let (index, port) = self.find_id(input)?;
        let control = &mut self.entries[index].control;
        control.layout.check_type::<T>(port)?;
        let slot = control.layout.knob_slot(port)?;
        control.set(slot, Box::new(value))?;
        Ok(())
    }

    /// Link an outbox to an inbox, in the same workstream or different
    /// ones. Both must be exposed by their roots.
    pub fn connect_mail<M: Message>(&mut self, from: Outbox<M>, to: Inbox<M>) -> Result<(), EngineError> {
        self.collect_garbage();
        let (from_ws, from_port) = self.locate(&from)?;
        let (to_ws, to_port) = self.locate(&to)?;
        self.connect_ports(from_ws, from_port, to_ws, to_port)
    }

    /// Like [`connect_mail`](Self::connect_mail), by ID: for wiring that
    /// comes from data. Kinds and types are checked here.
    pub fn connect_mail_ids(&mut self, from: InterfaceId, to: InterfaceId) -> Result<(), EngineError> {
        self.collect_garbage();
        let (from_ws, from_port) = self.find_id(from)?;
        let (to_ws, to_port) = self.find_id(to)?;
        let (source, target) = (self.layout(from_ws), self.layout(to_ws));
        let (out, inb) = (source.port(from_port), target.port(to_port));
        if out.kind != InterfaceKind::Outbox {
            return Err(EngineError::NotAnOutbox(out.path.clone()));
        }
        if inb.kind != InterfaceKind::Inbox {
            return Err(EngineError::NotAnInbox(inb.path.clone()));
        }
        if out.type_id != inb.type_id {
            return Err(EngineError::TypeMismatch {
                from: out.path.clone(),
                from_type: out.type_name,
                to: inb.path.clone(),
                to_type: inb.type_name,
            });
        }
        self.connect_ports(from_ws, from_port, to_ws, to_port)
    }

    /// A handle for sending into an inbox from outside any block, e.g. from
    /// a device driver's callback.
    pub fn sender<M: Message>(&self, inbox: Inbox<M>) -> Result<MailSender<M>, EngineError> {
        let (ws, port) = self.locate(&inbox)?;
        self.sender_port(ws, port)
    }

    /// Like [`sender`](Self::sender), by ID.
    pub fn sender_id<M: Message>(&self, inbox: InterfaceId) -> Result<MailSender<M>, EngineError> {
        let (ws, port) = self.find_id(inbox)?;
        let info = self.layout(ws).port(port);
        if info.kind != InterfaceKind::Inbox {
            return Err(EngineError::NotAnInbox(info.path.clone()));
        }
        self.sender_port(ws, port)
    }

    /// A sender into the inbox that provides `tag`, from outside any block
    /// (e.g. a driver's callback finding the inbox that wants its events without
    /// knowing where it is). Exactly one exposed inbox must provide it.
    pub fn sender_tag<M: Message>(&self, tag: Tag<M>) -> Result<MailSender<M>, EngineError> {
        let (ws, port) = self.only_provider(tag.id(), tag.name(), InterfaceKind::Inbox)?;
        self.sender_port(ws, port)
    }

    /// Receive what the outbox providing `tag` sends, outside any block.
    /// Exactly one exposed outbox must provide it.
    pub fn listen_tag<M: Message>(&mut self, tag: Tag<M>, delivery: Delivery) -> Result<MailReceiver<M>, EngineError> {
        self.collect_garbage();
        let (ws, port) = self.only_provider(tag.id(), tag.name(), InterfaceKind::Outbox)?;
        if self.layout(ws).port(port).type_id != TypeId::of::<M>() {
            return Err(wrong_type(self.layout(ws), port));
        }
        self.listen_port(ws, port, delivery)
    }

    /// Requests for tags that nothing answers (decision 30: warnings, not
    /// errors): ports nothing in their tree provides, and mailbox ends no
    /// workstream provides either. Paths start with the workstream label.
    pub fn unresolved_tags(&self) -> Vec<UnresolvedTag> {
        let mut result = Vec::new();
        for (ws, entry) in self.entries.iter().enumerate() {
            let layout = &entry.control.layout;
            for &port in &layout.unresolved {
                let port = port as usize;
                if self.engine_candidates(ws, port).is_some_and(|c| c.len() == 1) {
                    continue;
                }
                result.push(crate::workstream::unresolved(layout, port, &entry.label));
            }
        }
        result
    }

    /// Problems with linking mailboxes by tag across workstreams: a tag
    /// several workstreams provide, a provider of the wrong type, or a
    /// real-time workstream that would send a message dropping memory. The
    /// engine links what it can whenever a workstream is added or rebuilt;
    /// call this once everything is added (the runtime does, at start).
    pub fn check_tags(&self) -> Result<(), EngineError> {
        for (ws, entry) in self.entries.iter().enumerate() {
            for &port in &entry.control.layout.unresolved {
                let port = port as usize;
                let Some(candidates) = self.engine_candidates(ws, port) else { continue };
                match candidates.as_slice() {
                    [] => {}
                    &[provider] => {
                        let (from, to) = orient((ws, port), provider, self.layout(ws).port(port).kind);
                        self.check_pair(from, to)?;
                    }
                    many => {
                        let tag = self.layout(ws).port(port).requests.map_or("", |t| t.name);
                        let candidates = many.iter().map(|&(w, p)| self.path(w, p)).collect();
                        return Err(EngineError::AmbiguousTag { tag, candidates });
                    }
                }
            }
        }
        Ok(())
    }

    /// Receive what an outbox sends, outside any block (a test, the host's
    /// loop). `delivery` sets this receiver's own queue.
    pub fn listen<M: Message>(&mut self, outbox: Outbox<M>, delivery: Delivery) -> Result<MailReceiver<M>, EngineError> {
        self.collect_garbage();
        let (ws, port) = self.locate(&outbox)?;
        self.listen_port(ws, port, delivery)
    }

    /// Like [`listen`](Self::listen), by ID.
    pub fn listen_id<M: Message>(&mut self, outbox: InterfaceId, delivery: Delivery) -> Result<MailReceiver<M>, EngineError> {
        self.collect_garbage();
        let (ws, port) = self.find_id(outbox)?;
        let info = self.layout(ws).port(port);
        if info.kind != InterfaceKind::Outbox {
            return Err(EngineError::NotAnOutbox(info.path.clone()));
        }
        if info.type_id != TypeId::of::<M>() {
            return Err(wrong_type(self.layout(ws), port));
        }
        self.listen_port(ws, port, delivery)
    }

    /// A workstream's root block, as its own type: where reaching handles
    /// from outside starts. Only while the engine still holds it (get
    /// handles before [`take`](Self::take); they stay valid).
    pub fn root<R: Block>(&self, id: WorkstreamId) -> Result<&R, EngineError> {
        let runner = self.entry(id)?.runner.as_ref().ok_or(EngineError::Taken)?;
        runner.root::<R>().ok_or(EngineError::Access(AccessError::ForeignHandle))
    }

    /// A phased workstream's Parallel block, as its own type (see
    /// [`Workstream::parallel`]), while the engine holds it.
    pub fn parallel<P: Block>(&self, id: WorkstreamId) -> Result<&P, EngineError> {
        let runner = self.entry(id)?.runner.as_ref().ok_or(EngineError::Taken)?;
        runner.parallel::<P>().ok_or(EngineError::Access(AccessError::ForeignHandle))
    }

    /// A block anywhere in the engine, as its own type (while the engine
    /// holds its workstream).
    pub fn get<B: Block>(&self, child: Child<B>) -> Result<&B, EngineError> {
        let entry = self.entries.iter().find(|e| e.control.layout.tree == child.tree).ok_or(EngineError::ForeignHandle)?;
        let runner = entry.runner.as_ref().ok_or(EngineError::Taken)?;
        runner.get(child).ok_or(EngineError::ForeignHandle)
    }

    /// The stepping side, while the engine holds it.
    pub fn workstream(&self, id: WorkstreamId) -> Option<&Workstream> {
        self.entry(id).ok()?.runner.as_ref()
    }

    pub fn workstream_mut(&mut self, id: WorkstreamId) -> Option<&mut Workstream> {
        self.entry_mut(id).ok()?.runner.as_mut()
    }

    /// Take the stepping side out, to move it to the thread that steps it.
    /// The engine keeps the control side: rebuilds, knob settings and new
    /// links still reach it.
    pub fn take(&mut self, id: WorkstreamId) -> Option<Workstream> {
        self.entry_mut(id).ok()?.runner.take()
    }

    /// Step every workstream the engine still holds, in the order they were
    /// added (for hosts that run everything on one thread, and tests), then
    /// free what they swapped out.
    pub fn step_all(&mut self) {
        for entry in &mut self.entries {
            if let Some(runner) = &mut entry.runner {
                runner.step();
            }
        }
        self.collect_garbage();
    }

    /// Free what workstreams have swapped out. Every method calls this;
    /// call it regularly when the engine is otherwise idle (e.g. once per
    /// UI frame).
    pub fn collect_garbage(&mut self) {
        for entry in &mut self.entries {
            entry.control.collect_garbage();
        }
    }

    /// A counter that changes whenever the engine's structure does: a
    /// workstream added or rebuilt, a mailbox connected or listened to. Knob
    /// settings don't count. Cheap: check it every frame and take a
    /// [`snapshot`](Self::snapshot) only when it moved.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// A plain-data picture of every workstream's tree and the links between
    /// them, for inspection tools. Taken from the control side, so it works
    /// while workstreams step elsewhere; allocates, so not every frame (see
    /// [`revision`](Self::revision)).
    pub fn snapshot(&self) -> EngineSnapshot {
        let layouts = self.entries.iter().map(|e| &*e.control.layout);
        EngineSnapshot {
            revision: self.revision,
            workstreams: self
                .entries
                .iter()
                .map(|e| {
                    let mut ws = snapshot::workstream(WorkstreamId(e.control.layout.tree), &e.label, &e.control.layout);
                    ws.icon = e.icon.clone();
                    ws
                })
                .collect(),
            mail_links: snapshot::engine_mail_links(
                layouts,
                self.entries.iter().map(|e| e.control.external()),
                &self.tag_links,
            ),
            unresolved: self.unresolved_tags(),
        }
    }

    /// The workstreams, with their display labels.
    pub fn workstreams(&self) -> impl Iterator<Item = (WorkstreamId, &str)> {
        self.entries.iter().map(|e| (WorkstreamId(e.control.layout.tree), e.label.as_str()))
    }

    // ---- helpers -------------------------------------------------------------------

    fn entry(&self, id: WorkstreamId) -> Result<&Entry, EngineError> {
        self.entries.iter().find(|e| e.control.layout.tree == id.0).ok_or(EngineError::UnknownWorkstream(id))
    }

    fn entry_mut(&mut self, id: WorkstreamId) -> Result<&mut Entry, EngineError> {
        self.entries.iter_mut().find(|e| e.control.layout.tree == id.0).ok_or(EngineError::UnknownWorkstream(id))
    }

    fn layout(&self, index: usize) -> &Layout {
        &self.entries[index].control.layout
    }

    /// A handle → (entry index, port), checking it's exposed.
    fn locate(&self, handle: &impl PortHandle) -> Result<(usize, usize), EngineError> {
        let index = self
            .entries
            .iter()
            .position(|e| e.control.layout.tree == handle.port_tree())
            .ok_or(EngineError::ForeignHandle)?;
        Ok((index, self.layout(index).handle(handle)?))
    }

    fn find_id(&self, id: InterfaceId) -> Result<(usize, usize), EngineError> {
        self.entries
            .iter()
            .enumerate()
            .find_map(|(i, e)| e.control.layout.by_id(id).ok().map(|port| (i, port)))
            .ok_or(EngineError::UnknownInterface(id))
    }

    /// Link unresolved mailbox requests to their one provider in another
    /// workstream (or an unexposed corner of their own), skipping links
    /// already made. Problems are left for [`check_tags`](Self::check_tags).
    fn resolve_tags(&mut self) {
        let mut pending = Vec::new();
        for ws in 0..self.entries.len() {
            for &port in &self.layout(ws).unresolved {
                let port = port as usize;
                if let Some(&[provider]) = self.engine_candidates(ws, port).as_deref() {
                    pending.push(orient((ws, port), provider, self.layout(ws).port(port).kind));
                }
            }
        }
        for (from, to) in pending {
            let ids = (self.layout(from.0).port(from.1).id, self.layout(to.0).port(to.1).id);
            if self.tag_links.contains(&ids) || self.check_pair(from, to).is_err() {
                continue;
            }
            if self.connect_ports(from.0, from.1, to.0, to.1).is_ok() {
                self.tag_links.push(ids);
            }
        }
    }

    /// For an unresolved request: the providers it could link to across the
    /// engine (exposed by their roots). `None` if it can't be linked from
    /// outside its tree: a port (never crosses workstreams), or not exposed.
    fn engine_candidates(&self, ws: usize, port: usize) -> Option<Vec<(usize, usize)>> {
        let layout = self.layout(ws);
        let info = layout.port(port);
        let tag = info.requests?;
        if !info.kind.is_mailbox() || !layout.exposed[port] {
            return None;
        }
        let candidates = self.providers(tag.id, info.kind.partner());
        Some(candidates.into_iter().filter(|&c| c != (ws, port)).collect())
    }

    /// Exposed interfaces of `kind` providing `tag`, in every workstream.
    fn providers(&self, tag: TagId, kind: InterfaceKind) -> Vec<(usize, usize)> {
        let mut result = Vec::new();
        for (ws, entry) in self.entries.iter().enumerate() {
            let layout = &entry.control.layout;
            for port in layout.exposed_ports() {
                let info = layout.port(port);
                if info.kind == kind && info.provides.is_some_and(|t| t.id == tag) {
                    result.push((ws, port));
                }
            }
        }
        result
    }

    fn only_provider(&self, tag: TagId, name: &'static str, kind: InterfaceKind) -> Result<(usize, usize), EngineError> {
        match self.providers(tag, kind).as_slice() {
            [] => Err(EngineError::UnknownTag(name)),
            &[one] => Ok(one),
            many => Err(EngineError::AmbiguousTag {
                tag: name,
                candidates: many.iter().map(|&(w, p)| self.path(w, p)).collect(),
            }),
        }
    }

    /// Whether outbox `from` may be linked to inbox `to`: same type, and
    /// real-time safe.
    fn check_pair(&self, from: (usize, usize), to: (usize, usize)) -> Result<(), EngineError> {
        let (out, inb) = (self.layout(from.0).port(from.1), self.layout(to.0).port(to.1));
        if out.type_id != inb.type_id {
            return Err(EngineError::TypeMismatch {
                from: self.path(from.0, from.1),
                from_type: out.type_name,
                to: self.path(to.0, to.1),
                to_type: inb.type_name,
            });
        }
        self.check_realtime(from.0, from.1)
    }

    /// For display: a port's path starting with its workstream's label.
    fn path(&self, ws: usize, port: usize) -> String {
        join(&self.entries[ws].label, &self.layout(ws).port(port).path)
    }

    fn connect_ports(&mut self, from_ws: usize, from_port: usize, to_ws: usize, to_port: usize) -> Result<(), EngineError> {
        self.check_realtime(from_ws, from_port)?;
        let inbox = self.layout(to_ws).port(to_port);
        let mailbox = inbox.mailbox.clone().expect("inboxes have mailboxes");
        if self.layout(from_ws).realtime
            && let Some(fns) = inbox.mail
        {
            // The real-time thread will send to it: fixed-size from now on
            // (allocated here, on the control thread), so sending never grows it.
            (fns.make_fixed)(&*mailbox);
        }
        self.entries[from_ws].control.add_target(from_port, mailbox)?;
        self.revision += 1;
        Ok(())
    }

    fn sender_port<M: Message>(&self, ws: usize, port: usize) -> Result<MailSender<M>, EngineError> {
        let layout = self.layout(ws);
        let mailbox = layout.port(port).mailbox.clone().and_then(|m| m.downcast::<Mailbox<M>>().ok());
        let mailbox = mailbox.ok_or_else(|| wrong_type(layout, port))?;
        Ok(MailSender { mailbox })
    }

    fn listen_port<M: Message>(&mut self, ws: usize, port: usize, delivery: Delivery) -> Result<MailReceiver<M>, EngineError> {
        self.check_realtime(ws, port)?;
        let (receiver, mailbox) = receiver::<M>(delivery, self.layout(ws).realtime);
        self.entries[ws].control.add_target(port, mailbox)?;
        self.revision += 1;
        Ok(receiver)
    }

    fn check_realtime(&self, ws: usize, port: usize) -> Result<(), EngineError> {
        let layout = self.layout(ws);
        let info = layout.port(port);
        if layout.realtime && info.mail.is_some_and(|f| f.drops) {
            return Err(EngineError::NotRealtimeSafe { path: info.path.clone(), type_name: info.type_name });
        }
        Ok(())
    }
}

/// (outbox, inbox) for a request and its provider.
fn orient(request: (usize, usize), provider: (usize, usize), request_kind: InterfaceKind) -> ((usize, usize), (usize, usize)) {
    if request_kind == InterfaceKind::Outbox { (request, provider) } else { (provider, request) }
}

fn wrong_type(layout: &Layout, port: usize) -> EngineError {
    let info = layout.port(port);
    EngineError::Access(AccessError::WrongType { path: info.path.clone(), actual: info.type_name })
}
