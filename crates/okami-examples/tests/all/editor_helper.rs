//! The scene editor's helper as it runs for VS Code: `run_helper` on a
//! real project, its commands written to a pipe and what it says read
//! back, its workstreams (content, vscode-link, encode, render, editor, stdin)
//! on threads of their own.

use std::{
    io::{BufReader, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use okami_block::{Block, Inbox, Io};
use okami_core::{InputEvent, Key, KeyEvent, MouseButton, PointerEvent, PointerEventKind, WindowEvent, WindowEventKind};
use okami_engine::input::{KEY_INPUT, POINTER_INPUT, WINDOW_INPUT};

/// What [`Hears`] was told.
static HEARD: Mutex<Vec<InputEvent>> = Mutex::new(Vec::new());

/// A game block asking for the window's input by tag, as a game's
/// controller does.
#[derive(okami_block::Ports, Default)]
struct Hears {
    #[inbox(capacity = 64, requests = POINTER_INPUT)]
    pointer: Inbox<PointerEvent>,
    #[inbox(capacity = 8, requests = WINDOW_INPUT)]
    window: Inbox<WindowEvent>,
    #[inbox(capacity = 8, requests = KEY_INPUT)]
    keys: Inbox<KeyEvent>,
}

#[okami_block::block]
impl Block for Hears {
    fn process(&mut self, io: &Io) {
        let mut heard = HEARD.lock().unwrap();
        heard.extend(io.receive(self.window).map(InputEvent::Window));
        heard.extend(io.receive(self.pointer).map(InputEvent::Pointer));
        heard.extend(io.receive(self.keys).map(InputEvent::Key));
    }
}

fn heard_window(kind: WindowEventKind) -> bool {
    HEARD.lock().unwrap().iter().any(|e| matches!(e, InputEvent::Window(w) if w.kind == kind))
}

fn heard_pointer(kind: PointerEventKind) -> bool {
    HEARD.lock().unwrap().iter().any(|e| matches!(e, InputEvent::Pointer(p) if p.kind == kind))
}

/// A camera and a cube (with the game's component), which a behaviour
/// slides along x while playing.
const SCENE: &str = r##"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0, 1.5, 4]
rotation_degrees = [-20.556, 0, 0]
[entity.Camera]

[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]
[entity.MeshDraw]
mesh = "#cube.mesh"
material = "#cube.material"
[entity.Orbit]
index = 0
[entity.NavGraph]
[entity.Behaviour]
graph = "slide"

[[entity]]
name = "place"
parent = "cube"
[entity.Transform]
translation = [0, 1, 0]
[entity.NavNode]

[behaviours.slide.nodes]
tick = { op = "on_tick", then = "go" }
go = { op = "set", component = "Transform", field = "translation", value = { op = "vec3", x = { op = "sin", x = { op = "mul", a = "tick.time", b = 3 } }, y = 0, z = 0 } }
"##;

/// What the helper wrote, shared with the test.
#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Output {
    /// The whole lines written so far, as JSON.
    fn lines(&self) -> Vec<serde_json::Value> {
        let bytes = self.0.lock().unwrap().clone();
        let text = String::from_utf8_lossy(&bytes);
        let complete = text.rfind('\n').map_or("", |end| &text[..end]);
        complete.lines().map(|line| serde_json::from_str(line).expect("a JSON line")).collect()
    }

    /// Wait (at most a minute) for a line `found` accepts, saying each
    /// frame was shown as VS Code does (the helper sends two at most until
    /// it hears that).
    fn wait_for(&self, shown: &mut Shown, what: &str, found: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(60) {
            let lines = self.lines();
            let frames: Vec<_> = lines.iter().filter(|line| is(line, "frame")).collect();
            for frame in &frames[shown.frames..] {
                match frame["tab"].as_str() {
                    Some(preview) => shown.preview(preview, serde_json::json!({"type": "frame"})),
                    None => shown.say(serde_json::json!({"type": "frame"})),
                }
            }
            shown.frames = frames.len();
            if let Some(line) = lines.into_iter().find(|line| found(line)) {
                return line;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("the helper never said {what}: {:#?}", self.lines().iter().map(|l| l["type"].clone()).collect::<Vec<_>>());
    }
}

/// The helper's stdin, and how many of its frames were acknowledged.
struct Shown {
    commands: std::io::PipeWriter,
    frames: usize,
}

impl Shown {
    fn say(&mut self, line: serde_json::Value) {
        writeln!(self.commands, "{line}").expect("the helper reads");
    }

    /// To the inspector's preview `tab`.
    fn preview(&mut self, tab: &str, command: serde_json::Value) {
        self.say(serde_json::json!({"type": "preview", "tab": tab, "command": command}));
    }
}

fn is(line: &serde_json::Value, kind: &str) -> bool {
    line["type"] == kind
}

#[test]
fn the_helper_runs_as_workstreams_speaking_through_its_pipes() {
    let _alone = crate::alone();
    let (input, commands) = std::io::pipe().expect("a pipe");
    let output = Output::default();
    let written = output.clone();
    let helper = thread::spawn(move || {
        // The registry isn't `Send`: made on the helper's thread.
        let mut registry = okami_engine::Registry::new();
        okami_content::register(&mut registry);
        okami_visual::register(&mut registry);
        // A game with `Orbit`, which SCENE uses (static_mesh's has no
        // components of its own now its motion is tracks).
        okami_sim::register_with_game(&mut registry, |game| {
            game.add("hears", Hears::default);
            okami_examples::text::game(game)
        });
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("editor_helper");
        let code = okami_editor::run_helper(
            &okami_examples::project_dir("static_mesh"),
            registry,
            "scenes/main.scene.toml",
            Some(&out),
            Some(Box::new(BufReader::new(input))),
            Box::new(written),
        );
        code == ExitCode::SUCCESS
    });

    let shown = &mut Shown { commands, frames: 0 };
    let ready = output.wait_for(shown, "ready", |l| is(l, "ready"));
    // The project's live settings, for Properties: render's shadows.
    let shadows = &ready["settings"][0];
    assert_eq!((shadows["file"].as_str(), shadows["path"][0].as_str()), (Some("config/render.toml"), Some("shadows")), "{ready:#}");
    let names: Vec<_> = shadows["properties"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert_eq!(names, ["distance", "cascades", "map_size", "blend"]);
    assert_eq!(shadows["properties"][2]["options"], serde_json::json!([512, 1024, 1536, 2048]));
    shown.say(serde_json::json!({"type": "request_snapshot"}));
    shown.say(serde_json::json!({"type": "resize", "width": 160, "height": 120}));
    shown.say(serde_json::json!({"type": "scene", "text": SCENE}));
    shown.say(serde_json::json!({"type": "select", "entity": 1}));

    // Its structure, under Workstreams in VS Code.
    output.wait_for(shown, "hello", |l| is(l, "hello"));
    let snapshot = output.wait_for(shown, "a snapshot", |l| is(l, "snapshot"));
    let names: Vec<&str> =
        snapshot["engine"]["workstreams"].as_array().expect("workstreams").iter().filter_map(|w| w["label"].as_str()).collect();
    for name in ["content", "vscode-link", "encode", "render", "editor", "play", "preview"] {
        assert!(names.contains(&name), "no {name} in {names:?}");
    }
    assert!(!names.contains(&"sim"), "the sim is paused (its blocks wait in `play`): {names:?}");
    let outside: Vec<_> =
        snapshot["engine"]["mail_links"].as_array().unwrap().iter().filter(|l| l["to"].is_null()).collect();
    assert!(outside.is_empty(), "mail to outside the engine: {outside:?}");

    output.wait_for(shown, "the scene loaded", |l| is(l, "loaded") && l["entities"] == 3);
    output.wait_for(shown, "a frame the new size", |l| is(l, "frame") && l["width"] == 160 && l["height"] == 120);
    let errors: Vec<_> = output.lines().into_iter().filter(|l| is(l, "error")).collect();
    assert!(errors.is_empty(), "{errors:#?}");

    // The project's config as edited: its shadows to the renderer (a new
    // map size: the maps made again), frames still coming.
    let render = |text: &str| serde_json::json!({"type": "config", "file": "config/render.toml", "text": text});
    shown.say(render("[shadows]\ncascades = 2\nmap_size = 512\n"));
    shown.say(serde_json::json!({"type": "config", "file": "config/profiles/render/low.toml", "text": "[shadows]\ncascades = 1\n"}));
    shown.say(serde_json::json!({"type": "config", "file": "config/profiles/audio/cave.toml", "text": ""}));
    shown.say(serde_json::json!({"type": "config", "file": "config/audio.toml", "text": "device = 3\n[buses.music]\nicon = \"music\"\n"})); // (the device isn't the editor's)
    shown.say(serde_json::json!({"type": "resize", "width": 128, "height": 96}));
    let offered = |l: &serde_json::Value, component: &str, name: &str| is(l, "choices") && l["choices"][component]["name"][0] == name;
    output.wait_for(shown, "the new profile to choose", |l| offered(l, "RenderProfile", "low"));
    output.wait_for(shown, "an audio profile", |l| offered(l, "AudioProfile", "cave"));
    let bus = output.wait_for(shown, "a sound's buses", |l| is(l, "choices") && l["choices"]["Sound"]["bus"] == serde_json::json!(["master", "music"]));
    assert_eq!(bus["choice_icons"]["Sound"]["bus"], serde_json::json!({ "music": "music" }));
    output.wait_for(shown, "a frame after the config", |l| is(l, "frame") && l["width"] == 128);
    let errors: Vec<_> = output.lines().into_iter().filter(|l| is(l, "error")).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    // A text that doesn't read: said, nothing else changes.
    shown.say(render("[shadows]\ncascades = \"many\"\n"));
    output.wait_for(shown, "an error for a bad config", |l| is(l, "error"));
    // A profile's too, its file named; and one that's gone isn't offered.
    shown.say(serde_json::json!({"type": "config", "file": "config/profiles/render/low.toml", "text": "[shadows]\ncascade = 1\n"}));
    output.wait_for(shown, "an error for a bad profile", |l| is(l, "error") && l["message"].as_str().is_some_and(|m| m.starts_with("config/profiles/render/low.toml: ")));
    shown.say(serde_json::json!({"type": "config", "file": "config/profiles/render/low.toml"}));
    output.wait_for(shown, "the profile gone", |l| is(l, "choices") && l["choices"].get("RenderProfile").is_none());
    // Another stack of passes: said that it needs a new helper.
    shown.say(render("passes = [{ type = \"color\" }]\n"));
    let reopen = |l: &serde_json::Value| is(l, "error") && l["message"].as_str().is_some_and(|m| m.contains("render passes changed"));
    output.wait_for(shown, "told of the changed passes", reopen);

    // Each debug visualizer changes the picture; off again, it's as it was.
    let picture = |shown: &mut Shown, visualizers: &[&str]| {
        shown.say(serde_json::json!({"type": "visualizers", "shown": visualizers}));
        let count = || output.lines().iter().filter(|l| is(l, "frame")).count();
        let before = count();
        // The frames already on their way are from before.
        output.wait_for(shown, "frames after the visualizers", |_| count() >= before + 5);
        output.lines().into_iter().rfind(|l| is(l, "frame")).unwrap()["jpeg"].clone()
    };
    let none = picture(shown, &[]);
    let (navigation, bounds) = (picture(shown, &["navigation"]), picture(shown, &["bounds"]));
    assert!(navigation != none && bounds != none && navigation != bounds, "each draws something of its own");
    assert_eq!(picture(shown, &["nothing like it"]), none);

    // Not playing: the pointer is the editor's.
    shown.say(serde_json::json!({"type": "pointer", "kind": "move", "x": 1, "y": 1}));

    // Flying, frames keep coming though nothing more is said (a key held
    // says nothing): past when they'd be one every half a second.
    shown.say(serde_json::json!({"type": "controller", "controller": "fly"}));
    shown.say(serde_json::json!({"type": "fly", "on": true, "up": 1, "speed": 0.01}));
    let began = Instant::now();
    let frames = || output.lines().iter().filter(|l| is(l, "frame")).count();
    output.wait_for(shown, "a while", |_| began.elapsed() > Duration::from_millis(2500));
    let before = frames();
    output.wait_for(shown, "frames while it flies", |_| began.elapsed() > Duration::from_millis(3300));
    assert!(frames() >= before + 5, "{} frames in 0.8 s", frames() - before);
    shown.say(serde_json::json!({"type": "fly", "on": false}));
    shown.say(serde_json::json!({"type": "controller", "controller": "orbit"}));
    shown.say(serde_json::json!({"type": "home"}));

    // Play: the scene runs on its own (frames keep coming), then stops.
    shown.say(serde_json::json!({"type": "play", "on": true}));
    output.wait_for(shown, "playing", |l| is(l, "playing") && l["on"] == true);
    let frames = || output.lines().into_iter().filter(|l| is(l, "frame")).collect::<Vec<_>>();
    let before = frames().len();
    output.wait_for(shown, "frames while playing", |_| frames().len() >= before + 20);
    // The behaviour moved the cube: the frames differ.
    let mut images: Vec<String> = frames()[before..].iter().map(|f| f["jpeg"].as_str().unwrap_or("").to_owned()).collect();
    images.sort();
    images.dedup();
    assert!(images.len() > 2, "the played scene moves ({} different frames)", images.len());

    // Seen through its camera, the mouse is the game's, as a window's
    // would be.
    let camera = |through: bool| move |l: &serde_json::Value| is(l, "camera") && l["through"] == through;
    output.wait_for(shown, "the scene's camera", camera(true));
    output.wait_for(shown, "the game hears the size", |_| heard_window(WindowEventKind::Resized { width: 128, height: 96 }));
    let press = |pressed| PointerEventKind::Button { button: MouseButton::Left, pressed };
    shown.say(serde_json::json!({"type": "pointer", "kind": "down", "x": 20, "y": 30}));
    output.wait_for(shown, "the game hears a press", |_| heard_pointer(press(true)));
    assert!(heard_pointer(PointerEventKind::Moved { x: 20.0, y: 30.0 }));
    assert!(!heard_pointer(PointerEventKind::Moved { x: 1.0, y: 1.0 }), "heard from before it played");
    // And the keys.
    shown.say(serde_json::json!({"type": "key", "key": "ArrowLeft", "pressed": true, "repeat": false}));
    output.wait_for(shown, "the game hears a key", |_| {
        HEARD.lock().unwrap().iter().any(|e| matches!(e, InputEvent::Key(k) if k.key == Key::ArrowLeft && k.pressed))
    });
    // A resize while playing.
    shown.say(serde_json::json!({"type": "resize", "width": 100, "height": 80}));
    output.wait_for(shown, "the game hears the new size", |_| heard_window(WindowEventKind::Resized { width: 100, height: 80 }));
    // The editor's view again: what was held is let go, and a drag turns the view.
    shown.say(serde_json::json!({"type": "through", "on": false}));
    output.wait_for(shown, "the game loses the mouse", |_| heard_pointer(press(false)) && heard_pointer(PointerEventKind::Left));
    shown.say(serde_json::json!({"type": "pointer", "kind": "move", "x": 2, "y": 2}));
    shown.say(serde_json::json!({"type": "through", "on": true}));
    shown.say(serde_json::json!({"type": "pointer", "kind": "move", "x": 40, "y": 40}));
    output.wait_for(shown, "the game has it back", |_| heard_pointer(PointerEventKind::Moved { x: 40.0, y: 40.0 }));
    assert!(!heard_pointer(PointerEventKind::Moved { x: 2.0, y: 2.0 }), "heard the editor's pointer");

    shown.say(serde_json::json!({"type": "play", "on": false}));
    output.wait_for(shown, "stopped", |l| is(l, "playing") && l["on"] == false);
    let last_camera = || output.lines().into_iter().rfind(|l| is(l, "camera"));
    output.wait_for(shown, "the view as it was", |_| last_camera().is_some_and(|l| l["through"] == false));
    let errors: Vec<_> = output.lines().into_iter().filter(|l| is(l, "error")).collect();
    assert_eq!(errors.len(), 3, "only the bad config's, the bad profile's and the changed passes': {errors:#?}");

    previews(&output, shown);

    shown.say(serde_json::json!({"type": "quit"}));
    assert!(helper.join().expect("the helper doesn't panic"), "the helper failed");
}

/// The inspectors' live previews, in the same helper beside its scene.
fn previews(output: &Output, shown: &mut Shown) {
    use serde_json::json;
    let of = |tab: &'static str, kind: &'static str| move |l: &serde_json::Value| is(l, kind) && l["tab"] == tab;
    let frames = |tab: &'static str| output.lines().into_iter().filter(of(tab, "frame")).collect::<Vec<_>>();
    // The newest picture, once what was asked has had time to show.
    let picture = |shown: &mut Shown, tab: &'static str| {
        let before = frames(tab).len();
        output.wait_for(shown, "a preview's frames", |_| frames(tab).len() >= before + 5);
        frames(tab).pop().unwrap()
    };
    shown.preview("p1", json!({"type": "open", "path": "scenes/main.scene.toml#blob.material"}));
    shown.preview("p2", json!({"type": "open", "path": "scenes/main.scene.toml#cube.mesh"}));
    let loaded = output.wait_for(shown, "a material loaded", of("p1", "loaded"));
    assert_eq!((loaded["domain"].as_str(), loaded["output"].as_str()), (Some("mesh"), Some("blob.material")));
    assert_eq!(output.wait_for(shown, "a mesh loaded", of("p2", "loaded"))["output"], "cube.mesh");
    let (blob, cube) = (picture(shown, "p1"), picture(shown, "p2"));
    assert_eq!((blob["width"].as_u64(), cube["height"].as_u64()), (Some(512), Some(512)));
    assert_ne!(blob["jpeg"], cube["jpeg"], "each its own scene");
    if let Some(dir) = std::env::var_os("OKAMI_PREVIEW_OUT") {
        for (name, image) in [("helper-blob", &blob), ("helper-cube", &cube)] {
            std::fs::write(PathBuf::from(&dir).join(name), image["jpeg"].as_str().unwrap()).unwrap();
        }
    }

    // A command is one preview's: the other's picture stays.
    shown.preview("p2", json!({"type": "orbit", "yaw": 1.0, "pitch": 0.0}));
    assert_ne!(picture(shown, "p2")["jpeg"], cube["jpeg"], "turned");
    shown.preview("p2", json!({"type": "home"}));
    assert_eq!(picture(shown, "p2")["jpeg"], cube["jpeg"], "and back");

    // Drawn at the size its window has; the other's as it was.
    shown.preview("p1", json!({"type": "size", "side": 300}));
    let sizes = |l: &serde_json::Value| (l["width"].as_u64(), l["height"].as_u64());
    output.wait_for(shown, "a frame of that size", |l| of("p1", "frame")(l) && sizes(l) == (Some(300), Some(300)));
    let resized = picture(shown, "p1");
    assert_eq!(sizes(&resized), (Some(300), Some(300)), "and so from then on");
    assert_eq!(sizes(&picture(shown, "p2")), (Some(512), Some(512)));

    // They go on while the scene plays.
    shown.say(json!({"type": "play", "on": true}));
    let plays = |on: bool| output.lines().iter().filter(|l| is(l, "playing") && l["on"] == on).count();
    output.wait_for(shown, "playing again", |_| plays(true) >= 2);
    picture(shown, "p1");
    shown.preview("p2", json!({"type": "show", "output": "blob.material"}));
    output.wait_for(shown, "the other output", |l| of("p2", "loaded")(l) && l["output"] == "blob.material");
    let stops = plays(false);
    shown.say(json!({"type": "play", "on": false}));
    output.wait_for(shown, "stopped again", |_| plays(false) > stops);

    // One that can't be built says so, by its tab; shown something that
    // can, it's built.
    shown.preview("p3", json!({"type": "open", "path": "scenes/nowhere.scene.toml#a.b"}));
    output.wait_for(shown, "an error", of("p3", "error"));
    // Closed: no more of its frames; the other's keep coming.
    shown.preview("p1", json!({"type": "close"}));
    picture(shown, "p2");
    let last = frames("p1").len();
    picture(shown, "p2");
    assert_eq!(frames("p1").len(), last, "closed");
    let errors: Vec<_> = output.lines().into_iter().filter(|l| is(l, "error") && l["tab"] != "p3").collect();
    assert_eq!(errors.len(), 3, "still only the config's: {errors:#?}");
}

/// ▶ on the first person example (docs/design/first-person.md): the game asks for the
/// cursor, the page is told while the view is the game's, and the mouse turns its camera.
#[test]
fn the_first_person_character_plays_in_the_scene_editor() {
    let _alone = crate::alone();
    let (input, commands) = std::io::pipe().expect("a pipe");
    let output = Output::default();
    let written = output.clone();
    let helper = thread::spawn(move || {
        let mut registry = okami_engine::Registry::new();
        okami_content::register(&mut registry);
        okami_visual::register(&mut registry);
        okami_sim::register_with_game(&mut registry, okami_examples::first_person::game);
        okami_examples::first_person::controllers(&mut registry);
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("first_person_editor");
        let dir = okami_examples::project_dir("first_person");
        let code = okami_editor::run_helper(&dir, registry, "scenes/main.scene.toml", Some(&out), Some(Box::new(BufReader::new(input))), Box::new(written));
        code == ExitCode::SUCCESS
    });
    let shown = &mut Shown { commands, frames: 0 };
    let ready = output.wait_for(shown, "ready", |l| is(l, "ready"));
    assert!(ready["components"].as_array().unwrap().iter().any(|c| c == "FirstPerson"), "for the menu");
    shown.say(serde_json::json!({"type": "resize", "width": 160, "height": 90}));
    let scene = std::fs::read_to_string(okami_examples::project_dir("first_person").join("content/scenes/main.scene.toml")).unwrap();
    shown.say(serde_json::json!({"type": "scene", "text": scene}));
    output.wait_for(shown, "a camera, the prefab's", |l| is(l, "camera") && l["available"] == true);
    let captures = || output.lines().into_iter().filter(|l| is(l, "capture")).map(|l| l["on"] == true).collect::<Vec<_>>();
    assert_eq!(captures(), [false; 0], "not while it's edited");

    shown.say(serde_json::json!({"type": "play", "on": true}));
    output.wait_for(shown, "the cursor asked for", |l| is(l, "capture") && l["on"] == true);
    // Until the picture stands still, then turned.
    let last = || output.lines().into_iter().rfind(|l| is(l, "frame")).map(|l| l["jpeg"].clone());
    let mut settled = Instant::now();
    let mut before = last();
    output.wait_for(shown, "a still picture", |_| true);
    while settled.elapsed() < Duration::from_millis(600) {
        output.wait_for(shown, "a frame", |l| is(l, "frame"));
        let now = last();
        if now != before {
            (before, settled) = (now, Instant::now());
        }
        thread::sleep(Duration::from_millis(20));
    }
    shown.say(serde_json::json!({"type": "motion", "dx": 400, "dy": 0}));
    output.wait_for(shown, "the view turned", |_| last() != before);

    // The editor's view: its cursor. The game's again; and stopped.
    shown.say(serde_json::json!({"type": "through", "on": false}));
    output.wait_for(shown, "the cursor back", |_| captures() == [true, false]);
    shown.say(serde_json::json!({"type": "through", "on": true}));
    output.wait_for(shown, "asked for again", |_| captures() == [true, false, true]);
    shown.say(serde_json::json!({"type": "play", "on": false}));
    output.wait_for(shown, "the cursor back at the end", |_| captures() == [true, false, true, false]);
    // A second play asks anew.
    output.wait_for(shown, "stopped", |l| is(l, "playing") && l["on"] == false);
    shown.say(serde_json::json!({"type": "play", "on": true}));
    output.wait_for(shown, "asked for in another play", |_| captures().len() == 5);
    let errors: Vec<_> = output.lines().into_iter().filter(|l| is(l, "error")).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    shown.say(serde_json::json!({"type": "quit"}));
    assert!(helper.join().expect("the helper doesn't panic"), "the helper failed");
}

/// Strokes undone and saved at once, as quickly as VS Code can ask, the
/// renderer on a thread of its own: each waits for the stroke before it.
#[test]
fn a_stroke_is_undone_and_saved_as_it_is_let_go() {
    let _alone = crate::alone();
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let project = tmp.join("projects/sculpt_helper");
    _ = std::fs::remove_dir_all(&project);
    crate::copy(&okami_examples::project_dir("terrain"), &project);
    let (file, picture) = (project.join("content/scenes/small.scene.toml"), project.join("content/terrain/hills.heightmap.png"));
    std::fs::write(&file, crate::sculpt::SCENE).unwrap();
    let original = std::fs::read(&picture).unwrap();

    let (input, commands) = std::io::pipe().expect("a pipe");
    let output = Output::default();
    let written = output.clone();
    let helper = thread::spawn(move || {
        let mut registry = okami_engine::Registry::new();
        okami_content::register(&mut registry);
        okami_visual::register(&mut registry);
        okami_sim::register_with_game(&mut registry, |_| Ok(()));
        let out = tmp.join("content").join("sculpt_helper");
        let input = Box::new(BufReader::new(input));
        okami_editor::run_helper(&project, registry, "scenes/small.scene.toml", Some(&out), Some(input), Box::new(written)) == ExitCode::SUCCESS
    });
    let shown = &mut Shown { commands, frames: 0 };
    let say = |shown: &mut Shown, line: &str| shown.say(serde_json::from_str(line).unwrap());
    output.wait_for(shown, "ready", |l| is(l, "ready"));
    shown.say(serde_json::json!({"type": "resize", "width": 160, "height": 120}));
    shown.say(serde_json::json!({"type": "load_file", "file": file.to_str(), "path": "scenes/small.scene.toml"}));
    say(shown, r#"{"type": "select", "entity": 0}"#);
    say(shown, r#"{"type": "brush", "on": true}"#);
    say(shown, r#"{"type": "sculpt", "kind": "raise", "radius": 0.5, "strength": 1, "softness": 0.5}"#);
    output.wait_for(shown, "a terrain to sculpt", |l| is(l, "paint_sets") && l["base"] == "terrain");
    let frames = || output.lines().iter().filter(|l| is(l, "frame")).count();
    output.wait_for(shown, "its heights loaded", |_| frames() > 40);
    assert!(!output.lines().iter().any(|l| is(l, "error") || is(l, "refused")));

    let stroke = |shown: &mut Shown| {
        say(shown, r#"{"type": "pointer", "kind": "down", "x": 80, "y": 60}"#);
        for x in 81..100 {
            shown.say(serde_json::json!({"type": "pointer", "kind": "move", "x": x, "y": 60}));
        }
        say(shown, r#"{"type": "pointer", "kind": "up", "x": 100, "y": 60}"#);
    };
    let count = |kind: &str| output.lines().iter().filter(|l| is(l, kind)).count();
    stroke(shown);
    output.wait_for(shown, "the stroke an edit", |l| is(l, "scene_changed") && !l["step"].is_null());
    for done in 1..=3 {
        stroke(shown);
        thread::sleep(Duration::from_millis(20)); // (a hand's least: the press is known of)
        say(shown, r#"{"type": "undo"}"#);
        say(shown, r#"{"type": "save"}"#);
        output.wait_for(shown, "saved", |_| count("saved") == done);
        assert_eq!(count("scene_changed"), 1 + 2 * done, "the stroke, then its undo, then the save");
    }
    assert!(std::fs::read(&picture).unwrap() != original, "the first stroke");
    say(shown, r#"{"type": "undo"}"#);
    say(shown, r#"{"type": "save"}"#);
    output.wait_for(shown, "saved", |_| count("saved") == 4);
    assert!(std::fs::read(&picture).unwrap() == original, "byte for byte");
    say(shown, r#"{"type": "quit"}"#);
    assert!(helper.join().expect("the helper ended"));
}

/// Stands for the audio, so the test makes no noise: keeps what the editor lets hear.
struct FakeAudio;

static PREVIEWED: Mutex<Vec<Vec<okami_audio::scene::PreviewSound>>> = Mutex::new(Vec::new());

#[derive(okami_block::Ports, Default)]
struct HearsPreview {
    #[inbox(provides = okami_audio::scene::PREVIEW)]
    preview: Inbox<okami_audio::scene::Preview>,
    #[inbox(provides = okami_audio::scene::SCENE_CHANGES)]
    changes: Inbox<okami_audio::scene::SceneChanges>,
    #[output(provides = okami_block::SHOULD_LOOP)]
    again: okami_block::Out<bool>,
}

#[okami_block::block]
impl Block for HearsPreview {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = true;
        io.wait_any(&[self.preview.into(), self.changes.into()], None);
        io.receive(self.changes).for_each(drop);
        PREVIEWED.lock().unwrap().extend(io.receive(self.preview).map(|preview| preview.0));
    }
}

impl okami_engine::Module for FakeAudio {
    fn configure(&mut self, cx: &mut okami_engine::Configure<'_>) -> Result<(), okami_engine::ModuleError> {
        let workstream = okami_block::Workstream::build(HearsPreview::default())?;
        cx.add_workstream(okami_audio::scene::WORKSTREAM, workstream, okami_engine::Schedule::Turn(okami_engine::Stage::Draw))?;
        Ok(())
    }
}

/// The Timeline's playhead over a sound (docs/design/timeline.md §9): played, it's
/// heard on its bus; dragged, a little of it; stopped, not.
#[test]
fn the_timelines_sounds_are_heard() {
    let _alone = crate::alone();
    let (input, commands) = std::io::pipe().expect("a pipe");
    let output = Output::default();
    let written = output.clone();
    let helper = thread::spawn(move || {
        let mut registry = okami_engine::Registry::new();
        okami_content::register(&mut registry);
        okami_visual::register(&mut registry);
        okami_sim::register(&mut registry);
        registry.add("audio", |_| Ok(Box::new(FakeAudio)));
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("sounds_editor");
        let dir = okami_examples::project_dir("sounds");
        let code = okami_editor::run_helper(&dir, registry, "scenes/main.scene.toml", Some(&out), Some(Box::new(BufReader::new(input))), Box::new(written));
        code == ExitCode::SUCCESS
    });
    let shown = &mut Shown { commands, frames: 0 };
    output.wait_for(shown, "ready", |l| is(l, "ready"));
    shown.say(serde_json::json!({"type": "resize", "width": 160, "height": 90}));
    let scene = std::fs::read_to_string(okami_examples::project_dir("sounds").join("content/scenes/main.scene.toml")).unwrap();
    shown.say(serde_json::json!({"type": "scene", "text": scene}));
    let told = output.wait_for(shown, "its waveforms", |l| is(l, "waveforms"));
    assert!(told["clips"]["sounds/chord.ogg"]["seconds"].as_f64().unwrap() > 1.0);

    let time = |seconds: f32, playing: bool| serde_json::json!({"type": "time", "seconds": seconds, "animation": "round", "playing": playing});
    let last = || PREVIEWED.lock().unwrap().last().cloned().unwrap_or_default();
    // The file has one at 1.5 s, twice as fast, on the right.
    shown.say(time(1.4, true));
    shown.say(time(1.6, true));
    output.wait_for(shown, "it playing", |_| !last().is_empty());
    let sound = last().remove(0);
    assert_eq!((sound.clip.path(), sound.bus.as_str(), sound.pan, sound.speed), ("sounds/chord.ogg", "music", 0.8, 2.0));
    assert!((sound.start - 0.2).abs() < 1e-3 && sound.end - sound.start > 0.5, "{sound:?}");
    shown.say(time(1.6, false));
    output.wait_for(shown, "it stopping", |_| last().is_empty());
    shown.say(time(1.7, false));
    output.wait_for(shown, "a little of it", |_| !last().is_empty());
    let grain = last().remove(0);
    assert!((grain.start - 0.4).abs() < 1e-3 && grain.end - grain.start < 0.2, "{grain:?}");
    shown.say(serde_json::json!({"type": "quit"}));
    assert!(helper.join().expect("the helper doesn't panic"), "the helper failed");
    PREVIEWED.lock().unwrap().clear(); // (or its clips stay loaded)
}
