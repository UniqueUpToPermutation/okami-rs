# Architecture

## Planned crates

```
okami/
├── crates/
│   ├── okami-core/    shared plain types: Clock/Timestamp, input events  ← exists (no deps)
│   ├── okami-audio/   AudioEngine trait over a block workstream, cpal output  ← exists
│   ├── okami-plugin/  (planned) VST3 hosting behind a safe API; plugins become audio nodes
│   ├── okami-visual/  wgpu renderer                                  ← exists
│   ├── okami-engine/  modules (audio, ...), projects, runtime threads; hosts the block Engine  ← exists
│   │                 (the ECS, our own per design/blocks.md §8, comes later)
│   ├── okami-ui/      egui panels on one graph canvas: GraphView, MaterialGraphView; the window module  ← exists
│   ├── okami-protocol/ inspection wire types (serde only, builds for wasm)  ← exists
│   ├── okami-vscode/  client: sends Engine snapshots to the VS Code extension over TCP  ← exists
│   ├── okami-webview/ GraphView as a WebAssembly app for the extension's webview  ← exists
├── tools/okami-vscode/ VS Code extension (plain JS): projects, inspection (hosts okami-webview)
└── third_party/      vendored crates ported to our egui version
```

Dependencies only point downward: `okami` → `okami-engine`/`okami-ui` →
`okami-audio`/`okami-visual` → `okami-core`. Lower crates never know
about the ECS.

## Engine and projects

Projects (Cargo workspaces with `config/`, `content/`, `crates/`) run on
`okami-engine`: modules named in `config/engine.toml` (the renderer's and the audio's settings beside it, `render.toml` and `audio.toml`) configure one shared
block `Engine`; each scheduled workstream gets a thread. See
[design/engine.md](../design/engine.md).

## Threads and data flow

```
window events (ui workstream) ──(mail)─────▶ ECS / simulation (overlapping the render)
                                                   │                  │
                                                   │ commands (rtrb)  │ RenderDelta per tick
                                                   ▼                  ▼
   audio thread (cpal callback)  ◀───────────  okami-audio        render thread (paced by vsync)
   never allocates/locks/blocks   analysis ──▶ (meters, FFT)     render ECS ── pins ──▶ pass blocks
```

- MIDI input was removed for now (2026-12-26, [decisions](decisions.md)). It
  went straight to audio, for latency, by a block's `Forwarder`.
- **Every thread but the program's main one is a workstream's**
  (owner, 2026-12-05), except threads a driver owns (cpal's
  callback, which steps the audio workstream). Something that has to block
  where mail can't wake it (a socket read, stdin) is a workstream of its
  own (`Io::blocking`), mailing the one that handles it.
- One `okami_core::Clock` is created at startup and shared by every thread;
  events are stamped on arrival (see [okami-core.md](okami-core.md)).
- Events carry high-resolution timestamps. Don't quantise; the player
  doesn't play to a fixed grid. Rhythm, if needed, is *derived* from what
  they play.
- **Sim and render are pipelined** (decision 27 in
  [blocks.md](../design/blocks.md), [render-delta.md](../design/render-delta.md)):
  the sim mails each step's `RenderDelta` (what changed in its ECS, made
  by database store: a generic `DatabaseDelta`) to the
  render workstream and starts the next step while that frame renders.
  The render workstream applies every delta, in order, to the scene in
  its ECS, its blocks query that ECS to draw, and the delta goes back to
  be refilled (two circulate, so the sim is at most a frame ahead). No
  interpolation: each frame draws the scene as it is.

## Windowing

In an engine, the `winit` module (okami-ui) owns the window; its startup
block outputs it, tagged `okami_engine::window::WINDOW`. The `render`
module's (okami-visual) startup block requests that tag, creates the
`wgpu::Surface` and the GPU on the entry thread, and mails them to the
`render` workstream, which renders on its own thread. Neither crate depends on the
other. The standalone `okami` app and the examples still own winit and
the surface themselves. Expected later: an output window (projector) plus
a control window (egui), sharing one GPU.
