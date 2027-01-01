# Design: state machines for scenes

**Status:** built (2026-12-10): every step of §8. Where the build
differs from a proposal, the section says so (*Built:*). Owner's decisions are under
*Decisions*; **Proposal** marks the agent's.

## Owner's brief (2026-12-10)

> I think next I want to state machines for scenes. A scene can have a set
> of top level state machines, with states and transitions. States and
> transitions can do things like run animations in the scene. Later, we
> will introduce a scripting layer that will allow us to determine how
> scenes change state. But for now please make a tool that will allow me
> to edit state machines in a scene and preview transitions, etc.
>
> Please reuse the graph viewer functionality you built for other tools.

## Decisions (owner)

S1. **A state plays animations**: on entering it, the scene's named
    animations it lists start from their beginning (looping or not, as the
    Timeline defines them); leaving it, they stop.
S2. **A transition blends over a duration** (0: a cut): the outgoing
    state's animated values fade into the incoming state's. A transition
    may play an animation of its own (a door swinging) before its target
    state starts.
S3. **Named triggers change state** until scripting comes: each transition
    waits for a trigger (`"open"`), fired by game blocks or, to preview, by
    the editor; or it goes when its state's animations finish.
S4. **The editor is a bottom-panel tab** beside the Timeline: the machine
    as a graph of states (boxes) and transitions (wires), drawn by the
    existing graph canvas (`okami_ui::canvas::GraphCanvas`, as the workstream
    and material views are); the selection's settings in the Properties
    view; preview controls driving the scene editor's viewport.

## 1. The file (Proposal)

Flat tables beside the animations and tracks, each naming its machine,
as a `[[track]]` names its animation:

```toml
[[machine]]
name = "door"                 # unique in the scene
initial = "closed"            # default: its first state

[[state]]
machine = "door"
name = "closed"               # unique in its machine
animations = ["shut"]         # started when it's entered (none: the file's values)
place = [0.0, 0.0]            # where the editor draws it (editor only)

[[state]]
machine = "door"
name = "open"
animations = ["ajar", "creak"]
place = [260.0, 0.0]

[[transition]]
machine = "door"
from = "closed"               # a state's name, or "*": from any state
to = "open"
trigger = "open"              # fired by name; or
# on_finish = true            # when every animation of `from` has ended
duration = 0.4                # seconds of blending (default 0: a cut)
animation = "swing"           # optional: played on the way
```

- **Checked** when the scene loads (and in the editor): names unique and
  not empty; `initial`, `from` and `to` name the machine's states (`from`
  may be `*`); a state's and a transition's animations exist; a transition
  has a `trigger` or `on_finish`, not both; durations aren't negative.
- `place` is only for editing (kept, ignored by the runtime).

## 2. Playing a machine: `okami-animation` (Proposal)

Shared by the runtime, the editor helper and the WebAssembly tab:

