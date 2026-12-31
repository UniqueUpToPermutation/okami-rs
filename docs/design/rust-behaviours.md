# Design: behaviours in Rust

Status: built, 2026-12-27. Macro: `okami-behaviour-derive` (`behaviour.rs`, `cut.rs`).
Runtime: `okami-sim`'s `rust_behaviours.rs`, run by `RunBehaviours`.

## Owner's brief (2026-12-27)

> I think we should have an API to build behaviours in native Rust. I
> imagine some more complicated behaviours might actually be easier to
> implement and read in Rust than in the behaviours editor. The biggest
> question is how to handle scheduling, exposing variables, etc.
>
> I like the ease with which you can thread behaviours together (e.g., run
> a timeline and then do something else), is there a nicer way to do this
> in the Rust API?
>
> Async is very nice. Can we build that?

## 1. What one looks like

```rust
/// Opens when it's told to, and closes by itself.
#[behaviour]
pub struct Door {
    /// Seconds it stays open.
    pub open_for: f32,
    #[state]
    open: bool,
}

impl Default for Door { /* open_for: 2.0 */ }

#[behaviour]
impl Door {
    #[on(Signal::Open)]
    async fn open(&mut self, cx: &mut Cx, by: Sender) {
        if self.open {
            return;
        }
        self.open = true;
        cx.play(self.slide(cx, UP)).await;      // the timeline runs to its end
        cx.send(by.0, Signal::Opened);
        cx.wait(self.open_for).await;           // seconds
        cx.play(self.slide(cx, DOWN)).await;
        self.open = false;
    }

    /// Any other function is its own.
    fn slide(&self, cx: &Cx, to: Vec3) -> NewTimeline { ... }
}
```

```rust
game.behaviour::<Door>("Door")?;        // in the game's `game` function
```

```toml
[entity.Door]                           # in a scene
open_for = 3.0
```

Which to use: a graph for a few nodes of wiring, or what a designer turns; Rust for one
entity's logic with branches, maths or texts; a block for work over many entities.

## 2. Decisions

R1. **A behaviour is a component, and its fields its variables.** So
    Properties, scene files, queries, snapshots and the state sent to others
    are the ones there are. An entity has one of a type; what would be two
    of a graph is two entities, or one behaviour with a list.
R2. **`#[state]`** marks a field that's the behaviour's own memory: editors
    don't show it. (A scene file may still have it: a dump does.)
    `#[range(0.0..=1.0)]` and `#[color]` say what its numbers mean, for the
    Timeline ([timeline](timeline.md) T12).
R3. **The same scheduling as graphs**: `RunBehaviours`' waves
    ([behaviours](behaviours.md) §4). It reads the world as the step began, what it
    does lands at the step's end, a signal is heard in the next wave, and graphs and Rust signal
    each other alike. A wave's entities run in parallel. On one entity: its graphs first, then
    its behaviours in Rust, in the order the game gave them.
R4. **Its own fields change at once**, so of two signals in one step the
    second finds what the first did. **Graphs' variables too, since the same day**
    (they read the step's start before: a text typed and a Backspace in one step lost one).
    Everything else still lands at the step's end.
R5. **Nothing is called that isn't asked for**: which events a type hears is
    known from its `#[on]`s, so one with no `tick` costs nothing per step (but looking at its waits).
R6. **`async fn` waits, without futures** (§3).
R7. **What a function asks for is by type** (`FromSignal`): the signal's value (`f32`, `Entity`,
    ...), `Sender`, `Click`, `Key`. If it isn't that, the function isn't called:
    as a graph, the wrong type does nothing, and nothing panics.
R8. **An editor offers both kinds in one list** (owner, 2026-12-27): Properties' *Add behaviour*
    has the scene's graphs, then the game's behaviours in Rust (`registered_behaviours`, in the helper's
    `ready` as `rust_behaviours`), each with its struct's doc comment. A graph becomes a run of the entity's
    `Behaviour`, one in Rust the component it is; *Add component* lists neither.
    Each has an open button: a graph's shows it in the Behaviours tab, one in Rust's its struct in the code
    (`type_name`, found as a type's is in a block's details).

