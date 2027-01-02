//! Synthetic input: the command layer. A producer — the touch layer, the pad, the remote console —
//! presses a **command by its `Bindings.xml` name**, never a key and never a device, and it runs
//! through the executor the pass's resolved chords use
//! ([`benilla_ui::script::UiScript::execute_binding`]): rebinding a key therefore never changes
//! what a HUD button or a pad button does.
//!
//! It is not the pointer layer. World picks, interaction, hover and interface clicks stay on the
//! virtual mouse ([`crate::touch::vmouse`]): those are the reference's mouse path, and nothing else
//! reproduces its focus, capture and drag rules.
//!
//! # Held rides the held bits; the stick never presses
//!
//! [`Synth::hold`] latches: the frame a producer first states a command its down-half runs, the
//! frame it stops the `runOnUp` up-half does — a key's press and release, made by a producer with
//! no key.
//!
//! [`Synth::analog`] is a stick's deflection and resolves to the four movement bits
//! ([`crate::touch::TouchMove`], which the input pass's head turns into
//! [`crate::host::bindings::TouchAxes`]) rather than to `MOVEFORWARD`'s body: a synthesized
//! `MoveForwardStart` is a key-down edge, and the press edges are what cancel autorun and casts
//! (decision 0890). A thumb on the stick is a held key, not a pressed one.

use std::collections::HashSet;

use bevy::prelude::*;

use crate::ui_host::script::UiKeyboardCapture;

/// A stick axis past which its digital direction reads as held. Eight-way output: a diagonal push
/// lights two axes, a straight one lights one.
const ANALOG_ON: f32 = 0.35;

/// A stick's raw deflection (`-1..=1` per axis) past a dead zone: zero inside the zone, and past it
/// rescaled from the zone's edge, so the first move outside reads small instead of jumping to the
/// zone's own travel.
pub(crate) fn dead_zone_rescale(raw: Vec2, zone: f32) -> Vec2 {
    let len = raw.length();
    if len <= zone {
        return Vec2::ZERO;
    }
    let scaled = ((len - zone) / (1.0 - zone)).min(1.0);
    raw / len * scaled
}

/// A resolved deflection's four digital directions, the four bits the mover reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StickBits {
    pub(crate) forward: bool,
    pub(crate) backward: bool,
    pub(crate) strafe_left: bool,
    pub(crate) strafe_right: bool,
}

/// The digital directions of a resolved deflection ([`ANALOG_ON`] on each axis).
pub(crate) fn directions(v: Vec2) -> StickBits {
    StickBits {
        forward: v.y > ANALOG_ON,
        backward: v.y < -ANALOG_ON,
        strafe_left: v.x < -ANALOG_ON,
        strafe_right: v.x > ANALOG_ON,
    }
}

/// This frame's synthetic input, written by the producers and spent by [`apply`].
///
/// A producer **restates** what it holds every frame; nothing here survives a frame on its own, so
/// a producer that stops — a finger lifting, a pad going idle — releases by not restating, exactly
/// as a key's release does.
#[derive(Resource, Default)]
pub(crate) struct Synth {
    /// The commands held down this frame.
    held: Vec<String>,
    /// The commands pressed and released inside this frame: a control with no up state.
    taps: Vec<String>,
    /// This frame's stick deflection, `-1..=1` per axis, y-up.
    analog: Option<Vec2>,
    /// What was held last frame, by the name the table was asked for.
    latched: HashSet<String>,
    /// The VM [`Self::latched`] belongs to. A fresh VM restarts its command table, so a latch
    /// across the swap names a body that is no longer there; the input pass drops its own latches
    /// for the same reason.
    session: Option<u64>,
}

impl Synth {
    /// Hold `command` down this frame.
    pub(crate) fn hold(&mut self, command: impl Into<String>) {
        self.held.push(name(command));
    }

    /// Tap `command`: its press and release in one frame, unless the frame also holds it.
    pub(crate) fn tap(&mut self, command: impl Into<String>) {
        self.taps.push(name(command));
    }

    /// This frame's stick deflection, `-1..=1` per axis, y-up — the producer's dead zone and radius
    /// already applied, since both are its own device's feel.
    pub(crate) fn analog(&mut self, v: Vec2) {
        self.analog = Some(v);
    }
}

/// Commands are matched against the table's upper-case names (`0x563150`).
fn name(command: impl Into<String>) -> String {
    command.into().to_ascii_uppercase()
}

