//! `okami-material-preview` as it runs for the inspector (`app::build` +
//! `run`): its commands written to a pipe, what it says read back, every
//! piece a workstream on a thread of its own, and nothing outside the
//! engine linked to it (no `host` in the graph).

use std::{
    io::{BufReader, Write},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// What the program wrote, shared with the test.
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
    fn lines(&self) -> Vec<Value> {
        let bytes = self.0.lock().unwrap().clone();
        let text = String::from_utf8_lossy(&bytes);
        let complete = text.rfind('\n').map_or("", |end| &text[..end]);
        complete.lines().map(|line| serde_json::from_str(line).expect("a JSON line")).collect()
    }
}

/// The program's stdin, and how many of its frames were acknowledged.
struct Inspector {
    commands: std::io::PipeWriter,
    output: Output,
    frames: usize,
}

impl Inspector {
    fn say(&mut self, line: Value) {
        writeln!(self.commands, "{line}").expect("the preview reads");
    }

    /// Wait (at most a minute) for a line `found` accepts, saying each
    /// frame was shown as the inspector does.
    fn wait_for(&mut self, what: &str, found: impl Fn(&Value) -> bool) -> Value {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(60) {
            let lines = self.output.lines();
            let frames = lines.iter().filter(|line| line["type"] == "frame").count();
            for _ in self.frames..frames {
                self.say(json!({"type": "frame"}));
            }
            self.frames = frames;
            if let Some(line) = lines.into_iter().find(|line| found(line)) {
                return line;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let kinds: Vec<_> = self.output.lines().iter().map(|l| l["type"].clone()).collect();
        panic!("the preview never said {what}: {kinds:?}");
    }
}

#[test]
fn the_preview_runs_as_workstreams_with_nothing_outside_the_engine() {
    let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../okami-examples/projects/static_mesh/content");
    let (input, commands) = std::io::pipe().expect("a pipe");
    let output = Output::default();
    let app = okami_preview::app::build(
        &content,
        "scenes/main.scene.toml#blob.material",
        Some(Box::new(BufReader::new(input))),
        Box::new(output.clone()),
        "material preview · test".into(),
    )
    .expect("the preview's workstreams");
    let running = thread::spawn(move || app.run());

    let inspector = &mut Inspector { commands, output, frames: 0 };
    inspector.say(json!({"type": "request_snapshot"}));
    inspector.wait_for("hello", |l| l["type"] == "hello");
    let snapshot = inspector.wait_for("a snapshot", |l| l["type"] == "snapshot");
    let engine = &snapshot["engine"];
    let mut labels: Vec<&str> =
        engine["workstreams"].as_array().unwrap().iter().map(|w| w["label"].as_str().unwrap()).collect();
    labels.sort();
    assert_eq!(labels, ["encode", "preview", "render", "stdin", "vscode-link"]);
    let outside: Vec<_> = engine["mail_links"].as_array().unwrap().iter().filter(|l| l["to"].is_null()).collect();
    assert!(outside.is_empty(), "mail to outside the engine: {outside:?}");

    inspector.wait_for("loaded", |l| l["type"] == "loaded" && l["domain"] == "mesh");
    // Frames keep coming while they're acknowledged.
    let frame = inspector.wait_for("a frame", |l| l["type"] == "frame");
    assert_eq!((frame["width"].as_u64(), frame["height"].as_u64()), (Some(512), Some(512)));
    while inspector.frames < 5 {
        inspector.wait_for("more frames", |_| true);
        thread::sleep(Duration::from_millis(10));
    }
    let errors: Vec<_> = inspector.output.lines().into_iter().filter(|l| l["type"] == "error").collect();
    assert!(errors.is_empty(), "{errors:?}");

    inspector.say(json!({"type": "quit"}));
    running.join().expect("the preview stops without panicking");
}
