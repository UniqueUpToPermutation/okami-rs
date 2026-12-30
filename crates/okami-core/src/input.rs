//! Keyboard, mouse and window events as plain Rust values.
//!
//! A window system (winit, in `okami-engine`'s `winit` module) delivers
//! these in its own types. They're translated once, at the edge, so the
//! rest of okami never depends on the window library.
//!
//! Every event carries the [`Timestamp`] it arrived at, on the shared
//! clock, so a key press can be placed against the simulation and audio. Most are
//! `Copy` (they own no memory), so even a real-time workstream may
//! receive them; only [`TextEvent`] holds a `String`.
//!
//! Positions and sizes are **physical pixels** (the window's real pixels),
//! origin at the top left of the window's inside, y down. Divide by the
//! [`WindowEventKind::ScaleFactor`] for logical (DPI-independent) units.

use crate::Timestamp;

/// Anything an input source reports, in one type (for one queue that keeps
/// the order between kinds).
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    Pointer(PointerEvent),
    Key(KeyEvent),
    Text(TextEvent),
    Window(WindowEvent),
}

impl InputEvent {
    pub fn time(&self) -> Timestamp {
        match self {
            InputEvent::Pointer(e) => e.time,
            InputEvent::Key(e) => e.time,
            InputEvent::Text(e) => e.time,
            InputEvent::Window(e) => e.time,
        }
    }
}

/// Which modifier keys were held (either side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Windows key, Command on macOS.
    pub meta: bool,
}

impl Modifiers {
    pub const NONE: Self = Self { shift: false, ctrl: false, alt: false, meta: false };

    pub fn any(self) -> bool {
        self != Self::NONE
    }
}

/// A mouse (or pen, touchpad) event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    pub time: Timestamp,
    pub kind: PointerEventKind,
    /// Held while this happened (for ctrl-click and the like).
    pub modifiers: Modifiers,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEventKind {
    /// The pointer is now at `(x, y)`, in physical pixels.
    Moved { x: f32, y: f32 },
    /// The mouse itself moved this far while the cursor is **captured** (hidden and
    /// held: a first person camera; okami-engine's `CURSOR_CAPTURE`), y down, in the
    /// mouse's own units: without the system's pointer acceleration, where it can be had
    /// without (not in a browser's page). Never otherwise.
    Motion { dx: f32, dy: f32 },
    Button { button: MouseButton, pressed: bool },
    Scrolled(ScrollDelta),
    /// The pointer came over the window.
    Entered,
    /// The pointer left the window.
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    /// Any other button, numbered by the platform.
    Other(u16),
}

/// How far a wheel or touchpad scrolled. Positive `y` is away from the
/// user (scroll up), positive `x` is to the right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollDelta {
    /// Wheel notches (lines).
    Lines { x: f32, y: f32 },
    /// Exact pixels (touchpads).
    Pixels { x: f32, y: f32 },
}

/// A key going down or up.
///
/// `key` is the key's **position**, named after a US keyboard, whatever
/// the layout: on a French keyboard the key labelled A is
/// [`Key::KeyQ`]. That's what playing the computer keyboard like an
/// instrument wants. For the characters typed, use [`TextEvent`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub time: Timestamp,
    pub key: Key,
    pub pressed: bool,
    /// The key is held and the system repeats it (only for presses).
    pub repeat: bool,
    /// Held while this happened (this key itself included, if it's one).
    pub modifiers: Modifiers,
}

/// Text typed: a character, or what an input method composed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextEvent {
    pub time: Timestamp,
    pub text: String,
}

/// Something happened to the window itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowEvent {
    pub time: Timestamp,
    pub kind: WindowEventKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowEventKind {
    /// The inside of the window is now this big, in physical pixels.
    Resized { width: u32, height: u32 },
    /// Physical pixels per logical pixel (1.0, 1.5, 2.0 on a high-DPI screen).
    ScaleFactor(f64),
    /// It gained (true) or lost keyboard focus.
    Focused(bool),
    /// It's hidden (true: minimised, covered) or visible again.
    Occluded(bool),
    /// The user asked to close it (the close button, Alt-F4).
    CloseRequested,
}

