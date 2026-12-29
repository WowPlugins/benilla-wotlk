//! Gamepad: the desktop pad as a producer on the command layer ([`crate::synth`]).
//!
//! 3.3.5a has no pad support, as it has no touch support (deviation, like [`crate::touch`]): the
//! left stick drives the same movement bits a thumb's does, and the buttons press the commands a
//! key's press runs, so a rebind or a profile applies to both and the pad never names a key.
//!
//! The right stick is the camera, as the mouse is on the reference: both axes feed the look
//! channel a touch swipe already uses ([`crate::touch::TouchLook`]). It is **not** the keyboard's
//! turn pair — the camera's input word has those bits but they turn the character, and the client
//! has no pitch bit at all (`player::camera`'s `follow_cmd`: "PitchUp and PitchDown are not
//! built"), so a stick on that pair turned the character sideways instead of the camera.
//!
//! # The layers
//!
//! The triggers are modifiers, not actions. Holding LT, RT or both switches the face and d-pad
//! buttons to another layer, so four times the bindings are in reach without letting go of the
//! sticks. A button resolves **once, at its press**: letting go of the trigger before the button
//! still releases the layer's binding, never the base one, and a button a layer does not remap
//! keeps its base binding.
//!
//! # The ring
//!
//! A button given to `radial` opens the **radial menu**: holding it and pointing a stick picks an
//! entry off the ring (the d-pad steps the highlight), and the release runs that entry's command.
//! A quick tap leaves the ring up until the south button picks or the east one cancels. The ring
//! is the command output only — drawing it is a HUD pass.
//!
//! Android has no evdev access for `bevy_gilrs`, so its pad arrives over JNI instead, forwarded by
//! the `GameActivity` subclass the Gradle shell builds ([`crate::android_pad`]); the poll below
//! reads one backend or the other and the mapping past the sample is the same on both.
//!
//! # The profile
//!
//! [`PadProfile`] is the pad's own mapping, read from `$BENILLA_HOME/pad.txt` — 3.3.5a has no pad
//! file, so it lives in the config root and speaks the prefs' own `key value` lines
//! ([`crate::android_prefs`]):
//!
//! ```text
//! stick 0.18                    the left stick's dead zone, a fraction of full travel
//! turn 0.18                     the right stick's
//! trigger 0.35                  the trigger travel that counts as held, for a layer
//! bind south JUMP               a button's command, by its `Bindings.xml` name
//! bind lt south ACTIONBUTTON1   a button's command in a layer (`base`, `lt`, `rt`, `both`)
//! radial start                  the button that opens the ring
//! ```
//!
//! A line the parser does not know is skipped, so an older file degrades per line. The first run
//! writes the whole mapping out ([`PadProfile::to_text`]) rather than leave the player a file name
//! and no file, and [`reload_profile`] re-applies an edit a second later with the game running.

use bevy::input::gamepad::{GamepadAxis, GamepadButton};
use bevy::prelude::*;

use crate::synth::Synth;

/// The file the profile is read from, under `$BENILLA_HOME`.
const FILE_NAME: &str = "pad.txt";

/// How far the aiming stick must lean before the ring's highlight follows it, past the dead zone.
const RADIAL_AIM: f32 = 0.5;

/// Hold time under which the ring button's release is a tap (a ring that stays up) rather than a
/// pick.
const RADIAL_TAP_SECS: f32 = 0.25;

/// The ring's entries, clockwise from the top: every window a desktop player reaches by key, by
/// its label and its `Bindings.xml` command.
const RADIAL_ITEMS: &[(&str, &str)] = &[
    ("Character", "TOGGLECHARACTER0"),
    ("Bags", "OPENALLBAGS"),
    ("Spellbook", "TOGGLESPELLBOOK"),
    ("Talents", "TOGGLETALENTS"),
    ("Quest log", "TOGGLEQUESTLOG"),
    ("Map", "TOGGLEWORLDMAP"),
    ("Social", "TOGGLESOCIAL"),
    ("Chat", "OPENCHAT"),
    ("Reputation", "TOGGLECHARACTER2"),
    ("Skills", "TOGGLECHARACTER1"),
    ("Pet", "TOGGLECHARACTER3"),
    ("Game menu", "TOGGLEGAMEMENU"),
];

pub(crate) struct PadPlugin;

