//! Workstream phases: **Begin, Parallel, End** (design §3a, decisions
//! 28–29).
//!
//! ```text
//!  Phased (root)
//!  ├── Begin      on the workstream's thread: waits / paces, drains inputs,
//!  │              provides per-step values by tag
//!  ├── Parallel   the computation, on rayon's pool, as parallel as the
//!  │              links allow
//!  └── End        on the workstream's thread: publishes results
//! ```
//!
//! Each phase's block is labelled by **what it does**, not by its phase
//! (owner, 2026-12-05): its type's name in words (`AwaitFrames` → `await
//! frames`), or a label given with [`Phased::named`]. Which phase a block
//! is in travels separately ([`BlockInfo::phase`](crate::BlockInfo)).
//!
//! Every block of `begin`'s subtree runs before every block of
//! `parallel`'s, and those before `end`'s, whatever the links say; a port
//! link pointing back (from a later phase to an earlier one) is a build
//! error.
//!
//! **Looping** doesn't need phases: after a step, a workstream steps again
//! if **any** of its blocks has a `bool` output tagged [`SHOULD_LOOP`]
//! that's `true` ([`Workstream::should_loop`]).
//!
//! **Skipping the Parallel phase**: a Begin block with a `bool` output
//! tagged [`RUN_PARALLEL`] that's `false` after Begin has run skips the
//! step's Parallel phase (End still runs). For a workstream whose world is
//! lent to another for a while (the scene editor's, during Play): none of
//! its Parallel blocks may touch it then.
//!
//! [`Workstream::should_loop`]: crate::Workstream::should_loop

use std::borrow::Cow;

use crate::{Block, Child, Ports, Registrar, Tag};

/// The tag of a `bool` output that asks for another step: a workstream
/// steps again if any block's is `true` (in any phase, or with no phases).
/// None, or all `false`: the workstream has finished.
pub const SHOULD_LOOP: Tag<bool> = Tag::named("okami_block::should_loop");

/// The tag of a Begin block's `bool` output that says whether this step's
/// Parallel phase runs: it's skipped if any is `false` (Begin and End run
/// as ever). None: it always runs. Outputs in other phases don't count.
pub const RUN_PARALLEL: Tag<bool> = Tag::named("okami_block::run_parallel");

/// The tag of a `bool` output that asks for another step **in the same round**,
/// where workstreams take turns ([`Workstream::take_turns`]): the sim has more
/// than one tick due. With a thread of its own a workstream steps on anyway.
///
/// [`Workstream::take_turns`]: crate::Workstream::take_turns
pub const STEP_AGAIN: Tag<bool> = Tag::named("okami_block::step_again");

/// Which phase of a workstream a block belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Phase {
    Begin,
    Parallel,
    End,
}

impl Phase {
    pub const ALL: [Phase; 3] = [Phase::Begin, Phase::Parallel, Phase::End];

    /// `begin`, `parallel` or `end`: the phase's name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Phase::Begin => "begin",
            Phase::Parallel => "parallel",
            Phase::End => "end",
        }
    }
}

/// The root of a workstream that runs in three phases, one child each:
/// Begin, Parallel and End. Each step runs them in that order:
///
/// - **begin**, on the workstream's own thread: sets the pace. It may wait,
///   for mail or for the next tick, so the thread sleeps until there's work.
/// - **parallel**, on the shared thread pool: the work itself. Its blocks
///   run side by side wherever their links allow, and must never wait.
/// - **end**, on the workstream's own thread again: hands results on, and
///   says whether to step again (`should_loop`).
///
/// Each child is labelled by what it does: its type's name in words, or
/// what [`named`](Self::named) gave it.
///
/// The root does nothing itself and links nothing: the phases reach each
/// other by tag, or through their own children's links, like any siblings.
///
/// ```ignore
/// let ws = Workstream::build(Phased::new(Every::new(60.0), Scene::default(), Repeat))?;
/// let scene = ws.parallel::<Scene>().unwrap();   // the Parallel block, as its own type
/// ```
#[derive(crate::BlockDoc)]
pub struct Phased<B, P, E> {
    parts: Option<(B, P, E)>,
    /// Labels given with [`named`](Self::named), by phase.
    names: [Option<Cow<'static, str>>; 3],
    pub begin: Child<B>,
    pub parallel: Child<P>,
    pub end: Child<E>,
}

impl<B: Block, P: Block, E: Block> Phased<B, P, E> {
    pub fn new(begin: B, parallel: P, end: E) -> Self {
        Self {
            parts: Some((begin, parallel, end)),
            names: [None, None, None],
            begin: Child::default(),
            parallel: Child::default(),
            end: Child::default(),
        }
    }

    /// Label `phase`'s block `label` (what it does: `prepare frame`)
    /// instead of its type's name in words.
    pub fn named(mut self, phase: Phase, label: impl Into<Cow<'static, str>>) -> Self {
        self.names[phase as usize] = Some(label.into());
        self
    }

    /// The label `phase`'s block gets.
    fn label<T>(&mut self, phase: Phase) -> Cow<'static, str> {
        self.names[phase as usize].take().unwrap_or_else(|| type_words::<T>().into())
    }
}

