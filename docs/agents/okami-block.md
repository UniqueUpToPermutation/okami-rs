# okami-block

Implementation of [design/blocks.md](../design/blocks.md), build-order
steps 1–3, 5a–5c: blocks, ports, interfaces, linking, the `Workstream`,
`#[derive(Ports)]`, mailboxes, the `Engine`, rebuilding while running,
linking by tag, phases, and the Parallel phase on rayon's pool. **Not yet:** delay blocks, the ECS, moving `okami-audio`
onto blocks.

## Files

- `block.rs`: the `Block` trait (`register`, `load`, `link`, `process`;
  only `register` is required). `In<T>`/`Out<T>`/`Child<B>` are `Copy`
  index handles. `Default` gives an unregistered handle, so block structs
  can `#[derive(Default)]`.
- `merge.rs`: `MergeMode {Single, Append, Sum}`, the `Merge` trait (sum for
  numbers, append for `Vec`), `Events<T: Stamped>` (appends sorted by
  timestamp, stably, by insertion: no allocation within capacity).
  A message type says when it happened by implementing `Stamped`.
- `build.rs`: build state, `Registrar`, `LoadContext`, `Linker`,
  interface dictionaries, `LinkError`/`BuildError`.
- `graph.rs`: `compile` (storage slots, merge steps, execution order,
  the `ParallelPlan`), `Layout`. Every `bool` output tagged
  `SHOULD_LOOP`, anywhere, is in `Layout::should_loop`; every Begin `bool`
  output tagged `RUN_PARALLEL` in `Layout::run_parallel`; every `STEP_AGAIN` one
  in `Layout::step_again` (`Workstream::step_again()`: another step in the same
  round, where workstreams take turns).
- `workstream.rs`: `Workstream::step` (inline, or with Parallel on the pool),
  `Io`, and the control API (`read`, `set`).