impl Plugin for PadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PadProfile>()
            .init_resource::<PadMapper>()
            .add_systems(
                Startup,
                // The file before the first frame's poll, with the prefs' own load.
                load_profile,
            );
        app.add_systems(
            Update,
            // The file's watcher, then the poll that reads what it changed — one chain, ordered as
            // a unit: after the touch arbiter, which fills the same frame state, and the press
            // band's first step; ahead of the pass that spends what this wrote
            // ([`crate::synth::apply`]).
            (reload_profile, poll_pad)
                .chain()
                .in_set(crate::ui_script::UiPress)
                .after(crate::touch::classify_touches)
                .after(crate::ui_tradeskill::drain_trade_skill)
                .before(crate::synth::apply),
        );
    }
}

/// Which trigger layer a button presses in: the triggers are modifiers, not actions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Layer {
    /// No trigger held.
    #[default]
    Base,
    /// The left trigger held.
    Lt,
    /// The right trigger held.
    Rt,
    /// Both triggers held.
    Both,
}

impl Layer {
    /// The layer the held triggers select.
    fn of(lt: bool, rt: bool) -> Self {
        match (lt, rt) {
            (true, true) => Layer::Both,
            (true, false) => Layer::Lt,
            (false, true) => Layer::Rt,
            (false, false) => Layer::Base,
        }
    }
}

/// One row of the mapping: in `layer`, `button` presses `command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PadRow {
    layer: Layer,
    button: GamepadButton,
    command: String,
}

/// The pad's mapping: both sticks' dead zones, the layer threshold, and what each button presses.
#[derive(Resource, Debug, Clone)]
pub(crate) struct PadProfile {
    /// The left stick's dead zone, a fraction of full travel.
    pub(crate) stick_dead_zone: f32,
    /// The right stick's.
    pub(crate) turn_dead_zone: f32,
    /// The trigger travel that counts as held, for a layer.
    pub(crate) trigger_dead_zone: f32,
    /// Every row, in the file's order; a button with no row in a layer falls back to base.
    pub(crate) rows: Vec<PadRow>,
    /// The button that opens the ring, if the player gives one.
    pub(crate) radial_button: Option<GamepadButton>,
}

impl Default for PadProfile {
    fn default() -> Self {
        let rows = [
            (GamepadButton::South, "JUMP"),
            (GamepadButton::East, "TOGGLESHEATH"),
            (GamepadButton::West, "SITORSTAND"),
            (GamepadButton::North, "TOGGLEAUTORUN"),
            (GamepadButton::Start, "TOGGLEGAMEMENU"),
            (GamepadButton::Select, "TOGGLEBACKPACK"),
        ]
        .into_iter()
        .map(|(button, command)| PadRow {
            layer: Layer::Base,
            button,
            command: command.to_string(),
        })
        .collect();
        Self {
            // A worn stick's tremor: the fraction the touch stick uses.
            stick_dead_zone: 0.18,
            turn_dead_zone: 0.18,
            trigger_dead_zone: 0.35,
            rows,
            // The face and menu buttons are all spoken for, so the ring is the player's to place.
            radial_button: None,
        }
    }
}

impl PadProfile {
    /// Applies one line of the profile: `stick`, `turn`, `trigger`, `bind`, `radial`; anything else
    /// is skipped.
    pub(crate) fn apply_line(&mut self, line: &str) {
        let Some((key, rest)) = line.split_once(' ') else {
            return;
        };
        match key {
            "stick" => {
                if let Ok(v) = rest.trim().parse::<f32>() {
                    self.stick_dead_zone = v.clamp(0.0, 0.9);
                }
            }
            "turn" => {
                if let Ok(v) = rest.trim().parse::<f32>() {
                    self.turn_dead_zone = v.clamp(0.0, 0.9);
                }
            }
            "trigger" => {
                if let Ok(v) = rest.trim().parse::<f32>() {
                    self.trigger_dead_zone = v.clamp(0.05, 0.95);
                }
            }
            "bind" => {
                // `bind <button> <COMMAND>`, or `bind <layer> <button> <COMMAND>`.
                let parts: Vec<&str> = rest.split_whitespace().collect();
                let (layer, button, command) = match *parts.as_slice() {
                    [button, command] => (Layer::Base, button, command),
                    [layer, button, command] => {
                        let Some(layer) = parse_layer(layer) else {
                            return;
                        };
                        (layer, button, command)
                    }
                    _ => return,
                };
                let Some(button) = pad_button(button) else {
                    return;
                };
                // A later line for the same slot replaces it, so a hand edit's last word wins.
                self.rows
                    .retain(|r| !(r.layer == layer && r.button == button));
                self.rows.push(PadRow {
                    layer,
                    button,
                    command: command.to_ascii_uppercase(),
                });
            }
            "radial" => {
                if let Some(button) = pad_button(rest.trim()) {
                    self.radial_button = Some(button);
                }
            }
            _ => {}
        }
    }

