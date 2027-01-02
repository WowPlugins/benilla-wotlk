//! **The virtual mouse**: the touch layer's world taps speak mouse to the game, because the game
//! — the world's click-to-target, the right button's interact, the hover pick — is written for
//! one. A tap arrives as the very messages winit's mouse would have produced (`CursorMoved`,
//! `MouseButtonInput`), and the window's cursor position is set, all ahead of Bevy's input
//! systems, so every reader in benilla sees an ordinary mouse.
//!
//! **One operation per frame.** benilla computes what is under the cursor (the UI hover, the
//! world pick) from the cursor position, and a click acts on that answer, so every gesture is a
//! small op sequence — a tap `move · press · release` over three frames (~50 ms at 60 Hz) — and
//! each "pressed this frame" reader gets its own frame. The press's pick is taken at the press
//! itself (the arm re-picks at the cursor, the reference's `PickAtCursor` at the press, so no
//! idle frame is owed to a hover a frame behind). The touch arbiter queues each gesture at its
//! trigger ([`super::classify_touches`]); this module drains it one op per frame.
//!
//! The arbiter's own channels stay as they are: the drag is [`TouchLook`] (the camera), the UI
//! finger is [`TouchPointer`] (the UI feed). The virtual mouse carries only what the world's
//! mouse path owes a tap: the click that selects, and the right button's hold that interacts.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bevy::input::mouse::MouseButtonInput;
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::{CursorMoved, PrimaryWindow};

/// How long a world tap's synthetic pointer lingers on its target before the exit. On a touch
/// device the finger is gone the instant it lifts, and the hover it stands for is all the
/// player has: the world tooltip — the name plate the desktop reads while the mouse rests —
/// is built from the hover pick, so clearing the cursor with the tap kills the plate the
/// same frame and the selection's tooltip is a flicker. The pointer parks on the target for
/// this long (the pick keeps answering, the plate keeps standing), and the next tap's aim
/// re-parks it wherever that lands.
const LINGER: Duration = Duration::from_millis(2500);

/// One synthetic mouse operation, consumed one per frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MouseOp {
    /// Aim the cursor here: the window's position set, and [`CursorMoved`] published so every
    /// cursor reader — the hover pick, the UI feed — sees the point this frame.
    Move(Vec2),
    /// Press or release a mouse button, with the cursor aimed at `pos` first (a tap's press
    /// lands on the point the sequence moved to, whatever frame boundary it crossed).
    Button {
        button: MouseButton,
        down: bool,
        pos: Vec2,
    },
    /// The synthetic pointer's exit: the window's position cleared back to `None`, so no hover
    /// reads a cursor that is not there. The last finger's lift clears immediately — a button's
    /// hover edge must die with the hand ([`VirtualMouse::clear`]) — while a world tap's exit
    /// lingers ([`VirtualMouse::tap`]).
    Clear,
    /// A wheel notch: a finger dragged over a pane that answers the wheel is a scroll, and the
    /// pane's own `OnMouseWheel` handler does the moving. `lines` is a line-delta, the shape
    /// winit hands a trackpad, so the UI's notch accumulator prices it like any other. The
    /// wheel dispatches wherever the cursor already stands — the arbiter aims it once, at the
    /// touchdown point, and this op carries no position of its own: a wheel that re-aimed would
    /// add a second op per scrolling frame (and the queue, drained one op a frame, would grow
    /// for the whole gesture), and a wheel that followed the finger would fall off the pane's
    /// rect the moment the thumb slid past it and hand the notch to the world frame — the
    /// camera's zoom, where a scroll was asked.
    Wheel { lines: f32 },
}

/// The queued operations the arbiter's taps produced, drained one per frame.
#[derive(Resource, Default)]
pub(crate) struct VirtualMouse {
    queue: VecDeque<MouseOp>,
    /// The world tap's parked exit: the cursor keeps its last aim until this instant, then the
    /// drain clears it (an empty queue's next frame). A newer tap or an explicit clear replaces
    /// or cancels it — the exit is always the *latest* intent's.
    exit_at: Option<Instant>,
}

