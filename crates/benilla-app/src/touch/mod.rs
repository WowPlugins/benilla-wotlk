//! Touch input: one arbiter that decides, **once per finger**, what that finger is for.
//!
//! # Why this module exists
//!
//! Touch used to be bolted onto the mouse path inside [`crate::ui_host::script::input::feed_ui_input`]:
//! it picked "the" touch out of the [`Touches`] resource and fed its position in as if it were a
//! cursor. That shape produced the three symptoms reported on-device, and all three are the same
//! bug wearing different clothes:
//!
//! 1. **Taps needed spamming.** Bevy's [`Touches::iter`] yields only *currently pressed* touches.
//!    On the frame a finger lifts, the touch has already moved to the just-released set, so
//!    `iter()` no longer yields it. With no real mouse attached, `Window::cursor_position()` is
//!    `None` too — so the whole `if let Some(cursor)` block was **skipped on every release
//!    frame**, and the UI's release half never dispatched. A click that never releases is a click
//!    that never fires. You could only land one by accident, hence: tap, tap, tap.
//! 2. **A second resting finger "fixed" it.** With another finger down, `iter()` still yielded
//!    *something* on the release frame, so the block ran and the release got through — via the
//!    wrong finger's coordinates, but through. That is the entire "two-finger quirk".
//! 3. **Timing mattered.** A tap that pressed and released inside one frame lost both halves.
//!
//! The fix is not a patch to the selection expression — it is giving touch its own pass with a
//! **sticky role per finger**, which is what every shipping touch client does:
//!
//! - A finger is classified **once, on touchdown**, and keeps that role until it lifts.
//! - Roles never migrate. A finger that started on the joystick cannot become a look-drag halfway
//!   through, and a finger that started over a button cannot start turning the camera because it
//!   drifted off the button.
//! - Each role has exactly one consumer, so two fingers can never fight over one axis.
//!
//! # The roles
//!
//! | Role | Claimed when | Drives |
//! |---|---|---|
//! | [`Role::Joystick`] | touchdown inside the joystick zone (and no joystick finger yet) | the deflection to [`crate::synth`], which writes [`TouchMove`] → WASD |
//! | [`Role::Overlay`] | touchdown inside an overlay button's circle ([`overlay::hit`]) or on the HUD pill ([`crate::android_hud::hit`]) | nothing while held; a tap on lift publishes [`overlay::OverlayTap`], a past-tap-budget move drags the control |
//! | [`Role::Ui`] | touchdown over a mouse-enabled UI frame | the virtual mouse's click and drag ([`vmouse`]); [`TouchPointer`] → the UI pointer (the hover feed) |
//! | [`Role::Look`] | anything else | [`TouchLook`] → camera yaw/pitch, and the world's taps, double taps and holds (the virtual mouse's). One finger turns the body (right-click's job); two or more orbit the camera only (left-click's — `TouchLook::finger_count` is how `player::camera` tells them apart) |
//! | [`Role::Radial`] | the pad's ring ([`crate::pad`]'s `radial`) is up | the wheel's pick: the finger's offset from the ring's centre aims the highlight, the lift decides — a lift inside the wheel picks the wedge it last aimed at, one outside cancels |
//!
//! # The gestures, as the reference touch port has them
//!
//! A click is the *lift's* — the finger's touchdown only aims the cursor (the hover, the
//! tooltip), and the tap's press and release run when it lifts, so a held finger is never a
//! click waiting to happen. A finger that has rested past the tap budget without dragging is a
//! *long press*, and its right click fires while the thumb still holds — the bag item's menu,
//! the loot window. A second tap inside [`DOUBLE_TAP_SECS`] of the last is a *double tap*, the
//! world's interact/attack. A finger that drags over the interface presses the left button
//! where it landed and releases where it lifted (the item pickup, the sliders); one that drags
//! over the world is the look swipe — and, once it has moved, it is a swipe for the rest of its
//! life ([`Finger::looking`]): a slow drag must never turn into a hold halfway through, which
//! would stop the camera dead under the thumb.
//!
//! # When the pointer leaves
//!
//! An interface finger's lift also takes the pointer with it ([`vmouse::VirtualMouse::clear`]):
//! the button it fired goes dark and its tooltip goes with it, because the hand that earned them
//! is gone. Only a *world* tap parks the pointer on its target for a moment — the selection's
//! tooltip is the one thing a touch player cannot hover for — and the next swipe clears it
//! ([`Role::Look`]'s first travel) so the parked point never stands on the screen while the
//! world turns under it.
//!
//! The order matters: the joystick is tested first so it keeps working even if an addon parks a
//! transparent full-screen frame over the world (a real failure mode — a frame that takes the
//! mouse would otherwise swallow the whole left thumb), and the overlay buttons are tested
//! before the FrameXML hit-test for the mirror-image reason — they must stay clickable even
//! when a full-screen frame covers their corner.
//!
//! # Mice are unaffected
//!
//! Nothing here reads or writes [`bevy::input::ButtonInput<MouseButton>`], and [`TouchPointer`] is
//! only consulted by the UI pass when the window reports no cursor of its own. A real mouse takes
//! the same path it always did.use bevy::input::touch::Touches;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::android_prefs::UiPrefs;

mod joystick;
pub(crate) mod overlay;
pub(crate) mod vmouse;

/// The touch diagnosis, debug builds only (`cfg!(debug_assertions)`, so the installed dev
/// package logs and the release strips it): one line per claim and per gesture trigger, for
/// `adb logcat`. A gesture that fails on the device reads its own trail — the claim's role,
/// which branch fired, what the virtual mouse queued — without a rebuild per hypothesis.
macro_rules! touch_trace {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

/// What a finger was claimed for on touchdown. Assigned once; never reassigned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Left-thumb movement stick.
    Joystick,
    /// An overlay button ([`overlay::hit`]): drives nothing while held, and lifts as an
    /// [`overlay::OverlayTap`] if the finger barely moved — the world tap's own test, so a
    /// sliding press off the button never toggles the device control it guards.
    Overlay,
    /// The native settings screen's modal finger: while the panel is open it owns every touch,
    /// and a tap on lift publishes [`crate::android_settings::SettingsTap`] for the panel's own
    /// buttons to resolve.
    Settings,
    /// Driving the UI pointer (this finger came down over a mouse-enabled frame).
    Ui,
    /// The pad's ring is up: this finger steers and picks the wheel (see [`crate::pad`]'s
    /// `radial`). The wash dims the world, so every finger belongs to the wheel while it stands.
    Radial,
    /// Free-swipe camera look, and — if it barely moves before lifting — a world tap.
    Look,
}

