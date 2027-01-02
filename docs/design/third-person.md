# Third person character and animation trees

Agreed with the owner, 2027-01-02. **Steps 1 to 3 are built** (§1 to §3);
the rest is a plan. A third person character that ships with the engine beside the
[first person](first-person.md) one: a prefab to place, a camera behind it.
Its motion comes from an **animation tree**: a kind of content that blends
clips by how fast and which way the character goes.

| | |
|---|---|
| Which way it faces (**owner**) | Where it's going; while the right mouse button is held, where the camera looks, and it strafes |
| Walking and running | It runs; a tap of Shift switches to walking and back |
| What moves the body | The controller, at once; the animation keeps pace. Not the clips (root motion): it answers quickly, the collision solver has the last word, and a client can step again from the host's state |
| Trees and timelines (**owner**) | The tree always runs; a timeline's clips fade in over its pose (§4) |
| Cutscenes (**owner**) | Position keys move the character, not its clips |
| Keying bones by hand in okami | Not now: clips are made in Blender. Still open |

## 1. Animated models (step 1, built)

A glTF file's skins and animations are read by the content build
(okami-asset `import/gltf/skin.rs`). Dropped into a scene, a character is
placed by a `PrefabInstance` and posed by a `ClipPlayer` beside it:

```toml
[[entity]]
name = "walker"
[entity.PrefabInstance]
prefab = "models/mannequin.glb"
[entity.ClipPlayer]
clip = "models/mannequin.glb#anim.Walk_Loop"   # also `speed`, `start`, `looping`
```

- **Parts:** `#skin.<i>` a `Skeleton`, `#anim.<name>` a `PoseClip`,
  `#mesh.<m>.<p>` of a mesh with a skin has skinned vertices, and
  `#material.<i>.skinned` is its material for them (a shader is for one kind
  of vertices).
- **One list of joints a file:** every skin has all of them, and the nodes
  above them (an armature, which may be turned or scaled). So one `Pose` fits
  the body, its clothes and its hair.
- **A `Pose` is for everything under it.** A skinned mesh wears its own or
  the nearest above it, so the character's entity has one `Pose` however many
  meshes and materials it's made of. Its joint matrices are uploaded once.
- **Clips go by joints' names**, so a file with only animations can move
  another file's model, if it was made for the same skeleton. A joint
  the clip doesn't name rests. Curved keys are made straight at 60 a second.
- **Vertices are in metres in the rest pose**, whatever units the file keeps
  them in: level of detail and sorting go by that.
- **The pose depends on the scene's time alone** (`ClipPlayer`,
  okami-sim `PlayClips`): nothing to keep for a step gone back to. In the scene
  editor the character stands at `start`.
- **Culled by its pose:** each joint has a box round the vertices it holds,
  moved as the joint is. (Before, the rest pose's box and a margin, which a
  long jump leaves.)
- **Joints aren't entities.** A mesh without a skin that hangs from one (a
  hat, a sword) is drawn where the rest pose has it, and doesn't follow yet.

Example: `mannequin`. Quaternius' mannequin and 20 clips of his Universal
Animation Library (CC0): jogs in 8 directions (5.4 m/s ahead, 3.2 sideways and
back), leans, walking ahead (1 m/s), sprint, 90° turns, a jump. **Walking
sideways and backwards is missing:** first the jogs played slower.

## 2. Animation trees (step 2, built)

A content file, `person.animation.toml`, so characters can share one. A scene's
[state machines](state-machines.md) play tracks on entities' fields; a tree
poses a skeleton. In a scene:

```toml
[entity.PrefabInstance]
prefab = "models/mannequin.glb"
[entity.TreePlayer]
tree = "person.animation.toml"
[entity.TreeValues]     # what the game sets; a track can too: `TreeValues.tired`
grounded = true
```