    /// The command `button` presses in `layer`: its own row, else the base layer's, as a button a
    /// layer does not remap keeps working.
    fn binding(&self, layer: Layer, button: GamepadButton) -> Option<&str> {
        let find = |l: Layer| {
            self.rows
                .iter()
                .find(|r| r.layer == l && r.button == button)
                .map(|r| r.command.as_str())
        };
        find(layer).or_else(|| (layer != Layer::Base).then(|| find(Layer::Base)).flatten())
    }

    /// The profile as the file's lines, the shape [`Self::apply_line`] reads back: the header a
    /// player needs to edit it, then the numbers, the ring's button, and every row by layer.
    fn to_text(&self) -> String {
        let mut out = String::from(
            "# benilla pad profile: re-read a second after an edit.\n\
             # `stick`/`turn`/`trigger` are fractions of full travel, 0..1.\n\
             # `bind [base|lt|rt|both] <button> <COMMAND>` presses a Bindings.xml command in a\n\
             # layer (the layer is left out for base), and `radial <button>` opens the ring.\n",
        );
        out.push_str(&format!("stick {:.2}\n", self.stick_dead_zone));
        out.push_str(&format!("turn {:.2}\n", self.turn_dead_zone));
        out.push_str(&format!("trigger {:.2}\n", self.trigger_dead_zone));
        match self.radial_button.and_then(button_name) {
            Some(name) => out.push_str(&format!("radial {name}\n")),
            // Left in as the hint it is: removing the `#` gives that button to the ring.
            None => out.push_str("# radial start\n"),
        }
        for layer in [Layer::Base, Layer::Lt, Layer::Rt, Layer::Both] {
            let mut seated = false;
            for row in self.rows.iter().filter(|r| r.layer == layer) {
                let Some(button) = button_name(row.button) else {
                    continue;
                };
                if !seated {
                    out.push('\n');
                    seated = true;
                }
                if layer == Layer::Base {
                    out.push_str(&format!("bind {button} {}\n", row.command));
                } else {
                    out.push_str(&format!(
                        "bind {} {button} {}\n",
                        layer_name(layer),
                        row.command
                    ));
                }
            }
        }
        out
    }
}

/// Rewrites the profile file whole. No `$BENILLA_HOME` (a desktop build run without the config
/// root) is a silent no-op, the same posture [`crate::android_prefs::UiPrefs::save`] takes; a
/// failed write is the volume's problem.
fn save_text(text: &str) {
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(FILE_NAME);
    if let Err(e) = std::fs::write(&path, text) {
        eprintln!("pad: could not write {}: {e}", path.display());
    }
}

/// A layer's name in the profile file.
fn parse_layer(name: &str) -> Option<Layer> {
    Some(match name.to_ascii_lowercase().as_str() {
        "base" => Layer::Base,
        "lt" => Layer::Lt,
        "rt" => Layer::Rt,
        "both" => Layer::Both,
        _ => return None,
    })
}

/// A button's name in the profile file, and the only place the spelling lives: the parser and the
/// file it writes ([`to_text`]) read the same table.
const BUTTON_NAMES: &[(GamepadButton, &str)] = &[
    (GamepadButton::South, "south"),
    (GamepadButton::East, "east"),
    (GamepadButton::West, "west"),
    (GamepadButton::North, "north"),
    (GamepadButton::C, "c"),
    (GamepadButton::Z, "z"),
    (GamepadButton::LeftTrigger, "ltrigger"),
    (GamepadButton::LeftTrigger2, "ltrigger2"),
    (GamepadButton::RightTrigger, "rtrigger"),
    (GamepadButton::RightTrigger2, "rtrigger2"),
    (GamepadButton::Select, "select"),
    (GamepadButton::Start, "start"),
    (GamepadButton::Mode, "mode"),
    (GamepadButton::LeftThumb, "leftthumb"),
    (GamepadButton::RightThumb, "rightthumb"),
    (GamepadButton::DPadUp, "dpadup"),
    (GamepadButton::DPadDown, "dpaddown"),
    (GamepadButton::DPadLeft, "dpadleft"),
    (GamepadButton::DPadRight, "dpadright"),
];

/// A button's name in the profile file.
fn pad_button(name: &str) -> Option<GamepadButton> {
    let name = name.to_ascii_lowercase();
    BUTTON_NAMES
        .iter()
        .find(|(_, n)| *n == name)
        .map(|(button, _)| *button)
}

/// A button as the profile file spells it.
fn button_name(button: GamepadButton) -> Option<&'static str> {
    BUTTON_NAMES
        .iter()
        .find(|(b, _)| *b == button)
        .map(|(_, name)| *name)
}

