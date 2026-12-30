//! The `winit` engine module (feature `winit`): opens the show's window
//! and forwards its keyboard, mouse and window events on the **`ui`
//! workstream**, where other modules listen. Register it with
//! [`register`](crate::register).
//!
//! ```toml
//! [modules.winit]
//! title = ""            # the window's title; empty: the project's name
//! width = 1280          # inside size, in logical pixels
//! height = 720
//! fullscreen = false    # borderless, on the current screen
//! exit_on_close = true  # closing the window stops the engine
//! rate = 60             # ui steps per second when no input arrives
//! ```
//!
//! ```text
//!  host (main) thread: winit's event loop ─ events ─▶ input inbox ─┐
//!                      steps `ui` at once, else `rate` times a s.   │
//!  ui workstream:  Ui (root) └─ window: WindowInput ──▶ pointer / keys / text / window / events
//!                  │                  └──▶ other modules' inboxes (connect_mail)
//!                  ├─ cursor: CaptureCursor ◀── the game's wish (CURSOR_CAPTURE)
//!                  └─ controllers: the game's, the step's events as its signals ──▶ sim
//! ```
//!
//! - **The host thread runs winit's event loop** ([`Module::host_loop`]):
//!   on macOS, iOS and the web it has to be the main thread, and windows
//!   belong to the thread that made them. The loop also does the
//!   runtime's updates. The `ui` workstream is stepped there too, right
//!   after events arrive (no waiting for a tick), and at least `rate`
//!   times a second.
//! - **Events are okami's own types** (`okami_core::input`), translated
//!   here, so nothing downstream depends on winit (okami-core has no
//!   dependencies at all). Each is stamped with
//!   the shared clock when it arrives.
//! - **Finding the outboxes:** a module listed *after* `winit` calls
//!   [`find`] in its `configure` and connects to the outboxes it wants.
//!   Or a block anywhere asks by tag: each outbox provides one
//!   ([`POINTER_INPUT`], [`KEY_INPUT`], [`TEXT_INPUT`], [`WINDOW_INPUT`],
//!   [`ALL_INPUT`]); an inbox requesting it is linked when its workstream
//!   is added (a game block in the sim does this).
//! - **The cursor is captured when the game asks** ([`CaptureCursor`]): hidden and
//!   held, the mouse heard as motion. Escape, or another window, gives it back.
//!   The motion is the mouse's own, without the system's pointer acceleration: winit
//!   says so by itself but on macOS (`raw_mouse.rs`). In the browser it's the pointer's.
//! - **The window itself** reaches other modules through the **startup
//!   workstream**: this module's startup block outputs it, tagged
//!   [`okami_engine::window::WINDOW`]; the `render` module (okami-visual)
//!   requests that tag and draws into it through its native handles,
//!   without either crate depending on the other.
//! - **Startup happens inside the event loop:** winit opens windows only
//!   once its loop runs, so the loop opens the window in `resumed` and then
//!   starts the engine ([`Host::startup`]): the startup workstream runs
//!   right there, on the main thread (where macOS wants GPU surfaces made
//!   too). If anything fails, the loop ends and the engine shuts down.
//! - **Without threads** (`[engine] threads = false`, or the browser;
//!   docs/design/web.md) the loop also steps the other workstreams, a
//!   [`Host::round`] each time the window is to be redrawn, and asks for
//!   the next redraw at once: the display sets the pace (`vsync`).
//! - **Shutdown also happens inside it** (`exiting`), so the window still
//!   exists while the shutdown workstream runs.
//! - No window system (a server, a test thread): `configure` fails, and
//!   the engine doesn't run.
//! - The window is empty until a visual module draws into it.

#[cfg(target_os = "macos")]
mod raw_mouse;

use std::{
    panic,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use ::winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, TouchPhase, WindowEvent as WinitEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::{CursorGrabMode, Fullscreen, Window, WindowAttributes, WindowId},
};
use okami_block::{
    Block, Child, Engine, In, Inbox, Io, MailSender, Out, Outbox, Ports, Registrar, SHOULD_LOOP, Workstream, WorkstreamId,
};
use okami_core::{
    Clock, InputEvent, Instant, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerEventKind, ScrollDelta, TextEvent,
    Timestamp, WindowEvent, WindowEventKind,
};
use serde::Deserialize;

use okami_engine::{
    Configure, Context, Controllers, Host, HostLoop, Module, ModuleError, Tick,
    window::{
        NativeWindow, WINDOW, WindowPort,
        raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle},
    },
};

/// The label of the workstream this module adds.
pub const WORKSTREAM: &str = "ui";

/// The window's input by tag: what [`WindowInput`]'s outboxes provide, so
/// a block in another workstream (a game block in the sim) gets it by
/// asking. They're the engine's: the scene editor provides the same ones
/// while it plays a scene.
pub use okami_engine::input::{ALL_INPUT, CURSOR_CAPTURE, CursorCapture, KEY_INPUT, POINTER_INPUT, TEXT_INPUT, WINDOW_EVENTS, WINDOW_INPUT};

