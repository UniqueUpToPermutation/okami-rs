//! [`ToGame`]: the viewport's input, the played game's.

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_core::{InputEvent, KeyEvent, PointerEvent, TextEvent, WindowEvent, WindowEventKind};
use okami_engine::input::{ALL_INPUT, KEY_INPUT, POINTER_INPUT, TEXT_INPUT, WINDOW_EVENTS, WINDOW_INPUT};
use okami_protocol::scene::{SceneCommand, TabCommand};

use super::{COMMANDS, GAME_POINTER, GamePointer, PLAY_PHASE, Play, PlayPhase, SIZE, commands_for};
use crate::input::GameInput;

/// While playing, the viewport's input is the game's, by the tags a
/// window's has (there's no window here): the mouse while the view is the
/// scene's camera (the game's: `play view` says which events), the keys
/// whatever the view, the viewport's size as the window's. What's held is let go when the mouse goes back to
/// the editor, and before the play stops (the keys by the window losing them).
/// The game's controllers read it here too, beside this block. In Begin: it runs while the
/// editor's Parallel phase doesn't.
#[derive(Ports, Default)]
pub struct ToGame {
    input: GameInput,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = GAME_POINTER)]
    pub pointer: In<Vec<GamePointer>>,
    #[input(requests = SIZE)]
    pub size: In<std::collections::HashMap<String, (u32, u32)>>,
    #[outbox(provides = POINTER_INPUT)]
    pub pointer_input: Outbox<PointerEvent>,
    #[outbox(provides = KEY_INPUT)]
    pub key_input: Outbox<KeyEvent>,
    /// (The viewport sends keys, not yet what they type.)
    #[outbox(provides = TEXT_INPUT)]
    pub text_input: Outbox<TextEvent>,
    #[outbox(provides = WINDOW_INPUT)]
    pub window_input: Outbox<WindowEvent>,
    #[outbox(provides = ALL_INPUT)]
    pub all_input: Outbox<InputEvent>,
    /// The same, for the controllers here, in this step.
    #[output(provides = WINDOW_EVENTS)]
    pub now: Out<Vec<InputEvent>>,
}

impl ToGame {
    fn send(&self, io: &Io, event: InputEvent) {
        match &event {
            InputEvent::Pointer(pointer) => io.send(self.pointer_input, *pointer),
            InputEvent::Window(window) => io.send(self.window_input, *window),
            InputEvent::Key(key) => io.send(self.key_input, *key),
            InputEvent::Text(text) => io.send(self.text_input, text.clone())
        }
        io.send(self.all_input, event);
    }
}

#[okami_block::block]
impl Block for ToGame {
    fn process(&mut self, io: &Io) {
        // The played tab's: its commands, its picture's size.
        let play = io.read(self.phase).clone();
        let phase = play.phase;
        let tab = play.tab.clone().unwrap_or_default();
        let size = io.read(self.size).get(&tab).copied().unwrap_or(crate::module::SIZE);
        let mut events = Vec::new();
        match phase {
            // A new game: it hasn't heard the size.
            PlayPhase::Handing => {
                self.input = GameInput::default();
                events.extend(self.input.resized(size));
            }
            PlayPhase::On => {
                for pointer in io.read(self.pointer).iter() {
                    match pointer {
                        GamePointer::Event(pointer) => events.extend(self.input.pointer(*pointer)),
                        GamePointer::Motion { dx, dy } => events.push(self.input.motion(*dx, *dy)),
                        GamePointer::Lost => events.extend(self.input.release()),
                    }
                }
                for command in commands_for(&io.read(self.commands), &tab) {
                    if let SceneCommand::Key { key, pressed, repeat } = command {
                        events.extend(self.input.key(key, *pressed, *repeat));
                    }
                }
                events.extend(self.input.resized(size));
            }
            // Before the stop, whose step takes it: the next play starts clean.
            PlayPhase::StopAsked => {
                events.extend(self.input.release());
                events.push(self.input.window(WindowEventKind::Focused(false)));
            }
            _ => {}
        }
        for event in &events {
            self.send(io, event.clone());
        }
        *io.write(self.now) = events;
    }
}
