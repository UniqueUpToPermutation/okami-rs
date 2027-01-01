//! Opens a window and prints its keyboard, mouse and window events, as a
//! module listening to the `winit` module's `ui` workstream would get
//! them. Close the window to quit.
//!
//! ```sh
//! cargo run -p okami-ui --example input_monitor
//! ```

use okami_block::{Delivery, MailReceiver};
use okami_core::{InputEvent, PointerEventKind};
use okami_engine::{
    Configure, Context, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Settings,
};
use okami_ui::winit;

/// Listens to every input event and prints it, on the host thread.
#[derive(Default)]
struct Monitor {
    events: Option<MailReceiver<InputEvent>>,
}

impl Module for Monitor {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let mut engine = cx.engine();
        let window = winit::find(&engine).ok_or("the winit module must come before this one")?;
        // A module of your own would `connect_mail` these to its blocks'
        // inboxes; listening is the same from outside any block.
        self.events = Some(engine.listen(window.events, Delivery::Queue(4096))?);
        Ok(())
    }

    fn update(&mut self, _cx: &mut Context<'_>) {
        let Some(events) = &self.events else { return };
        for event in events.drain() {
            // Mouse moves come fast; show them on one line.
            if let InputEvent::Pointer(p) = &event
                && let PointerEventKind::Moved { x, y } = p.kind
            {
                print!("\rpointer at {x:7.1} {y:7.1}   ");
                continue;
            }
            println!("\r{:9.3}s {event:?}", event.time().as_secs_f64());
        }
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let module = |name: &str| ModuleConfig {
        name: name.into(),
        kind: name.into(),
        settings: Settings::new(toml::Table::new()),
    };
    let config = EngineConfig { modules: vec![module("winit"), module("monitor")], vscode: None, update_rate: 60.0, workers: None, threads: true, profiles: Default::default() };
    let project = Project::in_memory(std::env::temp_dir(), "input monitor", config);

    let mut registry = Registry::builtin();
    okami_ui::register(&mut registry);
    registry.add("monitor", |_| Ok(Box::new(Monitor::default())));
    let runtime = Runtime::start(project, &registry);
    for failure in runtime.failed() {
        eprintln!("warning: module {:?} isn't running: {}", failure.module, failure.error);
    }
    runtime.run();
    println!();
}