/// A layer's name in the profile file.
fn layer_name(layer: Layer) -> &'static str {
    match layer {
        Layer::Base => "base",
        Layer::Lt => "lt",
        Layer::Rt => "rt",
        Layer::Both => "both",
    }
}

/// Reads the file once at boot. A missing file leaves the defaults standing and writes them out
/// spelled whole, so the player's first run has something to edit instead of a file name in a
/// comment; a missing mount writes nothing and the pad still works on the defaults.
fn load_profile(mut profile: ResMut<PadProfile>) {
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(FILE_NAME);
    let Ok(text) = std::fs::read_to_string(&path) else {
        save_text(&profile.to_text());
        return;
    };
    for line in text.lines() {
        profile.apply_line(line);
    }
}

/// Watches the file and re-applies it when it changes: a hand edit lands within a second, with the
/// game running — the only feedback loop a pad player has while tuning a dead zone.
fn reload_profile(
    mut profile: ResMut<PadProfile>,
    time: Res<Time>,
    mut wait: Local<f32>,
    mut seen: Local<Option<std::time::SystemTime>>,
) {
    *wait += time.delta_secs();
    if *wait < 1.0 {
        return;
    }
    *wait = 0.0;
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(FILE_NAME);
    let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
        return;
    };
    if *seen == Some(modified) {
        return;
    }
    *seen = Some(modified);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    // From the defaults, so a line the player deleted goes back to what it was instead of
    // lingering from the previous read.
    *profile = PadProfile::default();
    for line in text.lines() {
        profile.apply_line(line);
    }
}

/// One frame of the pad, as a backend reports it: sticks `-1..=1` with `+y` up, triggers `0..=1`,
/// and the buttons whose edges fell inside this frame. The Android backend builds it too, from the
/// state its JNI callbacks write ([`crate::android_pad`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct PadSample {
    pub(crate) left: Vec2,
    pub(crate) right: Vec2,
    pub(crate) lt: f32,
    pub(crate) rt: f32,
    pub(crate) pressed: Vec<GamepadButton>,
    pub(crate) released: Vec<GamepadButton>,
}

/// Camera look travel a fully deflected right stick asks for per second, in the logical pixels
/// [`crate::touch::TouchLook`] counts — the same unit `player::camera` integrates for a swipe and
/// for the mouse, so the speed the reference's `cameraTurnSpeed`/`cameraPitchMoveSpeed` give a
/// mouse is the speed this reaches too.
const LOOK_PX_PER_SEC: f32 = 700.0;

/// What the mapper asks of the command layer this frame.
#[derive(Clone, Debug, Default, PartialEq)]
struct PadFrame {
    /// The commands to hold, each resolved at its button's press.
    held: Vec<String>,
    /// The commands to tap: a press and release inside one frame, and a ring's pick.
    taps: Vec<String>,
    /// The left stick's deflection, dead zone applied, `-1..=1` with `+y` forward.
    analog: Option<Vec2>,
    /// The right stick as camera look, in the logical pixels a swipe would have moved
    /// ([`crate::touch::TouchLook`]'s unit): `+x` turns right, `+y` looks down.
    ///
    /// Why look and not the keyboard's turn/pitch pair: the client's camera word has no pitch bit
    /// at all (`player::camera`'s `follow_cmd`: "PitchUp and PitchDown are not built"), and its
    /// turn bits move the *character*, not the camera — feeding them from a stick alongside a look
    /// session had the two turning each other's work over (the stick read as a sideways run).
    /// One source for the camera, as the reference has for the mouse.
    look: Vec2,
}

/// The ring while it is up.
#[derive(Clone, Debug)]
struct Radial {
    /// The button holding it open (its release picks), or `None` once a tap left it up.
    button: Option<GamepadButton>,
    held_for: f32,
    selected: Option<usize>,
    moved: bool,
}

/// The per-frame mapper: one pad, from the frame a backend reports to the commands it asks for,
/// with the press-time layer resolution and the ring's state carried between frames.
#[derive(Resource, Default)]
pub(crate) struct PadMapper {
    /// The command each held button resolved to at its press, by button.
    latched: Vec<(GamepadButton, String)>,
    radial: Option<Radial>,
}

