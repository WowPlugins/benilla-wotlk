//! Raises and lowers the Android soft keyboard — from the touch overlay's keyboard button, not
//! from anything the game UI does.
//!
//! The first scheme drove the IME from "a text field has focus": the FrameXML
//! `UiKeyboardCapture::typing` flag OR the login screen being up, shown on the rise, retried
//! every two seconds while held. On-device that read as *the keyboard you cannot dismiss*:
//! on the login screen the OR holds every frame, so the retry clock re-raised the keyboard
//! every two seconds forever — hiding it from the system (the back gesture, the IME's own
//! collapse button) bought two seconds of quiet, then it came back. And that was the scheme
//! working as designed: the design itself was wrong, because *whether the on-screen keyboard
//! is present is the player's decision* on a touch device, not a consequence of where an edit
//! cursor happens to be — a chat box can be open while you read the screen, a login field is
//! always "focused", and neither implies you want the keyboard up.
//!
//! The keyboard is a device surface the player toggles, exactly like the stick and the
//! buttons: the overlay's keyboard button ([`crate::touch::overlay`]) publishes
//! [`OverlayTap::Keyboard`], and each tap flips [`SoftKeyboardVisible`], firing the JNI
//! show/hide **once** on the flip. No retry clock: a show request can still be silently
//! dropped before the window has focus, but a tap proves the window *has* focus — the finger
//! just landed on it — so the one fire-and-forget request lands.
//!
//! An edit box taking the keys is the second edge ([`UiKeyboardCapture::typing`]): the chat line
//! rising, or the box handing focus back, fires the same one-shot request. It is an **edge and
//! not a level** — the reason the old scheme failed was a level held by the login screen plus a
//! clock that re-raised it, so a keyboard the player dismissed by hand came back two seconds
//! later. Here a dismissal changes no focus: the box keeps the keys, the edge does not fire
//! again, and the keyboard stays down until the player leaves the box and returns to it.
//!
//! Off Android the JNI edge is a deliberate no-op ([`keyboard_edge`]) rather than something
//! every caller gates with its own `#[cfg]` — the same split `textinput::clipboard` already
//! uses for its own platform backends. The toggle itself runs everywhere: the state machine is
//! platform-neutral, only its effect is not.

use bevy::prelude::*;

use crate::touch::overlay::OverlayTap;

pub(crate) struct AndroidKeyboardPlugin;

impl Plugin for AndroidKeyboardPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SoftKeyboardVisible>()
            .add_message::<SoftKeyboardRequest>()
            // The toggle reads, never writes, its inputs, so it rides the press pass's slot at
            // the chain's tail: the overlay's `OverlayTap` and the settings chain's
            // `SoftKeyboardRequest`s are both written earlier in the same input frame, and the
            // JNI edge lands before the input pass reads the state they moved.
            .add_systems(
                Update,
                toggle_keyboard
                    .in_set(crate::ui_host::script::UiPress)
                    .after(crate::windows::tradeskill::drain_trade_skill)
                    .before(crate::host::bindings::BindingSet),
            );
        // The IME's text is only a surface Android has: a hardware keyboard's keys arrive as key
        // events everywhere, but a phone's soft keyboard types through the input connection, which
        // winit hands over as `Ime::Commit` (see [`ime_commit`]).
        #[cfg(target_os = "android")]
        app.add_message::<bevy::window::Ime>().add_systems(
            Update,
            (
                ime_commit
                    .in_set(crate::ui_host::script::UiPress)
                    .before(crate::android_settings::take_typed)
                    .before(crate::host::bindings::BindingSet),
                // The action key (the IME's 发送/完成), the one press the input connection never
                // commits as text (see [`ime_action_send`]).
                ime_action_send
                    .in_set(crate::ui_host::script::UiPress)
                    .before(crate::android_settings::take_typed)
                    .before(crate::host::bindings::BindingSet),
            ),
        );
    }
}