/// `[modules.winit]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WinitSettings {
    /// The window's title; empty: the project's name.
    pub title: String,
    /// Inside size, in logical pixels.
    pub width: u32,
    pub height: u32,
    /// Borderless fullscreen on the current screen.
    pub fullscreen: bool,
    /// Closing the window stops the engine. If false, the close request is
    /// only forwarded (a `CloseRequested` window event).
    pub exit_on_close: bool,
    /// How often the `ui` workstream steps when no input arrives.
    pub rate: f64,
}

impl Default for WinitSettings {
    fn default() -> Self {
        Self { title: String::new(), width: 1280, height: 720, fullscreen: false, exit_on_close: true, rate: 60.0 }
    }
}

/// The window's side of the engine: the `ui` workstream, which passes the
/// window's keyboard, mouse and resize events on to whoever wants them.
///
/// The `ui` workstream's root. Its children are the UI's parts: the
/// window's input, and the game's controllers, which make its signals of it
/// ([`Controllers`]). Their mailboxes float up, so other
/// workstreams connect to them directly.
#[derive(Ports, Default)]
pub struct Ui {
    #[child]
    pub window: Child<WindowInput>,
    pub cursor: Child<CaptureCursor>,
    /// Asks for another step (always): the window's input is forwarded
    /// until the engine shuts down. The event loop stops stepping the
    /// workstream once no block asks any more.
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
    controllers: Controllers,
    /// Where the window will be (none: a test's `ui`, without one).
    slot: Arc<WindowSlot>,
}