/// `T`'s name in lowercase words, without its path or generics:
/// `AwaitVsCode` → `await vs code`, `JpegEncoder<X>` → `jpeg encoder`,
/// `GPUUploader` → `gpu uploader`. A default label for a block.
pub fn type_words<T: ?Sized>() -> String {
    let full = std::any::type_name::<T>();
    let name = full.split('<').next().unwrap_or(full);
    let name = name.rsplit("::").next().unwrap_or(name);
    let chars: Vec<char> = name.chars().collect();
    let mut words = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' {
            words.push(' ');
            continue;
        }
        if c.is_uppercase() && i > 0 {
            let before = chars[i - 1];
            let after_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            // A new word: after a lowercase letter or digit, or the last
            // capital of an acronym (`GPUUploader`: the `U` of `Uploader`).
            if before.is_lowercase() || before.is_ascii_digit() || (before.is_uppercase() && after_lower) {
                words.push(' ');
            }
        }
        words.extend(c.to_lowercase());
    }
    words
}

impl<B: Block, P: Block, E: Block> Ports for Phased<B, P, E> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl<B: Block, P: Block, E: Block> Block for Phased<B, P, E> {
    fn register(&mut self, r: &mut Registrar) {
        // Registered once per build; a rebuild brings a fresh `Phased`.
        let Some((begin, parallel, end)) = self.parts.take() else { return };
        // Keyed by phase, so a block's ID doesn't change with its label.
        let spec = |phase: Phase, label| crate::Spec::new(crate::Key::named(phase.name()), label);
        self.begin = r.child(spec(Phase::Begin, self.label::<B>(Phase::Begin)), begin);
        self.parallel = r.child(spec(Phase::Parallel, self.label::<P>(Phase::Parallel)), parallel);
        self.end = r.child(spec(Phase::End, self.label::<E>(Phase::End)), end);
        r.mark_phases([self.begin.index, self.parallel.index, self.end.index]);
    }
}

/// Keeps the workstream running: its `should_loop` output is always
/// `true` (tag [`SHOULD_LOOP`]), so the workstream steps again as soon as
/// a step ends, until it's stopped or rebuilt. Usually a phased root's
/// End.
///
/// It does no work and doesn't set the pace: the Begin phase does that
/// (waiting for mail, or for the next tick). Without any `should_loop`
/// that's `true`, a workstream runs one step and finishes.
#[derive(Default, crate::BlockDoc)]
pub struct Repeat {
    should_loop: crate::Out<bool>,
}

impl Ports for Repeat {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.should_loop = r.output("should_loop", true);
        r.provide(self.should_loop, SHOULD_LOOP);
    }

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for Repeat {}

/// A Begin block that **steps its workstream when mail arrives**: it waits
/// on its `mail` inbox, so the thread sleeps until a message comes, then
/// provides the newest message on its `latest` output for the Parallel
/// phase to read. Both are linked by tag (the inbox's and `latest`'s are
/// given when it's made).
///
/// - Several messages since the last step: only the newest is kept.
/// - The output keeps the last message until a newer one comes, so a step
///   that [timed out](Self::timeout) still sees the previous one (a
///   renderer redraws the last frame).
/// - A message that's replaced goes back out through the `returned`
///   outbox ([`returning`](Self::returning)): the sender can reuse it,
///   e.g. two messages circulating between a producer and a consumer
///   (blocks.md decision 27). Without a return tag it's dropped here.
/// - When the workstream is interrupted (shutting down) it returns at once
///   and changes nothing.
#[derive(crate::BlockDoc)]
pub struct AwaitMail<M> {
    inbox_tag: Tag<M>,
    latest_tag: Tag<Option<M>>,
    return_tag: Option<Tag<M>>,
    timeout: Option<std::time::Duration>,
    capacity: usize,
    pub inbox: crate::Inbox<M>,
    pub latest: crate::Out<Option<M>>,
    pub returned: crate::Outbox<M>,
}

impl<M: crate::Message + Sync> AwaitMail<M> {
    /// Wait for mail tagged `inbox` (no time limit); provide the newest as
    /// `latest`.
    pub fn new(inbox: Tag<M>, latest: Tag<Option<M>>) -> Self {
        Self {
            inbox_tag: inbox,
            latest_tag: latest,
            return_tag: None,
            timeout: None,
            capacity: 4,
            inbox: Default::default(),
            latest: Default::default(),
            returned: Default::default(),
        }
    }

    /// Step anyway if nothing came for this long (the Parallel phase then sees
    /// the previous message, or `None`).
    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Send replaced messages to whoever provides `tag`, for reuse.
    pub fn returning(mut self, tag: Tag<M>) -> Self {
        self.return_tag = Some(tag);
        self
    }
}

impl<M: crate::Message + Sync> Ports for AwaitMail<M> {
    fn register_ports(&mut self, r: &mut Registrar<'_>) {
        self.inbox = r.inbox("mail", crate::Delivery::Queue(self.capacity));
        r.provide(self.inbox, self.inbox_tag);
        self.latest = r.output("latest", None::<M>);
        r.provide(self.latest, self.latest_tag);
        self.returned = r.outbox("returned");
        if let Some(tag) = self.return_tag {
            r.request(self.returned, tag);
        }
    }

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl<M: crate::Message + Sync> Block for AwaitMail<M> {
    fn process(&mut self, io: &crate::Io) {
        if io.wait(self.inbox, self.timeout) == crate::Waited::Interrupted {
            return;
        }
        for message in io.receive(self.inbox) {
            let replaced = io.write(self.latest).replace(message);
            if let Some(replaced) = replaced {
                io.send(self.returned, replaced);
            }
        }
    }
}

/// An empty phase: a Begin or End with nothing to do. It has no ports
/// and does no work. A Begin that's `Nothing` doesn't wait, so the
/// workstream steps as fast as something else lets it (or once, if
/// nothing asks for another step).
#[derive(Default, crate::BlockDoc)]
pub struct Nothing;

impl Ports for Nothing {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for Nothing {}
