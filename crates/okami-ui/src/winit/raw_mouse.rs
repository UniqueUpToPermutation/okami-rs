//! [`RawMouse`]: how far the mouse itself moved, on macOS, as winit already tells it
//! elsewhere.
//!
//! winit's `MouseMotion` on macOS is the *pointer's*: with the system's pointer
//! acceleration in it (the same distance on the desk turns a camera more the faster
//! it's done), and none at all when that comes to nothing, so slow aiming is
//! lost. macOS has the mouse's own movement on the same events; winit doesn't pass
//! it on, so they're looked at on their way to it.

use std::{cell::Cell, ptr::NonNull, rc::Rc};

use block2::RcBlock;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask};
use objc2_core_graphics::{CGEvent, CGEventField};

/// Adds up the mouse's movement, on the main thread (where macOS gives events:
/// it isn't `Send`).
pub(super) struct RawMouse {
    moved: Rc<Cell<(f64, f64)>>,
    monitor: Retained<AnyObject>,
    /// Told apart, not merged while an event waits.
    each: Cell<bool>,
}

impl RawMouse {
    /// `None`: macOS wouldn't have it (winit's own is left).
    pub(super) fn new() -> Option<Self> {
        let moved = Rc::new(Cell::new((0.0, 0.0)));
        let sum = moved.clone();
        let look = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit gives a valid event, for as long as this runs.
            let (dx, dy) = movement(unsafe { event.as_ref() });
            let (x, y) = sum.get();
            sum.set((x + dx, y + dy));
            event.as_ptr() // on to the window, as it was
        });
        let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDragged | NSEventMask::RightMouseDragged | NSEventMask::OtherMouseDragged;
        // SAFETY: the block gives back the event it was given.
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &look) }?;
        Some(Self { moved, monitor, each: Cell::new(false) })
    }

    /// How far since the last [`take`](Self::take) (y down); `None`: not at all.
    pub(super) fn take(&self) -> Option<(f32, f32)> {
        let (dx, dy) = self.moved.take();
        (dx != 0.0 || dy != 0.0).then_some((dx as f32, dy as f32))
    }

    /// Whether it has moved since the last [`take`](Self::take).
    pub(super) fn has_moved(&self) -> bool {
        self.moved.get() != (0.0, 0.0)
    }

    /// Have every event told (`on`), while the movement is a game's: macOS merges those that
    /// wait, and doesn't say that the mouse's own movement is added up.
    pub(super) fn tell_each(&self, on: bool) {
        if self.each.replace(on) != on {
            NSEvent::setMouseCoalescingEnabled(!on);
        }
    }
}

impl Drop for RawMouse {
    fn drop(&mut self) {
        self.tell_each(false);
        // SAFETY: what adding it gave, taken away once.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

/// How far the mouse moved in `event`; if it doesn't say (a remote desktop's, a
/// program's), how far the pointer did.
fn movement(event: &NSEvent) -> (f64, f64) {
    let raw = event.CGEvent().map_or((0.0, 0.0), |event| {
        let field = |field| CGEvent::double_value_field(Some(&event), field);
        (field(CGEventField::EventUnacceleratedPointerMovementX), field(CGEventField::EventUnacceleratedPointerMovementY))
    });
    if raw == (0.0, 0.0) { (event.deltaX(), event.deltaY()) } else { raw }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{CGEventType, CGMouseButton};

    use super::*;

    #[test]
    fn the_mouses_own_movement_is_told_and_the_pointers_without_it() {
        let event = |fields: &[(CGEventField, i64)]| {
            let event = CGEvent::new_mouse_event(None, CGEventType::MouseMoved, CGPoint { x: 5.0, y: 5.0 }, CGMouseButton::Left).unwrap();
            fields.iter().for_each(|&(field, value)| CGEvent::set_integer_value_field(Some(&event), field, value));
            NSEvent::eventWithCGEvent(&event).unwrap()
        };
        let pointer = [(CGEventField::MouseEventDeltaX, 12), (CGEventField::MouseEventDeltaY, -7)];
        assert_eq!(movement(&event(&pointer)), (12.0, -7.0));
        let raw = [(CGEventField::EventUnacceleratedPointerMovementX, 3), (CGEventField::EventUnacceleratedPointerMovementY, -2)];
        assert_eq!(movement(&event(&[pointer, raw].concat())), (3.0, -2.0), "not sped up");
        assert_eq!(movement(&event(&raw)), (3.0, -2.0), "too slow for the pointer to move");
    }
}