```toml
# person.animation.toml
clips = "models/mannequin.glb"   # where clips named without a path are
root = "body"

[stride]                # clips that walk are at the same point of their step
by = "velocity"
feet = ["foot_l", "foot_r"]

[parameters]
velocity = { from = "velocity", smooth = 0.1 }   # m/s: right, ahead
grounded = true

[nodes.move]
op = "blend_2d"
by = "velocity"
points = [
  { at = [0, 0], clip = "Idle_Loop" },
  { at = [0, 0.98], clip = "Walk_Loop" },       # `at`: how fast the clip walks
  { at = [0, 5.7], clip = "Jog_Fwd_Loop" },
  { at = [2.3, 0], clip = "Jog_Right_Loop" },
]

[nodes.body]
op = "states"
initial = "move"
states = { move = { node = "move" }, air = { clip = "Jump_Loop" } }
transitions = [
  { from = "move", to = "air", when = { grounded = false }, duration = 0.15 },
  { from = "air", to = "move", when = { grounded = true }, duration = 0.2 },
]
```

- **Nodes:** `clip` (`speed`, `looping`, `moves`), `blend` along a number, `blend_2d`
  over a pair, `states`, `look` (§3), and `layer` (`over` on `base`, on `joints` and what hangs from
  them, by a `weight`). A blend's point or a state is a clip or another node.
- **`blend_2d`** joins its points into triangles (Delaunay's) and blends the three round
  a place, so the blend's speed is exactly the one asked for; beyond them all, the nearest.
- **Parameters** are numbers, pairs or true and false. `from` measures one from how the
  character's entity moves: `velocity`, `speed`, `turning` (degrees a second). So whatever
  moves it, a track or the collision solver, the tree needn't be told. What carries it (the
  kinematic body it stands on: a lift, a ferry) doesn't count: riding, it stands. `TreeValues` wins over what's
  measured. `smooth`: the seconds it takes to follow.
- **Steps matched:** one *stride* for the whole tree, 0 to 1 over two steps. Where in each
  walking clip that starts is found from its feet (the left one furthest ahead, the way it goes), so
  clips needn't be cut alike. It goes as fast as makes the blend's steps cover the ground; at most
  twice as fast as recorded.
- **`at` is the speed of the feet**, not the file's root motion: the library's backwards jog says 3.2 m/s
  and its feet do 4.7.
- **Transitions** wait for parameters (`when`: true, false, `above`, `below`) and `on_finish`, which
  begins `duration` before the clip's end. One taken during another starts from the pose as it is: nothing jumps.
  Triggers (fired by behaviours) come with §4.
- **Kept as state** (`TreeState`): the stride, the states that show, the smoothed parameters. The pose is
  worked out from it, so a step gone back to goes on as it did. It isn't sent: each player's machine runs
  the trees of everyone's characters, by how they move.

The rules are in okami-animation (`tree.rs`: `TreeFile` → `Tree`, `TreeState`), plain data for the editor's
tab (step 5); the asset is okami-asset's `AnimationTree`, the block okami-sim's `PlayTrees` (`trees.rs`).

Example: `locomotion`, the mannequin round a course of every direction and speed.
Of the ground covered with a foot down, it slides over 10% or less walking, running ahead and sprinting,
about 20% jogging backwards, 40 to 50% strafing: there the clip's own feet go at different speeds (1.9 and 3.3 m/s).
Held (§5), at most 15%.
- **How many steps a second** is the author's: a clip's `speed` with `at` (or `moves`) left as it is makes its steps shorter,
  not the character faster. The engine measures how fast the clip's feet go and, where that isn't what `at` says (by more than
  15%), brings each foot nearer to under its hip or further from it (`feet.rs`, `Legs::stride`; trees with `[feet]`). The library's jog
  takes 2.1 very long steps a second, which looked slow (Phil, 2027-01-02): at `speed = 1.25` it's 2.7 at the same 5 m/s.
- **Walking backwards** is the walk played backwards (`speed = -1.2`); sideways, the jogs with shorter steps: no clips of it yet.

