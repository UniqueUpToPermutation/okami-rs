//! Draw one of the webview's views natively, in a window, and save what it
//! shows as a PNG: for looking at a change to the graph canvas without VS
//! Code.
//!
//! ```sh
//! okami-content-builder --inspect "scenes/main.scene.toml#cube.material" <content> <out> > inspection.json
//! cargo run -p okami-webview --example screenshot -- material inspection.json shot.png
//! cargo run -p okami-webview --example screenshot -- graph engine.json shot.png [a workstream's id to show…]
//! cargo run -p okami-webview --example screenshot -- material inspection.json shot.png [text=<its file>] [select=<node>] [preview=<file.jpg>] 847,353   # click first
//! cargo run -p okami-webview --example screenshot -- properties message.json shot.png [height=<pixels>] [x,y clicks…]
//! cargo run -p okami-webview --example screenshot -- content messages.json shot.png [folder=<dir>] [inside=<file>] [scenes]
//! cargo run -p okami-webview --example screenshot -- timeline main.scene.toml shot.png [sounds=<messages.json>] [x,y clicks…] [size=1100,420] [scale=2]
//! cargo run -p okami-webview --example screenshot -- machines main.scene.toml shot.png [x,y clicks…]
//! cargo run -p okami-webview --example screenshot -- behaviours main.scene.toml shot.png [blocks=<message.json>] [x,y clicks…]
//! cargo run -p okami-webview --example screenshot -- animation_tree person.animation.toml shot.png [models=<message.json>] [preview=<file.jpg>] [x,y clicks…]
//! ```
//!
//! `zoom=<factor>,<x>,<y>` with any graph (material, graph, machines,
//! behaviours) zooms in on that point before the clicks. `right=x,y` is a right-click.
//! `hover=x,y`: where the pointer goes after the clicks.
//! `theme=light`, with any view: as in a light VS Code theme.
//!
//! `material` takes what `okami-content-builder --inspect` prints; `graph`
//! an `EngineGraph` as JSON (what the extension's snapshot carries);
//! `properties` a message for the Properties view (`{"type":"entity",
//! "model":{…}}`, what the extension sends it), or a list of them, in a
//! narrower window; `content` the content browser's messages (`content`,
//! `thumbnails`, `bytes`: what contentPanel.js sends), shown in a folder or
//! inside a scene (`scenes`: as the Scenes view); `timeline` a scene file, shown as the Timeline shows it
//! (playhead at 0.5 s), in a short wide window (`sounds=`: a list of the
//! messages about its sounds, `waveforms` and `audio`); `machines` a scene file,
//! shown as the State Machines view shows it; `behaviours` a scene file,
//! shown as the Behaviours view shows it.

use std::path::PathBuf;

use base64::Engine as _;
use okami_webview::{AnimationTreeApp, BehavioursApp, Inspector, MachinesApp, MaterialInspector, PropertiesApp, TimelineApp, content::ContentBrowser};

enum View {
    Material(Box<MaterialInspector>),
    Graph(Box<Inspector>),
    Properties(Box<PropertiesApp>),
    Content(Box<ContentBrowser>),
    Timeline(Box<TimelineApp>),
    Machines(Box<MachinesApp>),
    Behaviours(Box<BehavioursApp>),
    Tree(Box<AnimationTreeApp>),
}

struct Shot {
    view: View,
    out: PathBuf,
    frames: u32,
    asked: bool,
    /// Points to click (logical pixels), one every few frames before the shot.
    clicks: Vec<(egui::Pos2, egui::PointerButton)>,
    /// Where the pointer goes after them.
    hover: Option<egui::Pos2>,
    /// Zoom in by this much about this point first.
    zoom: Option<(f32, egui::Pos2)>,
}

