# Vendored crates (and assets)

Copies of third-party crates that we had to change, and assets we ship. Keep their licence
files, and record here where each came from and what we changed.

| Crate | Upstream | Licence | Changes |
|---|---|---|---|
| `codicons` (font, not a crate) | https://github.com/microsoft/vscode-codicons (npm `@vscode/codicons` 0.0.46-24) | CC BY 4.0 | None: `codicon.ttf` and `codicon.csv` as published. Used by `enso-ui`'s graph view; see its README. |
| `hack` (font, not a crate) | https://github.com/source-foundry/Hack 3 (as in `epaint_default_fonts` 0.37.0) | MIT, Bitstream Vera | None. Debug text's font: baked into `crates/okami-visual/src/debug/font.bin`, by a test in `font.rs` beside it. |

**Why vendor a crate?** enso pins egui 0.37 because egui-wgpu 0.37 uses
wgpu 30, the renderer's version. Two egui versions can't share one UI, so
a widget crate built for an older egui has to be moved to ours: copy it
here with its licence, port it, give its manifest `[lints.rust] warnings =
"allow"` (so third-party code doesn't fail our clippy runs), add it to the
root `Cargo.toml` by path, and record it in the table. (egui-snarl and
egui-scale lived here until 2026-12-05, when the patch editor that used
them was removed.)