## 3. The character (step 3, built)

In okami-character, as the first person one: a capsule moved by the collision solver. A
scene places the engine's prefab and puts a model under it:

```toml
[[entity]]
name = "player"
[entity.Transform]
[entity.PrefabInstance]
prefab = "engine:prefabs/third_person.prefab.toml"   # the capsule and the camera
[entity.PlayedBy]
player = 1
[entity.ThirdPerson]          # speeds, turning, jumping: all its settings
run_speed = 5.0

[[entity]]
name = "person"
parent = "player"
[entity.Transform]
[entity.ThirdPersonBody]      # turned as it faces, its tree told how it goes
[entity.PrefabInstance]
prefab = "models/mannequin.glb"
[entity.TreePlayer]
tree = "person.animation.toml"
```

- **Keys:** WASD or the arrows, the mouse, Space; Shift switches between running and walking; the right mouse
  button held strafes. They're signals (`ThirdPersonSignal`), so a gamepad or a behaviour can say them.
- **Speeds:** running 5 m/s, walking 1.5, strafing and backwards 3; a quarter of a second to a full run.
- **Going freely**, it goes where it *faces*, and turns to where it's asked to go at up to 480° a second: it runs round a
  corner, and turns before it runs back. The tree leans it by how fast it turns.
- **Strafing**, it faces where the camera looks. Standing, its head and chest do and its feet stay, until it looks
  more than 60° round (`step_from`); then they step after it (`step_time`).
- **The tree's values** it sets on the `ThirdPersonBody`: `grounded`, `rising` (m/s, in the air), `aim` (degrees to its right
  the camera looks) and `aiming` (1 strafing), `turn` (1 stepping to the right, -1 to the left). How fast it goes the tree measures itself.
- **A tree's `look` node**, new: turns a chain of joints until the last, the head, looks `by` degrees to the right, whichever way
  the clip had it. So the library's turning clips, whose heads lead, don't turn it twice.
- **The camera** (`ThirdPersonCamera`) circles with the mouse, past the right shoulder, nearer and further over while it
  strafes. A ball swept from the character keeps it out of walls: closer at once, back out smoothly. Nearer than
  0.6 m, the body isn't drawn. It goes smoothly up stairs.
