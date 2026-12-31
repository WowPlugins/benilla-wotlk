//! The Android pad backend: the Java activity's dispatch overrides land here, and the poll reads
//! them back out once a frame.
//!
//! `gilrs` has no Android backend — it reads `/dev/input`, which an app sandbox cannot open — and
//! a `NativeActivity` hands its input queue to native code, so a pad can only be read where
//! Android itself gives input to Java: the two `Activity` overrides in
//! `android/app/src/main/java/com/benilla/wotlk/MainActivity.java`. That class is a thin
//! forwarder — it names no button and applies no dead zone — and everything that decides what a
//! press *means* stays on this side: key codes become
//! [`GamepadButton`](bevy::input::gamepad::GamepadButton)s here, axes become
//! [`PadSample`](crate::pad::PadSample)'s sticks and triggers here, and
//! [`PadMapper`](crate::pad::PadMapper) maps them to commands exactly as it does for a desktop pad.
//!
//! Two threads meet in [`imp`]: the Java UI thread writes (a key callback per press and release,
//! an axis callback per axis per motion event) and the game thread reads once a frame. One mutex
//! covers the state; both sides hold it for a handful of field writes, so no frame waits on an
//! event.
//!
//! Nothing here is device-specific: Android normalises a pad through its own HID mapping, so
//! `KEYCODE_BUTTON_A` is the south face button on every pad it recognises, whatever the label on
//! the plastic.
//!
//! **No time-based stale timeout, deliberately.** A pad reports an axis only when it *changes*, so
//! a stick held still sends nothing for as long as it is held — the state is stale by definition
//! and still correct. A timeout would therefore stop a player who keeps the stick pushed, which is
//! how the client is played. The one case a timeout would cover, events stopping because the
//! activity lost the focus, is covered exactly instead: [`MainActivity`] calls `nativePadReset` on
//! `onPause`, and a reset releases every held button and centres the sticks.
//!
//! [`MainActivity`]: ../../../android/app/src/main/java/com/benilla/wotlk/MainActivity.java

/// Off Android there is no JNI bridge and no pad: `sample` is always `None`, so the poll falls back
/// to nothing instead of carrying its own `#[cfg]` (the split [`crate::android_jni`] and
/// [`crate::android_keyboard`] use).
#[cfg(not(target_os = "android"))]
mod imp {
    use crate::pad::PadSample;

    /// Always `None`: no pad reaches a desktop build through this path — `gilrs` does
    /// ([`crate::pad`]'s own backend).
    pub(crate) fn sample() -> Option<PadSample> {
        None
    }
}

#[cfg(target_os = "android")]
mod imp {
    use std::sync::Mutex;

    use bevy::input::gamepad::GamepadButton;
    use bevy::math::Vec2;

    use crate::pad::PadSample;

    /// `KeyEvent.ACTION_DOWN`: the only action that opens a press (`ACTION_UP` closes it, and the
    /// repeated `ACTION_MULTIPLE` a held key sends carries no fresh edge).
    const ACTION_DOWN: i32 = 0;

    /// How far a hat axis must lean before it counts as a d-pad direction: Android reports a hat
    /// as a `-1..=1` axis, and a pad at rest reports exactly 0.
    const HAT_THRESHOLD: f32 = 0.5;

    /// What the UI thread has written and the game thread has not drained yet.
    struct State {
        /// The left stick, Android's `+y` down already flipped to the pad convention's `+y` up.
        left: Vec2,
        /// The right stick, from `AXIS_Z`/`AXIS_RZ`.
        right: Vec2,
        /// The right stick as `AXIS_RX`/`AXIS_RY`: some pads report the second stick there
        /// instead, so [`State::sample`] takes whichever pair last moved.
        right_alt: Vec2,
        /// Trigger travel, `0..=1`. A pad carries each trigger on one of two axes — the gamepad
        /// pair or the flight stick's `GAS`/`BRAKE` — so the pair is kept apart and the frame reads
        /// whichever is further in. A running maximum over both, what this did first, could never
        /// come back down: one press left the trigger reading fully held for the rest of the
        /// session, and every layer it switched stuck with it.
        lt: f32,
        lt_alt: f32,
        rt: f32,
        rt_alt: f32,
        /// The d-pad's hat axes.
        hat: Vec2,
        /// The buttons down right now, a key's and a hat direction's alike, so a pad that reports
        /// its d-pad both ways cannot double-press.
        held: Vec<GamepadButton>,
        /// The press and release edges taken since the last frame read them.
        edges: Vec<(GamepadButton, bool)>,
        /// A pad has spoken at least once. Until then there is no pad, and the poll stays out of
        /// the command layer's way as it does on a desktop with nothing plugged in.
        seen: bool,
    }

    impl State {
        const fn new() -> Self {
            Self {
                left: Vec2::ZERO,
                right: Vec2::ZERO,
                right_alt: Vec2::ZERO,
                lt: 0.0,
                lt_alt: 0.0,
                rt: 0.0,
                rt_alt: 0.0,
                hat: Vec2::ZERO,
                held: Vec::new(),
                edges: Vec::new(),
                seen: false,
            }
        }

