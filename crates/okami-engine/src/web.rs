//! The browser's console, for the log and for panics
//! (docs/design/web.md). There's no stderr there.

use wasm_bindgen::JsValue;
use web_sys::console;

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
        std::panic::set_hook(Box::new(|info| console::error_1(&JsValue::from_str(&format!("okami stopped: {info}")))));
    }
}