impl PadMapper {
    /// Advance one frame. `dt` is the frame time in seconds.
    fn poll(&mut self, sample: &PadSample, profile: &PadProfile, dt: f32) -> PadFrame {
        let mut out = PadFrame::default();
        let left = crate::synth::dead_zone_rescale(sample.left, profile.stick_dead_zone);
        if left != Vec2::ZERO {
            out.analog = Some(left);
        }
        let right = crate::synth::dead_zone_rescale(sample.right, profile.turn_dead_zone);

        // The ring owns the sticks and the buttons while it is up; movement keeps working under it,
        // so a player can walk the ring.
        if self.radial.is_some() {
            self.step_radial(left, right, sample, profile, dt, &mut out);
            return out;
        }

        // The right stick is the camera, whole: one frame's worth of mouse travel on both axes.
        // Pushing right turns right; pushing forward looks up (the look channel counts a downward
        // move as positive). See `PadFrame::look` for why this is not the keyboard's turn pair.
        out.look = Vec2::new(right.x, -right.y) * LOOK_PX_PER_SEC * dt;

        // The buttons: resolve at the press, and hold what the press resolved to until the button
        // comes up, so a trigger let go first still releases the layer's binding.
        for button in &sample.released {
            self.latched.retain(|(b, _)| b != button);
        }
        let layer = Layer::of(
            sample.lt >= profile.trigger_dead_zone,
            sample.rt >= profile.trigger_dead_zone,
        );
        for button in &sample.pressed {
            if profile.radial_button == Some(*button) {
                self.radial = Some(Radial {
                    button: Some(*button),
                    held_for: 0.0,
                    selected: None,
                    moved: false,
                });
                // The press that opens the ring is the ring's, not a binding's, and a hold that was
                // running is let go as the ring takes the pad.
                self.latched.clear();
                return out;
            }
            let Some(command) = profile.binding(layer, *button) else {
                continue;
            };
            if sample.released.contains(button) {
                // Pressed and released inside one frame: the hold's down and up halves.
                out.taps.push(command.to_string());
            } else {
                self.latched.push((*button, command.to_string()));
            }
        }
        for (_, command) in &self.latched {
            out.held.push(command.clone());
        }
        out
    }

    /// Advance the ring one frame: the aim, the d-pad's steps, and the pick or the cancel.
    fn step_radial(
        &mut self,
        left: Vec2,
        right: Vec2,
        sample: &PadSample,
        profile: &PadProfile,
        dt: f32,
        out: &mut PadFrame,
    ) {
        let Some(radial) = self.radial.as_mut() else {
            return;
        };
        radial.held_for += dt;
        // Either stick aims the ring: the right one normally, the left when it is the moving one.
        let pointer = if right != Vec2::ZERO { right } else { left };
        if pointer.length() > RADIAL_AIM {
            radial.selected = Some(radial_index(pointer, RADIAL_ITEMS.len()));
            radial.moved = true;
        }
        // The d-pad steps the highlight, for a player who would rather not aim a stick.
        let n = RADIAL_ITEMS.len();
        if sample
            .pressed
            .iter()
            .any(|b| matches!(b, GamepadButton::DPadRight | GamepadButton::DPadDown))
        {
            radial.selected = Some(radial.selected.map_or(0, |s| (s + 1) % n));
        }
        if sample
            .pressed
            .iter()
            .any(|b| matches!(b, GamepadButton::DPadLeft | GamepadButton::DPadUp))
        {
            radial.selected = Some(radial.selected.map_or(n - 1, |s| (s + n - 1) % n));
        }
        let mut pick = None;
        let mut close = false;
        match radial.button {
            Some(button) if sample.released.contains(&button) => {
                if radial.moved || radial.held_for >= RADIAL_TAP_SECS {
                    pick = radial.selected;
                    close = true;
                } else {
                    // A quick tap: the ring stays up until the south button picks or east cancels.
                    radial.button = None;
                }
            }
            None => {
                if sample.pressed.contains(&GamepadButton::South) {
                    pick = radial.selected;
                    close = true;
                } else if sample.pressed.contains(&GamepadButton::East)
                    || sample.pressed.iter().any(|b| Some(*b) == profile.radial_button)
                {
                    close = true;
                }
            }
            _ => {}
        }
        if close {
            self.radial = None;
        }
        if let Some(i) = pick {
            out.taps.push(RADIAL_ITEMS[i].1.to_string());
        }
    }
}

/// Which of `n` equal wedges a direction points into, wedge 0 centred on straight up, clockwise.
fn radial_index(v: Vec2, n: usize) -> usize {
    let n = n.max(1);
    // atan2 of (x, y) is the clockwise angle from +y.
    let mut a = v.x.atan2(v.y);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    let wedge = std::f32::consts::TAU / n as f32;
    (((a + wedge / 2.0) / wedge) as usize) % n
}

