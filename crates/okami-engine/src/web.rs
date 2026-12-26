//! In a browser (docs/design/web.md): the project downloaded as a
//! [`Bundle`], and the console for the log and for panics (there's no
//! stderr).

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::console;

use crate::{Bundle, Project, Registry};

/// The project's bundle, beside the page.
const BUNDLE: &str = "okami.bundle";
/// The page's element that says why there's no game, if it has one.
const MESSAGE: &str = "okami-message";

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

/// Show `text` over the page (empty: nothing), if it has a place for it.
pub(crate) fn show(text: &str) {
    if let Some(element) = document().and_then(|d| d.get_element_by_id(MESSAGE)) {
        element.set_text_content(Some(text));
    }
}

struct Console;

impl log::Log for Console {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = JsValue::from_str(&format!("{}: {}", record.target(), record.args()));
        match record.level() {
            log::Level::Error => console::error_1(&line),
            log::Level::Warn => console::warn_1(&line),
            log::Level::Info => console::info_1(&line),
            log::Level::Debug | log::Level::Trace => console::debug_1(&line),
        }
    }

    fn flush(&self) {}
}

/// Log to the console from now on. A panic ends the program there, and
/// without this it'd only say "unreachable".
pub(crate) fn log_to_console() {
    if log::set_logger(&Console).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
        std::panic::set_hook(Box::new(|info| {
            console::error_1(&JsValue::from_str(&format!("okami stopped: {info}")));
            show("The game stopped because of an error. The browser's console says more.");
        }));
    }
}

/// Download the project beside the page and run it. Returns once it runs.
pub(crate) async fn run_page(registry: Registry) -> Result<(), String> {
    let window = web_sys::window().ok_or("no page to run in")?;
    let bundle = Bundle::from_bytes(download(&window, BUNDLE).await.map_err(|err| format!("{BUNDLE}: {err}"))?)
        .map_err(|err| format!("{BUNDLE}: {err}"))?;
    let mut project = Project::from_bundle(bundle).map_err(|err| err.to_string())?;
    let query = window.location().search().map_err(|err| format!("{err:?}"))?;
    let query = web_sys::UrlSearchParams::new_with_str(&query).map_err(|err| format!("{err:?}"))?;
    if let Some(scene) = query.get("scene").filter(|s| !s.is_empty()) {
        project = project.with_scene(std::path::Path::new(&scene)).map_err(|err| err.to_string())?;
        log::info!("?scene: starting {scene}");
    }
    log::info!("{}: starting", project.name());
    if let Some(document) = document().filter(|d| d.title().is_empty()) {
        document.set_title(project.name());
    }
    show("");
    // Its exit code: there's no process to exit.
    let _ = crate::run(project, &registry);
    Ok(())
}

/// The bytes at `url`, relative to the page.
async fn download(window: &web_sys::Window, url: &str) -> Result<Vec<u8>, String> {
    // JavaScript's errors are any value at all: shown as they are.
    let text = |err: JsValue| format!("{err:?}");
    let response = JsFuture::from(window.fetch_with_str(url)).await.map_err(text)?;
    let response: web_sys::Response = response.dyn_into().map_err(text)?;
    if !response.ok() {
        return Err(format!("the server answered {} {}", response.status(), response.status_text()));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(text)?).await.map_err(text)?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}
