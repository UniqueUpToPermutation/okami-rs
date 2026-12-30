//! The keys and the mouse as the character's signals. It runs beside the
//! window, not in the sim (docs/design/multiplayer.md §4).

use okami_block::{Block, In, Io, Outbox, Ports};
use okami_core::{InputEvent, Key, KeysHeld, PointerEvent, PointerEventKind};
use okami_engine::input::WINDOW_EVENTS;
use okami_sim::{BehaviourEnum, BehaviourValue, SIGNALS, SignalMail};
use okami_visual::glam::{Vec2, Vec3};

use crate::FirstPerson;

/// What a [`FirstPerson`]'s player tells it. Whatever says these moves it: a
/// gamepad's controller, a behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
pub enum FirstPersonSignal {
    /// Go this way from now on, from the way it looks: x right, z backwards;
    /// or nowhere (zero).
    Move,
    /// Turn by this much: x right, y down, in the mouse's units
    /// ([`FirstPerson::sensitivity`]).
    Look,
    /// Jump.
    Jump,
    /// Crouch from now on (true), or stand up.
    Crouch,
}

/// WASD or the arrows go, the mouse looks, Space jumps, Ctrl or C held crouches.
/// (C too, because Ctrl+W closes a browser's tab.)
#[derive(Ports, Default)]
pub struct FirstPersonController {
    #[input(requests = WINDOW_EVENTS)]
    pub events: In<Vec<InputEvent>>,
    #[outbox(requests = SIGNALS)]
    pub signals: Outbox<SignalMail>,
    held: KeysHeld,
    said: Held,
}

/// What the keys held say.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Held {
    go: Vec2,
    crouch: bool,
}

impl Held {
    fn of(keys: &KeysHeld) -> Self {
        let x = keys.axis(&[Key::KeyA, Key::ArrowLeft], &[Key::KeyD, Key::ArrowRight]);
        let z = keys.axis(&[Key::KeyW, Key::ArrowUp], &[Key::KeyS, Key::ArrowDown]);
        Self {
            go: Vec2::new(x, z).normalize_or_zero(),
            crouch: keys.any(&[Key::ControlLeft, Key::ControlRight, Key::KeyC]),
        }
    }
}

impl okami_engine::Controller for FirstPersonController {
    type Controls = FirstPerson;
}

#[okami_block::block]
impl Block for FirstPersonController {
    fn process(&mut self, io: &Io) {
        let send = |signal: FirstPersonSignal, value| io.send(self.signals, SignalMail::from_controller::<Self>(signal, value));
        let mut look = Vec2::ZERO;
        for event in io.read(self.events).iter() {
            if let InputEvent::Pointer(PointerEvent { kind: PointerEventKind::Motion { dx, dy }, .. }) = event {
                look += Vec2::new(*dx, *dy);
                continue;
            }
            self.held.hear(event);
            let now = Held::of(&self.held);
            let said = std::mem::replace(&mut self.said, now);
            if said.go != now.go {
                send(FirstPersonSignal::Move, BehaviourValue::Vec3(Vec3::new(now.go.x, 0.0, now.go.y)));
            }
            if said.crouch != now.crouch {
                send(FirstPersonSignal::Crouch, BehaviourValue::Bool(now.crouch));
            }
            if let InputEvent::Key(key) = event
                && (key.key, key.pressed, key.repeat) == (Key::Space, true, false)
            {
                send(FirstPersonSignal::Jump, BehaviourValue::None);
            }
        }
        // All the mouse moved in this step, once.
        if look != Vec2::ZERO {
            send(FirstPersonSignal::Look, BehaviourValue::Vec3(look.extend(0.0)));
        }
    }
}