impl eframe::App for Shot {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some((factor, pos)) = self.zoom {
            // After the view's own fit, before the first click.
            match self.frames {
                5 => input.events.push(egui::Event::PointerMoved(pos)),
                7 => input.events.push(egui::Event::Zoom(factor)),
                _ => {}
            }
        }
        // Click k: moved there at frame 10 + 10k, pressed the next, let go the one after.
        let Some(k) = self.frames.checked_sub(10) else { return };
        let (click, step) = ((k / 10) as usize, k % 10);
        let Some(&(pos, with)) = self.clicks.get(click) else {
            if let Some(pos) = self.hover.filter(|_| step == 0 && click == self.clicks.len()) {
                input.events.push(egui::Event::PointerMoved(pos));
            }
            return;
        };
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: with,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match step {
            0 => input.events.push(egui::Event::PointerMoved(pos)),
            1 => input.events.push(button(true)),
            2 => input.events.push(button(false)),
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| match &mut self.view {
            View::Material(app) => app.ui(ui),
            View::Graph(app) => app.ui(ui),
            View::Properties(app) => app.ui(ui),
            View::Content(app) => app.ui(ui),
            View::Timeline(app) => app.ui(ui),
            View::Machines(app) => app.ui(ui),
            View::Behaviours(app) => app.ui(ui),
            View::Tree(app) => app.ui(ui),
        });
        self.frames += 1;
        // About 60 frames a second, as a real view runs: a frame count is
        // then a time too, so animations (a popup fading in) have finished.
        std::thread::sleep(std::time::Duration::from_millis(16));
        let ctx = ui.ctx().clone();
        // Let the layout settle (sizes as drawn, the fit), then take a
        // screenshot of the next frame; the callback saves it and closes.
        // (A tooltip takes half a second to come.)
        let hovering = if self.hover.is_some() { 40 } else { 0 };
        if self.frames == 30 + hovering + 10 * self.clicks.len() as u32 && !self.asked {
            self.asked = true;
            let out = self.out.clone();
            let close = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                let [w, h] = image.size;
                let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                let png = image::RgbaImage::from_raw(w as u32, h as u32, bytes).expect("sized");
                png.save(&out).expect("saves");
                println!("saved {}", out.display());
                close.send_viewport_cmd(egui::ViewportCommand::Close);
                close.request_repaint();
            })));
        }
        ctx.request_repaint();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [kind, input, out, rest @ ..] = args.as_slice() else {
        eprintln!("usage: screenshot (material|graph|properties|content|timeline|machines|behaviours|animation_tree) <input> <out.png> [workstream ids]");
        std::process::exit(2);
    };
    let json = std::fs::read_to_string(input).expect("reads the input");
    let view = match kind.as_str() {
        "material" => {
            let mut app = MaterialInspector::new();
            // `text=<file>`: the inspected file's own (an effect's tracks are read from it).
            let text = rest.iter().find_map(|a| a.strip_prefix("text=")).map(|f| std::fs::read_to_string(f).expect("the file's text"));
            let inspection: serde_json::Value = serde_json::from_str(&json).expect("an inspection");
            app.receive(&serde_json::json!({ "type": "inspection", "inspection": inspection, "text": text }).to_string());
            // `preview=<file.jpg>`: that picture in its live preview.
            if let Some(file) = rest.iter().find_map(|a| a.strip_prefix("preview=")) {
                let jpeg = base64::engine::general_purpose::STANDARD.encode(std::fs::read(file).expect("the picture"));
                app.receive(r#"{"type":"preview","event":{"type":"starting"}}"#);
                app.receive(&format!(
                    r#"{{"type":"preview","event":{{"type":"frame","width":1,"height":1,"jpeg":"{jpeg}"}}}}"#
                ));
            }
            // `select=<node>`: that node selected (the wires not touching it greyed out).
            if let Some(node) = rest.iter().find_map(|a| a.strip_prefix("select=")) {
                app.select_node(node);
            }
            View::Material(Box::new(app))
        }
        "content" => {
            let mut app = if rest.iter().any(|a| a == "scenes") { ContentBrowser::scenes() } else { ContentBrowser::new() };
            let messages: Vec<serde_json::Value> = serde_json::from_str(&json).expect("a list of messages");
            messages.iter().for_each(|m| app.receive(&m.to_string()));
            for arg in rest {
                if let Some(dir) = arg.strip_prefix("folder=") {
                    app.open_folder(dir);
                } else if let Some(file) = arg.strip_prefix("inside=") {
                    app.go_inside(file);
                }
            }
            View::Content(Box::new(app))
        }
        "timeline" => {
            let mut app = TimelineApp::new();
            let file = std::path::Path::new(input).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            // The engine's own marks (some of them): the helper says them all.
            let marks = serde_json::json!({
                "Light": { "color": { "kind": "color" } },
                "SpriteDraw": { "anchor": { "kind": "range", "min": 0, "max": 1 } },
            });
            app.receive(&serde_json::json!({ "type": "scene", "file": file, "text": json, "time": 0.5, "marks": marks,
                "entity_icons": { "lamp": "lightbulb" },
                "component_icons": { "Transform": "move", "Light": "lightbulb", "SpriteDraw": "file-media", "MeshDraw": "symbol-structure" } }).to_string());
            if let Some(path) = rest.iter().find_map(|a| a.strip_prefix("sounds=")) {
                let messages = std::fs::read_to_string(path).expect("the sounds' messages");
                let messages: Vec<serde_json::Value> = serde_json::from_str(&messages).expect("a list of messages");
                messages.iter().for_each(|m| app.receive(&m.to_string()));
            }
            View::Timeline(Box::new(app))
        }
        "machines" => {
            let mut app = MachinesApp::new();
            let file = std::path::Path::new(input).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            app.receive(&serde_json::json!({ "type": "scene", "file": file, "text": json }).to_string());
            View::Machines(Box::new(app))
        }
        "behaviours" => {
            let mut app = BehavioursApp::new();
            // The game's own blocks: `blocks=<file>`, the message the extension sends.
            if let Some(path) = rest.iter().find_map(|a| a.strip_prefix("blocks=")) {
                app.receive(&std::fs::read_to_string(path).expect("the blocks message"));
            }
            let file = std::path::Path::new(input).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            app.receive(&serde_json::json!({ "type": "scene", "file": file, "text": json }).to_string());
            View::Behaviours(Box::new(app))
        }
        // `properties`: what the Properties view shows of it instead.
        "animation_tree" => {
            let mut app = AnimationTreeApp::new();
            // `models=<message.json>`: the clips and joints of its models, as the extension sends them.
            if let Some(path) = rest.iter().find_map(|a| a.strip_prefix("models=")) {
                app.receive(&std::fs::read_to_string(path).expect("the models message"));
            }
            let file = std::path::Path::new(input).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            app.receive(&serde_json::json!({ "type": "tree", "file": file, "text": json }).to_string());
            if let Some(file) = rest.iter().find_map(|a| a.strip_prefix("preview=")) {
                let jpeg = base64::engine::general_purpose::STANDARD.encode(std::fs::read(file).expect("the picture"));
                app.receive(r#"{"type":"preview","event":{"type":"starting"}}"#);
                app.receive(&format!(r#"{{"type":"preview","event":{{"type":"frame","width":1,"height":1,"jpeg":"{jpeg}"}}}}"#));
            }
            // `inside=<node>`: its states; `select=<node>` (or `node/state`, `node/<transition>`, a parameter); `<parameter>:=<value>`.
            for arg in rest {
                if let Some(node) = arg.strip_prefix("inside=") {
                    app.show_states(node);
                } else if let Some(name) = arg.strip_prefix("select=") {
                    app.select_named(name);
                } else if let Some((name, value)) = arg.split_once(":=") {
                    app.try_value(name, serde_json::from_str(value).expect("a value"));
                }
            }
            if rest.iter().any(|a| a == "properties") {
                let asked = app.take_outgoing().into_iter().rev().find(|m| m.contains(r#""type":"select""#)).expect("selected");
                let mut properties = PropertiesApp::new();
                properties.receive(&asked.replacen(r#""type":"select""#, r#""type":"tree""#, 1));
                View::Properties(Box::new(properties))
            } else {
                View::Tree(Box::new(app))
            }
        }
        "properties" => {
            let mut app = PropertiesApp::new();
            // One message, or a list of them (e.g. `assets`, then `entity`).
            match serde_json::from_str::<Vec<serde_json::Value>>(&json) {
                Ok(messages) => messages.iter().for_each(|m| app.receive(&m.to_string())),
                Err(_) => app.receive(&json),
            }
            View::Properties(Box::new(app))
        }
        _ => {
            let mut app = Inspector::new();
            app.receive(&format!(r#"{{"type":"snapshot","engine":{json}}}"#));
            for id in rest.iter().filter(|a| !a.contains(',')) {
                app.receive(&format!(r#"{{"type":"show_workstream","id":{id}}}"#));
            }
            View::Graph(Box::new(app))
        }
    };
    let size = match kind.as_str() {
        // `height=<pixels>`: a taller one.
        "properties" => [420.0, rest.iter().find_map(|a| a.strip_prefix("height=")?.parse().ok()).unwrap_or(520.0)],
        "animation_tree" if rest.iter().any(|a| a == "properties") => [380.0, 700.0],
        "timeline" => [1100.0, 260.0],
        "machines" | "behaviours" => [1100.0, 360.0],
        _ => [1400.0, 800.0],
    };
    // `size=` the window's, in points; `scale=` pixels to a point.
    let number = |name: &str| rest.iter().find_map(|a| a.strip_prefix(name)).map(str::to_owned);
    let size = number("size=").map_or(size, |s| {
        let (w, h) = s.split_once(',').expect("size=width,height");
        [w.parse().expect("width"), h.parse().expect("height")]
    });
    let scale: f32 = number("scale=").map_or(1.0, |s| s.parse().expect("scale=factor"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size(size.map(|s| s * scale)),
        ..Default::default()
    };
    // `zoom=`, and `x,y` arguments: points to click first.
    let zoom = rest.iter().find_map(|a| a.strip_prefix("zoom=")).map(|z| {
        let z: Vec<f32> = z.split(',').map(|n| n.parse().expect("zoom=factor,x,y")).collect();
        (z[0], egui::pos2(z[1], z[2]))
    });
    let clicks = rest
        .iter()
        .filter(|a| !a.contains(":=") && !["zoom=", "size=", "scale=", "theme=", "hover="].iter().any(|name| a.starts_with(name)))
        .filter_map(|a| {
            let (at, with) = match a.strip_prefix("right=") {
                Some(at) => (at, egui::PointerButton::Secondary),
                None => (a.as_str(), egui::PointerButton::Primary),
            };
            let (x, y) = at.split_once(',')?;
            Some((egui::pos2(x.parse().expect("x"), y.parse().expect("y")), with))
        })
        .collect();
    let hover = rest.iter().find_map(|a| a.strip_prefix("hover=")).map(|at| {
        let (x, y) = at.split_once(',').expect("hover=x,y");
        egui::pos2(x.parse().expect("x"), y.parse().expect("y"))
    });
    let shot = Shot { view, out: out.into(), frames: 0, asked: false, clicks, hover, zoom };
    let light = rest.iter().any(|a| a == "theme=light");
    eframe::run_native("screenshot", options, Box::new(move |cx| {
        if light {
            cx.egui_ctx.set_theme(egui::Theme::Light);
        }
        cx.egui_ctx.set_zoom_factor(scale);
        Ok(Box::new(shot))
    })).expect("runs");
}
