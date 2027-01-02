# Multiplayer: a server, clients that predict

Draft, 2026-12-26; steps 1 and 2 built (the fixed tick, the ECS's history that the
renderer draws between ticks with, and snapshots). A game written once plays alone, or on a
server with clients: the server's sim is the truth, each client runs its own
sim ahead of it so its player answers at once, and corrects itself when the
server's state comes. The first game to play this way is okami-demos'
platformer.

## Owner's brief (2026-12-26)

- **History:** components stored across time as well as entities, so a client
  can rewind a few frames and step again. "It would be good for the renderer
  and simulation to know that their state is the state as of a certain frame."
- **Two ways to run:** as now (the sim triggers a frame, then waits for the
  renderer), or server and client, with a fixed tick, the sim and the renderer
  decoupled.
- **The same gameplay in both**, made of behaviours, signals and state
  machines. Entities are shared by default, or marked server, player or
  client. A **signal barrier** separates players from the rest, and another a
  player's controller from the player: signals crossing them cross the network. (The
  first barrier is now round what's predicted, and entities are local unless they're marked: §3.)

## Decisions (owner, 2026-12-26)

1. **State that affects gameplay is always in the ECS.** This narrows
   [scene-forest](scene-forest.md)'s "blocks keep their own state as fields":
   see §2.
2. **Client and server need a fixed tick. Playing alone steps once per frame drawn**,
   which has less lag. It changes while the game runs; the only setting is the
   server's tick rate.
3. **The client runs ahead of the server state it sees**, by enough ticks to
   make up for the lag.
4. **A full snapshot of a tick is the truth.** The client goes back to it and
   steps again only the ticks it's ahead by.
5. **At first it always rewinds**, whether it was right or not, so that
   rewinding is tested all the time.
6. **State says which frame it's from** (§5).
7. **The platformer first**, at 60 ticks a second. A fall restarts only the player
   who fell; the flag restarts the level for both.
8. **Entities are local unless they're marked `Server`**, and those are predicted or not
   (§3), rather than player or not. Not predicted is the default.
9. **The server sends state, clients send input** (§4). The server also sends the
   signals that go from what isn't predicted to what is, so that a hit or a death
   happens once.
10. **Input is signals**, of the game's own type, entering what's predicted from another
    workstream or from a local entity (§4). From the ui workstream to the sim:
    recorded for each tick, sent to the server, and kept to step again with.