/// One finger the arbiter is tracking.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Finger {
    pub id: u64,
    pub role: Role,
    /// Where it came down (logical px, y-down from top-left — the space `Touch::position()` and
    /// `Window::cursor_position()` share).
    pub start: Vec2,
    /// Last frame's position, so this pass computes its own deltas rather than relying on
    /// `Touch::delta()` (whose presence and semantics have moved between Bevy versions; owning it
    /// here keeps the look feel identical no matter what the engine reports).
    pub last: Vec2,
    /// Current position.
    pub pos: Vec2,
    /// Seconds since touchdown — the tap-vs-drag discriminator for [`Role::Look`].
    pub age: f32,
    /// Total path length travelled (px). A tap is *short in both* time and distance; using
    /// straight-line displacement instead would let a fast circular scrub count as a tap.
    pub travel: f32,
    /// The interface finger's drag has begun: the left press landed where the finger landed
    /// ([`vmouse::VirtualMouse::press`]), the moves between ride the aim, the lift releases.
    /// Set once, on the frame the finger's travel first passes the tap budget.
    pub dragging: bool,
    /// The world finger has started to swipe. Set once, on the frame its travel first passes the
    /// tap budget, and never cleared: a finger that moved is a look for the rest of its life.
    /// Without it a slow drag reached the hold's deadline while still under the tap distance and
    /// turned into a long press — the camera stopped dead and a right click nobody asked for
    /// went off. The reference touch port's `looking`, judged the same way.
    pub looking: bool,
    /// The hold's right click has fired (the world's or the interface's): the tap the lift
    /// would have made must not fire behind it — the hold *is* the gesture.
    pub long_fired: bool,
    /// The floating control this finger came down on, with the control's offset snapshot at
    /// touchdown: the drag adds the finger's travel to that snapshot, so the control never
    /// jumps under the thumb. `None` when the finger claimed nothing draggable.
    pub drag: Option<(DragTarget, Vec2)>,
    /// This interface finger came down on a pane that answers the wheel, so its drag is a
    /// **scroll** and not a click: the finger's vertical travel is paid out as fractional wheel
    /// notches ([`SCROLL_PX_PER_NOTCH`]) instead of pressing the left button. Decided once, at
    /// touchdown, from the wheel's own hit test — a drag that starts on a button and slides over
    /// a list stays a drag.
    pub scroll: bool,
}

/// Which floating control an [`Role::Overlay`] finger came down on — the drag's write target.
/// The tap verdict is re-derived from the stored position on release, but the drag needs its
/// target for the whole gesture, so the claim carries it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum DragTarget {
    /// The overlay keyboard button ([`overlay::OverlayTap::Keyboard`]).
    Keyboard,
    /// The overlay settings button ([`overlay::OverlayTap::Settings`]).
    Settings,
    /// The HUD monitor pill ([`crate::android_hud`]).
    Hud,
}

/// Every finger currently down, with its role. Rebuilt incrementally each frame by
/// [`classify_touches`] — entries are added on touchdown and removed *after* the release frame has
/// been consumed, which is what keeps a release from being dropped.
#[derive(Resource, Default)]
pub(crate) struct Fingers {
    pub active: Vec<Finger>,
}

impl Fingers {
    fn find(&self, id: u64) -> Option<&Finger> {
        self.active.iter().find(|f| f.id == id)
    }
    fn has_role(&self, role: Role) -> bool {
        self.active.iter().any(|f| f.role == role)
    }
}

/// The joystick's output for this frame, in the same shape the movement decoder already speaks.
///
/// Read by [`crate::player::input::move_axes`] as an extra *held* source, exactly the way
/// `/follow` enters as the forward term (decision 0890): synthesized input rides the HELD state
/// and never the key-down edge, so it can't trip the autorun cancel set. Toggle autorun, push the
/// stick forward, and autorun survives — same as holding W does not cancel it.
#[derive(Resource, Default, Clone, Copy)]
pub(crate) struct TouchMove {
    /// Digital W.
    pub forward: bool,
    /// Digital S.
    pub backward: bool,
    /// Digital Q (strafe left) — see [`JoystickCfg::strafe_mode`] for why strafe and not turn.
    pub strafe_left: bool,
    /// Digital E (strafe right).
    pub strafe_right: bool,
    /// The raw analog vector, `-1..=1` per axis, y-up. Kept even though the movement model is
    /// digital: the gait/animation layer can taper a walk off it later without re-deriving the
    /// stick, and it is what the visuals draw the knob from.
    pub analog: Vec2,
    /// Is a finger on the stick right now? (Drives the visuals' opacity and knob return.)
    pub engaged: bool,
}

/// The stick's two outputs in one parameter: the device's own knob state ([`TouchMove`]) and the
/// command layer's frame ([`crate::synth::Synth`]), which resolves the deflection into the movement
/// bits. One parameter because the arbiter already sits at Bevy's parameter ceiling.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct StickOut<'w> {
    mv: ResMut<'w, TouchMove>,
    synth: ResMut<'w, crate::synth::Synth>,
}

/// Camera-look delta accumulated from every [`Role::Look`] finger this frame, in logical px —
/// deliberately the same unit and sign convention as `AccumulatedMouseMotion::delta`, so the
/// camera applies it through the *existing* yaw/pitch integrator instead of growing a second one.
#[derive(Resource, Default, Clone, Copy)]
pub(crate) struct TouchLook {
    pub delta: Vec2,
    /// A look finger is down — the camera treats this as "a look button is held", which is what
    /// makes free-swipe work without a mouse button to hold.
    pub active: bool,
    /// How many [`Role::Look`] fingers are down this frame. The camera reads this to pick which
    /// mouse button a swipe stands in for: 1 finger turns the body (right-click's job), 2+ fingers
    /// orbit the camera only (left-click's job) — see `player::camera`'s own doc on the split.
    pub finger_count: u8,
}

/// The UI pointer as touch sees it. The UI pass reads this **instead of** re-deriving a touch from
/// [`Touches`], and — critically — `pos` stays valid on the release frame.
#[derive(Resource, Default, Clone, Copy)]
pub(crate) struct TouchPointer {
    /// Logical px, y-down. `None` when no UI finger is down. The UI pass reads it as the
    /// touch stand-in for a missing cursor; the click itself is the virtual mouse's synthetic
    /// pair — the same path a desktop mouse's press and release take.
    pub pos: Option<Vec2>,
}