/// The IME's committed text, turned into the key press every text surface already reads.
///
/// A soft keyboard never sends key events for what it types: the IME composes in its own window
/// and hands the finished text to the activity (`InputConnection.commitText`). On Android winit
/// raises no [`bevy::window::Ime`] at all — its `set_ime_allowed` only shows or hides the keyboard
/// — so the text is read off the activity's own `TextInputState`
/// ([`crate::android_jni::ime_text`]); the `Ime` reader stays for the desktops that do send it.
///
/// The client's text surfaces read `KeyboardInput.text` — the field winit fills for a hardware key
/// — so without this turn a phone typed into silence: the chat box, the login fields and the
/// settings panel all stayed empty whatever the keyboard showed, Chinese and English alike.
///
/// One message per commit, carrying the whole string: an IME commits a word, not a keystroke, and
/// `char_input` takes a run of characters. Pre-edit text is the IME's own preview and is not
/// inserted; the `Key::Character` arm with an unidentified key code is what a composition-only
/// keyboard produces, and it carries no binding (no chord names it).
#[cfg(target_os = "android")]
fn ime_commit(
    mut ime: MessageReader<bevy::window::Ime>,
    mut keys: MessageWriter<bevy::input::keyboard::KeyboardInput>,
    visible: Res<SoftKeyboardVisible>,
    window: Query<Entity, With<bevy::window::PrimaryWindow>>,
) {
    use bevy::input::keyboard::{Key, KeyCode, NativeKeyCode};
    use bevy::input::ButtonState;
    let mut commit = |window: Entity, value: &str| {
        keys.write(bevy::input::keyboard::KeyboardInput {
            key_code: KeyCode::Unidentified(NativeKeyCode::Unidentified),
            logical_key: Key::Character(value.into()),
            state: ButtonState::Pressed,
            text: Some(value.into()),
            repeat: false,
            window,
        });
    };
    for event in ime.read() {
        let bevy::window::Ime::Commit { window, value } = event else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        commit(*window, value);
    }
    // The activity's input connection, read only while the player has the keyboard up: whether the
    // IME is present is the player's decision ([`SoftKeyboardVisible`]), and a keyboard that is
    // not up cannot have committed anything.
    if visible.0 {
        if let Some(value) = crate::android_jni::ime_text() {
            if let Some(window) = window.iter().next() {
                commit(window, &value);
            }
        }
    }
}

/// Whether the player has asked the soft keyboard up. The JNI show/hide rides this flag's
/// edges — never "because a field has focus" (see the module doc on why that scheme lost).
#[derive(Resource, Default)]
pub(crate) struct SoftKeyboardVisible(pub(crate) bool);

#[cfg(target_os = "android")]
mod ime_action {
    /// The action the activity's editor callback has handed over and the game has not spent
    /// yet, `-1` when none. One slot, not a queue: the action key is a press, not a stream,
    /// and a second press before the first is spent means exactly one Enter anyway.
    static PENDING: std::sync::Mutex<i32> = std::sync::Mutex::new(-1);

    /// `MainActivity.nativeImeAction(int action)`: the IME's editor action (`EditorInfo`'s
    /// `IME_ACTION_*`), forwarded whole from the activity's `onEditorAction` override.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_benilla_wotlk_MainActivity_nativeImeAction(
        _env: *mut core::ffi::c_void,
        _class: *mut core::ffi::c_void,
        action: i32,
    ) {
        if let Ok(mut pending) = PENDING.lock() {
            *pending = action;
        }
    }

    /// The pending action, if any, spent on the read.
    pub(crate) fn take() -> Option<i32> {
        let mut pending = PENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *pending >= 0 {
            Some(std::mem::replace(&mut *pending, -1))
        } else {
            None
        }
    }
}

