# Sounds, buses and listeners

**Built, 2026-12-31.** (Owner: "the audio engine should have buses so that I can send sounds to
different buses. Buses can then have a stack of filters applied on top of them (like in logic).
Also, we should add sound to assets ... let's not worry about streaming ... a Sound component
[that] will specify its bus ... 2D and 3D listeners ... the user will set up a bus and apply a 3d
listener filter to it, this filter will use the position of the 3d listener and the sounds and
spatialize audio accordingly.") To hear it: `cargo run -p okami-examples -- sounds`.

## Buses

In the project's `config/audio.toml` (in VS Code: the project's **Audio Settings**, where
buses and filters are added, ordered and set):

```toml
device = "default"               # or part of an output's name, or "none"

[buses.world]
volume_db = -3.0
muted = false                    # true: silent, whatever its volume
icon = "globe"                   # how tools show it: a Codicon's name; not given: a mixer's sliders
output = "master"                # another bus; not given: master
filters = [                      # in order
    { kind = "listener_3d" },
    { kind = "low_pass", cutoff = 8000.0, resonance = 0.2 },
    { kind = "delay", time = 0.25, feedback = 0.3, mix = 0.2 },
    { kind = "gain", db = 2.0 },
]
```

- **Its icon** is chosen by clicking it in Audio Settings. A `Sound`'s `bus` is a drop-down of the buses with theirs (the helper's `choices` and
  `choice_icons`, sent again as `config/audio.toml` or an audio profile changes), those only a profile has among them.
- `master` is always there, set up or not: every bus ends in it, and the speakers play it.
- A bus plays what's sent to it and the buses that output to it, through its filters, at its volume.
- **Muted** (`muted = true`), a bus is silent, and so is what goes into it. Its sounds stay on it and go on unheard. It's how a
  profile does without one of the project's buses, which it can't remove: that would put its sounds on `master`, unplaced.
- **A listener filter must be first, and the only one**: it places each sound, and past the
  first filter they're one mix. Buses that output to it join after it, so they aren't placed twice.
- What's wrong (an output that isn't there, a loop, a number out of range) stops the project from
  starting, saying which bus.

### Profiles

`config/profiles/audio/<name>.toml` changes some of this (a cave's echoes, the music turned down) for a scene with an `AudioProfile { name }`,
or for the whole project ([profiles.md](profiles.md)). Sounds play on while the buses change.

## Sounds

A sound file (`wav`, `ogg` Vorbis, `mp3`, `flac`) in `content/` is an asset (`SoundClip`), decoded
when content is built and loaded whole. `sounds.toml` or `name.ogg.toml`: `mono`.

```toml
[entity.Sound]
clip = "sounds/fire.ogg"   # the rest is optional
bus = "world"              # master
volume_db = -6.0           # 0
speed = 1.0                # 2: twice as fast, an octave up
looping = true             # false
playing = true
near = 2.0                 # 1: at full volume up to here from the listener ...
far = 30.0                 # 50: ... silent from here
```

- It starts from the beginning when it appears playing, when `playing` turns true and when its clip
  changes. Without its entity it stops (a short fade, no click).
- A bus that isn't there: played on `master`, warned about once.
- **`Hidden` is silent. `Disabled` is still heard**: it only isn't simulated
  ([multiplayer.md](multiplayer.md) §3). A player nobody plays is neither seen nor heard.
- Up to 128 sounds at once on a bus.

## One-offs

A sound started and forgotten, with no entity: what an animation's `[[sound]]`s are
([timeline.md](timeline.md) §9). It has a clip, a bus, a volume, a speed and a **pan**, and plays once to its end.

- The sim's `Animate` tells which were started in a step, and `PublishSounds` sends them with the step's changes
  (`SceneChanges::started`, each a `OneOff`). `PlaySounds` keeps them until they're over, or until what
  started them is gone, hidden or left out.
- They have no place, so a listener filter plays them as recorded.
- **`PREVIEW`**: what an editor lets hear (the Timeline, played or scrubbed), mailed to the `audio scene` workstream by
  the helper: all of it each time (`PreviewSound`: from where in the clip to where), heard without a step of the sim.

## Listeners

`Listener3D` (no settings) and `Listener2D { width }`, usually on the player's camera. The filter
of a bus plays its sounds from where they are to that listener: how loud by `near` and `far`, how far
left or right by the listener's right. In 2D only x and y count, and `width` is how far to a side a
sound is heard on that side alone. With several, the first that isn't another player's (or of
one nobody plays) hears; with none, or a sound that has no place, it's heard as recorded.

## How it goes

- **The audio has a world of its own**, as the renderer has (owner, 2026-12-31): the `audio scene`
  workstream (okami-audio, `scene.rs`; made by the `audio` module). At the end of each step the sim's
  `PublishSounds` mails it what changed in what's heard (`SceneChanges`: a `DatabaseDelta<AudioSet>`,
  which player this is, and the scenes left out), and doesn't wait for it. `AwaitScene` applies it.
- `PlaySounds` there mails the audio thread a `SoundFrame`: **every** sound that plays and
  who listens, not what changed. The audio thread takes the newest, so one skipped loses nothing. It
  can't keep the world itself: applying a delta allocates and frees, and none may be missed.
- **A sound is heard the step that makes it.** Before, `PlaySounds` was in the sim and read the scene as the step
  began: a step later. The hand-off costs about 0.1 ms, 0.7 ms with 10,000 entities moving (`okami-audio/tests/scene.rs` measures it).
- `ReceiveSounds` (okami-audio) takes it; a `BusSounds` per bus plays its own, and places them.
- **The audio thread never frees**: `SoundKeeper`, on the sender's side, holds every frame and sample it
  sent until nobody else does.
- A step stepped again (multiplayer) changes nothing there: its changes are in the delta of the tick it leads to
  (`World::hold_deltas`), so nothing starts twice.

## Not yet

- Streaming: a long piece of music is all in memory.
- More filters (reverb, compressor, high-pass, equalizer): a node each
  ([okami-audio.md](../agents/okami-audio.md), "Adding a node kind"), then a `Filter`.
- Buses changed while playing (entities of the audio's world, perhaps).
- One-offs from the game's code or a behaviour: only animations start them.
- Doppler, walls in the way, head-related (HRTF) placing.