/// Tunables. Every one is an env var so a device can be dialled in without a rebuild — the same
/// posture as the rest of the `WOW_*` surface.
#[derive(Resource, Clone, Copy)]
pub(crate) struct JoystickCfg {
    /// Fraction of window width, from the left edge, inside which a touchdown claims the stick.
    pub zone_w: f32,
    /// Fraction of window height, from the bottom edge, likewise.
    pub zone_h: f32,
    /// Radius (logical px) at which the stick reads full deflection.
    pub radius: f32,
    /// Fraction of `radius` below which the stick reads zero — kills thumb tremor.
    pub dead_zone: f32,
    /// Look sensitivity multiplier applied to the raw px delta before the camera sees it.
    pub look_scale: f32,
    /// A look finger lifting under both of these is a world tap, not a drag.
    pub tap_max_secs: f32,
    pub tap_max_px: f32,
    /// `true` (the default): stick left/right **strafes**. The vanilla keyboard model turns with
    /// A/D unless mouse-looking — but on touch, look is a separate always-available gesture, so
    /// turning with the stick as well would fight the swipe and make the avatar spin under the
    /// camera. Strafing is what every touch port of this control scheme settles on. Set
    /// `WOW_TOUCH_STRAFE=0` for the literal A/D-turn behaviour.
    pub strafe_mode: bool,
    /// Master switch. Defaults on for Android, off elsewhere, and force-on with `WOW_TOUCH=1`
    /// (which is how you test the whole layer on a desktop box with a touchscreen).
    pub enabled: bool,
}

impl Default for JoystickCfg {
    fn default() -> Self {
        let env_f = |k: &str, d: f32| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(d)
        };
        let env_b = |k: &str, d: bool| {
            std::env::var(k)
                .ok()
                .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                .unwrap_or(d)
        };
        Self {
            // ~15% smaller than the original 0.45×0.60 footprint (issue's touch-enhancement ask):
            // 0.45×0.85 ≈ 0.38, 0.60×0.85 = 0.51. This only shrinks the RECTANGLE a touchdown has
            // to land inside to claim the stick — `radius` (how far the thumb then has to drag for
            // full deflection once anchored) is a separate, untouched knob; the ask was the
            // touchzone's screen footprint, not the stick's own feel.
            zone_w: env_f("WOW_TOUCH_ZONE_W", 0.38).clamp(0.05, 1.0),
            zone_h: env_f("WOW_TOUCH_ZONE_H", 0.51).clamp(0.05, 1.0),
            // The reference touch port's stick (`inilla-core`'s `stick_radius: 56`): full
            // deflection a thumb's length from the touchdown, and a base ring the phone's
            // ~400-logical-px width can hold at a third. `110` read as two-thirds of the width
            // — a circle the thumb crossed before the stick answered.
            radius: env_f("WOW_TOUCH_RADIUS", 56.0).max(20.0),
            dead_zone: env_f("WOW_TOUCH_DEADZONE", 0.18).clamp(0.0, 0.9),
            look_scale: env_f("WOW_TOUCH_LOOK", 1.0).max(0.01),
            tap_max_secs: env_f("WOW_TOUCH_TAP_SECS", 0.35).max(0.05),
            tap_max_px: env_f("WOW_TOUCH_TAP_PX", 16.0).max(1.0),
            strafe_mode: env_b("WOW_TOUCH_STRAFE", true),
            enabled: env_b("WOW_TOUCH", cfg!(target_os = "android")),
        }
    }
}

/// Where the stick is currently anchored. The stick is **floating**: it centres wherever the thumb
/// lands inside the zone rather than sitting at a fixed spot, so you never have to look down to
/// find it. `None` when no joystick finger is down.
#[derive(Resource, Default)]
pub(crate) struct JoystickAnchor {
    pub centre: Option<Vec2>,
}

/// Ordering label — everything that *consumes* touch state runs after this.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TouchInputSet;

pub(crate) struct TouchPlugin;

impl Plugin for TouchPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Fingers>()
            .init_resource::<TouchMove>()
            .init_resource::<TouchLook>()
            .init_resource::<TouchPointer>()
            .init_resource::<JoystickAnchor>()
            .init_resource::<JoystickCfg>()
            .init_resource::<vmouse::VirtualMouse>()
            // The virtual mouse drains one op per frame ahead of Bevy's own input pass, so the
            // gestures' synthetic `CursorMoved`/`MouseButtonInput` reach the engine's input
            // systems the same frame — the interface's click, the world's click-to-target, the
            // right button's interact and the hover pick all read them as an ordinary mouse
            // ([`vmouse`]).
            .add_systems(
                PreUpdate,
                vmouse::run.before(bevy::input::InputSystems),
            )
            // `Update` and not `PreUpdate`: `Touches` is refreshed by Bevy's own input pass in
            // `PreUpdate`, so running here needs no explicit `.after(InputSystems)` — every
            // `PreUpdate` system has already finished. That avoids naming an engine set whose
            // name has moved between releases, and costs nothing: the consumers are all in
            // `Update` too, ordered behind `TouchInputSet`.
            // Ahead of the frame's input pass ([`crate::host::bindings::run_input_pass`]), which reads
            // `TouchPointer` for the finger's press and release, injects a tap as a left click and
            // a swipe as a look move, and syncs the stick into the bindings' held word; the mover
            // and camera read those later in the frame. A VM holder (the UI hit test), like the
            // pass itself.
            .add_systems(
                Update,
                // Ordered against `run_input_pass` from its own declaration in
                // [`crate::host::bindings`] (`.after(TouchInputSet)`): this side's anchor is a plain
                // system before the pass, an exclusive system, and that direction of the edge
                // sent the flat dependency sort into an empty-cycle error (`Cycle([])`) on the
                // schedule build. The reverse declaration holds the same order. A `UiPress`
                // member (the arbiter feeds the pass's tap and look), in the input slot: before
                // the net drain and the tick, as `game_plugins::schedule_tests` checks.
                classify_touches
                    .in_set(TouchInputSet)
                    .in_set(crate::ui_host::script::UiPress),
            )
            .add_plugins(joystick::JoystickVisualsPlugin)
            .add_plugins(overlay::OverlayButtonPlugin);
    }
}

/// The two resources the arbiter reaches for that are not touch's own: the native settings panel
/// (modal while it is open, so it owns every finger) and the pad's pointer (raised, it owns the
/// glass). One parameter for both because Bevy's system arity ends at sixteen arguments and this
/// pass sits exactly at it.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct PanelHands<'w> {
    pub(crate) settings: Option<ResMut<'w, crate::android_settings::AndroidSettings>>,
    pub(crate) pad_pointer: Option<ResMut<'w, crate::pad::PadPointer>>,
    /// The pad's mapper, for the ring: the arbiter claims a finger for it and its state machine
    /// spends the pick. An `Option` like the rest — not every test app builds the pad.
    pub(crate) radial: Option<ResMut<'w, crate::pad::PadMapper>>,
}