impl Ui {
    pub fn new(controllers: Controllers) -> Self {
        Self { controllers, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for Ui {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.cursor = r.child("cursor", CaptureCursor { slot: self.slot.clone(), ..CaptureCursor::default() });
        self.controllers.register(r);
    }
}

/// The window's input: everything you do in the window (keys, mouse, typed
/// text, resizing, closing), passed on to other workstreams.
///
/// The event loop, on the main thread, posts each event to `input`; this
/// block sends them out again sorted by kind (`pointer`, `keys`, `text`,
/// `window`) and all together, in order (`events`), so a block can listen
/// to just what it needs.
#[derive(Ports, Default)]
pub struct WindowInput {
    /// Fed by the event loop. Room for a burst of mouse moves.
    #[inbox(capacity = 1024)]
    pub input: Inbox<InputEvent>,
    #[outbox(provides = POINTER_INPUT)]
    pub pointer: Outbox<PointerEvent>,
    #[outbox(provides = KEY_INPUT)]
    pub keys: Outbox<KeyEvent>,
    #[outbox(provides = TEXT_INPUT)]
    pub text: Outbox<TextEvent>,
    #[outbox(provides = WINDOW_INPUT)]
    pub window: Outbox<WindowEvent>,
    /// Everything, in the order it happened.
    #[outbox(provides = ALL_INPUT)]
    pub events: Outbox<InputEvent>,
    /// The same, for the controllers here, in this step.
    #[output(provides = WINDOW_EVENTS)]
    pub now: Out<Vec<InputEvent>>,
}

#[okami_block::block]
impl Block for WindowInput {
    fn process(&mut self, io: &Io) {
        let mut now = io.write(self.now);
        now.clear();
        for event in io.receive(self.input) {
            match &event {
                InputEvent::Pointer(e) => io.send(self.pointer, *e),
                InputEvent::Key(e) => io.send(self.keys, *e),
                InputEvent::Text(e) => io.send(self.text, e.clone()),
                InputEvent::Window(e) => io.send(self.window, *e),
            }
            io.send(self.events, event.clone());
            now.push(event);
        }
    }
}

/// Captures the cursor while the game wants it ([`CURSOR_CAPTURE`]): hidden and
/// held, so that the mouse only turns the view.
///
/// It's captured as soon as the game asks, given back when the game stops
/// asking, and always when the player presses Escape or goes to another
/// window; a click in the window captures it again.
#[derive(Ports, Default)]
pub struct CaptureCursor {
    #[inbox(provides = CURSOR_CAPTURE)]
    pub wish: Inbox<CursorCapture>,
    #[input(requests = WINDOW_EVENTS)]
    pub events: In<Vec<InputEvent>>,
    hold: Hold,
    slot: Arc<WindowSlot>,
}

#[okami_block::block]
impl Block for CaptureCursor {
    fn process(&mut self, io: &Io) {
        let wish = io.receive(self.wish).last();
        let captured = self.slot.get().is_some_and(|w| w.is_captured());
        let Some(capture) = self.hold.next(wish, &io.read(self.events), captured) else { return };
        if let Some(window) = self.slot.get() {
            window.capture(capture);
        }
    }
}

/// Whether the cursor should be captured: what [`CaptureCursor`] knows.
#[derive(Debug, Default)]
struct Hold {
    wanted: bool,
    /// Another window has the keyboard.
    away: bool,
}

impl Hold {
    /// To capture the cursor (`true`) or give it back, or neither: after the
    /// game's `wish`, if it said one, and this step's `events`.
    fn next(&mut self, wish: Option<CursorCapture>, events: &[InputEvent], captured: bool) -> Option<bool> {
        let mut now = captured;
        if let Some(CursorCapture(wanted)) = wish {
            self.wanted = wanted;
            now = wanted && !self.away;
        }
        for event in events {
            match event {
                InputEvent::Key(KeyEvent { key: Key::Escape, pressed: true, .. }) => now = false,
                InputEvent::Window(WindowEvent { kind: WindowEventKind::Focused(focused), .. }) => {
                    self.away = !focused;
                    now &= focused;
                }
                // (A click's in this window, whatever was said of its focus.)
                InputEvent::Pointer(PointerEvent { kind: PointerEventKind::Button { button: MouseButton::Left, pressed: true }, .. }) => {
                    now |= self.wanted;
                }
                _ => {}
            }
        }
        (now != captured).then_some(now)
    }
}

/// The `ui` workstream's outboxes (see [`WindowInput`]), to connect to.
#[derive(Debug, Clone, Copy)]
pub struct WindowOutboxes {
    pub pointer: Outbox<PointerEvent>,
    pub keys: Outbox<KeyEvent>,
    pub text: Outbox<TextEvent>,
    pub window: Outbox<WindowEvent>,
    pub events: Outbox<InputEvent>,
}

/// The window's outboxes, if a `winit` module was configured before you
/// (or ask for them by tag: [`POINTER_INPUT`] and the others).
/// Found by the root block's type ([`Ui`]), not by name. Call it in
/// `configure` (the engine still holds the workstream then):
///
/// ```ignore
/// let mut engine = cx.engine();
/// let window = okami_ui::winit::find(&engine).ok_or("needs the winit module first")?;
/// engine.connect_mail(window.keys, my_keys_inbox)?;
/// ```
pub fn find(engine: &Engine) -> Option<WindowOutboxes> {
    engine.workstreams().find_map(|(id, _)| {
        let root = engine.root::<Ui>(id).ok()?;
        let input = engine.get(root.window).ok()?;
        Some(WindowOutboxes {
            pointer: input.pointer,
            keys: input.keys,
            text: input.text,
            window: input.window,
            events: input.events,
        })
    })
}

/// The open window as other modules see it: winit's window and its size,
/// kept here because asking winit for it from another thread isn't cheap
/// everywhere (macOS goes through the main thread).
struct SharedWindow {
    window: Window,
    /// Width in the high 32 bits, height in the low: one atomic, so a
    /// reader never sees half a resize.
    size: AtomicU64,
    /// The cursor is hidden and held here (in the browser: asked to be).
    captured: AtomicBool,
}

impl SharedWindow {
    /// Hide the cursor and hold it here, or give it back.
    fn capture(&self, on: bool) {
        let done = if on {
            // Into the window first: held outside it, clicks would go to
            // whatever is there. (Not possible everywhere: then it's held where it is.)
            let size = self.window.inner_size();
            let _ = self.window.set_cursor_position(PhysicalPosition::new(size.width / 2, size.height / 2));
            // Held still where that's possible, else kept inside (X11).
            self.window.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            self.window.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(err) = &done {
            log::warn!("winit: the cursor can't be {}: {err}", if on { "captured" } else { "given back" });
        }
        let on = on && done.is_ok();
        self.captured.store(on, Ordering::Relaxed);
        // The browser hides the one it holds, and shows it when the player
        // takes it back, which nobody tells us.
        #[cfg(not(target_arch = "wasm32"))]
        self.window.set_cursor_visible(!on);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_captured(&self) -> bool {
        self.captured.load(Ordering::Relaxed)
    }

    /// As the browser has it: it may refuse, and Escape is its own (the page
    /// never hears that key).
    #[cfg(target_arch = "wasm32")]
    fn is_captured(&self) -> bool {
        let document = web_sys::window().and_then(|w| w.document());
        self.captured.load(Ordering::Relaxed) && document.is_some_and(|d| d.pointer_lock_element().is_some())
    }

    fn set_size(&self, width: u32, height: u32) {
        self.size.store((u64::from(width) << 32) | u64::from(height), Ordering::Relaxed);
    }
}

impl HasWindowHandle for SharedWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.window.window_handle()
    }
}

impl HasDisplayHandle for SharedWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.window.display_handle()
    }
}

impl NativeWindow for SharedWindow {
    fn size(&self) -> (u32, u32) {
        let size = self.size.load(Ordering::Relaxed);
        ((size >> 32) as u32, size as u32)
    }
}

/// Where the event loop puts the window once it's open, for the startup
/// block to hand on. A `OnceLock`: set once, then read from anywhere.
type WindowSlot = OnceLock<Arc<SharedWindow>>;

/// Hands the window to the modules that draw into it (the renderer), once,
/// at startup.
///
/// This module's startup block: outputs the window the event loop opened
/// (it runs right after), tagged [`WINDOW`] for other modules' startup
/// blocks. No window: the module fails, and the engine doesn't run.
#[derive(Ports)]
struct OpenWindow {
    slot: Arc<WindowSlot>,
    #[output(provides = WINDOW)]
    window: Out<WindowPort>,
}