/// Spend the frame's synthetic input: the latch diff, then the taps, then the stick's bits. Runs
/// after the arbiters that fill [`Synth`] and before the pass that dispatches this frame's key
/// edges and reads the held word into the mover and the camera.
pub(crate) fn apply(world: &mut World) {
    world.resource_scope(|world, mut synth: Mut<Synth>| {
        let mut held: HashSet<String> = std::mem::take(&mut synth.held).into_iter().collect();
        let mut taps = std::mem::take(&mut synth.taps);
        let analog = synth.analog.take();

        // A fresh VM's table is not the one the latches named.
        let session = world
            .get_non_send_resource::<benilla_ui::script::UiScript>()
            .map(|s| s.session());
        if session != synth.session {
            synth.session = session;
            synth.latched.clear();
        }

        // The gates: a focused EditBox's keys are its own, and the loading cover takes everything.
        // The pass freezes the bits under both, so a press that ran would leave its bit set with no
        // latch to clear it.
        let typing = world
            .get_resource::<UiKeyboardCapture>()
            .is_some_and(|c| c.typing);
        let covered = world
            .get_resource::<crate::glue::loading_screen::LoadingScreen>()
            .is_some_and(|c| c.covering());
        if typing || covered {
            held.clear();
            taps.clear();
        }

        // The latch diff, the up-halves before the down-halves: a hand-off between two producers
        // leaves the bit set once, not twice with one release missing.
        for command in synth.latched.difference(&held).cloned().collect::<Vec<_>>() {
            synth.latched.remove(&command);
            run(world, &command, false);
        }
        for command in held.difference(&synth.latched).cloned().collect::<Vec<_>>() {
            synth.latched.insert(command.clone());
            run(world, &command, true);
        }
        // A tap of a command the frame holds is that hold's press, not a second one.
        taps.retain(|c| !synth.latched.contains(c));
        for command in taps {
            run(world, &command, true);
            run(world, &command, false);
        }

        // The stick: the four digital directions the mover reads. The knob vector and the engaged
        // flag are the producing device's own (a touch stick's visuals), left as it wrote them.
        if let Some(v) = analog {
            if let Some(mut mv) = world.get_resource_mut::<crate::touch::TouchMove>() {
                let d = directions(v);
                mv.forward = d.forward;
                mv.backward = d.backward;
                mv.strafe_left = d.strafe_left;
                mv.strafe_right = d.strafe_right;
            }
        }
    });
    // The pad's own VM half — its snapshot and this frame's edges — rides this pass's lend: the
    // poll before it filled the snapshot, and `Benilla.gp`'s readers see it in the same frame.
    crate::pad::publish_pad(world);
}

/// One command through the binding executor, with the `World` lent to whatever its body reaches. A
/// name the table does not know runs nothing and is no error: a profile's names are user data.
fn run(world: &mut World, command: &str, down: bool) {
    let ran = crate::ui_host::script::safe_world::lend(world, |script| {
        script.execute_binding(command, down)
    });
    if let Some(Err(e)) = ran {
        warn!("synth({command}): {e}");
    }
}

pub(crate) struct SynthPlugin;

