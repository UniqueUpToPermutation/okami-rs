# Design: animation tracks and the timeline

**Status:** decided (2026-12-08); the first step (§8: steps 1–4) built, and
animations (T8–T11). Owner's decisions are
under *Decisions*; **Proposal** marks the agent's.

## Owner's brief (2026-12-08)

> I want to start building a timeline for scene animation. It should be
> similar to blender, where you can create an animation track for any field
> that is of type float/vec/Transform, etc. A scene will have a collection
> of tracks and tracks can decide to auto-loop or not.
>
> The timeline panel should go in the bottom panel with content.

## Decisions (owner)

T1. **A track animates one field** of one entity's component: any field
    whose value is a number, a vector (2–4 numbers, a colour) or true or
    false (2026-12-11), the
    parts of a `Transform` included.
T2. **A scene has a collection of tracks**; each track may loop. (Since T9:
    its animation does.)
T3. **Time is seconds** (answer, 2026-12-08). Tracks play from when the
    scene starts; **game blocks can start, stop, seek and change the speed
    of a track by name** (a MIDI note starting one, say). Beats may come
    later as another clock.
T4. **Tracks are written in the `.scene.toml`**, beside its entities and
    generators.
T5. **The first step is the runtime and the editor's timeline**: the
    format, playback in the sim, and in VS Code a timeline panel (tracks,
    keyframes, a playhead to scrub, play/pause) with a key button beside
    animatable fields in Properties.