#[okami_block::block]
impl Block for OpenWindow {
    fn process(&mut self, io: &Io) {
        match self.slot.get() {
            // `Arc<SharedWindow>` → `Arc<dyn NativeWindow>`: an unsizing coercion.
            Some(window) => *io.write(self.window) = Some(window.clone() as Arc<dyn NativeWindow>),
            None => io.fail("the window couldn't be opened"),
        }
    }
}

/// The module: see the [module docs](self).
pub struct WinitModule {
    settings: WinitSettings,
    event_loop: Option<EventLoop<()>>,
    attributes: Option<WindowAttributes>,
    ui: Option<WorkstreamId>,
    sender: Option<MailSender<InputEvent>>,
    runner: Option<Workstream>,
    clock: Clock,
    slot: Arc<WindowSlot>,
}

impl WinitModule {
    pub fn new(settings: WinitSettings) -> Self {
        Self {
            settings,
            event_loop: None,
            attributes: None,
            ui: None,
            sender: None,
            runner: None,
            clock: Clock::new(),
            slot: Arc::default(),
        }
    }
}

impl Module for WinitModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let s = &self.settings;
        if !(s.rate.is_finite() && s.rate > 0.0) {
            return Err(format!("rate must be a positive number of steps per second, not {}", s.rate).into());
        }
        let event_loop = create_event_loop()?;
        let title = if s.title.trim().is_empty() { cx.project().name().to_owned() } else { s.title.clone() };
        let size = LogicalSize::new(s.width, s.height);
        let attributes = Window::default_attributes().with_title(title);
        #[cfg(not(target_arch = "wasm32"))]
        let mut attributes = attributes.with_inner_size(size);
        #[cfg(target_arch = "wasm32")]
        let mut attributes = in_page(attributes, size);
        if s.fullscreen {
            attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }

        let workstream = Workstream::build(Ui { slot: self.slot.clone(), ..Ui::new(cx.controllers().clone()) })?;
        let mut engine = cx.engine();
        let id = engine.add(WORKSTREAM, workstream);
        engine.set_icon(id, "record-keys")?;
        let window = engine.root::<Ui>(id)?.window;
        let input = engine.get(window)?.input;
        self.sender = Some(engine.sender(input)?);
        self.ui = Some(id);
        self.event_loop = Some(event_loop);
        self.attributes = Some(attributes);
        self.clock = cx.clock();
        drop(engine);
        cx.add_startup(OpenWindow { slot: self.slot.clone(), window: Out::default() });
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        // Taken now, not in configure: modules configured after this one
        // reach the outboxes through the engine (`find`) until then.
        let id = self.ui.ok_or("not configured")?;
        let runner = cx.engine().take(id).ok_or("the ui workstream was taken out of the engine by someone else")?;
        self.runner = Some(runner);
        Ok(())
    }

    fn host_loop(&mut self) -> Option<Box<dyn HostLoop>> {
        let app = App {
            attributes: self.attributes.take()?,
            window: None,
            started: false,
            slot: self.slot.clone(),
            runner: self.runner.take()?,
            sender: self.sender.take()?,
            clock: self.clock,
            modifiers: Modifiers::NONE,
            exit_on_close: self.settings.exit_on_close,
            period: Duration::from_secs_f64(1.0 / self.settings.rate),
            index: 0,
            pending: false,
            next_step: Instant::now(),
            next_update: Instant::now(),
            #[cfg(target_os = "macos")]
            mouse: None,
            #[cfg(target_os = "macos")]
            next_motion: Instant::now(),
        };
        Some(Box::new(WinitLoop { event_loop: self.event_loop.take()?, app }))
    }
}

/// winit refuses an event loop off the main thread on several platforms,
/// by panicking. A missing window mustn't take the show down, so that
/// becomes an error.
fn create_event_loop() -> Result<EventLoop<()>, ModuleError> {
    match panic::catch_unwind(EventLoop::new) {
        Ok(Ok(event_loop)) => Ok(event_loop),
        Ok(Err(err)) => Err(format!("no window system: {err}").into()),
        Err(_) => Err("no window system: the event loop must be created on the main thread".into()),
    }
}

struct WinitLoop {
    event_loop: EventLoop<()>,
    app: App,
}