- `Machines` (the file's tables, `check`), `Machine`, `State`,
  `Transition`.
- `MachinePlayer`: where one machine is: its state, seconds in it, and the
  transition under way (which, seconds into it). `fire(trigger)`,
  `enter(state)`, `advance(dt)` (moving on when a transition or its
  animation ends, taking `on_finish` transitions), and **`layers()`**: the
  animations to show now, each at a time and with a **weight**.
- **The blend:** in a state, its animations at weight 1, timed from when
  it was entered. During a transition of duration `d`, `t` seconds in:
  the target's animations (started when the transition began) at
  `w = t / d`, the source's (still running) at `1 − w`. With an
  animation of its own, that animation takes the target's place: it fades
  in over `d`, plays to its end, then the target state starts (its
  animations from 0).
- **A trigger during a transition** is looked for from its target: the
  running transition ends at once (its target entered) and the new one
  starts from there. A trigger no transition takes is ignored.
- `from = "*"` transitions are looked at after the state's own.

## 3. Blending values (Proposal)

`Animator` samples **weighted layers**: for each animated field, the
layers whose animations animate it give values; their weights add to `W`.
The value is `Σ wᵢ·vᵢ + (1 − W)·base` (the file's value) while `W < 1`,
else `Σ wᵢ·vᵢ / W`. Rotations blend as quaternions (normalized weighted
sum, signs aligned). A field only the outgoing state animates thus slides
back to the file's value as it fades out.

*Built:* signs aligned alone is the short way between rotations, and
that flips when a rotation still playing passes halfway round from the
one it blends with (owner, 2026-12-10: "a jarring transition where the
sphere suddenly jumps" on `stop` in `lights`: the ring still circling as
it faded). So the blend is kept near **the rotation shown last frame**
(the entity's `Transform`: `blend_rotations(…, near)`): of the ways the
signs allow, the one landing nearest it, if nearer than the short way by
more than 2° (`KEEP_WAY`; a blend just starting still goes the short
way). The spin then winds back to rest. The sim's `Animate` reads the
transforms for it; the helper its world's.

## 4. At run time: the sim (Proposal)

- The `Animator` of a scene with machines holds one `MachinePlayer` per
  machine. **An animation a machine uses is the machine's**: its own
  playback (`autoplay`, `TrackControl` play/stop) doesn't apply; the others
  play as before.
- `Animate` advances each machine by the step's `dt`, applies the game's
  triggers, and writes the blended values.
- **Game blocks fire triggers** through the `TrackControl` they already
  use: `fire(machine, trigger)` (every instance, or one with `on`).
- *Built:* the blend goes through every animator now, machine or not
  (`Animator::values_of`, weight 1 for a plain animation), so two plain
  animations animating one field at once **average** where the last one
  used to win. No example did that (their golden images are unchanged).
  Tested in a real sim: okami-sim `tests/machine.rs`.

## 5. The editor helper (Proposal)

The helper doesn't run machines: the tab does (it has `MachinePlayer`) and
sends what to show each frame, as the Timeline sends its playhead:

- `SceneCommand::Layers { layers: [{ animation, time, weight }] }`: the
  scene drawn with those animations blended (every other animated field at
  the file's value). The Timeline's `time` command takes over again when
  it's next sent.

## 6. VS Code (Proposal)

- **The State Machines view** (`okami.machines`): a webview in a tab of its
  own in the bottom panel beside the Timeline, running okami-webview's
  `MachinesApp`, following the active scene editor like the Timeline.
- **A bar:** the machine (picked; added, renamed, deleted), its initial
  state, and **Preview** (▶ starts the machine in its initial state, ■
  stops; while previewing, its state's time).
- *Built:* triggering is in the graph (owner, 2026-12-10: "move the
  triggering of events into the graph view"): while previewing, each
  transition's row has a ▶ that takes that transition now
  (`MachinePlayer::take`), live only from the state the preview is in;
  the bar's trigger buttons are gone.
- **The graph** (`GraphCanvas`): a node per state (its name, a tab *Start* on
  the initial one, its animations as the subtitle), one input pin (entered), an
  output row per transition leaving it (its trigger, or *on finish*, and
  its duration) wired to its target's input. A node `* any state` holds
  the `from = "*"` transitions, if there are any. Nodes move by dragging
  (saved as `place`); the background's menu adds a state; a node's menu
  sets it initial, adds a transition to another state, or deletes it.
  While previewing, the current state is lit and a running transition's
  row and wire are lit (its progress is in the bar, so the node doesn't
  widen as it counts); double-clicking a state enters it.
- *Built:* a wire going backwards (to a state left of where it leaves)
  loops below both nodes, in the shared canvas, so A→B and B→A don't run
  along each other; every graph view draws backward wires that way now.
- **Properties** shows the selected state (name, animations) or transition
  (from, to, trigger or on finish, duration, animation), edited into the
  file.
- Every change is made by the scene editor's helper
  (okami-editor `scene::machines`), one edit of the scene editor's document (its
  undo, its save).

## 7. Not yet

- Scripting (conditions, parameters, events back to the game).
- Machines inside nested scenes addressed by the parent scene.
- Blending curves other than linear; sub-machines; layers with masks.

## 8. Build order

1. `okami-animation`: the file, checking, `MachinePlayer`, tests.
2. Weighted sampling in `Animator`; machines in the sim; `trigger`.
3. The helper's `layers` command.
4. The tab (`MachinesApp` on `GraphCanvas`), the extension's view and text
   edits, Properties.
5. An example scene with a machine (`lights`: `show`, *moving* ⇄
   *still*, nothing firing it, for previewing; its golden image unchanged
   as the machine now plays what autoplayed); docs.