/// The window, the UI engine and the OS pasteboard in one parameter: the arbiter sits exactly at
/// Bevy's sixteen-argument ceiling, so the aim reads (`ui_hit_share`, `wheel_hit_at`) and the chat
/// long-press's clipboard write ride together.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct TouchGlass<'w, 's> {
    /// The window the gestures live on, with its raw handle for the Wayland clipboard backend.
    window: Query<'w, 's, (&'static Window, Option<&'static bevy::window::RawHandleWrapper>), With<PrimaryWindow>>,
    /// The UI engine, for the hit tests the claims and a chat long-press ask. An `Option` like
    /// the panel hands — not every harness builds the UI.
    script: Option<NonSend<'w, benilla_ui::script::UiScript>>,
    /// The pasteboard a chat long-press's copy writes. `NonSend`: no backend is `Sync` (X11's
    /// connection, NSPasteboard's main thread, the JNI env's thread).
    clipboard: NonSendMut<'w, crate::ui_host::textinput::HostClipboard>,
}

/// The arbiter. Runs once per frame, before anything reads touch state.
#[expect(
    clippy::too_many_arguments,
    reason = "one pass owns the whole arbitration; splitting it would mean publishing half-built \
              frame state between systems, which is exactly the class of bug this replaces"
)]
pub(crate) fn classify_touches(
    touches: Res<Touches>,
    time: Res<Time<Real>>,
    cfg: Res<JoystickCfg>,
    // `ResMut`: the drag publishes into it (the offsets), while the claims read it.
    mut prefs: ResMut<UiPrefs>,
    mut glass: TouchGlass,
    mut fingers: ResMut<Fingers>,
    // The stick's two outputs in one parameter (the arbiter is at Bevy's parameter ceiling).
    mut stick: StickOut,
    mut look: ResMut<TouchLook>,
    mut pointer: ResMut<TouchPointer>,
    mut anchor: ResMut<JoystickAnchor>,
    mut overlay_taps: MessageWriter<overlay::OverlayTap>,
    mut settings_taps: MessageWriter<crate::android_settings::SettingsTap>,
    // The virtual mouse the gestures ride: a tap's `move · press · release` sequence, a drag's
    // held button, drained one op per frame by [`vmouse::run`] ([`vmouse`]'s module doc).
    mut vm: ResMut<vmouse::VirtualMouse>,
    // The last world tap, its point and time: a second tap inside [`DOUBLE_TAP_SECS`] and within
    // reach of the first is the world's right click — the double tap's interact/attack.
    mut last_tap: Local<Option<(Vec2, f64)>>,
    // An `Option` because the settings plugin is not in every test app's build, the same shape
    // the input pass's loading-cover read takes. `ResMut`: the panel's drag scroll writes it,
    // the pad's pointer is moved by a finger while it is up, and the ring's finger steers the
    // pad's wheel.
    mut hands: PanelHands,
) {
    // Reset the per-frame outputs. The *fingers* persist; their published effects do not.
    *stick.mv = TouchMove::default();
    *look = TouchLook::default();
    *pointer = TouchPointer::default();

    let Ok((window, raw_handle)) = glass.window.single() else {
        fingers.active.clear();
        anchor.centre = None;
        return;
    };
    if !cfg.enabled {
        fingers.active.clear();
        anchor.centre = None;
        return;
    }

    let dt = time.delta_secs();
    let (win_w, win_h) = (window.width(), window.height());
    // The Wayland backend's connection, for the chat long-press's copy; every other backend
    // answers `None` here and ignores it.
    let wl_display = crate::ui_host::textinput::wayland_display(raw_handle);

    // ── 1. Claim newly-pressed fingers ──────────────────────────────────────────────────────
    //
    // Classification happens here and nowhere else. Note this reads `iter_just_pressed()`, which
    // is authoritative for "came down this frame" regardless of how many fingers are already
    // resting — the coin-flip that `iter().next()` used to run is gone entirely.
    for t in touches.iter_just_pressed() {
        if fingers.find(t.id()).is_some() {
            continue;
        }
        let pos = t.position();
        let in_zone = pos.x <= win_w * cfg.zone_w && pos.y >= win_h * (1.0 - cfg.zone_h);
        // The UI hit's footprint: the share of the window the mouse-enabled frame under the
        // point covers. A small button outranks the stick ([`BUTTON_SHARE_MAX`]); a full-screen
        // container must not — the stick's zone-first claim is what keeps the left thumb alive
        // under an addon's transparent backdrop.
        let ui_share = ui_hit_share(glass.script.as_deref(), win_w, win_h, pos);

        // A finger on a floating control carries its drag target and the control's offset
        // snapshot at touchdown; the drag adds the travel to that snapshot (the publish pass
        // below), so the control never jumps under the thumb.
        let mut drag = None;
        let role = if hands.settings.as_deref().is_some_and(|s| s.open) {
            // The modal panel owns every finger: no stick, no UI, no look — see
            // [`crate::android_settings`]'s module doc. The claim is re-derived on release from
            // the stored position, so the panel's buttons may move under a held finger freely.
            Role::Settings
        } else if hands.radial.as_deref().is_some_and(|m| m.radial_state().is_some()) {
            // The pad's ring owns the glass while it is up — the wash dims the world and the
            // wheel's own exits are the lift's, so every finger belongs to the wheel. Before the
            // stick and the UI hit-test for the same modal reason the settings panel claims
            // first: a wheel half covering the stick's corner must still aim from there.
            Role::Radial
        } else if let Some(tap) = overlay::hit(pos, Vec2::new(win_w, win_h), &prefs) {
            // A button claims its finger before the FrameXML hit-test — see the module doc on
            // the mirror-image ordering. Which button the tap lands on is re-derived from the
            // stored position on release; the drag target is the claim's.
            drag = Some(match tap {
                overlay::OverlayTap::Keyboard => (DragTarget::Keyboard, prefs.keyboard),
                overlay::OverlayTap::Settings => (DragTarget::Settings, prefs.settings),
            });
            Role::Overlay
        } else if crate::android_hud::hit(pos, Vec2::new(win_w, win_h), &prefs) {
            // The HUD pill, after the buttons — it must never shadow a device control when the
            // player drags it onto their corner.
            drag = Some((DragTarget::Hud, prefs.hud));
            Role::Overlay
        } else if ui_share.is_some_and(|share| share <= BUTTON_SHARE_MAX) {
            // A small mouse-enabled frame — an action button, a bag slot, a quest accept —
            // outranks the stick: a control under the thumb must click, and a real button is
            // far smaller than the zone, so the stick still has the rest of its corner.
            Role::Ui
        } else if in_zone && !fingers.has_role(Role::Joystick) {
            // The stick wins its zone outright — see the module doc on full-screen addon frames.
            anchor.centre = Some(pos);
            Role::Joystick
        } else if ui_share.is_some() {
            // A large mouse-enabled frame (a chat pane, a window's body) takes the finger where
            // the stick's zone does not reach.
            Role::Ui
        } else {
            Role::Look
        };

        // A drag that starts on a small control — the claim's own rule above — stays a drag: the
        // wheel pane beneath it (a plugin's backdrop, the world frame) never outranks the button
        // the thumb is on. The scroll test is the *dispatch's* answer (`wheel_script_hit`, a
        // script behind the flag), not the flag alone: a pane whose chrome carries the flag
        // without a script would be walked past at dispatch time, the notch falling to the world
        // frame's zoom — the camera's zoom, where a scroll was asked.
        let scroll = role == Role::Ui
            && ui_share.is_some_and(|share| share > BUTTON_SHARE_MAX)
            && wheel_hit_at(glass.script.as_deref(), win_h, pos);
        touch_trace!(
            "[touch] claim id={} role={role:?} at=({:.0},{:.0}) ui_share={ui_share:?} scroll={scroll}",
            t.id(),
            pos.x,
            pos.y
        );

        fingers.active.push(Finger {
            id: t.id(),
            role,
            start: pos,
            last: pos,
            pos,
            age: 0.0,
            travel: 0.0,
            dragging: false,
            looking: false,
            long_fired: false,
            drag,
            scroll,
        });
    }

    // ── 2. Advance every live finger ────────────────────────────────────────────────────────
    for f in &mut fingers.active {
        if let Some(t) = touches.get_pressed(f.id) {
            let p = t.position();
            f.last = f.pos;
            f.pos = p;
            f.travel += (p - f.last).length();
            f.age += dt;
        }
    }

    // The tap's time budget tracks the frame the device can afford: 0.35 s reads right at 60 Hz,
    // but a heavily-loaded device runs ~8 Hz — the audio log measures it — where a real tap spans
    // three frames, 0.36 s, and a fixed budget classifies every tap a long-press (which is
    // exactly what the device reported: every tap came back the right button). Six frames at the
    // current frame time, floored at the 60 Hz reading, is the same gesture at any frame rate;
    // the long-press's own ceiling rides the same rule at its 1 s reading. The hold's right
    // click fires the instant a finger has rested past this budget, so the budget gates the
    // hold, not only the tap.
    let tap_secs = secs_budget(cfg.tap_max_secs, 6.0, dt);

    // ── 3. Publish this frame's outputs ─────────────────────────────────────────────────────
    for f in &mut fingers.active {
        match f.role {
            Role::Joystick => {
                let centre = anchor.centre.unwrap_or(f.start);
                // y is flipped into the movement model's y-up: screen-up must read as forward.
                let raw = Vec2::new(f.pos.x - centre.x, centre.y - f.pos.y) / cfg.radius;
                // The dead zone and the axis thresholds are the command layer's rules
                // ([`crate::synth`]), shared with every other stick.
                let v = crate::synth::dead_zone_rescale(raw, cfg.dead_zone);
                stick.mv.analog = v;
                stick.mv.engaged = true;
                // Walking turns the world under the parked pointer as surely as a swipe does:
                // the selection's tooltip has had its moment, and the point must not keep
                // answering for whatever the body brings in front of it.
                if v != Vec2::ZERO {
                    vm.cancel_park();
                }
                // The digital directions are the command layer's ([`crate::synth`]): the
                // deflection goes out as a stick vector and comes back as [`TouchMove`]'s four
                // bits before the input pass reads them, so a pad's stick takes the same path.
                // `strafe_mode` decides what the lateral axis means; with it off the axis sends
                // nothing, as it always has, while the knob still draws the full deflection.
                stick.synth.analog(if cfg.strafe_mode {
                    v
                } else {
                    Vec2::new(0.0, v.y)
                });
            }
            Role::Look => {
                // The pad's own hand is up: the glass is a pointing surface, not the camera's. A
                // raised pointer exists to be clicked with, and on a phone the right stick is not
                // the only hand — the finger's travel moves that pointer, a trackpad's drag, and
                // the camera stays put. Its lift then clicks where a tap always does (below), so a
                // short press still selects under the pointer.
                if let Some(pad) = hands.pad_pointer.as_deref_mut().filter(|p| p.engaged) {
                    if !f.looking && f.travel > cfg.tap_max_px {
                        f.looking = true;
                    }
                    let d = f.pos - f.last;
                    if d != Vec2::ZERO {
                        pad.drag_by(d, Vec2::new(win_w, win_h), &mut vm);
                    }
                    continue;
                }
                // Moving takes the pointer with it, on the first travel: a tap parks the cursor on
                // its target for the tooltip's sake ([`vmouse`]'s `LINGER`), and that parked point
                // must not stand on the screen while the world turns under it — whatever slides
                // onto it would read as a mouseover with no hand behind it. Any movement counts,
                // not the swipe's slop: even a small camera nudge moves the world under the point.
                if f.pos != f.last {
                    vm.cancel_park();
                }
                // A finger that has travelled past the tap budget's distance is a swipe for good
                // (the reference touch port's `looking`). Judged before the hold below: without
                // it a slow drag hit the hold's deadline while still inside the tap distance,
                // fired the right click, and the camera stopped dead under the thumb — the
                // "swipe turns a little and freezes" the device reported.
                if !f.looking && f.travel > cfg.tap_max_px {
                    f.looking = true;
                }
                // The hold's right click fires the instant the finger has rested past the tap
                // budget: the interact (the loot window, the NPC's greet) runs while the thumb
                // still holds — the reference touch port's long press — and the lift then owes
                // no tap (`long_fired`), nor a look: the hold is the gesture.
                if !f.looking && !f.long_fired && f.age >= tap_secs {
                    f.long_fired = true;
                    // A chat long-press is a copy, not a context menu: the message band under
                    // the touchdown point goes to the pasteboard (with its own chat-frame
                    // receipt from `CopyToClipboard`), and the right click the hold would
                    // otherwise fire on the world stays silent. The touchdown point, not the
                    // thumb's drift: the message is the one the finger came down on.
                    let chat = copy_chat_message_at(
                        &mut glass.clipboard,
                        glass.script.as_deref(),
                        win_h,
                        wl_display,
                        f.start,
                    );
                    touch_trace!(
                        "[touch] look-hold id={} age={:.2} chat={chat}",
                        f.id,
                        f.age
                    );
                    if !chat {
                        vm.tap(f.pos, MouseButton::Right);
                    }
                }
                if !f.long_fired {
                    look.delta += (f.pos - f.last) * cfg.look_scale;
                    look.active = true;
                    look.finger_count += 1;
                }
            }
            Role::Radial => {
                // The wheel's aim: the finger's offset from the ring's centre, flipped into the
                // pad's y-up convention, is the direction the highlight follows — the same
                // hysteresis the stick's aim rides, so a thumb resting near a wedge boundary
                // holds the highlight still. The wheel's geometry is the paint's own
                // ([`crate::ui_radial::ring_geometry`]), so a finger and a wheel never disagree
                // about where an entry sits. Inside the hub the finger aims nothing: a thumb
                // resting at the middle is reading, not steering.
                if let Some(mapper) = hands.radial.as_deref_mut() {
                    let (centre, radius) = crate::ui_radial::ring_geometry(Vec2::new(win_w, win_h));
                    let from_centre = f.pos - centre;
                    if from_centre.length() <= radius && from_centre.length() > radius * 0.25 {
                        let dir = Vec2::new(from_centre.x, -from_centre.y);
                        mapper.radial_touch_aim(dir);
                    }
                }
            }
            Role::Settings => {
                // The panel's column scrolls with the drag: the finger's y delta moves the
                // content, clamped to the panel's surplus ([`crate::android_settings::max_scroll`]
                // — zero on a tall screen, where the whole column fits). A drag past the tap
                // budget never reads as a tap on lift ([`Role::Overlay`]'s test), so scroll and
                // tap stay distinct gestures. Beyond the scroll the finger publishes nothing
                // while held; its lift is the [`crate::android_settings::SettingsTap`], in the
                // release pass below.
                if let Some(settings) = hands.settings.as_mut() {
                    let ime = settings.ime;
                    let bounds = crate::android_settings::max_scroll(Vec2::new(win_w, win_h), ime);
                    settings.scroll = (settings.scroll - (f.pos.y - f.last.y)).clamp(0.0, bounds);
                }
            }
            Role::Overlay => {
                // Past the tap budget the finger is dragging the control it claimed: the offset
                // is the touchdown snapshot plus the finger's straight-line travel, so the
                // control tracks the thumb from wherever it was grabbed. Within the budget the
                // finger publishes nothing — the tap verdict is the release's ([`overlay`]).
                if let Some((target, grab)) = f.drag {
                    if f.travel > cfg.tap_max_px {
                        let offset = grab + (f.pos - f.start);
                        match target {
                            DragTarget::Keyboard => prefs.keyboard = offset,
                            DragTarget::Settings => prefs.settings = offset,
                            DragTarget::Hud => prefs.hud = offset,
                        }
                    }
                }
            }
            Role::Ui => {
                pointer.pos = Some(f.pos);
                // The cursor follows the UI finger while it lives over the interface: the feed
                // prefers the system cursor to the finger, and a world tap's stale point would
                // otherwise read as where the finger is not. A scroll finger's moves are its own
                // exception — the touchdown aim parks the cursor on the pane it landed on, and
                // the wheel dispatches there for the whole gesture: a wheel that followed the
                // thumb would fall off the pane's rect mid-slide and hand the notch to the world
                // frame (the camera's zoom), while a wheel op that re-aimed would double the op
                // count per scrolling frame and grow the one-per-frame queue for the gesture.
                if touches.just_pressed(f.id) || (f.pos != f.last && !f.scroll) {
                    vm.aim(f.pos);
                }
                // The hold's right click first, and whether the finger reads as a scroll pane's
                // or not: a resting thumb is a long-press (the bag item's menu, the player
                // frame's menu, the action button's auto-cast), and the scroll verdict is about
                // *moving* travel, not about resting. Before the fix the scroll branch's
                // `continue` ran ahead of this, so a finger mis-read as a scroll pane's — one
                // wheel-enabled frame's rect under a UI control — lost the menu gesture whole.
                // The travel cap is the tap budget itself, so hold and drag stay disjoint: a
                // thumb that has slid past the budget is a drag (or a scroll), never a hold.
                if !f.dragging
                    && !f.long_fired
                    && f.age >= tap_secs
                    && f.travel <= cfg.tap_max_px
                {
                    f.long_fired = true;
                    touch_trace!(
                        "[touch] ui-hold id={} age={:.2} travel={:.0} scroll={} right at=({:.0},{:.0})",
                        f.id,
                        f.age,
                        f.travel,
                        f.scroll,
                        f.start.x,
                        f.start.y
                    );
                    vm.click(f.start, MouseButton::Right);
                }
                if f.scroll {
                    // A finger on a pane that answers the wheel scrolls it: each frame's travel
                    // is paid out as a *fraction* of a notch — the UI's notch accumulator
                    // ([`crate::host::bindings::WheelNotches`]) carries the fraction between
                    // frames — so the pane advances in even proportion to the finger instead of
                    // sitting still for frames and jumping whole notches. One op per frame, so a
                    // fast flick never queues a backlog that keeps scrolling after the finger
                    // has stopped. Nothing is pressed — a press here would drag whatever the
                    // finger landed on out from under itself.
                    let lines = (f.pos.y - f.last.y) / SCROLL_PX_PER_NOTCH;
                    if lines != 0.0 {
                        touch_trace!(
                            "[touch] scroll id={} at=({:.0},{:.0}) lines={lines:.3}",
                            f.id,
                            f.pos.x,
                            f.pos.y
                        );
                        vm.scroll(lines);
                    }
                    continue;
                }
                // The drag: the left press lands where the finger landed the moment the finger's
                // travel passes the tap budget (the reference touch port presses on the first
                // slop — item pickup and sliders ride the held button), the moves between ride
                // the aim above, the lift releases ([`Role::Ui`]'s retire).
                if !f.dragging && !f.long_fired && f.travel > cfg.tap_max_px {
                    f.dragging = true;
                    touch_trace!(
                        "[touch] ui-drag id={} travel={:.0} press at=({:.0},{:.0})",
                        f.id,
                        f.travel,
                        f.start.x,
                        f.start.y
                    );
                    vm.press(f.start, MouseButton::Left, true);
                }
            }
        }
    }

    // ── 4. Retire released fingers — *after* publishing their release ────────────────────────
    //
    // This is the fix for the dropped-release bug. A finger that lifted this frame is still in
    // `fingers.active` at this point, so its last known position is still available to hand to the
    // UI, and the release is reported alongside it. Only then is it dropped.
    //
    // A tap is the lift's own click (the reference touch port's release-time click): the hold's
    // right click has already fired mid-hold (`long_fired`), the drag's press is already riding
    // the held button, so what a lift contributes is the gesture the thumb meant all along.
    let mut retire: Vec<u64> = Vec::new();
    for f in &fingers.active {
        if touches.just_released(f.id) || touches.get_pressed(f.id).is_none() {
            // `get_pressed().is_none()` is the belt to `just_released`'s braces: a touch cancelled
            // by the OS (a system gesture, an incoming call) never reports a release at all, and a
            // finger left in `active` forever would pin the joystick or the look session on.
            match f.role {
                Role::Ui => {
                    pointer.pos = Some(f.pos);
                    // The drag's release lands where the finger lifted (the item drops there);
                    // a tap — a finger that neither dragged nor held — clicks at the touchdown
                    // point, the left button's own press and release. A scroll finger whose thumb
                    // actually moved owes no click: its gesture was the wheel, and a press on the
                    // lift would land on the row the thumb had just scrolled past. A scroll finger
                    // that barely moved is still a tap — the row, the link, the button it landed
                    // on — so it clicks like any other.
                    let scrolled = f.scroll && f.travel > cfg.tap_max_px;
                    if !scrolled {
                        if f.dragging {
                            touch_trace!(
                                "[touch] ui-lift id={} drag release at=({:.0},{:.0})",
                                f.id,
                                f.pos.x,
                                f.pos.y
                            );
                            vm.press(f.pos, MouseButton::Left, false);
                        } else if !f.long_fired {
                            touch_trace!(
                                "[touch] ui-tap id={} age={:.2} travel={:.0} click at=({:.0},{:.0})",
                                f.id,
                                f.age,
                                f.travel,
                                f.start.x,
                                f.start.y
                            );
                            vm.click(f.start, MouseButton::Left);
                        }
                    } else {
                        touch_trace!(
                            "[touch] ui-lift id={} scrolled, no click",
                            f.id
                        );
                    }
                    // The hand is gone, so the pointer goes with it (the reference touch port's
                    // `Leave`): the cursor leaves the frame it just clicked. Without this it stayed
                    // parked on the button — lit, with its tooltip standing for seconds after a tap
                    // that was only ever meant to fire it.
                    vm.clear();
                }
                Role::Overlay => {
                    // The same tap test a world tap uses, so a press that slides off (or a
                    // screen-edge system gesture that never settles) never toggles the control.
                    if f.age <= tap_secs && f.travel <= cfg.tap_max_px {
                        if let Some(tap) = overlay::hit(f.pos, Vec2::new(win_w, win_h), &prefs) {
                            overlay_taps.write(tap);
                        }
                    } else if f.travel > cfg.tap_max_px {
                        // A drag repositioned a control: the new offsets persist. Saving on the
                        // lift — not per frame — keeps the volume's writes at one per gesture.
                        prefs.save();
                    }
                }
                Role::Settings => {
                    // The panel's tap, resolved by the panel's own hit tests
                    // ([`crate::android_settings::take_taps`]) — the same tap test keeps a
                    // slide across the panel from landing on a button. No time budget: a native
                    // button fires when the finger lifts off it, however long the press lasted,
                    // and a panel row that ignores a slow, deliberate press reads as broken (the
                    // Start Game report). A slide is still a scroll, not a tap, and the panel's
                    // hit test adds the scroll back, so a press that moved a few px keeps
                    // resolving the row it started on.
                    if f.travel <= cfg.tap_max_px * 1.5 {
                        settings_taps.write(crate::android_settings::SettingsTap { pos: f.pos });
                    }
                }
                Role::Look => {
                    // The tap, the lift's: a left click selects — unless it lands inside the
                    // double-tap window of the last tap, which is the right button's
                    // interact/attack (the reference touch port's double tap). A hold's right
                    // click has already fired mid-hold (`long_fired`) and owes nothing; a
                    // dragged finger was the look swipe, and the lift contributes no click.
                    if !f.long_fired && f.age <= tap_secs && f.travel <= cfg.tap_max_px {
                        let now = time.elapsed_secs_f64();
                        let double = last_tap.is_some_and(|(p, at)| {
                            now - at <= DOUBLE_TAP_SECS
                                && (p - f.pos).length() < DOUBLE_TAP_PX
                        });
                        if double {
                            *last_tap = None;
                            vm.tap(f.pos, MouseButton::Right);
                        } else {
                            *last_tap = Some((f.pos, now));
                            vm.tap(f.pos, MouseButton::Left);
                        }
                    }
                }
                Role::Radial => {
                    // The lift decides: a finger that ends inside the wheel picks the wedge it
                    // last aimed at (a bare tap aims on its touchdown frame, so a tap is a pick);
                    // one that ends outside cancels the ring, the finger's own ESC. Whatever the
                    // pad's stick was doing, the wheel is closed by the same hand that steered it.
                    if let Some(mapper) = hands.radial.as_deref_mut() {
                        let (centre, radius) =
                            crate::ui_radial::ring_geometry(Vec2::new(win_w, win_h));
                        if (f.pos - centre).length() <= radius {
                            mapper.radial_touch_pick();
                        } else {
                            mapper.radial_touch_cancel();
                        }
                    }
                }
                Role::Joystick => {
                    anchor.centre = None;
                }
            }
            retire.push(f.id);
        }
    }
    fingers.active.retain(|f| !retire.contains(&f.id));
}