R9. **What moves and draws is a behaviour too** (owner, 2026-12-30: a game's custom blocks as
    behaviours where they can be): `cx.add_velocity` and `cx.teleport` tell kinematic bodies, moved
    in the same step (`RunBehaviours` has an `Out<BodyCommands>`: the solver runs after it);
    `cx.draw()` is debug drawing in the entity's scene; `cx.paint` changes a grid's cell. `tick` is heard
    after the step's signals from outside, so a character moves in the step its key arrives.

**A block or a behaviour?** One entity's logic is a behaviour. A block is for what decides
between many entities at once (who goes first of two cubes), makes entities, or runs in the
editor too. On a client only what's local or predicted runs its behaviours, so what everyone should see for
themselves about an entity of the host's (a ring over the goal) is a behaviour on a `Client` entity under it.

## 3. Waiting

A Rust future can't be copied, written down or read back. Everything in the sim's world must be: a
client goes back to the host's state every tick and steps again, perhaps from the middle
of a wait. So `#[behaviour]` cuts an `async fn` at its waits into **parts**, ordinary code in one
`match`, and what waits is **plain data**: which part is next, and the variables it needs.

```text
let mut n: u32 = 3;        Part0 {}      n = 3; go to Part1 { n }
while n > 0 {              Part1 { n }   if n > 0 { wait 1 s, then Part2 { n } } else { end }
    cx.wait(1.0).await;
    n -= 1;                Part2 { n }   n -= 1; go to Part1 { n }
}
```

| awaited | goes on | gives |
|---|---|---|
| `cx.wait(seconds)` | in the first step at least that much later | |
| `cx.play(timeline)` | in the step after the timeline's last | |
| `cx.signal(Signal::Close)` | in the wave the entity hears it, before what else hears it | its value, or a `Sender`; one of another type is let by |

- **Kept in `Waits<Parts>`**, a component beside the behaviour, numbered: so snapshots
  have it, and it's sent as state (`add_state`, "Door waits"). A timeline says in its `TimelineEnd`
  which wait is its own (`Then::Rust`), as it does a graph's node. One called off
  (`TrackControl::cancel`) takes its wait with it: what's after it never runs, as in a graph.
- **Times are the scene's**, which every program playing together has alike.
- **After a wait everything is read again**: `self` and what `cx` reads are as they are by then; variables
  and arguments are as they were.
- **Several wait at once**, also of one function: each its own variables. An entity that goes
  takes them with it.
- **Calling an `async fn`** (`self.open(cx, by)`) starts it, up to its first wait. (Unlike Rust's, which would do nothing.)
- **The parts are numbered by the code**, so only the same build can read another's: what playing together asks anyway.

What it asks of the code, each said by the compiler where it's broken:

- a wait stands by itself, `x.await;` or `let by: Entity = x.await;`, not inside an expression;
- a variable needed after a wait has its type written (a macro sees no types), and is something that can
  be kept (`Keep`: numbers, texts, vectors, entities, lists of them; `impl Keep for Paint {}` for a game's
  own). Only those needed: which, the macro works out;
- no references kept (what they point at may be gone);
- waits can be in `if`, `match`, `while`, `loop` and blocks; not in a `for`, whose iterator can't be kept, nor in a closure;
- a name kept can't be hidden by another of the same name.

## 4. Played with others

Nothing of its own: the behaviour and its waits are components, so an entity that's
`Server` has them sent when they change, and a predicted one's are gone back to and stepped again. (Graphs'
variables aren't sent.) A field that changes every tick is sent every tick; what a local
behaviour can do is better kept there.

What refers to entities is found by `Keep::map_entities`, which `#[behaviour]` calls for every field.

## 5. Tests

- `okami-behaviour-derive`: what the macro refuses, and what it says.
- `okami-sim/tests/rust_behaviours.rs`: branches, loops, `break`s and `return`s around waits; a sim
  gone back to every step of a door opening, waiting and closing, and stepped again, the same each
  time; the state sent in the middle of a timeline and of a time to another world, which goes on alike.
- In okami-demos: the blocks' `Roller`, the menu's `AddressField`.

## 6. Later

- Waiting for one of several things (a signal, or five seconds).
- Awaiting another `async fn` of the behaviour; a scene's animation played to its end.
- Making and removing entities from `cx`; taking a component away.