impl HostLoop for WinitLoop {
    fn run(self: Box<Self>, host: &mut Host) {
        let WinitLoop { event_loop, mut app } = *self;
        app.next_update = Instant::now();
        if let Err(err) = event_loop.run_app(&mut Handler { app: &mut app, host }) {
            log::error!("winit: the event loop failed: {err}");
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(self: Box<Self>, host: Host) {
        use ::winit::platform::web::EventLoopExtWebSys;
        let WinitLoop { event_loop, mut app } = *self;
        app.next_update = Instant::now();
        event_loop.spawn_app(Spawned { app, host });
    }
}

/// The loop in the browser: [`Handler`], owning what it handles (the page
/// calls it long after [`HostLoop::spawn`] returned).
#[cfg(target_arch = "wasm32")]
struct Spawned {
    app: App,
    host: Host,
}

#[cfg(target_arch = "wasm32")]
impl Spawned {
    fn handler(&mut self) -> Handler<'_> {
        Handler { app: &mut self.app, host: &mut self.host }
    }
}

#[cfg(target_arch = "wasm32")]
impl ApplicationHandler for Spawned {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.handler().resumed(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.handler().exiting(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window: WindowId, event: WinitEvent) {
        self.handler().window_event(event_loop, window, event);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        self.handler().device_event(event_loop, device, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.handler().about_to_wait(event_loop);
    }
}

/// The id of the page's canvas to draw into ([`in_page`]).
#[cfg(target_arch = "wasm32")]
const CANVAS: &str = "okami";

/// The window in the browser: the page's `<canvas id="okami">`, as large as
/// the page lays it out, or a new canvas of the configured size added to
/// the page.
#[cfg(target_arch = "wasm32")]
fn in_page(attributes: WindowAttributes, size: LogicalSize<u32>) -> WindowAttributes {
    use ::winit::platform::web::WindowAttributesExtWebSys;
    use web_sys::{HtmlCanvasElement, wasm_bindgen::JsCast};
    let element = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id(CANVAS));
    match element.and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok()) {
        Some(canvas) => attributes.with_canvas(Some(canvas)),
        None => attributes.with_append(true).with_inner_size(size),
    }
}

/// The mouse's motion is posted at most this often, a gaming mouse's thousand events a
/// second added up: each post is a ui step.
#[cfg(target_os = "macos")]
const MOTION_EVERY: Duration = Duration::from_millis(2);

/// The event loop's state (outlives the handler, which borrows the host).
struct App {
    attributes: WindowAttributes,
    window: Option<Arc<SharedWindow>>,
    /// The engine was started (resumed can come again, e.g. on mobile).
    started: bool,
    slot: Arc<WindowSlot>,
    runner: Workstream,
    sender: MailSender<InputEvent>,
    clock: Clock,
    modifiers: Modifiers,
    exit_on_close: bool,
    /// Between ui steps when nothing arrives.
    period: Duration,
    index: u64,
    /// Events were posted since the last step.
    pending: bool,
    next_step: Instant,
    next_update: Instant,
    /// The mouse's own movement, there while the window is; and when it's next posted.
    #[cfg(target_os = "macos")]
    mouse: Option<raw_mouse::RawMouse>,
    #[cfg(target_os = "macos")]
    next_motion: Instant,
}

impl App {
    fn is_captured(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.is_captured())
    }

    /// The mouse moved, with the cursor captured.
    fn post_motion(&mut self, dx: f32, dy: f32) {
        let kind = PointerEventKind::Motion { dx, dy };
        let (time, modifiers) = (self.clock.now(), self.modifiers);
        self.post(InputEvent::Pointer(PointerEvent { time, kind, modifiers }));
    }

    /// Posts how far the mouse itself has moved, if it's the game's. When to look
    /// again: some was held back.
    #[cfg(target_os = "macos")]
    fn hear_mouse(&mut self, now: Instant) -> Option<Instant> {
        let captured = self.is_captured();
        let mouse = self.mouse.as_ref()?;
        mouse.tell_each(captured);
        if !captured {
            mouse.take(); // the pointer's, not the game's
            return None;
        }
        if now < self.next_motion {
            return mouse.has_moved().then_some(self.next_motion);
        }
        if let Some((dx, dy)) = mouse.take() {
            self.next_motion = now + MOTION_EVERY;
            self.post_motion(dx, dy);
        }
        None
    }

    fn post(&mut self, event: InputEvent) {
        self.sender.send(event);
        self.pending = true;
    }

    fn step(&mut self, now: Instant) {
        // Finished: no block asks for another step (decision 29).
        if self.index > 0 && !self.runner.should_loop() {
            return;
        }
        self.runner.step_with(&Tick { index: self.index, period: self.period, time: self.clock.now() });
        self.index += 1;
        self.pending = false;
        self.next_step = now + self.period;
    }
}

struct Handler<'a> {
    app: &'a mut App,
    host: &'a mut Host,
}