/// A second tap inside this window on the world is the right button's interact/attack — the
/// reference touch port's `double_tap_ms` (300 ms).
const DOUBLE_TAP_SECS: f64 = 0.3;
/// And within this distance of the first tap's point (`inilla-core`'s 40 pt reach).
const DOUBLE_TAP_PX: f32 = 40.0;

/// How much finger travel pays out one wheel notch. Stock `ScrollFrameTemplate_OnMouseWheel`
/// moves half a pane per notch and the faux lists move a row, so this is the finger's price for
/// either — a thumb's worth of travel a pane's movement, halved from the first reading of 48 so a
/// slow drag pays out twice as often and never sits still between jumps.
const SCROLL_PX_PER_NOTCH: f32 = 24.0;

/// A small mouse-enabled frame's ceiling, as its share of the window's area: at or under it the
/// touch arbiter ranks the hit over the movement stick. An action button lands far under
/// (~0.5% of a phone's window); a chat pane or a window's body lands over (~17%) and keeps
/// losing to the stick in its corner — and an addon's full-screen transparent backdrop always
/// does, which is the whole point of the stick's zone-first claim.
const BUTTON_SHARE_MAX: f32 = 0.12;

/// Does a touchdown at `pos` (logical px, y-down) land on a mouse-enabled UI frame, and how
/// much of the window does that frame cover?
///
/// Mirrors the coordinate conversion the UI pass already does: flip through the window height into
/// the engine's y-up space, then divide by the seam scale into its 768-virtual units. The share
/// converts the hit frame's rect back to window units for the comparison — [`BUTTON_SHARE_MAX`]
/// ranks it. The world frame is mouse-enabled by construction but its hit belongs to the WORLD
/// (decision 1983) — otherwise every swipe over open terrain would classify as `Role::Ui` and
/// the camera would never move.
fn ui_hit_share(
    script: Option<&benilla_ui::script::UiScript>,
    win_w: f32,
    win_h: f32,
    pos: Vec2,
) -> Option<f32> {
    let script = script?;
    let s = crate::ui_host::script::seam_scale(win_h);
    let (x, y) = (pos.x / s, (win_h - pos.y) / s);
    let (id, rect) = script.hit_test_rect(x, y)?;
    if script.is_world_frame(id) {
        return None;
    }
    let covered = (rect.width() * s) * (rect.height() * s);
    Some(covered / (win_w * win_h))
}