- `parallel.rs`: `configure_parallel_pool(threads)` (sizes rayon's
  global pool, names its threads `okami:parallel#N`; only the first call
  in a process can), `default_parallel_threads(heavy)` (cores less
  `heavy`, at least 1) and `parallel_threads()`. `Engine::set_heavy_thread
  (id, true)` declares a workstream with a compute-heavy thread of its own
  (audio's callback); `Engine::heavy_threads()` counts them.

## How a build runs (`Workstream::build(root)`)

1. **Register:** `root.register`. `Registrar::child` registers the child
   immediately (recursively), then stores it in the flat block table.
   Block *indices* (internal) follow registration order, so a parent comes
   before its children. Block *identity* is the `BlockId` (see Identity).
2. **Load:** in reverse ID order (children before parents).
3. **Dictionaries:** in reverse ID order. A block's dictionary holds its
   own ports, its children's dictionaries (display paths prefixed with the
   child's label), minus ports it marked `private`, plus its aliases. The root's dictionary is
   `Workstream::interfaces()`.
4. **Link:** each block is taken out of the table, `link` runs with a
   `Linker` that can see its children (`&l[child]` downcasts through
   `Any`, which is why `Block: Any`), and the block is put back. A port may
   be linked only if it's in **a child's dictionary**. That one check
   enforces decision 8 (a parent's own ports aren't in its children's
   dictionaries), decision 14 (descendants' floated ports are) and
   `private`.
5. **Compile:**
   - every output gets a storage slot;
   - a `Single` input with one link **shares the source's slot** (no copy);
   - an unlinked input gets its own slot holding its default: a **knob**,
     settable with `Workstream::set`;
   - a merging input with links gets its own slot plus a `MergeStep`
     (clear, then merge each source) that runs before its block.

   Execution order is Kahn's algorithm over the links' owners, picking the
   lowest ID when there's a choice (deterministic). A cycle →
   `BuildError::Cycle` (delay blocks aren't implemented yet).

## Running

- Slots are `AtomicRefCell<Box<dyn Any + Send + Sync>>` (crate
  `atomic_refcell`: `RefCell` with an atomic borrow flag). `Io::read` and
  `Io::write` return `AtomicRef`/`AtomicRefMut` guards (re-exported), so a
  block can hold reads and writes of *different* ports at once without
  `unsafe`, on any pool thread. No locks, no allocation (the no-alloc test
  still passes). `AtomicRef` has no `Display`: format `*io.read(..)`.
- **Port values are `Send + Sync`** (`Registrar::input`/`output`,
  `Merge`, knob setters, `AwaitMail<M>`, importer `Params`): on the pool,
  two blocks may read one output at once.
- **The pool** (decision 33): rayon's **global** pool, always: there's
  no setting (owner, 2026-12-02; `WorkPool` and `use_pool` are gone).
  `is_pooled()` says whether Parallel really runs there (not for real-time
  workstreams, nor without phases, nor when `ParallelPlan::parallel` is
  false: at most one Parallel block has ports). `rayon::in_place_scope`
  from the stepping thread. `graph::parallel_plan` (at
  compile time): the Parallel blocks (contiguous in the execution order:
  `order[start..end]`), `deps` (how many Parallel blocks each reads from, by
  port links, deduplicated), `dependents`, and per-step scratch
  (`remaining: AtomicU32`, `cells: Mutex<Cell>`: the block and its scratch memory). A
  pooled step: Begin inline (`run_inline`) → `run_pooled`: move the Parallel
  blocks into `cells` (pointer moves), reset `remaining`, then
  `rayon::in_place_scope`: spawn every block with no deps; each `Task::run`
  merges its inputs, runs the block (`Shared::run`, panics caught), then
  `fetch_sub(AcqRel)` on each dependent and spawns the one it brought to
  zero; after the scope, blocks move back and failures are recorded →
  End inline. The `Mutex` per block is uncontended (one task per block);
  it only lets `Block: Send` cross threads safely. `Io` has `pooled`:
  `Io::wait`/`sleep` panic there (the block is switched off). Tests:
  `tests/pool.rs` (parallel meeting, diamond with a `Sum` merge, two
  workstreams on one pool, failures, inline cases).
- **Scratch memory** (`Io::scratch() -> &bumpalo::Bump`): for lists a block
  builds and drops in one `process`: `iter.collect_in(io.scratch())`,
  `bumpalo::collections::Vec::new_in(io.scratch())`. `Shared::run` resets it
  before the block runs; the biggest chunk is kept, so a warm step allocates
  nothing. One per Parallel block (`graph::Cell`; not per pool thread: a block
  waiting for rayon work of its own may run another block on the same thread
  meanwhile), one for all the blocks run inline (`Graph::scratch`). It borrows
  from `io`, so keeping it in the block, an output or mail doesn't compile
  (std's `Vec` can't take an allocator in stable Rust; bumpalo's own does).
  `Bump` isn't `Sync`: work given to rayon keeps arenas of its own in the
  block's state (`RunBehaviours`' `Runner`s). Panics on a real-time
  workstream. Tests: `tests/scratch.rs`; how often a sim step allocates has a
  limit per example, `okami-examples/tests/allocations.rs`.
- `Io` refuses ports of other blocks (panic → block disabled).
- A panicking `process` is caught: the block is set to `None` and listed by
  `Workstream::disabled()`; the rest keep running. `Io::fail(message)`
  does the same without a panic, once `process` returns;
  `Workstream::failures()` gives each switched-off block's path and
  message (the panic's message, if any). Used by the engine's startup
  workstream to fail a module.
- `Registrar::child_boxed(spec, Box<dyn Block>, type_name)`: a child of
  a type unknown at compile time (no typed handle; link it by tag). The
  engine's startup/shutdown roots use it. (Its `Box` is dropped
  on the workstream's thread. Revisit for real-time workstreams.)
- Composites without a routine are still visited (a no-op call). That's
  cheap; skip them if profiles ever say otherwise.

## `#[derive(Ports)]` (crate `okami-block-derive`)

`Block: Ports`. Registration runs `register_ports` (generated) and then
`Block::register` (optional, hand-written). Every block derives `Ports`,
even with no annotated fields, because `Ports` is a supertrait.

- `#[input(name, default, merge)]` on `In<T>`, `#[output(name, initial)]`
  on `Out<T>`, `#[child(name, init)]` on `Child<B>`, `#[private]` next to
  a port. Missing values use `Default::default()`. The expressions run
  inside `register_ports`, so they may use `self` (`default =
  self.initial`).
- Fields register in declaration order. Fields without attributes are
  plain state.
- What a derive can't express (ports that depend on configuration, private
  flags or aliases on *children's* ports via `Registrar::get`) goes in
  `Block::register`, which runs after the derived part.
- Generated code names `::okami_block::...`, so the derive only works
  outside the `okami-block` crate (tests and doctests are outside).
- **The struct's doc comment becomes `Ports::doc`** (the `///` lines,
  joined, one leading space stripped), carried by `BlockInfo::doc` and
  `BlockSnapshot::doc` to VS Code, where it's the block's **Description**
  under its type in the details. A hand-written `Ports` impl gets the same
  from `#[derive(okami_block::BlockDoc)]` on the struct (an inherent
  `BLOCK_DOC` const) and `fn doc(&self) -> &'static str { Self::BLOCK_DOC }`.
  **Every block has one**: start with a plain sentence saying what it's for
  (someone inspecting a running engine reads it), then the details. Write
  the doc's links as rustdoc links; the view shows their text only.
- The macro checks the handle type of each field (`#[output]` on an `In`
  is an error) and reports **all** bad fields at once, with spans. It uses
  syn 2 (also in the tree: syn 3, pulled in by other crates).

## `#[derive(Describe)]` and port schemas

- The trait and data (`Describe`, `TypeDesc`, `Shape`) live in
  `okami_core::describe` (plain data, no dependencies), so okami-core
  describes its own types by hand (a macro whose exhaustive pattern breaks
  the build if a struct gains a field; a `match` per enum). okami-block
  re-exports the module and the trait, and the derive
  (`okami-block-derive`) generates `shape(depth)`.
- **Autoref specialization** (`Probe`, `ViaDescribe`, `ViaUnknown`):
  `(&&Probe::<T>::new()).type_desc(d)` uses `T`'s `Describe` if it has
  one, else names it (`Shape::Unknown`). Only works where `T` is concrete,
  i.e. in macro output. The `Describe` derive uses it for field types (so
  they needn't all implement it; type parameters get a `Describe` bound);
  the `Ports` derive uses it per port (`describe_port(&self.field)` →
  `Registrar::describe`), so hand-written `register` code and generic
  blocks record no schema.
- Schemas go `PortEntry` → `PortInfo` → `InterfaceSnapshot.schema` →
  the protocol. Built at registration (off the stepping thread), cut at
  `describe::DEPTH` (8) levels.

## Mailboxes and the engine (step 2)

- `mail.rs`: `Mailbox<M>` is **lossless** (owner, 2026-12-03): a
  `crossbeam_queue::SegQueue` that grows as needed. It becomes
  **fixed-size** (a `OnceLock<ArrayQueue>` of the delivery's capacity,
  set once and never unset) when a real-time thread is involved: an inbox
  of a real-time workstream (fixed when built), an inbox a real-time
  outbox is connected to (`Engine::connect_ports`, via
  `MailFns::make_fixed`, on the control thread), a listener on a
  real-time outbox (`receiver(delivery, realtime)`). Fixed queues
  `force_push`, evicting the **oldest** when full; the evicted one is
  freed on the sender's thread and counted (`dropped`). `take` drains the
  lossless queue first, so what was queued before the switch still comes
  first. `Delivery::Latest` is always fixed with capacity 1 (replacing
  isn't counted). `Delivery::Queue(n)` defaults to 64 (only used when
  fixed).
- Interfaces now have an `InterfaceKind`: `In`, `Out`, `Inbox`, `Outbox`.
  Mailbox ends are stored as "ports" internally (same handles, names,
  visibility and `private`), with `MailFns` (type-specific function
  pointers) instead of values.
- Linking: `Linker::connect_mail(outbox, inbox)` or `connect_ids`
  (which accepts either kind of pair). The visibility rules are the same as
  for ports. Fan-in and fan-out are unlimited; a duplicate pair is ignored.
  Mail links **don't affect execution order**.
- Compile: each inbox gets an `Arc<Mailbox<M>>`; each outbox gets a
  `Vec<Arc<Mailbox<M>>>` of targets (type-erased as `Box<dyn Any>`).
- Step: first, each inbox's **budget** is set to the number of messages
  waiting. `Io::receive` yields at most that many, so messages sent during
  the step (even by blocks earlier in the same step) wait for the next one.
  Unread messages stay queued. `Io::send` clones the message for all
  targets but the last; with no targets, the message is simply dropped.
- `Workstream::build_realtime`: **every** outbox's type must satisfy
  `!needs_drop` (not just connected ones: sending to an unconnected outbox
  also drops on the sending thread). The engine checks again when
  connecting.
- `Engine` (`engine.rs`): workstreams by `WorkstreamId` (labels are for
  display). `connect_mail(outbox, inbox)` takes handles (they carry their
  tree tag, so the engine finds the workstreams itself);
  `connect_mail_ids` takes `InterfaceId`s. `sender(inbox)` → `MailSender`
  (`Clone`, for the host thread and tests; a thread that isn't one is
  better a workstream, or a `Forwarder`); `listen(outbox, delivery)` →
  `MailReceiver` (for the host and tests); `_id` variants of both.
  `root::<R>(id)` / `get(child)` reach handles. `take(id)` moves a workstream out to its thread (it's
  `Send`); `step_all()` steps all of them in order on one thread.
  Connections are made before the workstreams start; changing them while
  running is step 3.

## Swapping while running (step 3)

- **Control / runner split** (`control.rs`, like `okami-audio`'s
  engine/processor). `Workstream` is the runner (graph + target table +
  queue ends). Its `Control` (layout, target lists, engine-made links, queue
  ends) stays with it until `Engine::add` takes it over; the engine keeps
  it even after `take`.
- `Command`s (control → runner, `rtrb`): `Swap(Box<Swap>)`,
  `Targets(Box<TargetTable>)`, `Set { slot, value }`. They're applied at
  the **start of `step`** by moving pointers only, and only while the
  garbage queue has room. What they replace comes back as `Garbage` and is
  freed by `Control::collect_garbage` (engine methods call it; standalone
  non-real-time workstreams call it after each step).
- **Stable indices** (`build.rs`): `Build::new(.., previous: Some(&Layout))`
  gives each block and interface whose ID existed before the same index;
  new ones get fresh indices; indices are **never reused**. So
  `build.blocks` and `build.ports` are sparse (`Option`), with
  `build.order` holding registration order. Handles from before a rebuild
  stay valid; a handle to a removed interface gives `AccessError::Gone`.
- **What carries over** (`Swap`):
  - **The fresh instance always runs,** so configuration and child handles
    come from the new build.
  - `carry_blocks` (same `BlockId` and Rust type): the runner calls
    `fresh.carry_state(old)` (derived: swaps `#[state]` fields), then
    `fresh.carry_over(old)` (optional hand-written hook). The old instance
    goes back as garbage. A crashed (switched-off) block starts fresh.
  - `keep_slots`: values of outputs and knobs whose port still exists
    with the same ID, kind and type (the slot boxes are swapped).
  - **Inbox mailboxes** are reused (`compile(.., previous)`), so
    `MailSender`s and other workstreams' links keep working.
  - **Engine-made links** live in `Control::external` by outbox
    `InterfaceId` and are re-added when compiling.
- `Layout` (`graph.rs`, `Arc`-shared): everything both sides need to check
  handles and IDs (`handle`, `typed`, `by_id`, `knob_slot`), plus the
  per-port slot, mailbox and `MailFns`. Engine methods use the control's
  layout, so they work while the runner is on another thread.
- `tests/swap.rs` covers each rule (including rebuilding and setting
  knobs while a thread steps the runner). `tests/no_alloc.rs` proves that
  stepping, including applying swaps, knob settings and new links, never
  allocates on a real-time workstream.

## Identity (decisions 23–25)

- `ids.rs`: `BlockId` (a UUID), `Key` (u64, unique per block across ports,
  mailboxes and aliases), `InterfaceId { block, key }`, `Spec { key,
  label }` (what every `Registrar` method takes; `"name".into()` gives
  `Key::named("name")` plus that label), `WorkstreamId`.
- Root ID: `BuildOptions::id`, or random. Child ID: `parent.child(key)` =
  UUID v5 of the key in the parent's namespace, so it's deterministic.
  `Registrar::child_with_id` is for children created from data (IDs from a
  file). Duplicate child IDs are a registration error.
- `Key::named` is FNV-1a and `const`. The derive keys by the **field** name
  (not the label) or by `id = N`.
- Handles carry `tree` (a global counter per build). The `Linker` refuses
  foreign handles (`LinkError::ForeignHandle`), and so does `Workstream`
  (`AccessError::ForeignHandle`). From outside, a port must be **exposed by
  the root** (`AccessError::NotExposed`).
- Outside access: `ws.root::<R>()` and `ws.get(child)` reach handles;
  `ws.read(port)`, `ws.set(input, v)` and `ws.dropped(inbox)` take
  handles; `read_id`/`set_id` take `InterfaceId`s. `Linker::id()` and
  `id_of(child)` build IDs for `connect_ids`.
- Labels are free text, may repeat, and are never looked up. They only
  build display paths (`Workstream::disabled`, error messages,
  `Interface::path`).

## Tags (design §5a, decisions 30–31)

- `Tag<T>` (`ids.rs`): a `TagId` (u64, `Tag::named` hashes like
  `Key::named`) plus a name for display; `T` is what the interface
  carries, so `Registrar::provide(port, tag)` / `request(port, tag)` are
  type-checked by the compiler (via `PortValue::Value`). The derive takes
  `provides = expr` / `requests = expr` on `#[input]`, `#[output]`,
  `#[inbox]`, `#[outbox]`. Stored on `PortEntry` as an untyped `TagRef`.
- **In a tree** (`Build::resolve_tags`, after every block's `link`,
  before compile): requests are taken in registration order; ones
  already linked on their side are skipped (explicit links win). Walk up
  from the request's block's parent; at each ancestor, candidates are the
  partner-kind providers it **sees** (its children's dictionaries, the
  same rule as `Linker`). One → linked through `Build::link` (the code
  `Linker` also uses, so visibility, types and merge modes are checked
  the same way) and recorded in `tag_links`; several →
  `BuildError::AmbiguousTag`; none → go up. The walk stops where the
  request itself isn't seen any more (`private`). Unanswered requests go
  to `Layout::unresolved`: `Workstream::unresolved_tags()`.
- **Across workstreams** (`engine.rs`): only mailbox requests exposed by
  their root, matched against mailbox providers exposed by any root.
  `Engine::add` and `rebuild` link what has exactly one candidate
  (remembered in `Engine::tag_links` by `InterfaceId`s, so a re-run never
  adds a link twice; the link itself lives on as an engine-made link in
  `Control::external`). `add` stays infallible; `check_tags()` reports
  ambiguity, type mismatches and real-time violations, and
  `unresolved_tags()` the warnings (paths prefixed with the workstream
  label). The runtime (`okami-engine`) calls both once every module is
  configured: errors are logged as a failure of `"engine"`, warnings with
  `log::warn!`.
- `Engine::sender_tag(tag)` / `listen_tag(tag, delivery)`: the one
  exposed inbox / outbox that *provides* the tag (none →
  `UnknownTag`, several → `AmbiguousTag`).
- Snapshot: `InterfaceSnapshot::{provides, requests}` (`TagSnapshot`),
  `Link::by_tag`, `EngineMailLink::by_tag`, `EngineSnapshot::unresolved`.
- **Not yet:** an engine tag link isn't removed when a rebuild makes it
  stale (the request now linked in-tree, or a closer provider), the same
  as for `connect_mail`; tags from data (patch files) need a by-ID
  `Registrar` call.
- Tests: `tests/tags.rs`, one per rule.

## Phases (design §3a, decisions 28–29)

- `phases.rs`: `Phased::new(begin, work, end)` is a root with three
  children, **labelled by what they do** (owner, 2026-12-05): the child's
  type in words (`type_words::<T>()`: `AwaitFrames` → `await frames`), or
  a label given with `.named(Phase::Begin, "prepare frame")`. Their keys
  stay `begin`, `parallel`, `end`, so IDs don't change with the label.
  Paths use labels (`render/prepare frame/gpu uploader`), so tests that
  find a block by path follow the label. `okami_ecs::phased` labels the
  Parallel block after the work, not `EcsParallel`. Named by hand: render
  (`prepare frame`, `draw frame`), sim (`pace step`, `simulate`),
  `add_paced` (`pace`), the VS Code writer (`await mail`, `write to vs
  code`). Which phase a block is
  in shows in the details (a `phase` row) and in the Workstreams sidebar
  (`Begin · RenderBegin`). Its `register` calls the
  crate-private `Registrar::mark_phases` (an error anywhere but the root),
  which sets `Build::phases`. `Repeat` (End: `should_loop` output, always
  `true`, tagged `SHOULD_LOOP`) and `Nothing` (an empty phase) are ready
  made. `Phase { Begin, Parallel, End }` (`name()`: the key, and the name on the wire).
- Compile (`graph.rs`): `phases_of` gives every block of each subtree its
  phase (`BlockInfo::phase`; the root has none). `execution_order` first
  refuses a port link whose source's phase is later than its target's
  (`BuildError::PhaseOrder`), then picks the ready block with the lowest
  (phase, registration position), so phases run in order.
  `flag_ports`: **every** `bool` output tagged `SHOULD_LOOP`, in
  any block, phased or not (`Layout::should_loop`; owner, 2026-12-02).
- **Skipping Parallel** (`RUN_PARALLEL`, `run_parallel_ports`): after
  Begin runs, `step_with` reads Begin's `RUN_PARALLEL` outputs; if any is
  `false` the Parallel phase doesn't run this step (End does). Its blocks'
  outputs keep their last values; their inboxes keep their mail. For a
  workstream that lends its world (the scene editor's during Play).
- `Workstream::should_loop()` reads those slots after a step: `true` if
  any is (no allocation; `false` without one); `is_phased()`;
  `parallel::<P>()` / `Engine::parallel::<P>(id)` reach the Parallel block as its own
  type, or, if it isn't a `W` (an ECS wraps it in `EcsWork<W>`), the first
  block of type `W` in the Parallel phase, in registration order
  (`root::<R>()` gives the `Phased`).
- The snapshot has `BlockSnapshot::phase`. Tests: `tests/phases.rs`.
- **Waiting in Begin** (`wake.rs`): `Io::wait(inbox, timeout) -> Waited
  { Ready, TimedOut, Interrupted }` and `Io::sleep(duration)`. A
  `Waiter` (`Mutex<Option<Thread>>` + `AtomicBool waiting`) lives in every
  `Mailbox` and in the workstream's `Interrupt`; `Mailbox::post` calls
  `notify` (fence, `try_lock`, `unpark`: never blocks). The waiter
  registers, fences, re-checks, then parks, so no wake-up is lost (the
  2000-message ping-pong in `tests/wait.rs` would hang otherwise). When
  mail arrives during `wait`, the inbox's budget is raised to what's
  there, so this step can take it. **Links made during `wait` aren't in
  effect in that step** (commands apply as a step begins): what it sends
  misses them, so mail meant for a new listener goes out a step later
  (okami-vscode's `WriteVsCode`). `Io::wait_any(&[AnyInbox], timeout)`
  waits on several inboxes at once (the scene editor's `AwaitEditor`:
  commands, frames back, frames unsent): `AnyInbox::from(inbox)` erases
  the message type (a fn pointer that downcasts the mailbox to the
  crate-private `Pending` trait: its count and its `Waiter`); it
  registers with every inbox's waiter, then parks once; `Ready` if any
  has mail. `Workstream::interrupter()` →
  `Interrupter::interrupt()` (sticky: later waits return at once).
  `Workstream::take_turns()` (one thread for all: design/web.md): waits
  return at once too, `TimedOut` with a time limit, else `Interrupted`,
  while `Io::is_interrupted()` stays false.
- `AwaitMail<M>` (`phases.rs`): Begin block; inbox `mail` (provides the
  inbox tag), output `latest: Option<M>` (provides the latest tag),
  outbox `returned` (requests the `returning` tag, if any). Ports are
  registered by hand (tags are fields). Tests: `tests/wait.rs`.
- **Taking an input's value** (decision 32): `Registrar::takes(input)`
  (`#[input(take)]`) sets `PortEntry::takes`; `Io::take(input) -> T`
  (`T: Default`) does `mem::take` on the input's slot, so the value moves
  instead of being copied. **`Io::replace(input, value) -> T`** does
  `mem::replace` instead (same inputs only): the writer finds `value` in
  its output next step, e.g. an emptied buffer to refill (the sim gives
  Database store an emptied delta as it takes the full one). A `Single` input shares its source's slot, so
  `graph::check_takes` requires a take input to be the **only** input
  linked to that output (`BuildError::SharedTake`); merged and unlinked
  (knob) inputs have their own slot. `Graph::takes` / `Io::takes` mark
  the ports; `Io::take` on any other input panics (block switched off).
  Tests: `tests/take.rs`.

## Late blocks, marks and drain

For the ECS (docs/design/ecs.md), but domain-agnostic (`late.rs`):

- **Marks.** A port value type can implement `Marked` (`fn mark() ->
  Mark { kind: TypeId, info: Arc<dyn Any> }`). The derive finds it on
  every port and mailbox field by autoref specialization (`mark_port`,
  `ViaMarked`/`ViaUnmarked`, as `Describe`), calling `r.set_mark`; by
  hand: `r.mark(port)`. Stored in `PortEntry::mark`.
- **Late blocks.** `r.late_child(spec, block, LateScope::{Parallel, Tree})`
  registers the child normally and records it. In `Build::new`, after
  `resolve_tags`, `register_late` gives each (in registration order) the
  interfaces in its scope (not its own, nor late blocks' still to come:
  those before it are included, owner 2026-12-03, for `PropagateTransforms`) that are **still
  unlinked and marked**, as `Unlinked { port: AnyPort, phase, kind,
  type_id, type_name, mark, path }` (`phase`: of the owning block, `None`
  without phases), in registration order, through
  `Block::register_late(r, &unlinked)`. It declares ports by erased type
  (`r.output_of(spec, &PortType)`, `r.input_of(spec, &PortType, mode)`;
  `PortType::of::<T>()` / `merging::<T>()`, usually carried in the mark)
  and links them with `r.connect_late(from, to)` (no visibility check;
  recorded as a tag link, so it shows as hidden wiring; `LinkError::NotLate`
  outside `register_late`). Then it loads, dictionaries are rebuilt, and
  requests it answered leave `unresolved`. `LateScope::Parallel` without
  phases is a build error. Only ports: children added late aren't loaded.
  `Io::read_any`/`write_any(AnyPort)` reach erased ports as `dyn Any`.
- **Order edges** (`Build::order_edges`, block → block, no data):
  `r.order(first, then)` for two children of the registering block;
  `r.run_after_late(port)` in `register_late` (this late block after the
  port's owner). They order execution like links (`execution_order`, the
  pooled `ParallelPlan`'s dependencies) and a backwards one across phases is a
  `PhaseOrder` error. Not in snapshots yet. Database store uses them to run
  after every query reader and after database load.
- **`MergeMode::Drain`:** fan-in that *takes* each source
  (`Merge::drain`, default append-then-clear; `Vec` moves), so writers
  start each step empty. `MergeStep::drain`; sources are sorted by their
  owner's **execution order** at compile time (the later writer wins,
  decision 16, whatever order the links were made in). `check_takes`
  forbids any other reader of a drained output (`SharedTake`).
- Tests: `tests/late.rs` (toy marks `Ask` and `Notes`).

## Threads outside the engine (`forward.rs`, `Io::blocking`)

Owner, 2026-12-05: "It is fine if main is not part of the blocks system,
but everything else should be." Three pieces make that possible:

- **`Io::forward(outbox) -> Forwarder<M>`**: sends through a block's own
  outbox from a thread that can't be a workstream (a driver's callback). The messages go wherever the outbox is linked,
  so the link is in the graph. The workstream keeps a `Forwarding` per
  forwarder (by port index, stable across rebuilds) and hands it the
  port's new typed targets whenever it applies a `Targets` or `Swap`
  command (`apply_commands`); the forwarder holds them as
  `Mutex<Arc<Vec<Arc<Mailbox<M>>>>>`, locked only to copy the `Arc`. A
  dropped forwarder is forgotten on the next refresh. Refused (panics,
  switching the block off) on a real-time workstream: refreshing
  allocates. Get it once and keep it.
- **`Io::blocking(cancel, work)`**: runs `work`, which blocks outside the
  engine (a socket read), with `cancel` armed in the workstream's
  `Interrupt`: `Interrupter::interrupt` sets the flag, wakes waits, then
  takes and calls `cancel` (shut the socket), so `work` returns. Armed
  after the flag is set: `None`, `work` never starts. Not in a pooled
  Parallel phase (`may_block`). `Io::is_interrupted()` for loops.
  Stdin can't be cancelled portably: the preview's `stdin` workstream
  isn't joined at shutdown.
- **`WorkstreamThread::spawn(label, thread name, workstream)`**: a
  workstream stepped on its own thread while `should_loop`, until
  `halt()` (flag + interrupt, no wait) or `stop()` (halt + join). Used by
  okami-engine's runtime, okami-vscode's `Inspection`, the preview. To stop several, halt all first, then stop each.
- Tests: `tests/forward.rs`.

## Inspection

`Engine::snapshot()` → `EngineSnapshot` (`snapshot.rs`): workstreams,
block trees, interfaces, port/mail links and execution order, as plain
data, built from the control side's `Layout` (which keeps tree, links and
order for this). `Engine::revision()` counts structural changes (add,
rebuild, connect, listen, `set_icon`). `Engine::set_icon(id, name)`
gives a workstream a Codicon name for display (kept in the engine's
entry, so it survives `take` and rebuilds; `WorkstreamSnapshot::icon`). Used by `okami-vscode`; see
[okami-vscode.md](okami-vscode.md#the-snapshot-okami-blocksrcsnapshotrs).

## API notes

- `Block::in_editor()` (false unless a block says so): a sim block that
  shows the scene and should run in the scene editor too (okami-sim's
  `editor_blocks`, okami-editor's Parallel phase). The platform itself
  never reads it.

- `Registrar::get(child)` reads a child's handles during `register`, to
  pass them to `private`/`alias`. In `link`, `&l[block]` reaches any block
  of the tree (e.g. a grandchild through a child's `Child` field).
- `Linker::connect` / `connect_mail` are typed (checked by the compiler);
  `connect_ids` checks kind and `TypeId` at link time.
- **Step context:** `Workstream::step_with(&ctx)` hands every block a
  `&dyn Any`, read with `io.context::<C>()` (`None` from plain `step()`).
  That's how audio blocks get `AudioContext` without the platform knowing
  about audio.
- `Workstream::peek(port)` → `Option<Ref<T>>`: like `read` but never
  allocates, even on failure (for reading results on real-time threads).
- `Engine::set_id(InterfaceId, value)`: knobs by ID (an editor working from data).
- `Events::push` never allocates: it returns `false` and drops the event
  at capacity.
- `#[derive(Ports)]` emits `::okami_block::...` paths, so a crate using it
  needs `okami-block` as a **direct** dependency.
  `Linker::available()` lists what can be linked.

Tests: `tests/blocks.rs` (one per design rule, small arithmetic blocks)
and `tests/mail.rs` (mailboxes, engine, threads), all by handle or ID.

## Only leaf blocks process

`Shared::run` (workstream.rs) returns at once for a block with children:
composites are structure only (docs/design/scene-forest.md). Every `impl
Block` carries `#[okami_block::block]` (okami-block-derive's attribute),
which adds `fn defines_process(&self) -> bool { true }` when the impl's
`process` has a body other than `let _ = ..;` statements. `graph::compile`
lists blocks with children whose `defines_process()` is true in
`Layout::ignored_process`, logs a warning for each, and
`Workstream::ignored_process` returns their paths. An impl without the
attribute is never warned about. okami-block names itself `okami_block`
(`extern crate self`) so the attribute works inside it.