impl ApplicationHandler for Handler<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.started {
            return;
        }
        match event_loop.create_window(self.app.attributes.clone()) {
            Ok(window) => {
                // Tell listeners what they start with; winit only reports
                // changes on some platforms.
                let time = self.app.clock.now();
                let size = window.inner_size();
                let scale = window.scale_factor();
                self.app.post(window_event(time, WindowEventKind::ScaleFactor(scale)));
                self.app.post(window_event(
                    time,
                    WindowEventKind::Resized { width: size.width, height: size.height },
                ));
                log::info!("winit: window open ({}x{} px, scale {scale})", size.width, size.height);
                let shared = Arc::new(SharedWindow { window, size: AtomicU64::new(0), captured: AtomicBool::new(false) });
                shared.set_size(size.width, size.height);
                // Only the first window is ever set (resumed returns early above).
                let _ = self.app.slot.set(shared.clone());
                self.app.window = Some(shared);
                #[cfg(target_os = "macos")]
                {
                    self.app.mouse = raw_mouse::RawMouse::new();
                }
            }
            Err(err) => log::error!("winit: no window ({err})"),
        }
        // Window or not, start the engine now: the startup workstream runs
        // here (its window block fails if there's none).
        if !self.app.started {
            self.app.started = true;
            if !self.host.startup() {
                self.host.stop();
                event_loop.exit();
            } else if self.host.takes_turns()
                && let Some(window) = &self.app.window
            {
                window.window.request_redraw(); // the first round
            }
        }
    }

    /// Shut down while the window still exists (the loop is ending).
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.host.shut_down();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window: WindowId, event: WinitEvent) {
        if matches!(event, WinitEvent::RedrawRequested) {
            if self.host.takes_turns() && !self.host.is_stopped() {
                // Input that just came is seen by this very round.
                if self.app.pending {
                    self.app.step(Instant::now());
                }
                self.host.round();
                if let Some(window) = &self.app.window {
                    window.window.request_redraw();
                }
            }
            return;
        }
        let time = self.app.clock.now();
        if let (WinitEvent::Resized(size), Some(window)) = (&event, &self.app.window) {
            window.set_size(size.width, size.height);
        }
        let mut events = Vec::new();
        translate(&event, &mut self.app.modifiers, time, |e| events.push(e));
        for e in events {
            self.app.post(e);
        }
        if matches!(event, WinitEvent::CloseRequested) && self.app.exit_on_close {
            // Deliver the close request (and let host-side modules see it)
            // before the engine stops.
            self.app.step(Instant::now());
            self.host.update();
            self.host.stop();
            event_loop.exit();
        }
    }

    /// The mouse itself, whatever the cursor does: the game's only while the
    /// cursor is captured.
    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _device: DeviceId, event: DeviceEvent) {
        let DeviceEvent::MouseMotion { delta: (dx, dy) } = event else { return };
        #[cfg(target_os = "macos")]
        if self.app.mouse.is_some() {
            return; // heard by itself (`hear_mouse`)
        }
        if self.app.is_captured() {
            self.app.post_motion(dx as f32, dy as f32);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        #[cfg(target_os = "macos")]
        let motion = self.app.hear_mouse(now);
        #[cfg(not(target_os = "macos"))]
        let motion: Option<Instant> = None;
        if self.app.pending || now >= self.app.next_step {
            self.app.step(now);
        }
        if now >= self.app.next_update {
            self.host.update();
            let period = self.host.update_period();
            self.app.next_update += period;
            if self.app.next_update < now {
                // Far behind (a stall): skip ahead, don't burst.
                self.app.next_update = now + period;
            }
        }
        if self.host.is_stopped() {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(motion.into_iter().fold(self.app.next_step.min(self.app.next_update), Instant::min)));
    }
}

fn window_event(time: Timestamp, kind: WindowEventKind) -> InputEvent {
    InputEvent::Window(WindowEvent { time, kind })
}

/// winit's event as okami's (none, one, or a key and its text). Tracks the
/// modifiers, which winit reports as events of their own.
fn translate(event: &WinitEvent, modifiers: &mut Modifiers, time: Timestamp, mut emit: impl FnMut(InputEvent)) {
    let pointer = |kind| InputEvent::Pointer(PointerEvent { time, kind, modifiers: *modifiers });
    match event {
        WinitEvent::ModifiersChanged(m) => *modifiers = from_modifiers(m.state()),
        WinitEvent::KeyboardInput { event, is_synthetic, .. } => {
            let pressed = event.state == ElementState::Pressed;
            // Synthetic presses are keys already held when the window got
            // focus: not played now, so not forwarded. Synthetic releases
            // (focus lost) are, so nothing stays stuck down.
            if *is_synthetic && pressed {
                return;
            }
            let key = KeyEvent { time, key: key(event.physical_key), pressed, repeat: event.repeat, modifiers: *modifiers };
            emit(InputEvent::Key(key));
            if let Some(text) = event.text.as_ref().filter(|t| pressed && !t.chars().all(char::is_control)) {
                emit(InputEvent::Text(TextEvent { time, text: text.to_string() }));
            }
        }
        WinitEvent::CursorMoved { position, .. } => {
            emit(pointer(PointerEventKind::Moved { x: position.x as f32, y: position.y as f32 }))
        }
        WinitEvent::MouseInput { state, button, .. } => emit(pointer(PointerEventKind::Button {
            button: mouse_button(*button),
            pressed: *state == ElementState::Pressed,
        })),
        // A finger is the left button: down where it lands, and nowhere once
        // it's lifted (so nothing stays pointed at). Phones, in a web page.
        WinitEvent::Touch(touch) => {
            emit(pointer(PointerEventKind::Moved { x: touch.location.x as f32, y: touch.location.y as f32 }));
            let button = |pressed| PointerEventKind::Button { button: MouseButton::Left, pressed };
            match touch.phase {
                TouchPhase::Started => emit(pointer(button(true))),
                TouchPhase::Moved => {}
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    emit(pointer(button(false)));
                    emit(pointer(PointerEventKind::Left));
                }
            }
        }
        WinitEvent::MouseWheel { delta, .. } => emit(pointer(PointerEventKind::Scrolled(match *delta {
            MouseScrollDelta::LineDelta(x, y) => ScrollDelta::Lines { x, y },
            MouseScrollDelta::PixelDelta(p) => ScrollDelta::Pixels { x: p.x as f32, y: p.y as f32 },
        }))),
        WinitEvent::CursorEntered { .. } => emit(pointer(PointerEventKind::Entered)),
        WinitEvent::CursorLeft { .. } => emit(pointer(PointerEventKind::Left)),
        WinitEvent::Resized(size) => {
            emit(window_event(time, WindowEventKind::Resized { width: size.width, height: size.height }))
        }
        WinitEvent::ScaleFactorChanged { scale_factor, .. } => {
            emit(window_event(time, WindowEventKind::ScaleFactor(*scale_factor)))
        }
        WinitEvent::Focused(focused) => emit(window_event(time, WindowEventKind::Focused(*focused))),
        WinitEvent::Occluded(occluded) => emit(window_event(time, WindowEventKind::Occluded(*occluded))),
        WinitEvent::CloseRequested => emit(window_event(time, WindowEventKind::CloseRequested)),
        _ => {}
    }
}

