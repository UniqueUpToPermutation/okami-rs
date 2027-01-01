# okami-audio

The audio engine. Its **public interface mirrors okami-visual's**: an
`AudioEngine` trait (`lib.rs`) implemented by `BlockAudioEngine`, with
resources (nodes) created up front and a plain-data `AudioWorld` submitted
per tick. **Underneath, and private,** it runs on the block platform
(`okami-block`; design: [design/blocks.md](../design/blocks.md)): a tree of
blocks in a **real-time workstream**; an `okami_block::Engine` on the
control thread builds and rebuilds it; an `AudioDriver` steps it from the
sound card's callback. Platform-agnostic: cpal 0.18 (WASAPI, CoreAudio,
ALSA/PipeWire). Nothing in the engine is OS-specific; keep it that way.

## The interface (what users see)

Modelled on okami-visual's old `Renderer` trait (retired 2026-12-03:
the renderer is blocks now, render-blocks.md).

| okami-visual (before blocks) | okami-audio |
|---|---|
| `Renderer` trait / `WgpuRenderer` | `AudioEngine` trait / `BlockAudioEngine` |
| `create_mesh`, `create_material`… → `Copy` IDs | `create_node(&NodeDesc)` / `update_node` / `destroy_node` → `NodeId` |
| `material_params` + `material_param::<T>(id, "name")` → `Param<T>` | `node_params` + `param::<T>(node, "name")` → `Param<T>` (also `node_inputs`/`node_outputs`, `input`/`output(node, "name")` → pins) |
| `RenderDelta` (an `DatabaseDelta`: changed components, by entity) | `AudioWorld` (`connect(from, to)`, `set_param`) |
| `render(target, &world)` | `submit(&world)` |
| subrenderers private | blocks, `AudioDriver`, `okami_block` private |
| fake in `tests/renderer_trait.rs` | fake in `tests/audio_engine_trait.rs` |

- `node.rs`: `NodeId` (counter, never reused; `NodeId::SPEAKERS` = 0, built
  in), `NodeDesc` (enum, plain data; static `title`/`inputs`/`outputs`/
  `params`), `Signal`, `PinInfo`, `ParamInfo` (range, default, log scale,
  unit), `InputPin`/`OutputPin` (node + index; a bare `NodeId` is index 0),
  `Param<T>` (a hashed name: `ParamKey`), sealed `ParamType` (`f32` only).
  **Pin and param names are the blocks' field names**, so
  `Key::named(name)` is the block interface's key.
- `world.rs`: `AudioWorld { wires, params }`. Wiring is the whole truth
  each submit (a free graph); **params persist** until set again;
  wires/params naming destroyed nodes are skipped.