/// Does a wheel notch at `pos` (logical px, y-down) reach a script — the dispatch's own answer,
/// [`UiScript::wheel_script_hit`], the one `OnMouseWheel` would run through. The touch arbiter's
/// test for "this finger's drag is a scroll": a quest log, a chat pane, a guild list answer the
/// wheel, and a finger dragged over one expects the list to move, not the thing under it to be
/// dragged. Same coordinate conversion as [`ui_hit_share`] — window px through the seam scale
/// into root units.
fn wheel_hit_at(script: Option<&benilla_ui::script::UiScript>, win_h: f32, pos: Vec2) -> bool {
    let Some(script) = script else {
        return false;
    };
    let s = crate::ui_host::script::seam_scale(win_h);
    script.wheel_script_hit(pos.x / s, (win_h - pos.y) / s)
}

/// The chat message under `start` (logical px, y-down, the touchdown point) onto the pasteboard,
/// `true` when a message band was there to copy. Same coordinate conversion as
/// [`wheel_hit_at`] — window px through the seam scale into root units, y flipped. The pasteboard
/// writes back `CopyToClipboard`'s chat receipt, so the thumb's work shows; a hand on the world
/// copies nothing and fires nothing.
fn copy_chat_message_at(
    clipboard: &mut crate::ui_host::textinput::HostClipboard,
    script: Option<&benilla_ui::script::UiScript>,
    win_h: f32,
    wl_display: Option<*mut std::ffi::c_void>,
    start: Vec2,
) -> bool {
    let Some(script) = script else {
        return false;
    };
    let s = crate::ui_host::script::seam_scale(win_h);
    let Some(text) = script.chat_message_at(start.x / s, (win_h - start.y) / s) else {
        return false;
    };
    // The band's text is the line as printed, markup and all: the same strip `CopyToClipboard`
    // runs, so a pasted message is what the chat shows, never the codes it was built with.
    clipboard.write(wl_display, &benilla_ui::script::clean_markup(&text));
    true
}