fn from_modifiers(m: ModifiersState) -> Modifiers {
    Modifiers { shift: m.shift_key(), ctrl: m.control_key(), alt: m.alt_key(), meta: m.super_key() }
}

fn mouse_button(button: ::winit::event::MouseButton) -> MouseButton {
    use ::winit::event::MouseButton as B;
    match button {
        B::Left => MouseButton::Left,
        B::Right => MouseButton::Right,
        B::Middle => MouseButton::Middle,
        B::Back => MouseButton::Back,
        B::Forward => MouseButton::Forward,
        B::Other(n) => MouseButton::Other(n),
    }
}

/// winit's key codes follow the same W3C names as [`Key`], except Super
/// (okami: Meta).
fn key(physical: PhysicalKey) -> Key {
    let PhysicalKey::Code(code) = physical else { return Key::Unknown };
    macro_rules! same_names {
        ($($k:ident),* $(,)?) => {
            match code {
                $(KeyCode::$k => Key::$k,)*
                KeyCode::SuperLeft => Key::MetaLeft,
                KeyCode::SuperRight => Key::MetaRight,
                _ => Key::Unknown,
            }
        };
    }
    same_names! {
        Backquote, Backslash, BracketLeft, BracketRight, Comma,
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
        Equal, IntlBackslash, IntlRo, IntlYen,
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
        KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
        Minus, Period, Quote, Semicolon, Slash,
        AltLeft, AltRight, Backspace, CapsLock, ContextMenu, ControlLeft, ControlRight, Enter,
        ShiftLeft, ShiftRight, Space, Tab,
        Delete, End, Help, Home, Insert, PageDown, PageUp,
        ArrowDown, ArrowLeft, ArrowRight, ArrowUp,
        NumLock, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
        NumpadAdd, NumpadDecimal, NumpadDivide, NumpadEnter, NumpadEqual, NumpadMultiply, NumpadSubtract,
        Escape, F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
        F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
        PrintScreen, ScrollLock, Pause,
    }
}

#[cfg(test)]
mod tests {
    use ::winit::{
        dpi::PhysicalSize,
    };
    use okami_block::Delivery;

    use super::*;

