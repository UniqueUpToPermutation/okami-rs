//! The player's input, by tag: what a block in another workstream (a game
//! block in the sim) asks for to get the mouse, the keys and the window's
//! events, whoever has them:
//! `#[inbox(requests = POINTER_INPUT)] pointer: Inbox<PointerEvent>`.
//!
//! Provided by the window (okami-ui's `winit` module: its `WindowInput`
//! block's outboxes), or, in the scene editor's helper, which has no
//! window, by the scene editor's viewport while it plays the scene
//! (okami-editor's `EditScene`). The game asks for the same either way,
//! and neither provider depends on the other.
//!
//! A game's **controllers** ([`Controllers`](crate::Controllers)) run beside
//! the provider instead, and read [`WINDOW_EVENTS`] in the step they come.
//!
//! The engine links them (only exposed mailboxes, one provider each).
//! With no provider the request goes unanswered: a warning, and nothing
//! arrives.

use okami_block::Tag;
use okami_core::{InputEvent, KeyEvent, PointerEvent, TextEvent, WindowEvent};

/// Mouse events.
pub const POINTER_INPUT: Tag<PointerEvent> = Tag::named("okami_engine::input::pointer");
/// Keys going down and up.
pub const KEY_INPUT: Tag<KeyEvent> = Tag::named("okami_engine::input::keys");
/// Text typed.
pub const TEXT_INPUT: Tag<TextEvent> = Tag::named("okami_engine::input::text");
/// The window resized, focused, closing…
pub const WINDOW_INPUT: Tag<WindowEvent> = Tag::named("okami_engine::input::window");
/// Everything, in order.
pub const ALL_INPUT: Tag<InputEvent> = Tag::named("okami_engine::input::events");
/// The game asking for the mouse ([`CursorCapture`]), mailed when it changes to
/// whoever has the window: `#[outbox(requests = CURSOR_CAPTURE)]`.
pub const CURSOR_CAPTURE: Tag<CursorCapture> = Tag::named("okami_engine::input::cursor_capture");
/// Everything of this step, in order, **within the workstream that has the
/// input**: what a controller there reads
/// (`#[input(requests = WINDOW_EVENTS)] events: In<Vec<InputEvent>>`).
pub const WINDOW_EVENTS: Tag<Vec<InputEvent>> = Tag::named("okami_engine::input::step");

/// Whether the game wants the cursor captured: hidden and held where it is, the
/// mouse heard as [`PointerEventKind::Motion`](okami_core::PointerEventKind::Motion)
/// (a first person camera).
///
/// It's a wish: the player can always have their cursor back (Escape, or
/// switching to another window), and a click in the window captures it again. A
/// browser captures only on a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CursorCapture(pub bool);