/// Publish this frame's pad input to the command layer.
fn poll_pad(
    profile: Res<PadProfile>,
    mut mapper: ResMut<PadMapper>,
    axis: Option<Res<Axis<GamepadAxis>>>,
    buttons: Option<Res<ButtonInput<GamepadButton>>>,
    time: Res<Time>,
    mut synth: ResMut<Synth>,
    mut look: ResMut<crate::touch::TouchLook>,
) {
    // The desktop pair first (it reports nothing off the desktop), then the phone's bridge.
    // Either may report no pad this frame, which keeps the command layer untouched — a pad that
    // is not there asks for nothing.
    let sample =
        desktop_sample(axis.as_deref(), buttons.as_deref()).or_else(crate::android_pad::sample);
    let Some(sample) = sample else {
        return;
    };
    let frame = mapper.poll(&sample, &profile, time.delta_secs());
    if let Some(v) = frame.analog {
        synth.analog(v);
    }
    // The right stick's look joins the same channel a swipe feeds. This pass runs after the touch
    // arbiter that clears the channel each frame and before the pass that spends it, so the write
    // lands on a fresh frame; the finger count says "a look is held", which is what makes the camera
    // engage for it (the right button's channel, as a swipe's would).
    if frame.look != Vec2::ZERO {
        look.delta += frame.look;
        look.active = true;
        look.finger_count += 1;
    }
    for command in frame.held {
        synth.hold(command);
    }
    for command in frame.taps {
        synth.tap(command);
    }
}

/// `gilrs`' resources as one sample: the desktop pad, whichever tools the player has plugged in.
/// `None` when bevy has no gamepad resources at all, which is every Android build — that platform
/// reads [`crate::android_pad`] instead.
#[cfg(not(target_os = "android"))]
fn desktop_sample(
    axis: Option<&Axis<GamepadAxis>>,
    buttons: Option<&ButtonInput<GamepadButton>>,
) -> Option<PadSample> {
    let (axis, buttons) = (axis?, buttons?);
    let read = |a: GamepadAxis| axis.get(a).unwrap_or(0.0);
    Some(PadSample {
        left: Vec2::new(read(GamepadAxis::LeftStickX), read(GamepadAxis::LeftStickY)),
        right: Vec2::new(
            read(GamepadAxis::RightStickX),
            read(GamepadAxis::RightStickY),
        ),
        lt: read(GamepadAxis::LeftZ),
        rt: read(GamepadAxis::RightZ),
        pressed: buttons.get_just_pressed().copied().collect(),
        released: buttons.get_just_released().copied().collect(),
    })
}