impl VirtualMouse {
    /// Queue a click at `pos`: the aim, the button pair — and the exit, parked [`LINGER`] out
    /// so the selection's tooltip survives to be read. The world's taps and long presses come
    /// through here: a left click selects, the right one interacts. The press's pick is taken at
    /// the press frame itself (the arm re-picks at the cursor), so no idle frame is owed.
    ///
    /// The interface has its own entry ([`Self::click`]): a button's tooltip is not worth a
    /// parked pointer, and the finger's lift is what ends its hover.
    pub(crate) fn tap(&mut self, pos: Vec2, button: MouseButton) {
        self.click(pos, button);
        self.exit_at = Some(Instant::now() + LINGER);
    }

    /// The interface's click at `pos`: the same three ops as [`Self::tap`], with **no** parked
    /// exit. The finger that made it owns the hover for as long as it is down (the arbiter's aim),
    /// and its lift clears the pointer ([`Self::clear`]), so the button it fired is never left lit
    /// with its tooltip standing behind a hand that is gone.
    pub(crate) fn click(&mut self, pos: Vec2, button: MouseButton) {
        self.queue.push_back(MouseOp::Move(pos));
        self.queue.push_back(MouseOp::Button {
            button,
            down: true,
            pos,
        });
        self.queue.push_back(MouseOp::Button {
            button,
            down: false,
            pos,
        });
    }

    /// One button edge at `pos`, the cursor aimed there first: the drag's halves. A drag's
    /// press lands where the finger landed and its release where the finger lifted, the move
    /// between riding [`Self::aim`] frame by frame — the press's hover edge and the release's
    /// OnClick each read their own point, as the finger's did. Neither half parks an exit: a
    /// held press must not have its pointer cleared under it, and the drag's release belongs to
    /// an interface finger whose lift clears outright.
    pub(crate) fn press(&mut self, pos: Vec2, button: MouseButton, down: bool) {
        self.queue.push_back(MouseOp::Button { button, down, pos });
    }

    /// Queues the pointer's exit: the position cleared to `None` one op later. Without it the
    /// synthetic mouse parks where the finger lifted and every reader keeps answering "the
    /// cursor is here" — the action bar's bright edge that never fades, the nameplate that
    /// stays a mouseover — a hover with no hand behind it. The UI finger lifts into this, so
    /// its hover edge dies with the finger; a world tap parks a [`LINGER`] exit instead.
    pub(crate) fn clear(&mut self) {
        self.exit_at = None;
        self.queue.push_back(MouseOp::Clear);
    }

    /// Drops a parked world-tap exit, if one is standing: the pointer leaves its target now.
    /// Called when the world starts moving under the parked point — a look swipe, the stick —
    /// because the point no longer stands for anything the hand is on: an object that slides
    /// onto it would read as a mouseover with nobody behind it (and raise its tooltip). A quiet
    /// no-op when nothing is parked, so a swipe that spans a hundred frames still queues one
    /// clear at most.
    pub(crate) fn cancel_park(&mut self) {
        if self.exit_at.take().is_some() {
            self.queue.push_back(MouseOp::Clear);
        }
    }

    /// Aims the cursor at `pos`: the UI finger's own sync, queued behind whatever is in flight
    /// (the reference touch port's queue order — no op jumps another). A world tap's queued
    /// sequence drains before a later finger's aim, and every button op carries its own `pos`,
    /// so a queued click is never misled by a cursor that passed through on the way.
    pub(crate) fn aim(&mut self, pos: Vec2) {
        self.queue.push_back(MouseOp::Move(pos));
    }

    /// One wheel notch, the cursor left where it stands: the arbiter aims it at the touchdown
    /// point once (a touch scroll is anchored to the pane the finger came down on, however far
    /// the thumb slides), and the pane's `OnMouseWheel` reads the cursor there. Queued like
    /// every other op, one notch a frame.
    pub(crate) fn scroll(&mut self, lines: f32) {
        self.queue.push_back(MouseOp::Wheel { lines });
    }

