# Design: one world, a scene forest

Status: **draft** (2026-12-23). Decided by the owner; replaces
[scenes-and-state](scenes-and-state.md).

## Decisions

- **One ECS world per workstream.** Several scenes are several **roots** of
  its entity tree: a scene forest. The ECS database stays `World`; a
  **scene** is a root and what's under it.
- **Scene-level data lives on the scene's root entity** (its clock, the
  editor's view and selection, a 2D scene's `Scene2D`): components there,
  not a separate store.
- **Per-scene structures are built per root**: the collision world's
  acceleration structures (it already keeps a TLAS per scene root,
  collision.md), visibility, anything that must not mix two scenes.
- **Blocks keep their own state as fields** (`#[state]`), state about the
  process and the block's job, as before scenes-and-state.
- **Only blocks without children may process.** A block with children is
  structure only: the workstream never calls its `process` (built
  2026-12-23). `#[okami_block::block]` on every `impl Block` says at compile
  time whether the impl gives `process` a body that does something
  (`Block::defines_process`); when the workstream is built, a block with
  children whose impl does is warned about (`log::warn!`, and
  `Workstream::ignored_process`). Whether a block has children is only known
  then (it registers them), so the warning can't come from the compiler.
  Work in a composite moves into a child block.
- **Prefab** stays the loaded asset (`Prefab`, placed by `PrefabInstance {
  prefab }`), from scenes-and-state §9.

## Still to design

- How a block that keeps per-entity bookkeeping (entities seen, started,
  waiting) keeps it apart per scene: by entity is enough while entity ids
  are unique, which they are (one allocator).
- How the editor serves several tabs: a root per tab in the editor's world,
  and the renderer drawing each root's camera into its own view.
- Which systems need a structure per root beyond collision.
