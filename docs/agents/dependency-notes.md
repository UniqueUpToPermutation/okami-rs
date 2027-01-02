# Dependency notes

These versions are newer than many agents' training data. When unsure, read
the source in `~/.cargo/registry/src/index.crates.io-*/<crate>-<version>/`
instead of guessing.

## Pins and why

| Crate | Version | Why |
|---|---|---|
| wgpu | 30.0 | Required by egui-wgpu 0.37 |
| naga | 30.0 (`wgsl-in`) | wgpu's own version: wgpu doesn't re-export it on the web |
| web-time | 1 | `okami_core::Instant` in the browser; the one winit uses there |
| winit | 0.30 | Required by egui-wgpu 0.37 (0.31 is beta) |
| glam | 0.34 (`bytemuck`, `serde` features) | `serde`: vectors and quaternions read from TOML arrays (scene files) |
| bytemuck | 1 (`derive`) | Pod structs for GPU buffers |
| egui / eframe | 0.37 | Must match wgpu 30 / winit 0.30. eframe's default features use the wgpu backend |
| cpal | 0.18 | |

## egui 0.37 / eframe 0.37 API facts (verified)

- The workspace's `egui` has the feature `experimental`: `egui::theme::StyleProvider`, used by okami-ui's `menus.rs`. Its API may change in any egui release.
- `eframe::App` has `fn ui(&mut self, ui: &mut egui::Ui, frame)` (plus an
  optional `logic`), not `update(ctx, frame)`.
- Panels: `egui::Panel::top(id)`, `Panel::bottom(id)` and
  `CentralPanel::default()`, each with `.show(ui, |ui| ..)` (`show_inside`
  is deprecated).
- `ui.close()` closes the enclosing menu/popup.
- **Never ask the context anything inside a context closure**
  (`ui.data_mut(|d| ..)`, `ui.input(|i| ..)`, `ctx.memory(|m| ..)`): e.g.
  `response.has_focus()` inside `data_mut` takes the context's lock twice.
  Natively egui reports a deadlock after 10 s; on WebAssembly (the VS Code
  views) it panics at once: "Parking not supported on this platform".
  Read what you need into a local first.

## wgpu 30 API facts (verified)

- `Instance::new(InstanceDescriptor::new_without_display_handle())`; `Instance::default()` also works.
- `request_adapter` / `request_device` return `Result`. `RequestAdapterOptions`
  has `apply_limit_buckets`, so use `..Default::default()`.
- `push_error_scope(filter)` returns a guard; `guard.pop()` is a future
  resolving to `Option<Error>` (block on it with pollster).
- **`device.poll(wait_indefinitely())` returning doesn't mean your `map_async`
  callback has run.** Every `queue.submit` also takes the device's finished
  mappings, and calls their callbacks after letting go of its locks: a
  submit on another thread may have taken yours and not called it yet. So
  after `poll`, wait for the callback itself (a blocking `recv`, not
  `try_recv`/`try_iter`; not in the browser, where it comes only once your
  code returns). It made picks answer "nothing" now and then (2026-12-30).
- `surface.get_current_texture()` returns `CurrentSurfaceTexture`:
  `Success(t) | Suboptimal(t) | Timeout | Occluded | Outdated | Lost | Validation`.
- Present with **`queue.present(surface_texture)`** (not `surface_texture.present()`).
- `PipelineLayoutDescriptor { bind_group_layouts: &[Option<&BindGroupLayout>], immediate_size }`
  (push constants are now "immediates").
- `VertexState.buffers` / `FragmentState.targets` are slices of `Option<_>`.
- `RenderPipelineDescriptor` and `RenderPassDescriptor` have `multiview_mask: Option<NonZeroU32>`.
- `DepthStencilState.depth_write_enabled: Option<bool>`, `depth_compare: Option<CompareFunction>`.
- `RenderPassColorAttachment` has `depth_slice: Option<u32>`.
- `SurfaceConfiguration` has `color_space` (default `Auto`).
- Device, Queue, Instance, Adapter, Buffer, Texture, TextureView, BindGroup,
  RenderPipeline etc. are all cheap `Clone` (Arc inside).
- `RenderPass<'_>` doesn't borrow resources set on it, so a `&self`
  method can record draws.

## glam 0.34

`Mat4::look_at_rh` / `perspective_rh` were **removed**. Use:

```rust
glam::camera::rh::view::look_at_mat4(eye, target, up)
glam::camera::rh::proj::directx::perspective(fov_y, aspect, near, far) // wgpu: depth 0..1, Y up
```

## winit 0.30

`ApplicationHandler` trait (`resumed`, `window_event`); create the window in
`resumed`. Use `Arc<Window>` so `instance.create_surface(window.clone())`
gives `Surface<'static>`.

`DeviceEvent::MouseMotion` is raw on Windows, but on macOS it's `NSEvent.deltaX/Y`: with
pointer acceleration in it. The mouse's own movement is in the same event's
`CGEvent`, fields 170 and 171 (`EventUnacceleratedPointerMovementX/Y`); okami-ui's
`raw_mouse.rs` reads them in a local event monitor, called within winit's `sendEvent:`.

## Mesa's software renderer (lavapipe)

- It crashes (a segfault, no message) in a fragment shader that reads a texture, or only its size, after a `discard` that left out all eight pixels it works
  on at once (Mesa 25.2.8, 2027-01-02: it takes the texture from the first pixel left, and there's none). A mesh fading (`VisibleRange`) with
  `cook_torrance`, which samples the environment BRDF table, did. So a generated `fs_main` works out its colour first (`okami_color`) and leaves pixels out
  last (okami-asset `graph/wgsl.rs`). Only materials' own functions in WGSL with a `discard` of their own could still meet it, and those aren't allowed.