    /// Drops everything queued: a world the session just left must not eat a stale tap
    /// ([`super::TouchPlugin`]'s reset path). The parked exit dies with the queue.
    #[allow(dead_code, reason = "the world-exit clear lands with the session reset")]
    pub(crate) fn reset(&mut self) {
        self.queue.clear();
        self.exit_at = None;
    }
}

/// Drains one op per frame, ahead of Bevy's own input pass ([`bevy::app::InputSystems`]): the
/// move sets the window's cursor and publishes [`CursorMoved`], the button publishes
/// [`MouseButtonInput`] — which Bevy's input systems turn into the `ButtonInput<MouseButton>`
/// state the bindings and the world frame's filter read. Everything downstream is the ordinary
/// mouse path, untouched. When the queue empties, a world tap's parked exit ([`LINGER`]) still
/// owes a clear: the drain holds the cursor on its target until the instant passes, then
/// returns the window to a mouseless state.
pub(crate) fn run(
    mut vm: ResMut<VirtualMouse>,
    mut cursor_events: MessageWriter<CursorMoved>,
    mut button_events: MessageWriter<MouseButtonInput>,
    mut wheel_events: MessageWriter<bevy::input::mouse::MouseWheel>,
    mut windows: Query<(Entity, &mut Window), With<PrimaryWindow>>,
) {
    // The parked exit runs only on an empty queue: anything queued (a newer tap's moves, the
    // UI finger's click) outranks the parked clear, and the UI finger's own queued [`MouseOp::Clear`]
    // cancels the parking outright when it drains.
    let exit_due = match vm.queue.front() {
        None => vm.exit_at.is_some_and(|at| Instant::now() >= at),
        Some(_) => false,
    };
    if exit_due {
        vm.exit_at = None;
    }
    let Some(op) = vm.queue.pop_front() else {
        if exit_due {
            if let Ok((_, mut window)) = windows.single_mut() {
                window.set_cursor_position(None);
            }
        }
        return;
    };
    // The diagnosis ([`super::touch_trace`]'s channel): which op left the queue, so a gesture
    // that died silently on the device shows whether the arbiter queued anything at all.
    #[cfg(debug_assertions)]
    eprintln!("[vmouse] {op:?}");
    let Ok((entity, mut window)) = windows.single_mut() else {
        vm.queue.clear();
        return;
    };
    match op {
        MouseOp::Move(pos) => {
            aim(&mut window, &mut cursor_events, entity, pos);
        }
        MouseOp::Button { button, down, pos } => {
            aim(&mut window, &mut cursor_events, entity, pos);
            button_events.write(MouseButtonInput {
                button,
                state: if down {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
                window: entity,
            });
        }
        MouseOp::Clear => {
            // No [`CursorMoved`] follows: the position's readers answer `None` — "no pointer" —
            // the same state a window whose mouse never entered sits in, which is what a touch
            // device is. The UI finger's clear also cancels a world tap's parked exit: the
            // latest intent wins.
            vm.exit_at = None;
            window.set_cursor_position(None);
        }
        MouseOp::Wheel { lines } => {
            // No aim: the cursor stays where the arbiter parked it (the touchdown point), so
            // the pane dispatch reads the finger's starting place however far it has slid.
            wheel_events.write(bevy::input::mouse::MouseWheel {
                unit: bevy::input::mouse::MouseScrollUnit::Line,
                x: 0.0,
                y: lines,
                window: entity,
            });
        }
    }
}

/// Sets the window's cursor to `pos` and publishes the moved event: one write per reader, both
/// answering at the same point.
fn aim(
    window: &mut Window,
    cursor_events: &mut MessageWriter<CursorMoved>,
    entity: Entity,
    pos: Vec2,
) {
    let delta = pos - window.cursor_position().unwrap_or(pos);
    window.set_cursor_position(Some(pos));
    cursor_events.write(CursorMoved {
        window: entity,
        delta: Some(delta),
        position: pos,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tap queues `move · press · release`, drained one per frame — every "pressed this
    /// frame" reader gets its own frame, and the press's pick is taken at the press itself (the
    /// arm re-picks at the cursor, so no idle frame is owed to a hover a frame behind) — and
    /// parks its exit [`LINGER`] out, so the hover pick keeps answering on the target and the
    /// selection's tooltip survives to be read.
    #[test]
    fn a_tap_is_three_frames_of_ops_and_a_parked_exit() {
        let mut vm = VirtualMouse::default();
        vm.tap(Vec2::new(100.0, 50.0), MouseButton::Left);
        assert_eq!(vm.queue.len(), 3);
        assert_eq!(vm.queue[0], MouseOp::Move(Vec2::new(100.0, 50.0)));
        assert_eq!(
            vm.queue[1],
            MouseOp::Button {
                button: MouseButton::Left,
                down: true,
                pos: Vec2::new(100.0, 50.0)
            }
        );
        assert_eq!(
            vm.queue[2],
            MouseOp::Button {
                button: MouseButton::Left,
                down: false,
                pos: Vec2::new(100.0, 50.0)
            }
        );
        assert!(vm.exit_at.is_some(), "the exit parks LINGER out");
        // One per frame: the first pop takes the move, not the press.
        assert_eq!(vm.queue.pop_front(), Some(MouseOp::Move(Vec2::new(100.0, 50.0))));
        assert!(matches!(vm.queue.front(), Some(MouseOp::Button { down: true, .. })));
    }

    /// A drag's press is one button edge with the cursor aimed at its own point: the press
    /// lands where the finger landed, its release where the finger lifted, the moves between
    /// riding `aim`.
    #[test]
    fn a_drag_press_is_one_button_edge() {
        let mut vm = VirtualMouse::default();
        vm.press(Vec2::new(100.0, 50.0), MouseButton::Left, true);
        assert_eq!(vm.queue.len(), 1);
        assert_eq!(
            vm.queue[0],
            MouseOp::Button {
                button: MouseButton::Left,
                down: true,
                pos: Vec2::new(100.0, 50.0)
            }
        );
        vm.press(Vec2::new(140.0, 60.0), MouseButton::Left, false);
        assert_eq!(
            vm.queue[1],
            MouseOp::Button {
                button: MouseButton::Left,
                down: false,
                pos: Vec2::new(140.0, 60.0)
            }
        );
    }

    /// The interface's click is the same three ops with nothing parked: the finger owns the
    /// hover while it is down, its lift clears, and a button is never left lit behind it.
    #[test]
    fn an_interface_click_parks_nothing() {
        let mut vm = VirtualMouse::default();
        vm.click(Vec2::new(100.0, 50.0), MouseButton::Left);
        assert_eq!(vm.queue.len(), 3);
        assert!(
            vm.exit_at.is_none(),
            "the interface's click leaves no parked pointer"
        );
    }

    /// A parked world tap's exit is dropped the moment the world moves: one clear, and a second
    /// call (a swipe's later frames) queues nothing.
    #[test]
    fn cancel_park_clears_a_parked_exit_once() {
        let mut vm = VirtualMouse::default();
        vm.tap(Vec2::new(100.0, 50.0), MouseButton::Left);
        vm.queue.clear();
        vm.cancel_park();
        assert!(matches!(vm.queue.pop_front(), Some(MouseOp::Clear)));
        assert!(vm.exit_at.is_none());
        vm.cancel_park();
        assert!(vm.queue.is_empty(), "a quiet no-op with nothing parked");
    }

    /// The UI finger's lift clears immediately, cancelling any parked exit: the latest intent
    /// wins, and a button's hover edge dies with the finger rather than LINGER's worth later.
    #[test]
    fn the_ui_fingers_clear_cancels_the_parked_exit() {
        let mut vm = VirtualMouse::default();
        vm.tap(Vec2::new(100.0, 50.0), MouseButton::Left);
        assert!(vm.exit_at.is_some());
        vm.clear();
        assert!(vm.exit_at.is_none(), "the parked exit is cancelled");
        assert!(matches!(vm.queue.back(), Some(MouseOp::Clear)));
    }

    /// `reset` drops a stale sequence: the world it was aimed at is gone.
    #[test]
    fn reset_drops_the_queue() {
        let mut vm = VirtualMouse::default();
        vm.tap(Vec2::ZERO, MouseButton::Left);
        vm.reset();
        assert!(vm.queue.is_empty());
    }
}
