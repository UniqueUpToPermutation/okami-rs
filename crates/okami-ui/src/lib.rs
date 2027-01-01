//! okami's user interface: the window and egui panels.
//!
//! * [`winit`] (feature `winit`, on by default): the engine module that
//!   opens the window and forwards keyboard, mouse and window events on
//!   the `ui` workstream. A project's app adds it with [`register`].
//! * [`canvas`]: the one graph renderer, [`GraphCanvas`](canvas::GraphCanvas):
//!   pan and zoom, node boxes and their pin rows, wires, dragging, menus.
//!   The two views below are configurations of it.
//! * [`GraphView`]: the block engine's compute graph, read-only, from an
//!   [`EngineGraph`](okami_protocol::EngineGraph) snapshot. Needs no engine,
//!   so it also runs in WebAssembly (the VS Code extension's webview).
//! * [`MaterialGraphView`]: a material's (or a function's) graph, from an
//!   `okami_protocol::material` inspection, on the same canvas: nodes move
//!   (saved to the file), comments, functions expanding in place.
//!   WebAssembly-friendly.
//! * [`PropertyInspector`]: edits layered settings (inherited or set
//!   here) described by `okami_protocol::content::PropertySchema`s; the
//!   content browser's parameter editor. Also WebAssembly-friendly.

pub mod canvas;
mod doc_text;
mod graph_view;
pub mod material_graph;
pub mod icons;
mod menus;
mod property_inspector;
#[cfg(feature = "winit")]
pub mod winit;

pub use menus::{accent, drop_down, submenu};
pub use graph_view::{GraphView, short_type};
pub use material_graph::{GraphContext, GraphEvent, MaterialGraphView, ParamInfo, Previewed, Textures, type_icon};
pub use property_inspector::{NumberLook, NumberMoved, Property, PropertyChange, PropertyInspector, humanize, modify, modify_toggle, number_slider, spaced};

/// Make okami-ui's engine modules available to `config/engine.toml`:
/// `winit`. A project's app calls this next to
/// `okami_engine::Registry::builtin()`.
#[cfg(feature = "winit")]
pub fn register(registry: &mut okami_engine::Registry) {
    registry.add("winit", |settings| Ok(Box::new(winit::WinitModule::new(settings.parse()?))));
}