        /// This frame's sample: the sticks as they stand, and the edges taken since the last call.
        fn sample(&mut self) -> Option<PadSample> {
            if !self.seen {
                return None;
            }
            // Per axis, not per pair: a pad may report the second stick's X on `AXIS_Z` and its Y
            // on `AXIS_RY` (or any other mix Android normalises into those slots), and picking the
            // pair on the strength of one axis — what this did first — then threw the other axis
            // away, which is exactly how a right stick ends up turning but never pitching.
            let mut sample = PadSample {
                left: self.left,
                right: Vec2::new(
                    if self.right.x != 0.0 {
                        self.right.x
                    } else {
                        self.right_alt.x
                    },
                    if self.right.y != 0.0 {
                        self.right.y
                    } else {
                        self.right_alt.y
                    },
                ),
                lt: self.lt.max(self.lt_alt),
                rt: self.rt.max(self.rt_alt),
                pressed: Vec::new(),
                released: Vec::new(),
            };
            for (button, down) in self.edges.drain(..) {
                if down {
                    sample.pressed.push(button);
                } else {
                    sample.released.push(button);
                }
            }
            Some(sample)
        }

        /// Everything back to rest: the sticks centred, the triggers up, and a release edge for
        /// every button still down — so a walk the pad started stops, and a held key is let go.
        ///
        /// The one release that needs help: while the client is in the foreground a pad restates
        /// itself on every change, so a stick left where it was stays where it was (a phone that
        /// took the focus stops sending events, and its last sample would otherwise stand for
        /// ever). [`MainActivity`] calls this on `onPause` — see the note on timeouts there.
        fn reset(&mut self) {
            self.left = Vec2::ZERO;
            self.right = Vec2::ZERO;
            self.right_alt = Vec2::ZERO;
            self.lt = 0.0;
            self.lt_alt = 0.0;
            self.rt = 0.0;
            self.rt_alt = 0.0;
            self.hat = Vec2::ZERO;
            for button in std::mem::take(&mut self.held) {
                self.edges.push((button, false));
            }
        }

        /// Press `button` unless it is already down, so a repeated key and a hat holding the same
        /// direction make one edge between them.
        fn press(&mut self, button: GamepadButton) {
            if self.held.contains(&button) {
                return;
            }
            self.held.push(button);
            self.edges.push((button, true));
        }

        /// Release `button` if it is down.
        fn release(&mut self, button: GamepadButton) {
            if let Some(index) = self.held.iter().position(|held| *held == button) {
                self.held.swap_remove(index);
                self.edges.push((button, false));
            }
        }

        /// One hat axis as its two d-pad buttons.
        fn hat_axis(&mut self, negative: GamepadButton, positive: GamepadButton, value: f32) {
            if value <= -HAT_THRESHOLD {
                self.release(positive);
                self.press(negative);
            } else if value >= HAT_THRESHOLD {
                self.release(negative);
                self.press(positive);
            } else {
                self.release(negative);
                self.release(positive);
            }
        }

        /// One axis of one motion event, in Android's own units: sticks and hats `-1..=1` with
        /// `+y` down, triggers `0..=1`.
        fn axis(&mut self, axis_id: i32, value: f32) {
            use axis::*;
            match axis_id {
                X => self.left.x = value,
                // Android's `+y` runs down the screen; [`PadSample`] counts `+y` forward, as every
                // pad API bevy wraps does.
                Y => self.left.y = -value,
                Z => self.right.x = value,
                RZ => self.right.y = -value,
                RX => self.right_alt.x = value,
                RY => self.right_alt.y = -value,
                // A pad carries a trigger on one of two axes and the other one reads 0: each is its
                // own slot, and [`State::sample`] takes the larger of the two this frame.
                LTRIGGER => self.lt = value,
                BRAKE => self.lt_alt = value,
                RTRIGGER => self.rt = value,
                GAS => self.rt_alt = value,
                HAT_X => {
                    self.hat.x = value;
                    self.hat_axis(GamepadButton::DPadLeft, GamepadButton::DPadRight, value);
                }
                HAT_Y => {
                    self.hat.y = value;
                    // Android's hat `+y` is down the screen, so a positive lean is the down button.
                    self.hat_axis(GamepadButton::DPadUp, GamepadButton::DPadDown, value);
                }
                _ => {}
            }
        }
    }