T6. **Interpolation per keyframe: constant, linear or bezier** (automatic
    handles, Blender's default). Handle editing in a curve view comes
    later.
T7. **The timeline panel is in the bottom panel, beside Content.** (Later:
    in a tab of its own there.)
T8. **A scene has any number of animations** (2026-12-08: "We should have
    the ability to have more than one animation. The animations might have
    different lengths"), switched between in the Timeline. Every track is in
    one.
T9. **Only animations loop** ("Animation only"): an animation loops, or
    not, at its own length; tracks don't loop on their own. The examples'
    motions are animations of their own, each autoplaying.
T10. **The frame rate is the scene's** (`[timeline] fps`, default 24; "or
    whatever I want to use as my animation rate"): keys stay in seconds,
    and the Timeline **snaps** them and the playhead to its frames, on by
    default.
T11. The Timeline's names column is resizable.
T12. **A field marked with a range shows its curve in its row, and a colour
    its gradient** (2026-12-30: "for fields that are marked as having a
    finite range, I would like to be able to see the animation curve in the
    timeline as one might see an automation curve in a DAW. For vec4
    quantities that are marked as colors, please show a gradient"). **Any
    single number gets a curve**: over its range if it's marked with one,
    else over what it goes through in the animation ("we'll just use the
    range of the quantity over the animation. But if range is set, then it
    should use that range").

T13. **Entities and the components in them open and close** in the Timeline
    (2026-12-30: "make it so that I can expand entities and components
    within those entities"), each with its icon: an entity's as in the
    scene tree, a component's as in Properties, a field's by its type.
T14. **A track is deleted from its right-click menu** (2026-12-30), on its
    name or its lane; on a key, the menu deletes the key too. No button a row.
T15. **Sounds in an animation** (2027-01-01: "the ability to put sounds in
    timelines (their waveform should render in the timeline editor) ... submit
    the sound as a one-off to the sound engine. We should support scrubbing ...
    specify the bus that the sound is sent to, and also edit its parameters like
    volume, pan, etc."): §9.

## 1. The file (Proposal)

```toml
[timeline]
fps = 24                              # default 24: what the Timeline snaps to

[[animation]]
name = "spin"                         # what the game and the Timeline call it
length = 4.0                          # optional (default: its tracks' last key)
loop = true                           # default false: every track holds its last key's value
autoplay = true                       # default true; false: waits for the game

[[track]]
animation = "spin"                    # default "main"
entity = "cube 0"                     # by name, as `parent` is
field = "Transform"                   # one track for the whole Transform
keys = [
  { time = 0.0, rotation_degrees = [0, 0, 0], translation = [0, 0, 0] },
  { time = 1.0, rotation_degrees = [0, 90, 0], interpolation = "linear" },
  { time = 2.0, rotation_degrees = [0, 180, 0], translation = [0, 1, 0] },
  { time = 4.0, rotation_degrees = [0, 360, 0], translation = [0, 0, 0] },
]

[[track]]
entity = "cube 0"
field = "MeshDraw.color"              # any other field: Component.field, `value` keys
keys = [{ time = 0.0, value = [1, 0, 0, 1] }, { time = 2.0, value = [0, 0, 1, 1] }]
```

- **Animations** are those the file declares, in its order, then those
  only tracks name (`main`, by default), with the defaults. Names are
  unique; a length is positive. Animations differ in length; a track's
  keys past its animation's length aren't reached.
- `[timeline]` is only for editing: the runtime reads and checks it, and
  doesn't keep it.
- A key's `interpolation` is how the value goes from it to the next key:
  `bezier` (the default), `linear` or `constant`.
- Values are as the file writes the field: a number, a list of 2–4, or
  `true`/`false`. True and false hold until the next key, whatever its
  `interpolation`; blended (a state machine's transition), the heavier wins.
  Every key of a track has the same shape.
- **A `Transform` is one track** (`field = "Transform"`; owner,
  2026-12-09): each key holds any of `translation` ([x, y, z]),
  `rotation_degrees` (Euler XYZ, as the Transform's file form) and `scale`
  (a number or [x, y, z]), the parts keyed at that time. Each part plays
  over the keys that have it, so a key may move without turning; parts no
  key has keep the base's value, so two animations (one moving, one
  turning) still combine. That is for keys written by hand: the tools key
  the whole Transform (owner, 2026-12-28; §5). `Transform.<part>` tracks are refused.
- **Rotations interpolate as rotations**: keys become quaternions; linear
  is a slerp, bezier a cubic Bézier on the sphere (De Casteljau with
  slerps, handles from the neighbours' angular velocity, averaged and
  clamped like the numbers' slopes, still at a turn-back), constant holds.
  Slerp goes the short way, so **consecutive rotation keys differ by at
  most 180° on each axis** (checked); a spin is keyed every 90° or so.
  Exactly 180° goes the way its degrees are written.
  Tools write new degrees near the neighbouring key
  (`okami_animation::degrees_near`: the
  same rotation's equivalent Euler angles), so keying never breaks that.
  An animated rotation is written as the `rotation` quaternion.
- Bezier handles are automatic and clamped (Blender's *Auto Clamped*): a
  key's slope is its neighbours' slope, flat at a local extreme and at the
  first and last key. That is a cubic Hermite curve with those slopes.
  A **closed loop** (its animation looping, a key at 0 and one at its length, the
  same value: `Track::seamless`) runs on through its end: the first and
  last keys' slopes see the keys across the loop, so a circle keyed every
  30° stays round (within 1%) and a bob has no hitch.
- A component is read from its table once, when the scene loads; its assets
  (`MeshDraw`'s `mesh` and `material`, a `#gen.out`) are looked up then.
- A field a track can set is a number (`f32`, `f64`), 2–4 of them (`[f32; 3]`,
  `Vec3`, …), true or false, or an `Option` of one, of a component that
  `#[derive(Component)]`s (okami-ecs).
- A track names an entity and a component it has, or one it doesn't have:
  then its other fields are the component's defaults.
- Tracks name only the file's own entities. Entities inside a nested
  `PrefabInstance` aren't addressed yet.

Compiling keeps the tracks, checked: the entity exists, the field is
`Component.field`, there are keys, times aren't negative and are in order,
values are numbers, lists of 2–4 numbers, or true or false, of one shape. Loading also checks
that the component is registered and that the track's first value fits
its field, naming the entity, component and field.

## 2. Evaluation: `okami-animation` (Proposal)

A small crate depending only on serde, so the runtime (okami-ecs, okami-sim),
the editor helper and the WebAssembly timeline share one implementation:
`Animation`, `Track` and `Key` (the file's form), `Interpolation`, `Value`
(1–4 numbers), `TimelineSettings`; `Tracks` (a file's animations, tracks and
`[timeline]`: `check`, `fps`, `clips`); `Clip` (an animation as it plays: its
tracks and length; `local_time` wraps when looping, else clamps;
`value_at(track, t)`); `Track::sample(t, cycle)` and `Track::seamless`.

## 3. In the world (Proposal)

- **Loading** gives a scene with tracks one more entity, a child of the
  instance: `Animator`, holding the tracks (`Arc`), their targets (the
  scene's entities: mapped to each instance's own by `map_entities`, as a
  `Parent` is), each animated component as the file has it (read once,
  typed), and each animation's playback (time, playing, speed).
- **Writing components chosen at run time**: a new staged output,
  `DynamicStore` (boxed values of any registered
  type), applied by database store with the typed stores. `Transform`s are
  written through a typed `Store<Transform>` so `PropagateTransforms` sees
  them the same step.
- **The `Animate` block** (okami-sim, in the sim's Parallel): reads the step
  (`SIM_STEP`), every `Animator`, and the game's track commands; advances
  each animation's time by `dt × speed` while playing, then applies the
  commands (one started this step starts from where it is; one sought
  shows the time asked for); samples each track in its animation;
  writes each animated component: a copy of the file's with the animated fields
  set by name (`Component::set_field`): no TOML once loaded. It is the only writer of `Animator`s.
- **The game controls animations** (by name) through `TrackControl`, an output any
  number of game blocks declare (`#[output] tracks: Out<TrackControl>`, no
  tag): `play(name)`, `stop(name)`, `seek(name, seconds)`,
  `set_speed(name, speed)`, for every instance or one (`on(instance)`).
  Applied the step they're written. A late block, `TrackControlLinks`,
  links every unlinked one in the Parallel phase to `Animate`'s input
  (drained), as database store gathers stores: a tag would allow only one
  provider (`AmbiguousTag`), and warn in every game that has none.
- An animated component belongs to its tracks: a game block writing the
  same component is overwritten (no order between them).
- Two animations playing at once that animate the same field **average**
  (weight 1 each; state-machines.md §3), since state machines blend
  through the same path.

## 4. The editor helper (Proposal)

`SceneCommand::Time { seconds, animation }`: the scene is drawn with that
animation's tracks sampled at that time (wrapped when it loops), and the
others' fields at the file's values, whatever its playback says
(`Animator::values_at`). The default is 0 in `main`; no animation named:
every one at that time.

## 5. VS Code (Proposal, built)

- **The Timeline view** (`okami.timeline`, a webview in a tab of its own
  in the bottom panel, beside Content's; the WebAssembly app `timeline` in okami-webview): one
  animation of the active scene editor at a time, picked in its bar, where
  it's also added and looped, beside **Snap** (on by default); renamed (its tracks follow),
  its length (auto: its last key), autoplay and the scene's frame rate set, and
  deleted (with its tracks), behind the bar's gear. Its tracks a row each, under their
  component's row and that under its entity's: a click on either closes or opens it
  (all start open; closed, its lane shows where its tracks have keys) (a `Transform` row lists its parts), keys as diamonds, on a soft bar from the first to the last, a line
  between keys when `linear`, a bar when `constant`, a time ruler (seconds, frames when zoomed in; frame ticks when there's room, shaded
  past the length) with the playhead (drag to scrub), play/pause (Space;
  round again at the length when looping, else stopping there; ←/→ a
  frame), delete, and the selected key's time, value (a Transform key: its parts;
  *+ Whole Transform* on one written by hand without all three) and
  interpolation.
  Keys are dragged in time (snapped to frames; Shift: the other way),
  deleted (Delete), added at the playhead (*+ Key*) or by double-clicking
  a row. A box dragged over the lanes selects keys on any track (Ctrl/Cmd
  adds; Ctrl/Cmd-click takes one in or out); several selected are dragged
  and deleted together. A number's key is dragged up and down too, its value: a
  drag goes the way it began, in time or value (Alt: both), the numbers selected
  all by as much, one step to undo. The lane's scale is what it was until it's let go;
  past its edge the value goes on, but not out of a field's marked range. The names column's edge drags. A track that doesn't check shows
  why on its row. A scene newly shown opens on the editor's animation if
  the file has it, else its first.
- **Curves and gradients** (T12). The marks are the component registry's
  (`set_range(component, field, 0.0..=1.0)`, `set_color(component, field)`;
  on a Rust behaviour's field, `#[range(0.0..=1.0)]`, `#[color]`), sent in
  the helper's `ready { field_marks }`. They say how to show a field, not
  what it may be: a value outside still loads, and is drawn at the lane's
  edge. A curve's row is taller: a line, filled
  under it, with its keys on it (a vector with a range: a line each for x, y, z and w,
  keys in the middle; one without: only its keys), the ends' values at the right. A colour, RGB or
  RGBA, is its gradient as the screen shows it, over a checkerboard where
  see-through. A field with `color` in its name counts as one unmarked, as
  Properties has it. Both are sampled with okami-animation, so they are what
  plays, and follow a key as it's dragged. True or false, and a
  `Transform`, show only their keys.
- **The animation picked is the scene editor's** (beside its playhead):
  the helper draws that animation, and keying from Properties and the
  gizmo goes into it (a value is "animated" there if it has a track in
  it).
- **The view only reads** (the text with `toml`, sampled with
  okami-animation). **The scene editor's helper makes the edits** it asks for by kind
  (`track_edits`, `key`, `animation_edit`, `fps`; okami-editor `scene::animations`), as one
  edit of the document (VS Code's undo and save). Each edit names its
  track's entity and field, so one made against an older scene is refused.
  Every scene edit is made there, so keying from Properties and the gizmo
  works with the Timeline closed.
- **The playhead** is per scene editor, kept by the extension: the
  timeline sets it; the helper is sent `time`; playing moves it each frame.
  A camera track is previewed by looking through the scene's camera (the
  scene editor's camera button, owner 2026-12-09): the viewport is the
  scene's camera at the playhead until the view is turned.
- **Flying a camera** (owner, 2027-01-01): an entity with a `Camera` has a
  camera button on its row. On, the viewport is seen through that camera at
  the playhead, and moving the view (turn, pan, wheel) moves the camera: a key
  at the playhead, made or changed, in the animation shown, with a track made if it
  has none. Nothing is written until the drag ends (the wheel: one step
  to undo for turns close together). Off, or another view chosen, the orbit
  camera is where it was. Unlike looking through the scene's camera (above), which the first turn leaves.
  With the fly camera (scene-editor.md) it's flown through the scene, one flight a key.
  Drag with the right or middle button as ever; an orthographic camera isn't
  zoomed by the wheel (its `height` isn't where it is).
- **Keying from Properties**: every animatable field of the selected
  entity gets a key button (◇; ◆ when the field has a track). It keys the
  shown value at the playhead. Editing a field that has a track, or
  dragging the gizmo on an animated `Transform`, keys the new value at the
  playhead instead of changing the base. A `Transform` part keys into the
  entity's Transform track (`keyPose`), and the key holds the whole
  Transform: the parts it hasn't yet as they are at the playhead (as the
  track plays them, else the entity's own).
- Renaming an entity renames it in its tracks; deleting an entity or
  removing a component deletes their tracks.
- Properties shows an animated field's value **at the playhead**, sampled by
  the view with okami-animation (on a key: that key's, also at a loop's end);
  the rest are the file's. It showed the file's for all at first: the value
  went back to it after every edit, and the key button then keyed that.

**A particle effect's tracks** are edited by the same view, inside the effect's inspector, over a particle's life:
[particles](particles.md), *Tracks*.

## 6. Not yet

A curve view with handle editing; tracks on nested prefabs' entities; beats
as a clock; events/markers; blending several tracks on one field;
animating other types (integers, assets) with `constant` keys.

## 7. Open

Nothing at the moment.

## 8. Build order

1. `okami-animation`: the format and evaluation, unit-tested.
2. okami-ecs: tracks in scene files (compile checks, `Animator`),
   `DynamicStore`, the registry making values; okami-sim: `Animate`,
   `TrackControl`; tests in a sim world.
3. okami-editor: `time`.
4. VS Code: the Timeline view, keying from Properties, renames and
   deletes; docs.

## 9. Sounds (built, 2027-01-01)

```toml
[[sound]]
animation = "open"            # main
time = 0.4                    # when the animation starts it, in seconds
clip = "sounds/creak.ogg"     # the rest is optional
bus = "effects"               # master: one of config/audio.toml's
volume_db = -3.0              # 0
pan = -0.5                    # 0: -1 left alone ... 1 right alone
speed = 1.2                   # 1: faster is higher, 0.05 to 20
lane = 1                      # 0: where the Timeline draws it, nothing else
volume_keys = [{ time = 0, value = -60 }, { time = 0.5, value = 0 }]   # instead of volume_db: fades in
pan_keys = [{ time = 0, value = -1 }, { time = 2, value = 1 }]         # instead of pan: left to right
```

- **Started and forgotten** ([audio](audio.md), *One-offs*): the animation getting to `time` starts it,
  and it plays to its end, though the animation ends or loops before that. It's silent
  once the scene's instance is gone or `Hidden`.
- Each pass of a loop starts it once; one at 0 as the animation starts. **Seeking
  starts nothing**, neither what's jumped over nor what's already begun. A state machine's animations start theirs too.
- **Volume and pan with keys** (`SoundCurves`): as a track's, with its interpolations; times are seconds from the sound's own start, as
  it's heard (at its speed), so they move with it. Where there are keys they alone count, not `volume_db` or `pan`. The audio thread
  samples them by how far the voice is, once a buffer, and glides between: the game, the preview and a scrubbed moment agree.
- In multiplayer, a step stepped again starts nothing again.
- An animation with no `length` is as long as its last key or the start of its last sound, whichever is later;
  the Timeline plays on until its sounds are over.
- **In the Timeline**: the sounds are on lanes above the tracks, each a block as long as it's heard, with its
  waveform (as loud as its volume makes it, keys too). *+ Sound* picks one and puts it at the playhead, on a lane with room for it.
  Dragged, along in time (snapped as keys are) or to another lane; boxes, Ctrl/Cmd-click and Delete as with keys; its
  bus, volume, pan, speed and time in the bar at the top. Keys and sounds aren't selected at once.
- **Its volume and pan are lanes under it**, opened by the chevron on the sound or its lane's name (or a double-click on the sound): a
  lane each for all the sounds of that lane, each sound's curve as far as it goes, a faint level line while it has no keys. A double-click
  adds a key where the value is there; keys drag up and down or along in time (Alt: both), are boxed, Ctrl/Cmd-clicked and deleted
  as tracks' are; the bar has the selected one's time, value and interpolation. Volume goes from -60 to 12 dB (24 if one's louder).
- **Heard there too**: playing, the sounds play; the playhead dragged, 80 ms of each from where it is, at
  most every 50 ms. It needs the project's `audio` module, and isn't heard during ▶ (the game is).

**Not yet**: a sound placed in the world (an entity's, heard from where it is: use a `Sound`
and a track on `playing`); trimmed or looping; its speed keyed.

## 10. Clips on characters (built, 2027-01-02)

A scene's `[[clip]]`s: recorded movements (a glTF file's animations) laid over what a character's animation tree does, fading in
and out. The file's format and how they're blended: [third-person](third-person.md) §4.

- **Lanes of their own** under the character's line (two at once go on two), a block as long as the clip shows, filled as high as it
  counts. Dragged along or to another lane; its ends trim it, what's seen at a time staying the same; its fades by the dots at the top.
- **+ Clip** lists the animations of the content folder's `.glb` files (`gltfClips.js` reads only their JSON), and is there only
  in scenes with a character (a named entity with a `TreePlayer` or `ClipPlayer`).
- An animation with no `length` lasts until its last clip's end too.
