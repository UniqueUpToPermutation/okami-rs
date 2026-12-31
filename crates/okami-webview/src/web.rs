//! The browser side (WebAssembly only): [`OkamiView`], the class the
//! webview's JavaScript creates.
//!
//! ```js
//! import init, { OkamiView } from "./okami_webview.js";
//! await init();
//! const view = new OkamiView();
//! await view.start(canvas, (json) => vscode.postMessage(JSON.parse(json)));
//! window.addEventListener("message", (e) => view.receive(JSON.stringify(e.data)));
//! ```
//!
//! Messages are passed as JSON strings both ways: one format (the
//! protocol's), and no JavaScript object mapping to keep in sync.

use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::prelude::*;

use crate::WebApp;

/// State shared between JavaScript calls and the eframe app (one thread
/// in the browser, so `Rc<RefCell>` is enough).
#[derive(Default)]
struct Shared {
    inbox: Vec<String>,
    ctx: Option<egui::Context>,
    /// Where a drag from outside is (canvas points), set by the page.
    drag_hover: Option<egui::Pos2>,
    /// The app's drop zones as of its last frame, for `drop_target`.
    drop_zones: Vec<(egui::Rect, String)>,
    /// Where drags out can start, as of its last frame, for `drag_source`.
    drag_sources: Vec<(egui::Rect, String, String)>,
}

#[wasm_bindgen]
pub struct OkamiView {
    runner: eframe::WebRunner,
    shared: Rc<RefCell<Shared>>,
}

#[wasm_bindgen]
impl OkamiView {
    #[wasm_bindgen(constructor)]
    #[allow(clippy::new_without_default)] // JavaScript calls `new OkamiView()`
    pub fn new() -> Self {
        // Route `log` to the browser console (the webview's devtools).
        let _ = eframe::WebLogger::init(log::LevelFilter::Info);
        Self { runner: eframe::WebRunner::new(), shared: Rc::default() }
    }

    /// Start drawing into `canvas`. `post` is called with each JSON message
    /// for the extension. `app`: `"graph"` (the default), `"content"`,
    /// `"properties"` or `"material"`. Returns a promise.
    pub fn start(&self, canvas: web_sys::HtmlCanvasElement, post: js_sys::Function, app: Option<String>) -> js_sys::Promise {
        let runner = self.runner.clone();
        let shared = self.shared.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let options = eframe::WebOptions {
                renderer: eframe::Renderer::Glow,
                // Shortcuts go on to VS Code's keybindings (`host_shortcut`).
                should_stop_propagation: Box::new(|event| !crate::host_shortcut(event)),
                ..Default::default()
            };
            runner
                .start(
                    canvas,
                    options,
                    Box::new(move |cc| {
                        crate::use_system_double_click(&cc.egui_ctx);
                        shared.borrow_mut().ctx = Some(cc.egui_ctx.clone());
                        Ok(Box::new(App { app: crate::app(app.as_deref().unwrap_or("graph")), shared, post }))
                    }),
                )
                .await?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// A message from the extension (JSON). Handled at the next frame,
    /// which this requests.
    pub fn receive(&self, json: String) {
        let mut shared = self.shared.borrow_mut();
        shared.inbox.push(json);
        if let Some(ctx) = &shared.ctx {
            ctx.request_repaint();
        }
    }

    /// A drag from outside is over the canvas at (`x`, `y`), in CSS pixels
    /// from its top left (which are egui points: eframe scales by the
    /// device pixel ratio). Highlights where it would land.
    pub fn drag_hover(&self, x: f32, y: f32) {
        let mut shared = self.shared.borrow_mut();
        shared.drag_hover = Some(egui::pos2(x, y));
        if let Some(ctx) = &shared.ctx {
            ctx.request_repaint();
        }
    }

    /// The drag left the canvas, or was dropped.
    pub fn drag_end(&self) {
        let mut shared = self.shared.borrow_mut();
        shared.drag_hover = None;
        if let Some(ctx) = &shared.ctx {
            ctx.request_repaint();
        }
    }

    /// Where a drop at (`x`, `y`) goes: the content browser's folder
    /// (relative to the content folder), the Properties view's asset field;
    /// `undefined` where nothing can be dropped (or in the graph view).
    pub fn drop_target(&self, x: f32, y: f32) -> Option<String> {
        crate::content::drop_target(&self.shared.borrow().drop_zones, egui::pos2(x, y))
    }

    /// The file a drag starting at (`x`, `y`) carries out of the view (a
    /// content browser's file tile); `undefined` elsewhere. The page makes
    /// the canvas draggable while the pointer is down on one.
    pub fn drag_source(&self, x: f32, y: f32) -> Option<String> {
        let pos = egui::pos2(x, y);
        self.shared.borrow().drag_sources.iter().find(|(rect, ..)| rect.contains(pos)).map(|(_, path, _)| path.clone())
    }

    /// The kind of what a drag starting at (`x`, `y`) carries (`mesh`,
    /// `material`, `scene`, …; empty if unknown), as its tile shows it;
    /// `undefined` off a tile. Carried by the drag, for where it's dropped.
    pub fn drag_kind(&self, x: f32, y: f32) -> Option<String> {
        let pos = egui::pos2(x, y);
        self.shared.borrow().drag_sources.iter().find(|(rect, ..)| rect.contains(pos)).map(|(.., kind)| kind.clone())
    }

    /// If the app panicked, why (for the webview to show).
    pub fn panic_message(&self) -> Option<String> {
        self.runner.panic_summary().map(|s| s.message())
    }
}

struct App {
    app: Box<dyn WebApp>,
    shared: Rc<RefCell<Shared>>,
    post: js_sys::Function,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let (inbox, hover) = {
            let mut shared = self.shared.borrow_mut();
            (std::mem::take(&mut shared.inbox), shared.drag_hover)
        };
        for message in inbox {
            self.app.receive(&message);
        }
        self.app.set_drag_hover(hover);
        self.app.ui(ui);
        {
            let mut shared = self.shared.borrow_mut();
            shared.drop_zones = self.app.drop_zones();
            shared.drag_sources = self.app.drag_sources();
        }
        for message in self.app.take_outgoing() {
            if let Err(err) = self.post.call1(&JsValue::NULL, &JsValue::from_str(&message)) {
                log::warn!("posting to the extension failed: {err:?}");
            }
        }
    }
}
