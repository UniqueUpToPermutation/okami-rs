# Profiles

Status: **built** (for the renderer 2026-12-31; in files of their own, for every module, 2027-01-01).

The owner: "I think we should have profiles for the renderer (this is also how we can do detail setting), a profile is an override a set
of options, then a scene should be able to set which renderer profile it is using." Then: "it would be better if they were saved underneath
the profiles/ folder of config/ and we have one for audio and one for renderer. [...] a set of overrides to the default configuration [...]
this work should be general. Any module can declare a configuration that shows up in the okami projects panel".

## 1. Why

`config/render.toml` said one thing for the whole project. A room wants its shadows sharp and near (30 metres); hills want them to reach 700,
softer. A cave wants echoes. A slow machine wants less of everything.

## 2. A module's settings, and its profiles

```text
config/
├── engine.toml                     which modules, and the project's own settings
├── render.toml                     the settings of the modules of kind `render`
├── audio.toml
├── pulse.toml                      a module of the game's own
└── profiles/
    ├── render/outdoors.toml        what the profile `outdoors` changes of render.toml
    ├── render/low.toml
    └── audio/cave.toml
```

A profile's file is written as the settings' own, and says **only what it changes**; the rest is the project's, and follows it when that changes:

```toml
# config/profiles/render/outdoors.toml
[shadows]
distance = 700.0
map_size = 2048
```

- **Tables go into each other; anything else takes the other's place** (`overlay`), a list whole: a bus's `filters` in a profile are all of them.
- **Any kind of module**, without code: okami-engine reads `config/<kind>.toml` and `config/profiles/<kind>/*.toml` into the module's `Settings`.
  A module that isn't okami's can keep its settings in `engine.toml`'s `[modules.<name>]` instead (not both), and have profiles over those.
- A file that doesn't read stops the project as it starts, the file named, whether or not it's asked for. So does a field that doesn't exist, in the
  renderer's and the audio's (a module of the game's can check its own: `Settings::parse_profiles`).

## 3. Who chooses

**The project, for its start**, in `config/engine.toml`, for every kind of module. The module is given those settings as if they were its own:

```toml
[profiles]
render = "low"
```

**The scene**, for the modules that can go over to another while they run:

```toml
[entity.RenderProfile]
name = "outdoors"

[entity.AudioProfile]
name = "cave"
```

On any entity; the scene's first one counts, as with `Sky` and `Ambient`. None, or an empty name: the settings the project started with. A name
it hasn't got is the same, and the log says so once. A scene's profile goes over what the project started with, and can change while the game runs.

| | A scene gets | Only at the start (the log says so) |
|---|---|---|
| render | `shadows`, `terrain`, `meshes` ([lod](lod.md)), `antialiasing` ([antialiasing](antialiasing.md)) and `occlusion` ([ssao](ssao.md)) (`RenderOptions`) | `vsync`, `queued_frames`, `corrections`, `layers`, `passes`: made once ([render-stack](render-stack.md) §5) |
| audio | `buses`, with their filters | `device` |

- **Render:** each view has its scene's (`Frame`): two scenes open in the editor's tabs are each drawn with their own. Other shadow maps are made
  only when `map_size` changes. `terrain.detail` times each terrain's own is never less than 1, below which patches would crack ([terrain](terrain.md)).
- **Audio:** the buses are one graph on one thread, so it's one scene's at a time: the one heard. Nodes both profiles have are kept (`BusNodes`),
  so sounds play on, echoes still ring, and volumes glide. A `Sound` on a bus the profile hasn't got is heard on `master`.
- **A module of the game's** has `Settings::profile(name)`: its settings whole, with that profile's over them.

## 4. In VS Code

- Each module's settings in the **Projects** view hold a **Profiles** folder: right-click it, *Add New...*; click a profile for its page in
  Properties; right-click it to delete it (to the trash). Each value has
  a pencil: off, it's shown as the project's, greyed; on, the profile sets it (at first to what it was). A bus's filters have one for all of them.
- `RenderProfile`'s and `AudioProfile`'s `name` are drop-downs of the project's. The renderer's show at once in the open scenes; audio's are heard
  the next time the game starts.
- **A module says what's in its file** where it's registered, and gets a page with a control for each:

```rust
registry.add("pulse", |settings| Ok(Box::new(Pulse::new(settings.parse()?))));
let beat = infer_properties(&Beat::default()).doc("rate", "Beats a minute.");
registry.configure("pulse", ConfigInfo::new("Pulse Settings").icon("pulse").about("How fast it beats").section("beat", "Beat", beat));
```

  VS Code learns of it from the project's app, as a scene is opened (or any module's page shown, the first time). Before that, a module with a
  file already has a page, without controls.

## 5. Open

- **O1: the player's choice.** A detail setting in a game's menu is the player's, not the scene's: "low" should go on in the next scene, and a scene
  that asks for `outdoors` still wants its long shadows on "low". One name per scene can't say both. Proposed: a profile chosen by the program, put
  over the scene's (project, then scene, then player), kept between scenes. `[profiles]` in `engine.toml` is the project's only.
- **O2: more to choose.** What saves most on a slow GPU isn't there yet: drawing the scene at a lower resolution than the screen's.