/// The IME's action key — the 发送 (send) / 完成 (done) button at the keyboard's corner — turned
/// into the Enter press every text surface already reads.
///
/// The action key never goes through the input connection as text: the IME calls
/// `performEditorAction`, GameTextInput hands it to the activity's editor callback, and winit's
/// Android backend drops it (`InputEvent::TextAction` matches no arm there) — so a chat line the
/// player had typed sat in the box however many times the send key was pressed. The activity's
/// `onEditorAction` override forwards the action to [`ime_action`], and this spends it as the
/// same two key edges a hardware Enter sends. Only the actions a keyboard's action key really
/// takes are spent (`GO`/`SEARCH`/`SEND`/`NEXT`/`DONE`/`PREVIOUS`); `NONE` and `UNSPECIFIED` are
/// not presses.
#[cfg(target_os = "android")]
fn ime_action_send(
    mut keys: MessageWriter<bevy::input::keyboard::KeyboardInput>,
    window: Query<Entity, With<bevy::window::PrimaryWindow>>,
) {
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyCode};
    let Some(action) = ime_action::take() else {
        return;
    };
    if !(2..=7).contains(&action) {
        return;
    }
    let Some(window) = window.iter().next() else {
        return;
    };
    for state in [ButtonState::Pressed, ButtonState::Released] {
        keys.write(bevy::input::keyboard::KeyboardInput {
            key_code: KeyCode::Enter,
            logical_key: Key::Enter,
            state,
            text: None,
            repeat: false,
            window,
        });
    }
}

/// A module other than the overlay button asking the keyboard up or down — the settings screen
/// (its input field is why the screen opened, so it raises the keyboard with itself) requests
/// `true` on open and `false` on close. The same edge rule applies: a request that matches the
/// current state is a no-op, so a caller can fire it on every state change without bookkeeping.
#[derive(Message, Clone, Copy)]
pub(crate) struct SoftKeyboardRequest(pub(crate) bool);

/// The toggle: the soft keyboard's whole state machine. The settings chain
/// ([`crate::android_settings`]) orders itself against this system's name — it writes a
/// `SoftKeyboardRequest` this consumes at the chain's tail.
///
/// Every source of an edge reads the IME's *real* visibility first
/// ([`crate::android_jni::soft_input_visible`]): the system can put the keyboard away on its own
/// (the IME's collapse button, the back gesture), and our flag cannot know. Syncing before each
/// flip means a manual hide is absorbed for free — the next tap raises the keyboard again on the
/// *first* press, instead of one press spending itself un-flipping stale state.
pub(crate) fn toggle_keyboard(
    mut visible: ResMut<SoftKeyboardVisible>,
    capture: Res<crate::ui_host::script::UiKeyboardCapture>,
    mut was_typing: Local<Option<bool>>,
    mut taps: MessageReader<OverlayTap>,
    mut requests: MessageReader<SoftKeyboardRequest>,
) {
    // The real state, when it can be read; the tracked flag where it cannot (desktop, or a JNI
    // answer that came back `None`). One query per input frame that has work: two attached-JNI
    // calls at most, and only on a tap or a request.
    let shown = crate::android_jni::soft_input_visible().unwrap_or(visible.0);
    visible.0 = shown;
    // The edit box's edge (see the module doc): the frame a box takes the keys is the frame the
    // keyboard rises, and the frame it gives them back is the frame it lowers — once each, so a
    // dismissal the box cannot see is not undone behind the player's back. It spends the frame's
    // one edge: the other two sources are the player's own hand and wait for the next frame.
    let typing = capture.typing;
    let typed_edge = was_typing.replace(typing) != Some(typing);
    if typed_edge && shown != typing {
        visible.0 = typing;
        keyboard_edge(typing);
    } else {
        for request in requests.read() {
            if shown != request.0 {
                visible.0 = request.0;
                keyboard_edge(request.0);
                break; // One edge per frame; a stale second request reads next frame's state.
            }
        }
        for tap in taps.read() {
            if matches!(tap, OverlayTap::Keyboard) {
                visible.0 = !shown;
                keyboard_edge(visible.0);
                break;
            }
        }
    }
}

/// Show or hide the real IME. `show_implicit`/`hide_implicit_only` both `false`: this is an
/// explicit toggle the player pressed, not the OS's own implicit-focus heuristic, so neither
/// flag's "only if implicit" carve-out applies.
#[cfg(target_os = "android")]
fn keyboard_edge(show: bool) {
    let Some(app) = bevy::android::ANDROID_APP.get() else {
        // Before `#[bevy_main]` has set the handle (very early startup) — nothing to call yet.
        // The request came from a button the player tapped, so the app is up; this arm is
        // unreachable in practice and costs a silent no-op if it ever weren't.
        return;
    };
    if show {
        app.show_soft_input(false);
    } else {
        app.hide_soft_input(false);
    }
}

