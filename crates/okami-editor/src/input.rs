//! The viewport's pointer and keys as the game's while the scene plays: the
//! scene editor's [`Pointer`]s and the frames' size as the events a window
//! would send ([`okami_engine::input`]), so a game block asking for the
//! mouse gets it in the editor too.
//!
//! The game has the mouse only while the view is the scene's camera: what
//! it works out from where the pointer is (which face is under it) is
//! right only through the camera it knows. The keys are its whatever the view.

use okami_core::{
    Clock, InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerEventKind, ScrollDelta, WindowEvent, WindowEventKind,
};
use okami_protocol::scene::{Pointer, PointerButton, PointerKind};

/// What the played game was told, so it can be told what changes.
#[derive(Debug, Default)]
pub struct GameInput {
    clock: Clock,
    /// The frames' size last said.
    size: Option<(u32, u32)>,
    /// Buttons held, as the game knows.
    held: Vec<MouseButton>,
    /// The pointer is over the viewport, as the game knows.
    inside: bool,
}

impl GameInput {
    /// What the pointer did, as a window says it.
    pub fn pointer(&mut self, pointer: Pointer) -> Vec<InputEvent> {
        let modifiers = Modifiers { shift: pointer.shift, ctrl: pointer.ctrl, ..Modifiers::NONE };
        let mut kinds = Vec::new();
        if pointer.kind == PointerKind::Leave {
            self.leave(&mut kinds);
        } else {
            if !std::mem::replace(&mut self.inside, true) {
                kinds.push(PointerEventKind::Entered);
            }
            // Where it is first: a press is where the pointer is now.
            kinds.push(PointerEventKind::Moved { x: pointer.x, y: pointer.y });
        }
        let button = match pointer.button {
            PointerButton::Left => MouseButton::Left,
            PointerButton::Middle => MouseButton::Middle,
            PointerButton::Right => MouseButton::Right,
        };
        match pointer.kind {
            PointerKind::Down if !self.held.contains(&button) => {
                self.held.push(button);
                kinds.push(PointerEventKind::Button { button, pressed: true });
            }
            // Only of a press the game was told of.
            PointerKind::Up if self.held.contains(&button) => {
                self.held.retain(|&b| b != button);
                kinds.push(PointerEventKind::Button { button, pressed: false });
            }
            // The page's positive is towards the user, okami's away.
            PointerKind::Wheel => kinds.push(PointerEventKind::Scrolled(ScrollDelta::Lines { x: 0.0, y: -pointer.delta })),
            _ => {}
        }
        self.events(kinds, modifiers)
    }

    /// The mouse moved while the game has the cursor.
    pub fn motion(&self, dx: f32, dy: f32) -> InputEvent {
        let kind = PointerEventKind::Motion { dx, dy };
        InputEvent::Pointer(PointerEvent { time: self.clock.now(), kind, modifiers: Modifiers::NONE })
    }

    /// A key, by the name of its place (`KeyA`); one okami doesn't name
    /// says nothing.
    pub fn key(&self, key: &str, pressed: bool, repeat: bool) -> Option<InputEvent> {
        let key = Key::from_name(key)?;
        Some(InputEvent::Key(KeyEvent { time: self.clock.now(), key, pressed, repeat, modifiers: Modifiers::NONE }))
    }

    /// The game loses the mouse (the play stops, or the view is the
    /// editor's again): what it has held is let go, and the pointer gone.
    pub fn release(&mut self) -> Vec<InputEvent> {
        let mut kinds = Vec::new();
        self.leave(&mut kinds);
        self.events(kinds, Modifiers::NONE)
    }

    /// The frames are this big: said when it changed.
    pub fn resized(&mut self, size: (u32, u32)) -> Option<InputEvent> {
        let changed = self.size.replace(size) != Some(size);
        changed.then(|| self.window(WindowEventKind::Resized { width: size.0, height: size.1 }))
    }

    /// As the game's window would say it.
    pub fn window(&self, kind: WindowEventKind) -> InputEvent {
        InputEvent::Window(WindowEvent { time: self.clock.now(), kind })
    }

    fn leave(&mut self, kinds: &mut Vec<PointerEventKind>) {
        kinds.extend(self.held.drain(..).map(|button| PointerEventKind::Button { button, pressed: false }));
        if std::mem::take(&mut self.inside) {
            kinds.push(PointerEventKind::Left);
        }
    }

    fn events(&self, kinds: Vec<PointerEventKind>, modifiers: Modifiers) -> Vec<InputEvent> {
        let time = self.clock.now();
        kinds.into_iter().map(|kind| InputEvent::Pointer(PointerEvent { time, kind, modifiers })).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(events: Vec<InputEvent>) -> Vec<PointerEventKind> {
        events
            .into_iter()
            .map(|e| match e {
                InputEvent::Pointer(p) => p.kind,
                other => panic!("not the pointer's: {other:?}"),
            })
            .collect()
    }

    fn at(kind: PointerKind) -> Pointer {
        Pointer { kind, x: 3.0, y: 4.0, button: PointerButton::Left, shift: false, ctrl: false, space: false, alt: false, delta: 2.0 }
    }

    const MOVED: PointerEventKind = PointerEventKind::Moved { x: 3.0, y: 4.0 };
    const fn left(pressed: bool) -> PointerEventKind {
        PointerEventKind::Button { button: MouseButton::Left, pressed }
    }

    #[test]
    fn the_viewports_pointer_is_a_windows_mouse() {
        let mut input = GameInput::default();
        assert_eq!(kinds(input.pointer(at(PointerKind::Down))), [PointerEventKind::Entered, MOVED, left(true)]);
        assert_eq!(kinds(input.pointer(at(PointerKind::Up))), [MOVED, left(false)]);
        let scrolled = PointerEventKind::Scrolled(ScrollDelta::Lines { x: 0.0, y: -2.0 });
        assert_eq!(kinds(input.pointer(at(PointerKind::Wheel))), [MOVED, scrolled]);
        assert_eq!(kinds(input.pointer(at(PointerKind::Leave))), [PointerEventKind::Left]);
    }

    #[test]
    fn a_game_losing_the_mouse_has_nothing_held() {
        let mut input = GameInput::default();
        input.pointer(at(PointerKind::Down));
        assert_eq!(kinds(input.release()), [left(false), PointerEventKind::Left]);
        assert_eq!(kinds(input.release()), []);
        // The button comes up later: the game was told already.
        assert_eq!(kinds(input.pointer(at(PointerKind::Up))), [PointerEventKind::Entered, MOVED]);
    }

    #[test]
    fn keys_are_named_as_the_page_names_them() {
        let input = GameInput::default();
        let Some(InputEvent::Key(event)) = input.key("ArrowLeft", true, false) else { panic!("a key") };
        assert_eq!((event.key, event.pressed, event.repeat), (Key::ArrowLeft, true, false));
        assert!(input.key("LaunchMail", true, false).is_none());
    }

    #[test]
    fn a_size_is_said_once() {
        let mut input = GameInput::default();
        assert!(input.resized((640, 400)).is_some());
        assert!(input.resized((640, 400)).is_none());
        assert!(input.resized((320, 200)).is_some());
    }
}
