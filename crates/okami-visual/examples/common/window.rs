//! The interactive window: winit, and one sim step and one render
//! workstream step per frame.

use std::{sync::Arc, time::Instant};

use okami_engine::window::NativeWindow;
use okami_visual::{SURFACE, Target, WindowSurface};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, NamedKey},
    raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle},
    window::{Window, WindowId},
};

use super::{Example, Simulation};

/// Open a window and run `E` until it is closed.
pub fn run<E: Example>() {
    // `CARGO_CRATE_NAME` is the example's own name, so its logs show too.
    let filter = format!("warn,okami_visual=info,{}=info", env!("CARGO_CRATE_NAME"));
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(filter)).init();

    let event_loop = EventLoop::new().expect("failed to create event loop");
    let mut app = App::<E> { state: None };
    event_loop.run_app(&mut app).expect("event loop failed");
}

/// The window as the render blocks see it. Everything runs on this
/// thread here, so its size is asked of winit directly.
struct ExampleWindow(Window);

impl HasWindowHandle for ExampleWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}

impl HasDisplayHandle for ExampleWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

impl NativeWindow for ExampleWindow {
    fn size(&self) -> (u32, u32) {
        let size = self.0.inner_size();
        (size.width, size.height)
    }
}

struct App<E> {
    state: Option<State<E>>,
}

struct State<E> {
    window: Arc<ExampleWindow>,
    sim: Simulation<E>,
    /// Simulation time, seconds: the wall clock, minus stalls.
    time: f64,
    last_frame: Instant,
}

impl<E: Example> ApplicationHandler for App<E> {
    // winit tells us when we may create windows (on desktop: once, at start).
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() {
            self.state = Some(State::new(event_loop));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                event_loop.exit()
            }
            WindowEvent::RedrawRequested => {
                state.frame();
                state.window.0.request_redraw(); // render continuously
            }
            // Resizes: the Target block follows the window's size.
            _ => {}
        }
    }
}

impl<E: Example> State<E> {
    fn new(event_loop: &ActiveEventLoop) -> Self {
        let window = event_loop.create_window(Window::default_attributes()).expect("failed to create window");
        window.set_title(&format!("okami · {}", E::TITLE));
        let window = Arc::new(ExampleWindow(window));
        let surface = pollster::block_on(WindowSurface::open(window.clone(), true, 1)).expect("failed to open the GPU");

        // The window reaches the render workstream as an engine's startup
        // would mail it.
        let sim = Simulation::new(Target::window());
        sim.engine.sender_tag(SURFACE).unwrap().send(surface);
        Self { window, sim, time: 0.0, last_frame: Instant::now() }
    }

    fn frame(&mut self) {
        // 1. One sim step per frame, by the time since the last frame.
        //    Clamped so a stall (e.g. dragging the window) can't make one
        //    huge step.
        let now = Instant::now();
        self.time += (now - self.last_frame).as_secs_f64().min(0.25);
        self.last_frame = now;
        self.sim.step(self.time);

        // 2. Live coding: mail edited shaders again.
        self.sim.assets.reload_changed();

        // 3. Render what this step produced (and present it).
        self.sim.draw();
    }
}