impl Plugin for SynthPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Synth>().add_systems(
            Update,
            apply
                // The press band's last step, as the frame's other press work is: after the
                // arbiters that fill it (the touch layer, the settings panel's inputs) and ahead
                // of the pass whose dispatch runs this frame's key edges.
                .after(crate::touch::TouchInputSet)
                .after(crate::android_keyboard::toggle_keyboard)
                .before(crate::host::bindings::BindingSet)
                .in_set(crate::ui_host::script::UiPress),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use benilla_ui::script::UiScript;

    /// A `runOnUp` command whose halves count themselves, and a plain one-shot.
    const BINDINGS: &str = r#"<Bindings>
        <Binding name="PROBEHOLD" runOnUp="true" header="PROBE">
            if ( keystate == "down" ) then
                PROBE_DOWN = (PROBE_DOWN or 0) + 1;
            else
                PROBE_UP = (PROBE_UP or 0) + 1;
            end
        </Binding>
        <Binding name="PROBEEDGE">PROBE_EDGE = (PROBE_EDGE or 0) + 1</Binding>
    </Bindings>"#;

    fn script() -> UiScript {
        let script = UiScript::new().expect("VM");
        script.register_bindings(&benilla_ui::bindings_xml::parse(BINDINGS).expect("well-formed"));
        script
    }

    fn harness() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        crate::ui_host::script::init_ui_half(&mut app);
        app.init_resource::<Synth>()
            .init_resource::<crate::touch::TouchMove>()
            .add_systems(Update, apply);
        app.insert_non_send_resource(script());
        app
    }

    /// A counter a body left in the VM; `0` when it never ran.
    fn count(app: &App, global: &str) -> i64 {
        app.world()
            .non_send_resource::<UiScript>()
            .eval::<i64>(&format!("return {global} or 0"))
            .expect("eval")
    }

    fn synth(app: &mut App) -> Mut<'_, Synth> {
        app.world_mut().resource_mut::<Synth>()
    }

    /// A held command runs its down-half once, keeps it across frames, and runs its up-half the
    /// frame the producer stops holding it.
    #[test]
    fn a_held_command_runs_its_down_half_once_and_its_up_half_when_let_go() {
        let mut app = harness();
        synth(&mut app).hold("PROBEHOLD");
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 0));
        // Restated every frame, and it is still one press.
        synth(&mut app).hold("probehold");
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 0));
        // Nothing restates it: the release.
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 1));
        app.update();
        assert_eq!(count(&app, "PROBE_UP"), 1, "a release is one up-half");
    }

    /// A tap is both halves inside the frame it was asked for.
    #[test]
    fn a_tap_runs_both_halves_in_one_frame() {
        let mut app = harness();
        synth(&mut app).tap("PROBEHOLD");
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 1));
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 1));
    }

    /// A tap of a command the same frame holds is that hold's press, not a second one.
    #[test]
    fn a_tap_of_a_held_command_does_not_press_twice() {
        let mut app = harness();
        {
            let mut s = synth(&mut app);
            s.hold("PROBEHOLD");
            s.tap("PROBEHOLD");
        }
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 0));
    }

    /// Typing suppresses a press and releases what was held: the bits are frozen under a focused
    /// EditBox, so a press that ran would leave one set with no latch to clear it.
    #[test]
    fn typing_suppresses_a_press_and_releases_what_was_held() {
        let mut app = harness();
        synth(&mut app).hold("PROBEHOLD");
        app.update();
        app.world_mut().resource_mut::<UiKeyboardCapture>().typing = true;
        synth(&mut app).hold("PROBEHOLD");
        synth(&mut app).tap("PROBEEDGE");
        app.update();
        assert_eq!((count(&app, "PROBE_DOWN"), count(&app, "PROBE_UP")), (1, 1));
        assert_eq!(count(&app, "PROBE_EDGE"), 0, "a tap is a press too");
        // Typing over, the producer's restated hold presses again.
        app.world_mut().resource_mut::<UiKeyboardCapture>().typing = false;
        synth(&mut app).hold("PROBEHOLD");
        app.update();
        assert_eq!(count(&app, "PROBE_DOWN"), 2);
    }

    /// The stick's deflection becomes the four digital directions the mover reads, past the axis
    /// threshold; the knob vector stays the producer's own.
    #[test]
    fn the_stick_writes_the_four_digital_bits() {
        let mut app = harness();
        synth(&mut app).analog(Vec2::new(0.8, -0.9));
        app.update();
        let mv = *app.world().resource::<crate::touch::TouchMove>();
        assert!(mv.backward && mv.strafe_right);
        assert!(!mv.forward && !mv.strafe_left);
        // Inside the threshold the axis reads nothing, as a thumb at rest does.
        synth(&mut app).analog(Vec2::new(0.2, 0.2));
        app.update();
        let mv = *app.world().resource::<crate::touch::TouchMove>();
        assert!(!mv.forward && !mv.backward && !mv.strafe_left && !mv.strafe_right);
    }

    /// A name the table does not know runs nothing and is no error, and it still latches so its
    /// release has a latch to drop.
    #[test]
    fn a_command_the_table_does_not_know_is_no_error() {
        let mut app = harness();
        synth(&mut app).hold("NOSUCHCOMMAND");
        synth(&mut app).tap("ALSONOTACOMMAND");
        app.update();
        app.update();
        assert_eq!(count(&app, "PROBE_DOWN"), 0);
    }

    /// The latches die with the VM that made them: a fresh table does not know the command, and the
    /// producer's restated hold presses it there rather than counting as a repeat.
    #[test]
    fn the_latches_die_with_their_vm() {
        let mut app = harness();
        synth(&mut app).hold("PROBEHOLD");
        app.update();
        app.insert_non_send_resource(script());
        synth(&mut app).hold("PROBEHOLD");
        app.update();
        assert_eq!(count(&app, "PROBE_DOWN"), 1, "the new VM's own press");
        assert_eq!(count(&app, "PROBE_UP"), 0, "nothing ran an up-half in it");
    }
}