    /// The axes the Java side forwards, by `MotionEvent.AXIS_*`. The rest of a pad's axes carry
    /// nothing the pad mapping reads.
    mod axis {
        /// The left stick.
        pub const X: i32 = 0;
        pub const Y: i32 = 1;
        /// The right stick, on the pads that report it here (the Android HID mapping's usual place
        /// for a second stick).
        pub const Z: i32 = 11;
        pub const RZ: i32 = 14;
        /// The right stick, on the pads that report it there instead.
        pub const RX: i32 = 12;
        pub const RY: i32 = 13;
        /// The triggers: the gamepad pair, and the flight-stick pair some pads use for them.
        pub const LTRIGGER: i32 = 17;
        pub const RTRIGGER: i32 = 18;
        pub const GAS: i32 = 22;
        pub const BRAKE: i32 = 23;
        /// The d-pad, as two hat axes rather than four buttons.
        pub const HAT_X: i32 = 15;
        pub const HAT_Y: i32 = 16;
    }

    /// The pad's own key code, as the button it is. `None` for everything else a pad may send (a
    /// pad's back key, a media key), which the Java side still consumes so it never reaches the
    /// client as a keyboard press.
    fn button_of(key_code: i32) -> Option<GamepadButton> {
        use GamepadButton::*;
        // The `KEYCODE_BUTTON_*` and `KEYCODE_DPAD_*` numbers, from `android.view.KeyEvent`.
        Some(match key_code {
            96 => South,          // KEYCODE_BUTTON_A
            97 => East,           // KEYCODE_BUTTON_B
            99 => West,           // KEYCODE_BUTTON_X
            100 => North,         // KEYCODE_BUTTON_Y
            102 => LeftTrigger2,  // KEYCODE_BUTTON_L1
            103 => RightTrigger2, // KEYCODE_BUTTON_R1
            104 => LeftTrigger,   // KEYCODE_BUTTON_L2
            105 => RightTrigger,  // KEYCODE_BUTTON_R2
            106 => LeftThumb,     // KEYCODE_BUTTON_THUMBL
            107 => RightThumb,    // KEYCODE_BUTTON_THUMBR
            108 => Start,         // KEYCODE_BUTTON_START
            109 => Select,        // KEYCODE_BUTTON_SELECT
            110 => Mode,          // KEYCODE_BUTTON_MODE
            19 => DPadUp,         // KEYCODE_DPAD_UP
            20 => DPadDown,       // KEYCODE_DPAD_DOWN
            21 => DPadLeft,       // KEYCODE_DPAD_LEFT
            22 => DPadRight,      // KEYCODE_DPAD_RIGHT
            _ => return None,
        })
    }

    /// The one pad the client reads. A `Mutex` rather than atomics: a press writes two fields (the
    /// held list and the edge it appends), and they must never be seen apart.
    static STATE: Mutex<State> = Mutex::new(State::new());

    /// The state, surviving a poisoned lock: a panic elsewhere must not take the pad down with it,
    /// and every field is plain data with no invariant a panic could have left half-written.
    fn lock() -> std::sync::MutexGuard<'static, State> {
        STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// This frame's pad, or `None` while no pad has sent anything.
    pub(crate) fn sample() -> Option<PadSample> {
        lock().sample()
    }

    // The two exports the Java shell declares `native`. `Java_<package>_<class>_<method>` is JNI's
    // own binding rule, so the class in the name must stay `com.benilla.wotlk.MainActivity` and the
    // method names must match `MainActivity.java`: that file and this one are one unit.
    //
    // Both are `static` on the Java side, so the second argument is the class, not an instance;
    // neither body touches the env, and raw pointers keep that explicit.

    /// `MainActivity.nativePadKey(int keyCode, int action)`: one pad key event, forwarded whole.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_benilla_wotlk_MainActivity_nativePadKey(
        _env: *mut core::ffi::c_void,
        _class: *mut core::ffi::c_void,
        key_code: i32,
        action: i32,
    ) {
        let Some(button) = button_of(key_code) else {
            return;
        };
        let mut state = lock();
        state.seen = true;
        if action == ACTION_DOWN {
            state.press(button);
        } else {
            state.release(button);
        }
    }

    /// `MainActivity.nativePadAxis(int axis, float value)`: one axis of one motion event.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_benilla_wotlk_MainActivity_nativePadAxis(
        _env: *mut core::ffi::c_void,
        _class: *mut core::ffi::c_void,
        axis_id: i32,
        value: f32,
    ) {
        let mut state = lock();
        state.seen = true;
        state.axis(axis_id, value);
    }

    /// `MainActivity.nativePadReset()`: let go of everything, for the moments the pad stops
    /// speaking to us — the activity pausing, another app taking the focus. Nothing will arrive to
    /// release a held stick or button after that, and the last sample would stand forever.
    ///
    /// Runs on the UI thread inside a lifecycle callback, so it never waits for the frame thread's
    /// lock: `try_lock` and skip if a frame holds it. A frame in flight already took its sample and
    /// the next one reads the reset; blocking here instead held `onPause` past the activity's own
    /// two-second wait for the lifecycle command (`android_app_set_activity_state timed out`).
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_benilla_wotlk_MainActivity_nativePadReset(
        _env: *mut core::ffi::c_void,
        _class: *mut core::ffi::c_void,
    ) {
        if let Ok(mut state) = STATE.try_lock() {
            state.reset();
        }
    }
}

pub(crate) use imp::sample;