- `engine.rs`: `BlockAudioEngine`, `AudioError`.
  - `submit` = `spec(world)` (validates pins and signals →
    `PatchSpec`), rebuild if it differs from `applied` (a failing spec is
    remembered in `failed` and its error returned again without
    rebuilding; `Busy` isn't remembered), then `set_id` for param values
    that differ from `sent`, then `collect_garbage`.
  - Node changes are recorded immediately and applied by the next submit
    (batched into one rebuild).
  - `start(device, clock)` moves the driver to the device;
    `render(out, channels, now)` steps it offline (tests, no device).
- `patch.rs` (private): the root `Audio` (the workstream, shown as
  `audio`) has two children, `patch: Patch` and `output: AudioOut` (sums
  its inputs; the device plays it), and links speaker wires
  (`Endpoint::Speakers`, split out of the spec in `Audio::new`) from the
  patch's floated-up node outputs to the output by ID. `Patch` is the
  data-defined composite: one `child_with_id(node's random BlockId)` per
  node, node-to-node wires via `connect_ids`.
- `sounds.rs`, `buses.rs`: **what plays, and where** ([design/audio.md](../design/audio.md)). `Buses`
  (plain settings) → `build_buses(audio, &buses)` → nodes and the `AudioWorld` to submit, through the
  public trait. Sounds aren't nodes: a `SoundFrame` (all that plays, and the listeners) is mailed to
  `SOUNDS`, whose inbox keeps only the latest, and each bus's `NodeDesc::Sounds { bus, listener }`
  (`BusSounds`) plays its own. Send frames through a `SoundKeeper`: it frees them, off the audio thread
  (leftovers of one that's gone: `collect_garbage`). Who sends them: `scene.rs`.
- `scene.rs`: **the audio's own copy of the scene** ([design/audio.md](../design/audio.md)): `Sound`, `Listener2D`,
  `Listener3D`, the `AudioSet` the sim sends the changes of, and the `audio scene` workstream
  (`AwaitScene` → database load → `PlaySounds`), an ordinary thread. `PlaySounds` also plays what has no entity: `OneOff`s
  (an animation's sounds, sent with a step's changes) and the editor's `Preview`. A `PlayingSound` is told apart by its
  `SoundId` (an entity's, a one-off's, a preview's: never the same), so a voice goes on from frame to frame, and has a
  `pan`, a `start` and an `end`. Its `curves` (volume and pan with keys, timeline.md §9) the voice samples itself, once a buffer,
  by how far it is; the `SoundKeeper` holds them like samples. Something new to hear by (a wall, a reverb
  zone): a component in `AudioSet`, read by a block here.
- A future **sequencer will be a node** (on the audio thread), not
  something that feeds the world per tick (owner, 2026-11-22).

### Adding a node kind

1. The block in `src/blocks/` (knobs as `In<f32>` with `DEFAULT_*`
   consts, state as `#[state]`).
2. A `NodeDesc` variant and its `title`/`inputs`/`outputs`/`params` (names
   = field names) in `node.rs`; an arm in `Patch::register`.
3. Use it in `tests/no_alloc.rs`.
4. If buses should have it: a `Filter` variant in `buses.rs`.

## Shape (underneath)

```
control thread                                    audio thread (device callback)
Engine ──rebuild / set / connect (rtrb)────────▶ AudioDriver → Workstream::step_with(&AudioContext)
       ◀──garbage (old graphs, values)──────────   per step (≤ max_block frames):
                                                     blocks → AudioOut, then AudioOut's sound → device (speaker-safe)
any thread ◀──StatsHandle (atomics)──────────────
```

- **Ports:** audio ports carry `AudioBuf` (stereo planar, `max_block` long,
  first `frames()` valid, **zero beyond**: an invariant `write()`
  maintains). Audio inputs
  that mix are declared `merge = Sum` (decision 15: the default is a single
  link).
- **`AudioContext`** (from `io.context::<AudioContext>()`): `sample_rate`,
  `frames`, `start..end`. `frame_of(time)`: rounded, late → 0, `None` if
  at/after `end`: for a source that plays events at their exact frame
  (unused until there is one).
- **Knobs** are unconnected `In<f32>` (defaults as `DEFAULT_*` consts on
  the block), set with `Engine::set` / `set_id`, and smoothed in the block
  (`blocks::Smoothed`). Knob values survive rebuilds.
- **State** that should survive rebuilds is `#[state]` (filter
  integrators, delay lines).

## Blocks (`blocks/`)

- `LowPass` (TPT SVF; `cutoff`, `resonance`), `Delay` (`time`,
  `feedback`, `mix`; lines allocated in `new`), `Gain` (`db`).
- `ReceiveSounds` (the newest `SoundFrame`), `BusSounds` (a bus's voices: resampled by speed, volumes and
  places gliding, a short fade when one stops; up to 128).
- `AudioOut`: the sink (`input`, `merge = Sum`). Expose it from the root
  and give its input handle to `AudioDriver::new`. It also has a
  `should_loop` output (tag `SHOULD_LOOP`, always `true`; owner,
  2026-12-02): the audio workstream isn't phased, and loops like any
  workstream while a block asks. `BlockAudioEngine::in_engine` declares
  it a compute-heavy thread (`Engine::set_heavy_thread`), so the parallel
  pool's default size leaves a core for the sound card's callback.

## Driver and device

- `AudioDriver::render(out, channels, now)`: the buffer stands for the
  `frames / rate` seconds **before** `now` (one buffer of latency, no
  jitter). It's cut into steps of ≤ `max_block`, each with its own
  `AudioContext` window (but once a step left no block asking for another,
  `Workstream::should_loop` false, it only outputs silence), then reads `AudioOut`'s input with
  `Workstream::peek` (never allocates; silence if the output is gone),
  interleaves it (stereo → first two channels, mono → mix, extra channels
  silent), and makes it speaker-safe (NaN → 0, clip ±1). Stats are atomics
  (`StatsHandle::read`: load, peak, frames, disabled blocks).
- `OutputDevice::start(driver, clock)`: f32 scratch allocated up front,
  converted to the device's sample format; callbacks larger than the scratch
  are rendered in pieces with adjusted `now`.
- Windows shared mode: 480-frame callbacks (10 ms) at 48 kHz, first ~1056
  (prefill). Lower latency would mean exclusive WASAPI or ASIO (future).

## Real-time rules, enforced

- `tests/no_alloc.rs`: `assert_no_alloc` around `BlockAudioEngine::render`
  through every node kind, param changes and **rewiring** (swaps apply inside
  `step`). Extend it when adding blocks.
- Blocks must not allocate in `process`: push to `Events` (bounded), write
  into preallocated `AudioBuf`s, keep `Vec`s within capacity.
- A panicking block is switched off by the workstream (counted in
  `Stats::disabled_blocks`); a rebuild gives it a fresh start.

## Using it

`BlockAudioEngine::new` makes its own block `Engine`;
`BlockAudioEngine::in_engine(config, Arc<Mutex<Engine>>, label)` adds the
audio workstream to a shared one instead (the `audio` module of
`okami-engine` does this, so other modules can mail it and inspection sees
it). The engine is locked only on control threads (`submit`, `snapshot`),
never by the audio callback.

```rust
let mut audio = BlockAudioEngine::new(device.audio_config());
let gain = audio.create_node(&NodeDesc::Gain)?;
let filter = audio.create_node(&NodeDesc::LowPass)?;
let cutoff = audio.param::<f32>(filter, "cutoff")?;
let stream = audio.start(device, clock)?;          // or audio.render(..) offline

// each tick:
world.clear();
world.connect(gain, filter);
world.connect(filter, NodeId::SPEAKERS);
world.set_param(filter, cutoff, 800.0);
audio.submit(&world)?;                             // rewiring while it plays
```

Tests: `src/engine_tests.rs` (public API, offline; in the crate for
`NodeDesc::Constant`, a sound source that exists only in its tests), `tests/audio_engine_trait.rs`
(a fake), `tests/no_alloc.rs` (public API), and block-level unit tests in
`src/tests.rs` (custom blocks, knobs, speaker safety); `src/sound_tests.rs` (buses, sounds,
listeners), `tests/scene.rs` (how long the hand-off takes; ignored), and okami-sim's `tests/sound.rs` (from a scene to what's heard).

## Next

VST3 hosting (`okami-plugin`, as a block whose ports come from the plugin),
analysis blocks sending levels to visuals by mailbox, delay
blocks for feedback.

## Profiles

Which buses there are can change while sounds play (`config/profiles/audio/`, [design](../design/profiles.md)). `BusNodes::world` makes an
`AudioWorld` for any `Buses`, using again the nodes it made before (by bus, place and kind) and setting **every** parameter: one left out
would keep what the last buses gave it. The `audio scene` workstream reads the scene's `AudioProfile`, and says its name on `scene::PROFILE`
when it's another; okami-engine's `audio` module hears it in `update` and submits that profile's world (again at the next one if the audio
thread hasn't taken the last: `AudioError::Busy`).