    #[test]
    fn the_cursor_is_the_games_until_the_player_takes_it_back() {
        let time = Timestamp::default();
        let escape = InputEvent::Key(KeyEvent { time, key: Key::Escape, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        let button = PointerEventKind::Button { button: MouseButton::Left, pressed: true };
        let click = InputEvent::Pointer(PointerEvent { time, kind: button, modifiers: Modifiers::NONE });
        let focus = |on| window_event(time, WindowEventKind::Focused(on));
        let mut hold = Hold::default();
        assert_eq!(hold.next(None, std::slice::from_ref(&click), false), None, "a game that doesn't ask");
        assert_eq!(hold.next(Some(CursorCapture(true)), &[], false), Some(true));
        assert_eq!(hold.next(None, &[], true), None, "already");
        assert_eq!(hold.next(None, &[escape], true), Some(false));
        assert_eq!(hold.next(None, &[], false), None, "not taken again by itself");
        assert_eq!(hold.next(None, std::slice::from_ref(&click), false), Some(true));
        assert_eq!(hold.next(None, &[focus(false)], true), Some(false));
        assert_eq!(hold.next(Some(CursorCapture(true)), &[], false), None, "not while in another window");
        assert_eq!(hold.next(None, &[focus(true)], false), None, "back, but not clicked");
        assert_eq!(hold.next(None, &[click], false), Some(true));
        assert_eq!(hold.next(Some(CursorCapture(false)), &[], true), Some(false));
    }

    fn translated(event: WinitEvent, modifiers: &mut Modifiers) -> Vec<InputEvent> {
        let mut out = Vec::new();
        translate(&event, modifiers, Timestamp::from_secs_f64(1.0), |e| out.push(e));
        out
    }

    #[test]
    fn mouse_and_window_events_become_okami_events() {
        let device_id = DeviceId::dummy();
        let mut modifiers = Modifiers::NONE;
        let time = Timestamp::from_secs_f64(1.0);

        let moved = translated(
            WinitEvent::CursorMoved { device_id, position: PhysicalPosition::new(10.5, 20.0) },
            &mut modifiers,
        );
        assert_eq!(
            moved,
            [InputEvent::Pointer(PointerEvent {
                time,
                kind: PointerEventKind::Moved { x: 10.5, y: 20.0 },
                modifiers: Modifiers::NONE
            })]
        );

        // Modifiers are remembered and attached to later events.
        assert!(translated(WinitEvent::ModifiersChanged(ModifiersState::CONTROL.into()), &mut modifiers).is_empty());
        let click = translated(
            WinitEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: ::winit::event::MouseButton::Right,
            },
            &mut modifiers,
        );
        assert_eq!(
            click,
            [InputEvent::Pointer(PointerEvent {
                time,
                kind: PointerEventKind::Button { button: MouseButton::Right, pressed: true },
                modifiers: Modifiers { ctrl: true, ..Modifiers::NONE }
            })]
        );

        let resized = translated(WinitEvent::Resized(PhysicalSize::new(800, 600)), &mut modifiers);
        assert_eq!(resized, [window_event(time, WindowEventKind::Resized { width: 800, height: 600 })]);
        assert!(translated(WinitEvent::RedrawRequested, &mut modifiers).is_empty());
    }

    #[test]
    fn a_finger_is_the_left_button() {
        use ::winit::event::Touch;
        let touch = |phase| {
            let location = PhysicalPosition::new(4.0, 8.0);
            let event = WinitEvent::Touch(Touch { device_id: DeviceId::dummy(), phase, location, force: None, id: 1 });
            let kinds = translated(event, &mut Modifiers::NONE.clone()).into_iter().map(|e| match e {
                InputEvent::Pointer(p) => p.kind,
                other => panic!("{other:?}"),
            });
            kinds.collect::<Vec<_>>()
        };
        let at = PointerEventKind::Moved { x: 4.0, y: 8.0 };
        let button = |pressed| PointerEventKind::Button { button: MouseButton::Left, pressed };
        assert_eq!(touch(TouchPhase::Started), [at, button(true)]);
        assert_eq!(touch(TouchPhase::Moved), [at]);
        assert_eq!(touch(TouchPhase::Ended), [at, button(false), PointerEventKind::Left]);
    }

    #[test]
    fn keys_map_by_position() {
        assert_eq!(key(PhysicalKey::Code(KeyCode::KeyA)), Key::KeyA);
        assert_eq!(key(PhysicalKey::Code(KeyCode::SuperLeft)), Key::MetaLeft);
        assert_eq!(key(PhysicalKey::Code(KeyCode::MediaPlayPause)), Key::Unknown);
    }

    #[test]
    fn window_input_forwards_by_kind_and_in_order() {
        let mut engine = Engine::new();
        let id = engine.add(WORKSTREAM, Workstream::build(Ui::default()).unwrap());
        let window = engine.root::<Ui>(id).unwrap().window;
        let input = engine.get(window).unwrap().input;
        let sender = engine.sender(input).unwrap();
        let outboxes = find(&engine).expect("found by its root's type");
        let keys = engine.listen(outboxes.keys, Delivery::Queue(16)).unwrap();
        let text = engine.listen(outboxes.text, Delivery::Queue(16)).unwrap();
        let all = engine.listen(outboxes.events, Delivery::Queue(16)).unwrap();

        let time = Timestamp::from_secs_f64(2.0);
        let press = KeyEvent { time, key: Key::KeyZ, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let typed = TextEvent { time, text: "z".into() };
        let closed = window_event(time, WindowEventKind::CloseRequested);
        sender.send(InputEvent::Key(press));
        sender.send(InputEvent::Text(typed.clone()));
        sender.send(closed.clone());
        engine.step_all();

        assert_eq!(keys.drain().collect::<Vec<_>>(), [press]);
        assert_eq!(text.drain().collect::<Vec<_>>(), std::slice::from_ref(&typed));
        assert_eq!(all.drain().collect::<Vec<_>>(), [InputEvent::Key(press), InputEvent::Text(typed), closed]);
    }

    #[test]
    fn registered_as_winit() {
        let mut registry = okami_engine::Registry::new();
        crate::register(&mut registry);
        assert_eq!(registry.kinds().collect::<Vec<_>>(), ["winit"]);
    }

    #[test]
    fn no_window_input_no_outboxes() {
        assert!(find(&Engine::new()).is_none());
    }
}