/// No `gilrs` on Android (`gilrs-core` has no backend there, and the sandbox cannot open
/// `/dev/input`): the phone's pad arrives over JNI instead.
#[cfg(target_os = "android")]
fn desktop_sample(
    _axis: Option<&Axis<GamepadAxis>>,
    _buttons: Option<&ButtonInput<GamepadButton>>,
) -> Option<PadSample> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PadSample {
        PadSample::default()
    }

    /// A frame a test builds by hand: the edges it names, the sticks and triggers it sets.
    fn poll(mapper: &mut PadMapper, profile: &PadProfile, sample: &PadSample) -> PadFrame {
        mapper.poll(sample, profile, 0.016)
    }

    /// The default profile binds the four faces and the two menu buttons, as the stock keys'
    /// commands do — a new face button must choose its command here rather than be dropped.
    #[test]
    fn the_default_profile_binds_the_face_and_menu_buttons() {
        let profile = PadProfile::default();
        for (button, command) in [
            (GamepadButton::South, "JUMP"),
            (GamepadButton::East, "TOGGLESHEATH"),
            (GamepadButton::West, "SITORSTAND"),
            (GamepadButton::North, "TOGGLEAUTORUN"),
            (GamepadButton::Start, "TOGGLEGAMEMENU"),
            (GamepadButton::Select, "TOGGLEBACKPACK"),
        ] {
            assert_eq!(profile.binding(Layer::Base, button), Some(command));
        }
        assert_eq!(profile.binding(Layer::Base, GamepadButton::DPadUp), None);
        assert_eq!(profile.radial_button, None);
    }

    /// A file's lines override per line: the dead zones, a rebind (last line wins), a command the
    /// file upper-cases, and a line nobody knows.
    #[test]
    fn the_file_overrides_line_by_line() {
        let mut profile = PadProfile::default();
        for line in [
            "stick 0.3",
            "turn 0.25",
            "trigger 0.5",
            "bind south ACTIONBUTTON1",
            "bind south targetnearestenemy",
            "bind dpadup TOGGLEAUTHORMBARPLACEHOLDER",
            "nonsense 1 2 3",
            "bind nosuchbutton JUMP",
            "bind nosuchlayer south JUMP",
        ] {
            profile.apply_line(line);
        }
        assert!((profile.stick_dead_zone - 0.3).abs() < f32::EPSILON);
        assert!((profile.turn_dead_zone - 0.25).abs() < f32::EPSILON);
        assert!((profile.trigger_dead_zone - 0.5).abs() < f32::EPSILON);
        assert_eq!(
            profile.binding(Layer::Base, GamepadButton::South),
            Some("TARGETNEARESTENEMY"),
            "the last line for a button wins, upper-cased"
        );
        assert_eq!(
            profile.binding(Layer::Base, GamepadButton::East),
            Some("TOGGLESHEATH")
        );
        assert_eq!(
            profile.binding(Layer::Base, GamepadButton::DPadUp),
            Some("TOGGLEAUTHORMBARPLACEHOLDER")
        );
    }

    /// A layered bind answers in its own layer only; the other layers and the base layer keep what
    /// they had.
    #[test]
    fn a_layered_bind_leaves_the_other_layers_alone() {
        let mut profile = PadProfile::default();
        profile.apply_line("bind lt west MULTIACTIONBAR1BUTTON3");
        profile.apply_line("radial start");
        assert_eq!(
            profile.binding(Layer::Lt, GamepadButton::West),
            Some("MULTIACTIONBAR1BUTTON3")
        );
        assert_eq!(
            profile.binding(Layer::Base, GamepadButton::West),
            Some("SITORSTAND")
        );
        assert_eq!(
            profile.binding(Layer::Both, GamepadButton::West),
            Some("SITORSTAND"),
            "an unremapped layer falls back to base"
        );
        assert_eq!(profile.radial_button, Some(GamepadButton::Start));
    }

    /// A dead zone outside the sensible range is clamped rather than taken, so a hand edit cannot
    /// leave the stick always-on or always-off.
    #[test]
    fn an_impossible_dead_zone_is_clamped() {
        let mut profile = PadProfile::default();
        profile.apply_line("stick 3");
        profile.apply_line("turn -1");
        profile.apply_line("trigger 9");
        assert!((profile.stick_dead_zone - 0.9).abs() < f32::EPSILON);
        assert_eq!(profile.turn_dead_zone, 0.0);
        assert!((profile.trigger_dead_zone - 0.95).abs() < f32::EPSILON);
    }

    /// The file and the profile speak the same language: what [`PadProfile::to_text`] writes,
    /// [`PadProfile::apply_line`] reads back — layer tags, upper-cased commands and the ring's
    /// button included, and the commented `radial` hint of an unbound ring reads as nothing.
    #[test]
    fn the_profile_round_trips_through_its_text() {
        let mut profile = PadProfile::default();
        for line in [
            "stick 0.25",
            "turn 0.3",
            "trigger 0.4",
            "bind lt west ACTIONBUTTON1",
            "bind both dpadup ACTIONBUTTON2",
            "radial start",
        ] {
            profile.apply_line(line);
        }
        let mut back = PadProfile::default();
        for line in profile.to_text().lines() {
            back.apply_line(line);
        }
        assert_eq!(back.rows, profile.rows);
        assert!((back.stick_dead_zone - 0.25).abs() < f32::EPSILON);
        assert!((back.turn_dead_zone - 0.3).abs() < f32::EPSILON);
        assert!((back.trigger_dead_zone - 0.4).abs() < f32::EPSILON);
        assert_eq!(back.radial_button, Some(GamepadButton::Start));

        let defaults = PadProfile::default();
        let mut back = PadProfile::default();
        for line in defaults.to_text().lines() {
            back.apply_line(line);
        }
        assert_eq!(back.rows, defaults.rows);
        assert_eq!(back.radial_button, None, "the hint is a comment, not a bind");
    }

    /// The triggers select a layer; the ring's wedges run clockwise from the top.
    #[test]
    fn layers_and_wedges_follow_the_pad() {
        assert_eq!(Layer::of(false, false), Layer::Base);
        assert_eq!(Layer::of(true, false), Layer::Lt);
        assert_eq!(Layer::of(false, true), Layer::Rt);
        assert_eq!(Layer::of(true, true), Layer::Both);
        assert_eq!(radial_index(Vec2::new(0.0, 1.0), 4), 0);
        assert_eq!(radial_index(Vec2::new(1.0, 0.0), 4), 1);
        assert_eq!(radial_index(Vec2::new(0.0, -1.0), 4), 2);
        assert_eq!(radial_index(Vec2::new(-1.0, 0.0), 4), 3);
        assert_eq!(radial_index(Vec2::new(-0.1, 1.0), 12), 0);
    }

    /// The left stick reaches the command layer as an analog deflection, dead zone applied; the
    /// right one is the camera, through the look channel on both axes.
    #[test]
    fn the_sticks_move_and_turn() {
        let profile = PadProfile::default();
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.left = Vec2::new(0.0, 0.05);
        s.right = Vec2::new(0.9, 0.0);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.analog, None, "inside the dead zone is no deflection");
        assert!(
            frame.held.is_empty(),
            "the right stick is the camera, not a held turn key"
        );
        assert!(frame.look.x > 0.0, "pushing right looks right");
        assert_eq!(frame.look.y, 0.0, "a level stick looks nowhere up or down");
        s.left = Vec2::new(0.0, 1.0);
        s.right = Vec2::new(0.0, 0.9);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.analog, Some(Vec2::new(0.0, 1.0)));
        // Forward looks up, and the look channel counts a downward move as positive.
        assert!(frame.look.y < 0.0, "the stick's forward push looks up");
        assert_eq!(frame.look.x, 0.0, "a level stick does not turn");
    }

    /// A press resolves in the layer held at that instant and keeps it until the button comes up,
    /// so letting go of the trigger first still releases what the press ran.
    #[test]
    fn a_press_keeps_the_layer_it_resolved_in() {
        let mut profile = PadProfile::default();
        profile.apply_line("bind lt west MULTIACTIONBAR1BUTTON3");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.lt = 0.9;
        s.pressed.push(GamepadButton::West);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec!["MULTIACTIONBAR1BUTTON3".to_string()]);
        s.lt = 0.0;
        s.pressed.clear();
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(
            frame.held,
            vec!["MULTIACTIONBAR1BUTTON3".to_string()],
            "the trigger's release is not the button's"
        );
        s.released.push(GamepadButton::West);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.held.is_empty());
        assert!(frame.taps.is_empty(), "the up-half is the command's own");
    }

    /// A button pressed and released inside one frame is a tap, not a hold that outlives it.
    #[test]
    fn a_one_frame_press_is_a_tap() {
        let profile = PadProfile::default();
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::South);
        s.released.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.taps, vec!["JUMP".to_string()]);
        assert!(frame.held.is_empty());
    }

    /// Holding the ring button and pointing picks the pointed entry when the button comes up, and
    /// the aim is the ring's, not the camera's, while it is up.
    #[test]
    fn holding_the_ring_button_and_pointing_picks_on_release() {
        let mut profile = PadProfile::default();
        profile.apply_line("radial start");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::Start);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.held.is_empty(), "the ring's button presses nothing");
        s.pressed.clear();
        s.right = Vec2::new(1.0, 0.0);
        s.left = Vec2::new(0.0, 1.0);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.analog, Some(Vec2::new(0.0, 1.0)), "movement still runs");
        assert!(frame.held.is_empty(), "the right stick aims, it does not turn");
        s.right = Vec2::ZERO;
        s.left = Vec2::ZERO;
        s.released.push(GamepadButton::Start);
        let frame = poll(&mut mapper, &profile, &s);
        let n = RADIAL_ITEMS.len();
        assert_eq!(frame.taps, vec![RADIAL_ITEMS[n / 4].1.to_string()]);
    }

    /// A tap leaves the ring up: the d-pad steps it and the south button picks, the east one
    /// cancels.
    #[test]
    fn tapping_the_ring_button_leaves_a_ring_the_buttons_finish() {
        let mut profile = PadProfile::default();
        profile.apply_line("radial start");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::Start);
        poll(&mut mapper, &profile, &s);
        s.pressed.clear();
        s.released.push(GamepadButton::Start);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.taps.is_empty(), "a tap opens the ring, it picks nothing");
        s.released.clear();
        s.pressed.push(GamepadButton::DPadRight);
        poll(&mut mapper, &profile, &s);
        s.pressed.clear();
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, Vec::<String>::new(), "a step presses nothing");
        s.pressed.push(GamepadButton::East);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.taps.is_empty(), "east cancels without picking");
        // The ring is down, so the next press is a binding again.
        s.pressed.clear();
        s.released.push(GamepadButton::East);
        s.pressed.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec!["JUMP".to_string()]);
    }

    /// The south button picks the stepped highlight, which is the first entry after one step.
    #[test]
    fn the_confirm_button_opens_the_stepped_entry() {
        let mut profile = PadProfile::default();
        profile.apply_line("radial start");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::Start);
        poll(&mut mapper, &profile, &s);
        s.pressed.clear();
        s.released.push(GamepadButton::Start);
        poll(&mut mapper, &profile, &s);
        s.released.clear();
        s.pressed.push(GamepadButton::DPadRight);
        poll(&mut mapper, &profile, &s);
        s.pressed.clear();
        poll(&mut mapper, &profile, &s);
        s.pressed.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.taps, vec![RADIAL_ITEMS[0].1.to_string()]);
    }
}