- **Kept as state:** `ThirdPersonState` (facing, looking, what's held, the step round), `CameraRig`. So multiplayer
  steps it again as it does the first person one; not tried with two players yet.

Example: `third_person`. Crouching later. Not yet: turning on the spot while *not* strafing uses no
turning clip (it's over in a third of a second); the head doesn't look up and down; other characters push the camera closer as walls do.

## 4. Trees and timelines (built)

The tree doesn't know of the timeline's clips: they're blended over its result,
joint by joint, by a weight that fades in and out. The tree runs on underneath,
so there's nothing to switch off and nothing jumps when the clip ends.

```text
position → tree → tree's pose ─┐
                               ├→ blended by weight → feet held (§5) → Pose
timeline → clip → clip's pose ─┘
```

```toml
[[clip]]                # beside [[track]] and [[sound]]
animation = "opening"   # main
entity = "player"       # the character, or an entity it's under
clip = "models/person.glb#anim.Interact"
time = 3.9              # when it starts in the animation, in seconds
length = 1.9            # how long it's there, its fades too
start = 0.0             # the rest is optional: how far into the clip it begins
speed = 1.0
looping = false         # over and over; else it stays as it ends
fade_in = 0.3           # 0.2
fade_out = 0.4
joints = ["spine_01"]   # only these and what hangs from them; none: the whole body
lane = 0                # where the Timeline draws it, nothing else
```

- **Keys on its `Transform`** move the character (`laid.rs`'s `LAID`, from `Animate`): its body is put where the keys say, the
  tree walks or turns its feet to the speed it really goes, and the controller lets go meanwhile. Where the animation ends,
  the player goes on from there.
- **Scrubbing** in the editor runs the tree from the animation's start to the playhead (`playhead.rs`), so the same moment looks
  the same whichever way one came to it.
- **In the Timeline**: lanes under the character's line, *+ Clip* at the playhead, blocks moved, trimmed at their ends and faded by
  the dots at their top; the rest in the bar at the top.
- **Example**: `doorway`: the player walks to a button, presses it, goes through the door that opens, and is then played.
- Not built: keys on a tree's value (`tired`), behaviours playing one clip, a slot *inside* a tree for outside clips (so that a node
  after it, a turned head, adds to them), keying joints by hand.

## 5. Feet on the ground (step 4, built)

```toml
[feet]                           # in the tree's file
joints = ["foot_l", "foot_r"]    # the ankles; each leg is that joint and the two it hangs from
toes = ["ball_l", "ball_r"]      # what they stand on last
when = { grounded = true }       # not in the air
```

After the tree's pose, each leg is bent (`okami-sim`, `feet.rs`) so that a foot that's down stays where it was put
down, turned as it was, while the body goes on over it, and stands on the ground that is there.

- **When a foot is down is found from the clips**: low in its clip and, in one that walks, going back under the body. In a
  blend each clip says so by its share; one that stands still hardly counts next to one that walks.
- **A foot falls behind** when its clip's goes slower or faster than the ground. It's put down ahead by half of what it fell
  behind the last time, so it's as far off at both ends of its stand. Further than 0.4 of the leg's length, it's dragged.
- **A foot out of reach goes up on its toes**; the hips go down a little for it.
- **Stopped in the middle of a stride**, one foot after the other steps to where it stands.
- **The ground** is what a ray down through the collision world meets, by the body's layers. The sole lies on it, up to 50°; the
  hips are as high over the feet as in the clip. Held on something that moves, a foot goes with it.
- **Within the step**: `PlayTrees` runs after `PropagateTransforms`, which says where everything ends this step (`PLACED`);
  a step behind, feet held would slide by a step's way.

How much of the ground covered with a foot down it slides (`tests/all/locomotion.rs`), before and now: walking 10 → 0%,
running 5 → 0%, turning 8–11 → 0%, sprinting 5 → 2%, diagonally 22 → 0%, backing up 21 → 0%, strafing 40–51 → 0–10%, walking
sideways 50–57 → 4–15%, walking backwards 0%.

## 6. The Animation Tree editor (step 5, built)

`*.animation.toml` opens in an editor of its own in VS Code (*Reopen Editor With… → Text Editor* shows the file).

- **The graph**: the tree's nodes, what's blended into what from left to right, on the canvas every okami graph uses. The tree
  plays in the editor itself (the same code as in a game), so what plays is green, each part with a bar of how much of it.
- **Trying it**: a slider for each parameter, at the left. In a blend, drag anywhere between its points. Nothing tried is written.
- **The character** plays at the top right as the sliders say, the floor going by under it as fast as it thinks it goes, so
  a clip that doesn't match its speed is seen to slide. Its feet aren't held there (§5): what's seen is the clips.
- **Editing**: + or a right click adds a node, a wire makes one a part of another, a double-click on a node of states shows those
  and their transitions. What's selected has its settings in Properties.
- **The file stays yours**: an edit changes the lines it has to and keeps comments; where nodes are is `[layout]`, written once
  one is moved. Unsaved until Ctrl+S, and the character shows what isn't saved yet.

## 7. Order

1. Animated models (built). 2. Animation trees (built). 3. The character, with an example
to play, `third_person` (built). 4. Feet on the ground: inverse kinematics that holds
planted feet and sets them on slopes and stairs (built). 5. The Animation Tree
editor in VS Code (built). Each is shown to the owner, then merged.

Left out for now: motion matching, clips between different skeletons
(retargeting), root motion, climbing, ragdolls.