11. **On a client, only its own player is predicted, and only it hears the controllers**
    (this replaces "other players are predicted too"). Others are as the newest snapshot
    has them. Two players bumping into each other is the hard case, and is tested from
    the start (§6). *(Refined, 2027-01-01: others **near one's own** are predicted while they are, §6, "Players who touch".)*
12. **A scene has its players in it, by number**; those nobody plays yet are disabled.
    Whoever joins when all are taken spectates (§3, "Players").

## 1. Timing and roles (proposal)

The timing follows from the role, and both change while the game runs: it starts
alone, and may join a server and leave it again.

| Role | Timing |
|---|---|
| `alone` | `Variable`: a step per frame drawn. The least lag |
| `host`, `client`; later `server` (a host with no window and no player of its own) | `Fixed`: a tick rate, the renderer decoupled |

**A host has one sim** (2026-12-26), not a server's and a client's side by side: its world
is the truth, and its player (number 1) plays in it directly, with no lag. The world knows
which it is (`okami_ecs::Role`: `Alone`, `Host { player }`, `Client { player }`; mail to
`ROLE`): a host steps everybody, but its own keys reach no other player.

**Timing is built** (`okami_sim::Timing`, mailed to `TIMING`; owner, 2026-12-26: "when
someone is not playing multiplayer we should use variable tick rate because there is
less latency"). The one setting is `[modules.sim] server_tick_rate = 60.0`, what a
server ticks at unless it's told another; a client takes its server's (`Fixed { rate }`).
(`fixed_dt` is something else, for tests: how long a step is, not how often steps run.)
The network switches it (§8): hosting or joined it's fixed, alone it's variable. The scene editor's Play steps
once a frame, as a game played alone does.

**The clock** (`TickClock`): each tick is due exactly a period after the last, however
late that one ran, and every step is exactly as long. Behind by more than `max_dt`,
what was missed is given up and the game slows down, rather than race after it.

**Drawing between ticks, by reading the past from the ECS** (owner, 2026-12-26: "the
way the renderer should blend is by being able to access previous states in the
ECS"). The sim's world numbers its frames, its deltas carry the number, so the
renderer's world has the same frames and keeps the one before (§7). What moves
(transforms, the camera, poses, the scene's time) is read as `Shown<T>`: between the
previous tick's value and the newest's. Culling, shadows and every kind of drawing
ask for that and know nothing of ticks.

**Values fade too:** what the game sets on materials (`InstanceValues`,
`MaterialValues`), tints, and sprites' and texts' sizes. A sprite's picture changes
at once, and so does a material's parameter that says `smooth = false` (which
picture, when something began: halfway between two is neither). Lights' own colours
still change on the tick, and debug drawing can't be blended: its lines aren't
anyone's, so nothing says which was which a tick ago. An effect that only needs to
know *when* it began is best made by its material from the scene's time.

Interpolation was removed on 2026-11-30 for its lag (blocks.md, decision 27): it's back
for a fixed tick only, where it costs a tick and what a tick takes to make. No
extrapolation: it shows things that never happened.

**When a tick is shown** (`AwaitDeltas`): the picture runs a period behind the clock,
and behind that by as long as ticks lately took to be made, so that the next is always
there when it's needed. A tick's delta waits until the picture has got to the tick
before.

**A jump** (`okami_ecs::Jump`, written on an entity in the step that puts it
somewhere) isn't blended, nor is what's under the entity. `BodyCommands::teleport`
writes it; a game's block or behaviour that sets a `Transform` far away doesn't yet
unless it writes `Jump` itself.

**On one thread** (the browser, [web](web.md)) a round steps the sim as many
times as ticks are due: none, one or several, up to a limit (`STEP_AGAIN`).

## 2. Gameplay state is in components

A snapshot holds components, so whatever else changes the game would survive a
rewind and be wrong. What a block may keep as fields:

- **A cache it can make again from components**: the collision world, a mesh.
- **What the player never notices**: whether something was logged already.

Everything else moves. What there was:

| State | Was in | Now |
|---|---|---|
| a runner's start, jump timers and facing | `Run::states` (platformer) | `Running` |
| the keys held | `Run::held` (platformer) | `Controls` |
| which behaviours had `on_start` | `RunBehaviours::started` | `Started` |
| the tick and its time | `StepClock` | the world's frame |
| a scene's time | `SceneClock::starts` | `SceneTime` |
| what a grid's brushes know of it | `GridKeeper::kept` | `Heard` |
| **mail in flight**: sent in one step, read in the next | a grid's edits, `SIGNALS` | `Messages`: read in the step they're sent |
| the keys held, and which way it faces | `Walk` (maze) | `Walking` |
| where an elevator is in its run | `Shuttles::runs` (maze) | `ShuttleRun` |

(The games' blocks in this table are behaviours in Rust since 2026-12-30, and these components their `#[state]` fields.)

Mail is easy to miss: a coin taken was erased by it. So the sim's own blocks tell each
other things in the tick (`okami_sim::Messages`, linked by type), and mail is for other
workstreams: input, which is recorded by tick (§4).

**The test that enforces it:** play, take a snapshot, play 10 ticks and keep the
result; go back, play the same 10 with the same input, compare. Any state left
outside shows up as a difference. It needs no network. The platformer has it
(`tests/rewind.rs`: 600 steps, each ten played twice, through a coin, spikes, a fall and
a win); the other demos will need it before they're played by several.

**A snapshot is the whole world** (`World::snapshot`, okami-ecs.md): every component is
`Clone`, and there's no list of types that count to keep right. What to leave out (what's
made from other things, local entities) is for the network's form of it, step 3.

## 3. What's shared: the server mark

**An entity is local, unless it's marked `Server`; what's `Server` may be predicted**
(owner, 2026-12-26: "by default we have all entities be "client", then we have a set of
entities be "server" and a set of entities within the server entities to be "predicted."
Then server is an explicit flag that the user has to toggle on an entity").

```toml
[entity.Server]
predicted = true      # left out: false
```

| | Local (unmarked) | `Server` | `Server`, `predicted` |
|---|---|---|---|
| the truth is | each program's own | the server's | the server's |
| on a client it's | stepped, once a tick | as the newest snapshot has it, drawn between two | stepped, ahead of the server |
| so it answers | at once | a round trip late | at once |
| and may be | another in each program | never wrong, only late | wrong, then corrected |
| goes back, and is stepped again | no | goes back | yes |
| for | the camera, the sky, what turns the mouse into signals, what never changes (walls, the ground) | enemies, what hurts, the score | players, jump pads, lifts, crates that are pushed, doors |

One rule follows, and the rest from it:

> **On a client, of what's shared only the predicted changes by stepping.** The rest of it
> changes only when a snapshot comes.

**Built** (okami-ecs `marks.rs`: `World::server`, `is_local`, `is_predicted`: what goes back, what's left
alone when steps are stepped again, what's recorded; `is_followed`: what a client leaves to the
host).

- **It goes down the tree**: what's under a server entity is too, and what a
  server grid's brushes make. The nearest mark counts.
- **`Client` is the way out**: under a server entity, it and what's under it are local after all (a
  sound, a name over a player, the camera on a walker's head).
- **So a scene's root is never marked**: all of it would be. What a game keeps about a whole
  scene goes on an entity of its own (the platformer's `rules`, with its `Level`).
- **But the scene's clock goes back wherever it is**: it's how far the steps have come, no
  entity's own. Its component says so (`Component::GOES_BACK`).
- **In a step stepped again** (`World::is_again`) a local entity is left alone: its
  behaviours don't run, and database store drops what's written to it (but for its world transform),
  and what a block spawned local (it did the first time, and that's still there). A timeline a
  behaviour makes is marked as its owner is.
- **What a forgotten mark does:** the thing goes its own way in each program, and nothing says so by
  itself. So the sim warns when a shared body meets one that moves and is local, and
  the Scene panel shows each entity's mark.

Another component, `PlayedBy { player }`, says which player an entity is (below).

- **Which to choose:** predict what a player touches, stands on or pushes. Don't
  predict what mustn't be taken back.
- **Why `predicted` is off unless said** (owner: "things will just appear laggy, but it is
  fine"): forgetting it makes something late,
  and still right. Forgetting to take it off would make deaths that didn't happen.
- **Other players aren't predicted**, though the file marks every player so
  (`World::is_predicted` knows whose is whose). They look smooth and right, a little
  late, and never jump about for a wrong guess. To one's own player they're a wall
  until the server says that they were pushed. If that's too sluggish they can be
  predicted again: whose is whose doesn't hang on the mark.
- **Kept in one place:** blocks run as they do now, over everything, and on a client
  database store drops what they wrote to anything shared and not predicted. A
  game's own blocks needn't know. A signal to such an entity (`paint`, to a grid) is
  dropped likewise.
- **To a body, one that isn't predicted is a wall**: a crate that isn't can't be pushed
  by the client, and moves when the server says.

### Brushes

What a brush makes (a grid's tiles, a CSG object's meshes and collider) is **derived**: worked out from the
grid's cells, or the object's primitives, and never more than that (owner, 2026-12-27).

1. **They're changed by signals**, whose whole effect is to write the ECS: the cells, a primitive. What's made
   of that is made in the next tick. *(Built for grids: the engine's signal `paint`, a vec4 of the cell and its number,
   from Rust (`SignalMail::paint`) or a behaviour's `send`; `PaintGrids` writes the grid. To come: signals for
   CSG objects, changed by nothing but their components.)*
2. **A brush isn't predicted.** A client signals its own player, as always (§4); the player, at the host,
   signals the brush. So the host can say no, and a wall goes a round trip after the key.
3. **The host applies it in tick N; the state of N has the new cells.** The client writes them as it goes back to N,
   and makes the brush again in N + 1, once, as the host did. Its own player is stepped again since, against the wall as
   it is.
4. **One that isn't shared is scenery:** everybody makes their own from the scene file (the CSG
   scene's courtyard). It can't change while playing together: refused, with a warning.

So **what a brush does is never dropped** (owner: "why are we throwing away edits/additions that brushes make to
begin with?"): it's made in whichever step it's heard of, one stepped again too, though the thing isn't shared. A new scene is always heard of in such a step: a client begins at the host's
state and catches up to be ahead of it. The rest of what's local is left alone there because it goes on from what it was and doesn't go
back (a camera easing after its player would rush ahead); what's derived comes out the same. The block says so, not the
thing: `#[output(initial = Store::derived())]` on what it writes (`Spawn`, `Despawn`, `DynamicStore` too). So a crate's
brush makes it whenever, and the block that lets it fall doesn't count there. Once made, it's as its source is: a local crate falls once a tick.

**Things made from other things aren't sent as they're made**: the tiles of a grid, the mesh of a CSG
object. Each side makes its own from the component they come from. **What happens to one since is**, as to any
other shared entity: a crate that was pushed, a goal that was reached. Each is called by what it was made from (§8).
A CSG object's meshes and collider never change by themselves, so nothing is said of them (`Component::made_changes`), but
they have such names too: a player's `Touching` refers to the collider. (Without, a client was told that it touched
nobody, never agreed, and was put right every tick: `two_walk_the_courtyard` in okami-demos, one time in four.)

**What a grid that isn't predicted makes may be**: the maze's crates and elevators say so themselves
(`Server { predicted: true }` on what the brush makes; the nearest mark counts), as a player pushes and rides
them. Its walls, and whether there is a crate, are the host's to say.

**Ids.** An `Entity` means something only within one process. On the wire an entity
from a scene file is its scene instance and its place in the file; a spawned one gets
a number from the server. *(Built: §8.)* Something a client spawns ahead of the server has to be
matched with the server's when that arrives (open).

### Players

**Built** (owner, 2026-12-26: "multiple player entities in the scene, identified by a number
(e.g., player 1, 2, 3, 4), by default players 2, 3, 4 are disabled and hidden until another
player joins the server"). A scene file holds every player who can play it, each where it
starts, so nothing is spawned over the network, and they're named alike everywhere:

```toml
[[entity]]
name = "player 2"
[entity.PrefabInstance]
prefab = "prefabs/runner.prefab.toml"
[entity.PlayedBy]
player = 2
[entity.Disabled]     # until somebody joins
```

- **`Disabled`: not simulated.** No query matches it or anything under it (but `EvenDisabled`), it
  hears no signals and doesn't collide. Anything else disabled is still seen and heard (owner,
  2026-12-31); **a player nobody plays isn't**, nor looked or listened through: it needn't be `Hidden`
  too (`World::is_unplayed`). The
  scene editor draws it and works on it like the rest, until ▶ (`Editing`, on the edited
  scene's root).
- **The sim is told who joined and left** (`PlayerChange`, mailed to `PLAYERS`); the
  `players` block takes `Disabled` off, or puts it on. That's for the server: a client has
  it from the snapshot. One who comes back goes on from where they left.
- **The network says which player is this program's own** (mail to `ROLE`; `World::role`,
  which isn't the game's state and isn't in snapshots).
- **The delivery rule** (`World::is_controlled_here`): a controller's signals reach the
  entities with the component it controls; on a host, of those, not other players; on a client only what's predicted
  there, so not other players, and its own local entities (the blocks scene's
  controller is one). Nothing is switched off, so nothing has to be kept in step with
  the snapshots.
- **More players than the scene has: they spectate** (owner). Their number is nobody's
  there, so nothing is their own, and their controllers reach nobody. The
  platformer's camera, which follows one's own runner, then follows the first.

### A jump pad

The pad is `Server`, predicted. Its behaviour sends `launch` to a runner that touches it, and
the runner's sets its velocity. The client is at tick 108, the snapshot it has is of
100.

1. **Tick 108, the client:** the runner touches the pad. Both are predicted, so
   `launch` reaches it now, and it flies at once.
2. **Tick 108, the server,** a little later: it has the same input, and does the same.
3. **The snapshot of 108 comes:** the same as the client had. Nothing is seen.

**If the client was wrong** (another player had pushed the runner off the pad): the
snapshot has it on the ground, the ticks since are stepped again from there, and the
drawing eases over to it.

**A pad that needs a second to recover** keeps that in a component. It's predicted, so
it goes back with the rest. If two players reach it at once, each sees themself
launched, and the server decides who was.

**Spikes** are the same scene the other way: not predicted, so their `hit` comes from the
server. A round trip late, and never taken back.

**That holds only for signals.** A signal says what it's from; a component a block writes
doesn't. The platformer's `Rules` used to write `Restart` onto a runner that touched
spikes: a client would have run that as a guess, whatever the spikes are marked. So what
mustn't be guessed has to be a signal: `Rules` sends `restart`, from the spikes, and the
runner's behaviour answers it.

## 4. What crosses the network

- **Client → server: the signals that enter what's predicted** from outside it, each with
  the tick it entered in.
- **Server → client: state**, each of one tick (what changed since the one the client has, §8), **and the signals**
  that tick sent from what isn't predicted to what is.

The state is what's true; the signals say what happened, so it can be shown.

**Input is whatever enters the predicted entities from outside the game both sides
step** (owner, 2026-12-26: "when a signal enters the set of predicted entities from either
client-only or from another workstream, it should be sent to the remote. This means
something like the controller in the blocks scene can exist purely client-only and then
movement is what is sent to the server"). Two ways in, one rule: it's recorded with its
tick, and sent.

| From | Example | Sent |
|---|---|---|
| another workstream | the platformer's controller (keys) → runner | `run`, `jump` |
| a local entity | the blocks scene's controller (mouse, a ray, the face under it) → player | `move`, with the face |

**Where it lands decides, not only where it's from** (owner: "the signal is only recorded if
it comes from another workstream and lands in the predicted set"): a click or a key that
reaches a local entity is heard by it, and neither recorded nor sent.

*(Built. The blocks scene's
`tests/rewind.rs`: a click, the camera turned since, and the steps again.)*

- **A local entity runs once a tick, and never again when ticks are stepped again.** The
  predicted ones then get what was recorded. So the ray is cast once, against what the
  player saw, and what they clicked can't change.
- **Each is recorded with its wave** (owner: "if a signal triggers a behaviour which sends
  another signal, the latter signal is in wave N+1 if the former is in wave N, in this
  instance, move will be in wave 1, but the server should replay it as such, so you not only
  need to send the signal, but also the wave it arrived in"). What another workstream
  sends is in wave 0. A local entity may answer a predicted one in the same tick: that's
  only a later wave.
- **In a wave, what enters is heard first**, then what the shared entities sent one
  another. Who sent it isn't there on the server, so it can't have a place by its sender.
- **The waves go on until the last recorded one**, though nothing may be pending between.
- **What's recorded is who got what**: a signal for each `Runner` is worked out once, as it
  enters.
- **Only one's own player can be sent to** (`PlayedBy`). The
  server refuses the rest, so the client doesn't send it, and says so in the log. To open a door, one's player is
  told, and tells the door.
- **To an entity that isn't predicted**, from a local one: dropped, and logged (to come,
  with the client's role: played alone, it's heard).
- **Signals only.** A local entity may read anything, but a field it sets, or a machine it
  fires, on a shared entity is dropped. A predicted one can't read a local one
  that changes: the server
  hasn't got it.
- **`on_click`, `on_key` and `on_mouse_move` are for local entities.** On a predicted one
  they'd enter unrecorded: refused in a multiplayer game (to come).

**No answer comes back by `from`.** The blocks' player keeps who asked while it rolls
(`asked.from`) and then tells them `arrived`. The server has no such entity, so the
first snapshot loaded forgets it, and the controller would wait for ever. So a local
entity looks at the player's state instead of waiting to be told. That is
right after a correction too. *(Built: the blocks' controller asks each step for the way from where its
player is (`own_player`), and sends every click; the player answers only when `idle`.)*

**Controllers beside the window** (built) turn keys, a gamepad or touches into the game's
own signals (`Run(1.0)`, `Jump(true)`, `Run(0.0)`), in the ui workstream, and mail them to
the sim.

- **A controller per scene, all running at once** (owner, 2026-12-26: "we ignore the
  signals for a scene that we're not currently running"). A program registers them
  (`Registry::controller`); they run beside the window's input and read it in the step
  it comes (`WINDOW_EVENTS`), and in the scene editor beside the played viewport's.
- **A controller has a component type it controls** (owner: "every controller has an
  associated component type. Then the signals are only broadcast to the entities that have
  that component type"): `impl Controller for .. { type Controls = Runner; }`, which
  registering one asks for. Its signals (`SignalMail::from_controller::<Self>`, mailed to
  `SIGNALS`) reach each entity with a `Runner` in the scenes playing; none has, nobody hears
  them. Two controllers may use a signal of the same name. Of several players',
  on a client, only its own does (§3, "Players").
- **So a signal is for one entity or for each with a component** (`To::Entity`, `To::Each`),
  from a controller or a block of the sim's alike.
- **`PlayerInput`, in the sim, records those that land on a predicted entity by tick**, and
  gives all to the game's blocks in the same step (`PLAYER_INPUT`), and to the behaviours
  with an `on` for them. `RunBehaviours` mails it those local entities sent. A tick
  stepped again gets what it had; what comes meanwhile waits for the next new one. The
  record isn't in the world: it's what happened outside, and going back mustn't change
  it. Ten seconds are kept.

There:

- **Behaviours get them as any signal** (`on { signal = "jump" }`), so they needn't know
  of keys, players or ticks.
- **A signal says what changed, a component what holds**: `Run(1.0)` sets the player's
  wish to run, kept in a component until `Run(0.0)`. A tick without signals changes
  nothing, so a player whose input is late just goes on.
- **None may be lost**: without its `Run(0.0)` a player would run for ever. A client
  sends each again until the server says that it has it. One that comes after
  its tick was stepped counts in the next, and isn't dropped.

**Signals between shared entities** go by whether each end is predicted:

| From → to | On a client | Over the network |
|---|---|---|
| predicted → predicted (pad → runner) | runs, as a guess | no: both sides run it |
| not predicted → predicted (spikes → runner) | dropped | **sent by the server** |
| predicted → not predicted (runner → a vault) | dropped | no: the server's own copy sends it |
| not predicted → not predicted | doesn't happen | no: its result is in the snapshot |

**Those the server sends** (a hit, a death; owner: "making sure that we don't trigger
things twice"):

- **To every client**, with the snapshot of their tick, numbered (the tick, the place
  in it). Sent again until the client says it has it; one it had already is dropped
  by its number. So each arrives exactly once, even if its snapshot was lost.
- **What it did to the game is in the snapshot already**: the health is lower. Run
  again by the runner's own behaviours it would count twice. So on a client it reaches
  only the local (`Client`) entities under the runner, which show it: a sound, a flash, the
  death's animation.

**Showing a predicted signal once.** The pad's `launch` also reaches local entities,
for its sound. But its tick may be stepped nine times, and a correction may move it by
a tick, or bring one the client had missed. So the client remembers what it showed
(which signal, from what, to what, when), and shows one only if there wasn't the same
within the last few ticks. A guess that was wrong may leave a sound that shouldn't
have been: accepted, since what mustn't be isn't predicted.

**Other things a tick does outside the sim** (`load_scene`, the log) come out only the
first time it's run.

## 5. Which frame state is from

Two different questions:

- **"As of": the tick this is known to be right for.** On a client the
  newest snapshot is right. What isn't predicted is still as of that, some ticks ago,
  and the renderer draws it between the last two snapshots. What's predicted has been
  stepped since, and is a guess, more so the longer ago that was. A component on the
  entity (`AsOf { tick }`), written when a snapshot is applied.
- **"Written": the tick a component last changed** (built: `World::written`, for
  types whose history is kept). It's what later lets the server send only what changed since a tick
  the client has.

They differ: a crate last moved at tick 90 and confirmed by the snapshot of tick
100 was written at 90, and is as of 100.

## 6. A client's tick (built)

The sim's `follow.rs` (`FollowHost`, in its Begin). Ticks are numbered as the host's, from the first
state of a scene on.

1. The host's next state, of tick **S**, is taken: a few wait, so uneven arrival isn't seen.
2. The world goes back to S: a snapshot is kept of each tick since. Only what this client
   steps itself goes back; what isn't predicted stays as the host said last.
3. The state is written into it. What was guessed right is the same already; else it's put
   right (`Corrected`), what the host doesn't mention being as the scene was made with.
4. S + 1 up to the client's tick is stepped, each with the input recorded for it, then the new
   tick, whose input is sent. Each is a whole step of the sim; only the last is drawn, and
   only in it are local entities stepped.

No state here: the tick is stepped, and nothing put right. None for 30 ticks: it stands still.

**How far ahead** (owner: "can we have the amount the client runs ahead depend on the latency?"): as
far as the network takes. The input for tick N must reach the host before it steps N. The
client says each tick where it is, and the host answers how early that came (`Got`, `InputSpare`).
`Lead` keeps a second and a half of those, and has all but the latest few come a tick early:

- **A little off:** ticks come up to 5% faster or slower. **More than two ticks late:** forward at once.
- **So it needs no latency, nor clocks that agree**, and an uneven network gets more than an even one.
- **Its own changes** are only heard of a round trip later, so what's heard is taken as if they
  hadn't been made. Else it would correct twice, and swing.
- **At most 30 ticks** ahead of the state (0.5 s at 60 a second): each is stepped again every tick.
  Further away, input comes late, and the host's state puts it right.

**Measured** (`app/tests/network.rs`, two programs on one computer, 60 ticks a second): 7 ticks ahead of the
state with nothing pretended, about 14 at a 120–160 ms round trip with 5% lost, 26 at 240–360 ms with 20% lost.
Of the first's 352 states 2 found something wrong, of the last's 221 18, by 0.18 at most, while
the two players ran into each other. Once both let go, all is the same in both to the last digit.

**A wrong guess** puts things somewhere else at once: another player turned round,
and is now half a metre from where they were drawn. The sim takes the server's word
immediately. **The picture takes it bit by bit** (built; owner, 2027-01-01: "add it to a correction variable that
every frame has a fraction of itself applied to the renderers state"):

- **The sim says what was put right.** Once it has stepped again to the tick last shown, what's now elsewhere than it
  was shown is listed with by how much: `Corrections`, on the scene's root, sent to the renderer with the tick.
- **The renderer's world keeps a correction per entity** (`okami_ecs::Correction`: moved, and turned): a new one is
  added to what's left of those before. Every frame takes a fraction of it away, by the time that passed, so it goes
  as fast at 60 frames a second as at 144. What's left is added as a `WorldTransform` is read to be drawn (`Shown`), so
  drawing, shadows, culling and the camera all have it, and none knows.
- **Never the sim's state.** What collides and what's sent is right at once.
- **`[corrections]` in `config/render.toml`:** `half_life` (0.1 s), and `furthest` (4 units): from further off it's there at
  once. So is what jumped (`Jump`).

**Players who touch** (built, 2027-01-01). One's own player is ahead of the host's last word, and the others are as of it: some
200 ms apart over the internet. Two who touched were bodies of two moments in one collision. Who jumped
with somebody on their head hit them where they'd stood long ago, and who was pushed was where they'd been before it. Now:

- **Others who may reach one's own player before the host says more are predicted too** (`near.rs`,
  `World::predict_players`), as if they went on doing what they do: near each other, all are of the same moment. By how they
  move and how far ahead this client is; through others too (a third on the second's head). Each is the host's again
  after half a second out of reach.
- **Their input is still theirs** (`World::is_own`): no key here reaches them, nor a signal of a local entity's. What they do next
  is known a trip late, and put right then.
- **Going ahead and coming back move them in the picture by what they do in that time**: eased, as any correction.
- **Somebody who still follows the host is a wall** to what's stepped here: they can't be pushed here, so they don't give way.
- **Who stands on somebody goes where they go, in the same step** (collision.md §11). It was the step after, so a rider left the
  ground at each jump of the one below, at the host too.

**Measured** (okami-demos' `app/tests/network_players.rs`, a 100–120 ms round trip, 2% lost each way): in the window of the one who
joined, one runner on another's head was drawn up to 0.4 off it as they ran and up to 0.3 as they jumped; now 0.02 at most.

Two runners sent at each other, with delay and loss, are a test from the first version on. Once input stops, both clients
must come to exactly the server's state. How far each correction moved a player is
measured, to see whether a change made it better or worse.

**What it costs:** with a state every tick, always going back, a client steps as many times a
tick as it's ahead. The platformer's step takes 1.1 ms in a debug build, so 13 of them nearly a whole tick. A
client that can't keep up (`MOST_TIME`) goes back every other tick only. §7 is how to do less.

## 7. History (begun)

With whole snapshots as the truth, going back is loading one: that needs no
history. History is for doing **less**:

- **Rewind only when wrong:** compare a snapshot with what the client had at that
  tick.
- **Send less:** only what changed since a tick the client is known to have. *(Built, §8, without the history: the host keeps the tick each component changed.)*
- **Look into the past on the server:** whether a shot hit where its player saw
  the target. Not needed for the platformer.

**Built** (okami-ecs `history.rs`), with the renderer its first user, a frame deep:
the world keeps the latest values as ever, and for chosen types
(`World::keep_history::<T>(frames)`) what each change overwrote ("it was X since
frame N", "it wasn't there"). `World::get_at(entity, frame)` is the owner's rule, the
latest entry at or before that frame. Ordinary reads cost nothing more, and an
entity that doesn't change has no entries. A deletion is an entry like any other,
a despawn too.

**Still to come:** taking a whole world back to a frame by its history (now it takes a
snapshot, a copy of everything: entities despawned since come back under their own ids).

## 8. Hosting and joining (begun)

```sh
OKAMI_HOST=1 cargo run -p app             # window 1: player 1
OKAMI_JOIN=127.0.0.1 cargo run -p app     # window 2: player 2
```

Or while it runs, as a scene's behaviours ask (`host_game`, `join_game`, `leave_game`: okami-demos' menu has a
switch, and an address to type); alone the sim steps once per frame, with others by the tick (§1).

Over **UDP**, as games do: TCP brings everything in order, so one lost message holds up all
after it, and here the newest makes the older worthless. What UDP leaves to us:

- **State** is said until it's there: each carries what changed since the last one the client
  says it has. A lost one needn't be sent again, the next carries it too; an older one arriving late is dropped.
- **Input** is said again until the host says that it has it.
- **Once-only things** (to come) are numbered and repeated until confirmed.
- **Size:** 1,200 bytes a datagram at most (`MAX_DATAGRAM`). A bigger snapshot goes in
  pieces; one missing, that snapshot is skipped.

**Built** (okami-net; [its page](../agents/okami-net.md)): whoever joins asks until it's
answered, gets the lowest number free, follows the host's scene and who's playing, and is gone
after 5 s of silence. `OKAMI_PRETEND=100,20,5` has what a program sends take 100 to 120 ms, and
loses 5% of it. The host's shared state goes to everybody each tick, and what each client's player
does goes to the host, so everybody is seen in every window. A client steps its own player ahead, and is put right (§6).

**So many players** (owner): `[modules.sim] max_players = 4`, whoever hosts too, in Project Settings. Another who asks to join is
told that it's full, and goes on asking. Where a scene has fewer players in it than that, the rest watch (§3).

**The same game only** (owner: "We should probably also check that the server and client have the
same binary somehow"). Whoever asks to join says which build it is (`Build`), and the host
refuses another, saying why in both logs:

- **The program:** the MD5 of its own file. Another platform's is always another file, so
  between two platforms it can't be compared: they're let in, with a warning.
- **The content** (the `content` folder as written, whatever its line ends) and the sim's settings: always.

### The state

**Built** (okami-ecs `state.rs`; the sim's `share.rs`; owner: "why can you not just send server entity
state across the udp connection?"). After each tick, the state of every `Server` entity of the scene:

- **What's changed since the scene was made**, not since the tick before: both made it from the
  same file, so what's still as it was needn't be said.
- **Only until the client has it** (owner, 2026-12-27: "states should only be sent until there's an acknowledgement"). The
  host remembers the tick each component last changed (`StateWriter::write` → `SceneChanges`), a client says with its
  input, every tick, which state it has (`StateHeld`), and is told what changed after that one (`SceneChanges::since`).
  Until it says so it's told again, so any may be lost. Whoever has none yet, or one over 600 ticks old, is told everything.
  One state still goes each tick, if only its number: the client's clock goes by them.
- **A state machine is said when it does something else than run on** (`runs_on`): the client's reader moves it on by itself, to the
  same digit.
- **What an animation or a timeline writes isn't sent** (owner, 2026-12-27: "does this update come from a timeline? If so, it
  shouldn't be sent, and rather, the host should send the timeline"). The state says once that a component is what that
  animator makes of it (`Is::AsMadeBy`), and the client works it out. The host works it out too, from what it has told, and says the
  value itself wherever something else came of it (another block wrote it, a timeline's last pose): a client is never wrong for it.
- **Size**, on average, with 60 ms of delay and 5% lost (before, all of it each tick): the platformer 345 bytes (1,943), the
  courtyard 198 (1,005), the maze 419 (3,151), the blocks about 330 (3,333).
- **Which components:** those registered by name. What scene files can hold is; what a game makes
  while playing (how a jump goes) it registers with `ComponentRegistry::add_state`. The host's log
  names, once, a game's component on a shared entity that isn't.
- **Which entity:** by where it's from: its place in the scene file it's of; the host's number, if
  it was made while playing; or the entity whose components it was made from and a key
  (`Component::made_from`: a grid's tile and its cell). The last are sent once they aren't as they were made.
- **On a client, each of the host's ticks is a tick**: a few states wait (two to begin with), so that
  uneven arrival isn't seen. They're written as the tick begins, so the renderer draws
  between them as between its own.
- **The client's own predicted entities** go back to the state's tick, and are stepped again (§6).

- **Where a shared scene's animations and state machines are** (owner, 2026-12-27: "the server should tell its clients when
  something shared enters a different state"): which state, since when, the transition under way
  (`Animator::place_in_time`). What they play is in the scene file. So a client's `in_state` is right of every player, and what's
  local under one (the blocks' cube's body, squashed as it rolls) is animated by it.

- **A timeline made while playing is sent whole, once** (as any change, until it's there): its poses, what it gives on the way
  and what goes on after it (`TimelineEnd`). It's of no scene file, so nobody else has it.
- **It's called by whose behaviour made it and in which step** (`SpawnedBy`), so the one a client made ahead of the host is the host's
  own if both made it in the same tick. If the click came to the host late, the client's goes and the host's takes its place, as far on
  as it is there. Marks go by who made it as well: it's shared as that is. A game's own spawns can say the same.
- **It costs more than its samples while it isn't acknowledged:** the blocks' longest way is 3.5 KB, sent each tick for a round trip.
  Their cube's 24 poses a roll are most of it.

**Not sent:** where a behaviour is (its variables); an entity of the scene file put under another parent. What a timeline gives on
the way (`Standing`) is in it for the client that plays it, and is sent as any component to those who only watch.

### The input

**Built** (the sim's `remote.rs`, `PlayerInput`): what's recorded for a client's own player (§4) goes to the
host, by the tick and wave it entered in, the entities by their shared names.

- **Each once, in order, none lost.** The client says all the host hasn't confirmed, every 15 ms,
  numbered; the host takes the next number and answers how many it has (`Inputs`, `Got`).
- **In the host's tick of the same number**, for which it's early (§6). One that comes too late is heard at
  once, and the client is put right.
- **Only to one's own player.** The client doesn't send anything else, and says so in its log; the host
  doesn't hear it. It hears no sender either: that's an entity of the client's.
- **Known:** whoever is gone with a key held down never lets go of it. Their runner is off, but if
  they join again it runs until they press a key.

**Next:** a jump pad and the spikes (§3), what the host sends once (a hit).

## Steps

1. **A fixed tick**, the renderer decoupled and drawing between ticks. Useful alone.
   *(Built.)*
2. **Snapshots:** the platformer's state into components, its rules' effects on runners
   as signals (§3), taking and loading a snapshot, and §2's test. *(Built.)*
3. **A server and two clients in one process**, their messages through a block
   that delays, drops and reorders them. Whole snapshots, always rewinding.
   Two players in the platformer, who can push each other, a jump pad and the spikes. **This is where the design proves itself.**
   *(Built: the platformer goes the same way at any step length, its `tests/rates.rs`;
   input as signals from controllers, recorded by tick, §4; the marks
   (now `Server` and `Client`), and what enters the predicted recorded with its wave; the scene's players, joining,
   leaving and spectating, two of them pushing each other, `tests/players.rs`.)*
4. **History** (§7): rewind only when wrong, send only changes *(the second built, §8)*.
   *(Changed, 2026-12-26: two programs on one computer over a real socket, not two clients in one
   process (§8), before the jump pad and the spikes. Built: hosting, joining, following the
   host's scene and players, the host's state, the clients' input, a client's tick (§6). Next: the jump pad and the spikes.)*
5. **A real network, for browsers.** A browser can't use plain UDP: WebSocket (simple, but one
   lost message holds up the rest) or WebTransport.

## Open questions

1. How fast a correction is eased, and past what distance it just jumps. *(Settings, §6: half in 0.1 s, 4 units.)*
2. Matching what a client spawned ahead of the server with the server's own (§3). *(By `SpawnedBy`: who made it, and when, §8.
   Timelines have it; a game's spawns may.)*
3. **Two times in one place:** a predicted runner meets an enemy where the snapshot has
   it, some ticks ago. Fine for spikes, which don't move; for something fast the
   server may see a hit the player thought they'd avoided.
4. **The order blocks go through entities in** is the storage's, which local entities
   are in too, and a server may have others. Where the order matters (sums, who's pushed
   first) both must sort by the entities' shared names.
5. Whether an entity can become predicted while playing (a ball someone is about to
   reach). The mark is a component, so nothing stops it. *(Other players do, near one's own: §6.)*