/// A gesture's time budget at this frame's rate: the env's reading at 60 Hz, floored at `frames`
/// frames of the current frame time — the same gesture at any frame rate.
fn secs_budget(env_secs: f32, frames: f32, dt: f32) -> f32 {
    env_secs.max(frames * dt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tap budget rides the frame rate: at 60 Hz the env's 0.35 s reading stands, at the
    /// device's measured ~8 Hz a three-frame tap (0.36 s) stays a tap, and the long-press's
    /// ceiling opens with it.
    #[test]
    fn the_tap_budget_tracks_the_frame_rate() {
        assert!((secs_budget(0.35, 6.0, 1.0 / 60.0) - 0.35).abs() < 1e-6);
        assert!(secs_budget(0.35, 6.0, 0.12) > 0.6, "a 0.36 s tap must fit");
        assert!(secs_budget(1.0, 12.0, 0.12) > 1.2, "the long-press ceiling opens too");
        assert!((secs_budget(0.35, 6.0, 0.0) - 0.35).abs() < 1e-6);
    }

    fn cfg() -> JoystickCfg {
        JoystickCfg {
            zone_w: 0.45,
            zone_h: 0.60,
            radius: 100.0,
            dead_zone: 0.2,
            look_scale: 1.0,
            tap_max_secs: 0.35,
            tap_max_px: 16.0,
            strafe_mode: true,
            enabled: true,
        }
    }

    /// The dead zone rescale: just past the edge must be a *small* deflection, not a jump to 0.2,
    /// and a thumb inside the zone is no deflection at all.
    #[test]
    fn dead_zone_rescales_instead_of_stepping() {
        let c = cfg();
        let just_past = crate::synth::dead_zone_rescale(Vec2::new(c.dead_zone + 0.01, 0.0), c.dead_zone);
        assert!(
            just_past.x > 0.0 && just_past.x < 0.02,
            "first step outside the dead zone must be small, got {just_past:?}"
        );
        assert_eq!(
            crate::synth::dead_zone_rescale(Vec2::splat(c.dead_zone * 0.5), c.dead_zone),
            Vec2::ZERO
        );
    }

    /// 8-way digital output: a clean diagonal lights both axes.
    #[test]
    fn diagonal_lights_both_axes() {
        let d = crate::synth::directions(Vec2::new(0.7, 0.7));
        assert!(d.forward && d.strafe_right && !d.backward && !d.strafe_left);
    }

    /// A straight push lights one axis only.
    #[test]
    fn cardinal_push_lights_one_axis() {
        let d = crate::synth::directions(Vec2::new(0.05, 0.9));
        assert!(d.forward && !d.backward && !d.strafe_left && !d.strafe_right);
    }

    /// The zone test is bottom-left: a touch top-right is never the stick.
    #[test]
    fn zone_is_bottom_left() {
        let c = cfg();
        let (w, h) = (1000.0, 800.0);
        let bottom_left = Vec2::new(100.0, 700.0);
        let top_right = Vec2::new(900.0, 100.0);
        let inz = |p: Vec2| p.x <= w * c.zone_w && p.y >= h * (1.0 - c.zone_h);
        assert!(inz(bottom_left));
        assert!(!inz(top_right));
    }

    /// A slow scrub that ends where it started is a drag, not a tap — distance is measured along
    /// the path, not end-to-end.
    #[test]
    fn travel_is_path_length_not_displacement() {
        let c = cfg();
        let mut travel = 0.0;
        let pts = [
            Vec2::new(0.0, 0.0),
            Vec2::new(40.0, 0.0),
            Vec2::new(40.0, 40.0),
            Vec2::new(0.0, 0.0),
        ];
        for w in pts.windows(2) {
            travel += (w[1] - w[0]).length();
        }
        assert!(
            travel > c.tap_max_px,
            "a round trip must not read as a stationary tap"
        );
    }
}