/// Which keys are held, by the input heard so far. All are let go when the
/// window loses the keyboard: it isn't told of those let go elsewhere.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeysHeld(Vec<Key>);

impl KeysHeld {
    pub fn hear(&mut self, event: &InputEvent) {
        match event {
            InputEvent::Key(key) => {
                self.0.retain(|&held| held != key.key);
                if key.pressed {
                    self.0.push(key.key);
                }
            }
            InputEvent::Window(WindowEvent { kind: WindowEventKind::Focused(false), .. }) => self.0.clear(),
            _ => {}
        }
    }

    /// Whether one of `keys` is.
    pub fn any(&self, keys: &[Key]) -> bool {
        keys.iter().any(|key| self.0.contains(key))
    }

    /// −1, 0 or 1: `less` held, neither (or both), `more` held.
    pub fn axis(&self, less: &[Key], more: &[Key]) -> f32 {
        f32::from(self.any(more)) - f32::from(self.any(less))
    }
}

macro_rules! keys {
    ($($(#[$doc:meta])* $key:ident),* $(,)?) => {
        /// A key, by position (see [`KeyEvent`]). Names follow the web's
        /// `KeyboardEvent.code` values (W3C UI Events), so they're
        /// documented and familiar.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[non_exhaustive]
        pub enum Key {
            $($(#[$doc])* $key,)*
            /// A key okami doesn't name (media keys, unusual layouts).
            Unknown,
        }

        impl Key {
            /// Every named key.
            pub const ALL: &[Key] = &[$(Key::$key),*];

            /// The key's name, as in the enum (`"KeyA"`, `"ArrowUp"`).
            pub const fn name(self) -> &'static str {
                match self {
                    $(Key::$key => stringify!($key),)*
                    Key::Unknown => "Unknown",
                }
            }

            /// The key with this [`name`](Self::name), e.g. from a config file.
            pub fn from_name(name: &str) -> Option<Key> {
                Self::ALL.iter().copied().find(|key| key.name() == name)
            }
        }
    };
}

keys! {
    // Writing keys (the letters and the keys around them).
    /// `` ` `` and `~` on a US keyboard.
    Backquote, Backslash, BracketLeft, BracketRight, Comma,
    Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    Equal,
    /// The extra key next to left Shift on ISO keyboards.
    IntlBackslash, IntlRo, IntlYen,
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
    KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    Minus, Period, Quote, Semicolon, Slash,
    // Functional keys.
    AltLeft, AltRight, Backspace, CapsLock, ContextMenu, ControlLeft, ControlRight, Enter,
    /// The Windows key, Command on macOS.
    MetaLeft, MetaRight,
    ShiftLeft, ShiftRight, Space, Tab,
    // Control pad and arrows.
    Delete, End, Help, Home, Insert, PageDown, PageUp,
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp,
    // Numpad.
    NumLock, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    NumpadAdd, NumpadDecimal, NumpadDivide, NumpadEnter, NumpadEqual, NumpadMultiply, NumpadSubtract,
    // Function row.
    Escape, F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
    PrintScreen, ScrollLock, Pause,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_through_their_names() {
        for &key in Key::ALL {
            assert_eq!(Key::from_name(key.name()), Some(key));
        }
        assert_eq!(Key::KeyA.name(), "KeyA");
        assert_eq!(Key::from_name("Nope"), None);
    }

    #[test]
    fn most_events_own_no_memory() {
        // So a real-time workstream may receive them (blocks.md decision 13).
        assert!(!std::mem::needs_drop::<PointerEvent>());
        assert!(!std::mem::needs_drop::<KeyEvent>());
        assert!(!std::mem::needs_drop::<WindowEvent>());
    }
}