/// Every other target: the whole point of the split above is that no caller needs its own
/// `#[cfg(target_os = "android")]` — `toggle_keyboard` runs everywhere, unconditionally, and
/// simply has nothing to do off Android.
#[cfg(not(target_os = "android"))]
fn keyboard_edge(_show: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// `OverlayTap` is registered by the touch layer's overlay plugin in the real app; the
    /// toggle's own tests register it directly so they need no window or touch hardware.
    fn keyboard_app() -> App {
        let mut app = App::new();
        app.add_message::<OverlayTap>()
            .init_resource::<SoftKeyboardVisible>()
            .init_resource::<crate::ui_host::script::UiKeyboardCapture>()
            .add_plugins(AndroidKeyboardPlugin);
        app
    }

    /// Typing in the chat box (`UiKeyboardCapture::typing`) raises the keyboard on the frame the
    /// box takes the keys, with no tap involved: a phone has a keyboard button, but a player who
    /// touched the chat line has already asked for it.
    #[test]
    fn a_box_taking_the_keys_raises_it() {
        let mut app = keyboard_app();
        app.update();
        app.world_mut()
            .resource_mut::<crate::ui_host::script::UiKeyboardCapture>()
            .typing = true;
        app.update();
        assert!(app.world().resource::<SoftKeyboardVisible>().0);
    }

    /// A keyboard the player put away stays away while the box keeps the keys: the box's focus is
    /// a level, the request is its edge, and only the edge fires. This is the bug the old scheme
    /// had — a losing level re-read on a timer — written down as a test.
    #[test]
    fn a_dismissed_keyboard_is_not_raised_again() {
        let mut app = keyboard_app();
        app.update();
        app.world_mut()
            .resource_mut::<crate::ui_host::script::UiKeyboardCapture>()
            .typing = true;
        app.update();
        assert!(app.world().resource::<SoftKeyboardVisible>().0);
        // The IME's own collapse button, seen through the tracked flag.
        app.world_mut().resource_mut::<SoftKeyboardVisible>().0 = false;
        for _ in 0..5 {
            app.update();
        }
        assert!(!app.world().resource::<SoftKeyboardVisible>().0);
    }

    /// Leaving the box gives the keyboard back: the same edge, read the other way.
    #[test]
    fn leaving_the_box_lowers_it() {
        let mut app = keyboard_app();
        app.update();
        let mut capture = app.world_mut().resource_mut::<crate::ui_host::script::UiKeyboardCapture>();
        capture.typing = true;
        app.update();
        assert!(app.world().resource::<SoftKeyboardVisible>().0);
        app.world_mut()
            .resource_mut::<crate::ui_host::script::UiKeyboardCapture>()
            .typing = false;
        app.update();
        assert!(!app.world().resource::<SoftKeyboardVisible>().0);
    }

    /// One tap on the overlay's keyboard button raises the keyboard.
    #[test]
    fn one_tap_shows_the_keyboard() {
        let mut app = keyboard_app();
        app.update(); // arm the reader
        app.world_mut()
            .write_message(OverlayTap::Keyboard);
        app.update();
        assert!(app.world().resource::<SoftKeyboardVisible>().0);
    }

    /// The next tap lowers it: the button is a toggle, and the keyboard's fate is the player's
    /// decision, re-decidable as often as they like — nothing re-raises it behind their back.
    #[test]
    fn the_next_tap_hides_it_again() {
        let mut app = keyboard_app();
        app.update();
        app.world_mut().write_message(OverlayTap::Keyboard);
        app.update();
        app.world_mut().write_message(OverlayTap::Keyboard);
        app.update();
        assert!(!app.world().resource::<SoftKeyboardVisible>().0);
    }

    /// Without a tap nothing happens: the keyboard no longer arrives on its own — no login
    /// screen, no focused edit box, no retry clock raising it behind the player's back.
    #[test]
    fn no_tap_no_keyboard() {
        let mut app = keyboard_app();
        app.update();
        app.update();
        app.update();
        assert!(!app.world().resource::<SoftKeyboardVisible>().0);
    }
}
