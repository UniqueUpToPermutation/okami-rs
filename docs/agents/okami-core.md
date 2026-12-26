# okami-core: shared plain types

No dependencies, by design: everything depends on it, so it must stay tiny.

- `time.rs`: `Clock` (an `Instant` epoch, `Copy`) and `Timestamp` (u64
  nanoseconds since the epoch). **Create one `Clock` at startup and share
  copies**; input events, the audio thread and the simulation only agree on time if they share an epoch. `Timestamp` is an integer, not
  an `Instant`, so tests can build "the event at 1.5 s" and values can be
  sent and compared exactly.
- `input.rs`: keyboard, mouse and window events (`InputEvent` = `Pointer`
  | `Key` | `Text` | `Window`), each with its arrival `Timestamp`. Made by
  okami-ui's `winit` module; **never winit's types** (owner). `Key` is a
  position named after `KeyboardEvent.code` (`KeyA` is the key labelled A
  on a US keyboard, Q on a French one); typed characters are
  `TextEvent`s. Pixels are physical; divide by `ScaleFactor` for logical.
  All but `TextEvent` are `Copy`.
- `describe.rs`: `Describe` (a type's fields and variants, as plain data,
  for the graph view) and its impls for std types and every okami-core
  message type; see [okami-block.md](okami-block.md) for the derive.
