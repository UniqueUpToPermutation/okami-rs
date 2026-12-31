# {{name}}

An okami project.

- `config/engine.toml`: which modules the engine creates, and their settings;
  `config/render.toml` and `config/audio.toml`: the renderer's and the audio's.
- `content/`: textures, sounds and other assets.
- `crates/`: this project's code. `app` is the binary; add module crates
  next to it and register them in `app/src/main.rs`.
- `.okami/`: okami itself, a git submodule pinned to the commit this project
  builds against.

Clone it with `git clone --recurse-submodules <url>` (or run
`git submodule update --init` after a plain clone): without `.okami` it
can't build.

**Changing okami for this project:** edit it in `.okami`, commit there, then
commit the project (its `.okami` shows as changed: the new commit it points
at). `git push` in the project pushes okami's new commits first. To take a
newer okami: `git -C .okami pull`, then commit the project. A new project
sets these for itself (`git config` in the project; do the same in a clone):

    git config submodule.recurse true
    git config push.recurseSubmodules on-demand

Run it with `cargo run -p app` (or the VS Code task "okami: run project").
With the okami VS Code extension open, the engine's workstreams and compute
graph show up there.

As a web page (for browsers with WebGPU), into `target/web/`, for any web
server; with `--open`, it's served here and opened too:

```sh
cargo run --manifest-path .okami/Cargo.toml -p xtask -- web
```
