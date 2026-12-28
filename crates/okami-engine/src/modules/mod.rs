//! Modules okami provides (registered by [`Registry::builtin`](crate::Registry::builtin)).
//!
//! `render` lives in okami-visual (it needs the renderer) and `sim` in
//! okami-sim: the sim mails `RenderDelta`s to the render workstream
//! (design/render-delta.md).

pub mod audio;
