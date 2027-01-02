//! Gamepad: the desktop pad as a producer on the command layer ([`crate::synth`]).
//!
//! 3.3.5a has no pad support, as it has no touch support (deviation, like [`crate::touch`]): the
//! left stick walks the character with the keyboard's own **W/A/S/D** — real key edges, not the
//! movement bits a touch stick writes — so a binding's `Start`/`Stop` body and every reader of the
//! keyboard see the pad, and a rebind carries the stick with it exactly as it carries a key. A
//! button presses either the command
//! a key's press runs — so a rebind or a profile applies to both — or, with `key`/`mouse`, the
//! keyboard key and mouse button a `steamlike` profile injects into the reference client. The
//! second form is the reason the pad can carry a mapping made for the Windows client: those
//! profiles are key-and-mouse maps, and the game's own bindings read them here unchanged.
//!
//! The right stick is the camera, as the mouse is on the reference: both axes feed the look
//! channel a touch swipe already uses ([`crate::touch::TouchLook`]). It is **not** the keyboard's
//! turn pair — the camera's input word has those bits but they turn the character, and the client
//! has no pitch bit at all (`player::camera`'s `follow_cmd`: "PitchUp and PitchDown are not
//! built"), so a stick on that pair turned the character sideways instead of the camera.
//!
//! # The layers
//!
//! Every layer is the player's own: a `switch` row holds one for as long as its button is down,
//! and the most recently activated layer wins — `steamlike`'s rule, where a profile holds a
//! shoulder, a d-pad direction or a trigger to reach a set of bindings. `base` is the fallback and
//! the only name the client makes up; everything else is a name a `switch` row spells, and one no
//! row holds up is simply not in reach.
//!
//! A trigger is a button like any other: its travel past `trigger` is its press and its fall back
//! under that the release, so `switch ltrigger L2层` holds `L2层` while LT is squeezed. That is
//! what makes a phone's pad work — it reports the trigger on an axis (`AXIS_L2`) and often sends no
//! key event at all, so the travel *is* the button's edge there, and a pad that sends both sees one
//! edge because the sample's list is deduplicated.
//!
//! A button resolves **once, at its press**: letting go of the layer's button before the button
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
//! trigger 0.35                  the trigger travel that counts as its press
//! bind south JUMP               a button's command, by its `Bindings.xml` name
//! bind L2层 south ACTIONBUTTON1  a button's command in a layer (`base`, or a name a `switch`
//!                               row holds up)
//! bind L2层 north radial        one of the client's own three actions instead of a command:
//!                               `radial` (the ring), `turn180`, `smart` (see below)
//! key north f1                  a button's keyboard key: the key itself, not a command
//! key north ctrl-3              a chord, held in the order written and let go in reverse
//! mouse west left               a button's mouse click, at the pointer
//! switch dpadup Layer1          hold the button for that layer (a `steamlike` layer switch)
//! switch ltrigger L2层          the same on a trigger: past its travel, up until it comes back
//! switch dpadup Layer1 ctrl-1   the same, with the chord held for as long as the layer is
//! pointer rightthumb            toggle the pad's own pointer: the right stick aims it, south
//!                               clicks left and east right
//! radial start                  the button that opens the ring
//! turn180 start                 the button that half-turns the character
//! smart select                  the button that acts on the scene: nearest npc, corpse or enemy
//! long 0.45 south 9             hold `south` that long to run `9` instead of its own binding
//! long L2层 0.45 south ctrl     the same hold only in the `L2层` layer: a hold belongs to the
//!                               layer the press was made in, and a layer that names none simply
//!                               has none — it never borrows base's
//! long 0.45 east smart          a hold may name any target a `bind` row can, the actions too
//! ```
//!
//! # The pointer
//!
//! With a `pointer` row the pad has a hand of its own: the button toggles it up, the right stick
//! (the camera's, while the pointer is down) aims it, and south and east click at it — the same
//! synthetic mouse the touch layer's taps use ([`crate::touch::vmouse`]), so a world pick, an
//! interface button and an addon's own frame all answer it alike. It is drawn with the game's own
//! cursor art ([`crate::ui_host::cursor`]); the left stick keeps walking while it is up.
//!
//! A line the parser does not know is skipped, so an older file degrades per line. The first run
//! writes the whole mapping out ([`PadProfile::to_text`]) rather than leave the player a file name
//! and no file, and [`reload_profile`] re-applies an edit a second later with the game running.

use bevy::input::gamepad::{
    Gamepad, GamepadAxis, GamepadButton, GamepadConnection, GamepadConnectionEvent,
};
use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
use bevy::input::ButtonState;
use bevy::prelude::*;

use benilla_ui::script::{GamepadView, RadialView, ScriptValue};

use crate::synth::Synth;

/// The file the profile is read from, under `$BENILLA_HOME`.
const FILE_NAME: &str = "pad.txt";

/// How far the aiming stick must lean before the ring's highlight follows it, past the dead zone.
const RADIAL_AIM: f32 = 0.45;

/// Hold time under which the ring button's release is a tap (a ring that stays up) rather than a
/// pick.
const RADIAL_TAP_SECS: f32 = 0.25;

/// The ring's entries, clockwise from the top: every window a desktop player reaches by key, by
/// its label and its `Bindings.xml` command. The labels are the client's own words for those
/// windows — the wheel is read at a glance under a thumb, and a translated name is the one the
/// rest of the interface uses.
pub(crate) const RADIAL_ITEMS: &[(&str, &str)] = &[
    ("角色", "TOGGLECHARACTER0"),
    ("背包", "OPENALLBAGS"),
    ("法术", "TOGGLESPELLBOOK"),
    ("天赋", "TOGGLETALENTS"),
    ("任务", "TOGGLEQUESTLOG"),
    ("地图", "TOGGLEWORLDMAP"),
    ("社交", "TOGGLESOCIAL"),
    ("聊天", "OPENCHAT"),
    ("声望", "TOGGLECHARACTER2"),
    ("技能", "TOGGLECHARACTER1"),
    ("宠物", "TOGGLECHARACTER3"),
    ("菜单", "TOGGLEGAMEMENU"),
];

pub(crate) struct PadPlugin;

impl Plugin for PadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PadProfile>()
            .init_resource::<PadMapper>()
            .init_resource::<PadPointer>()
            .init_resource::<PadConsumed>()
            .init_resource::<PadPresses>()
            .init_resource::<PadUi>()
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
            (reload_profile, ring_exit, poll_pad)
                .chain()
                .in_set(crate::ui_host::script::UiPress)
                .after(crate::touch::classify_touches)
                .after(crate::windows::tradeskill::drain_trade_skill)
                // Behind the settings panel's field, which reads the key messages itself while the
                // panel is up: the pad's synthesized keys are the game's, and must not arrive ahead
                // of the panel's own read.
                .after(crate::android_settings::take_typed)
                .before(crate::synth::apply),
        );
    }
}

/// The layer every button falls back to, and the name the file spells it with.
const BASE_LAYER: &str = "base";

/// What a button does in its layer.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A `Bindings.xml` command, run through the command layer ([`crate::synth`]) — the game's own
    /// bindings, whatever the player has them set to.
    Command(String),
    /// A keyboard key, or a chord: down in the order written at the press, up in reverse at the
    /// release. The keys the game's binding dispatch sees are the keys a keyboard would send.
    Keys(Vec<KeyCode>),
    /// A mouse button, clicked at the pointer.
    Mouse(MouseButton),
    /// The ring ([`crate::ui_radial`]): the press opens it and nothing else of the button's runs.
    /// A `bind` row spells it `radial`, so it answers in any layer and on a hold like any other.
    Radial,
    /// Half a turn on the camera, spent where the speed law lives (one `turn180` row's meaning).
    Turn180,
    /// The scene's own action ([`SMART_ACTION`]): talk to the nearest npc, loot the corpse at hand,
    /// or swing at the nearest enemy. A `bind`/`long` row spells it `smart`.
    Smart,
    /// A layer held for as long as the button is, with a chord held alongside it — `steamlike`'s
    /// `SwitchLayer`/`SwitchLayerAndKey`, the state the layer's own rows are resolved in.
    Held {
        layer: String,
        keys: Vec<KeyCode>,
    },
}

/// The three actions a row names by word rather than by a `Bindings.xml` command: `radial`,
/// `turn180` and `smart`. They are not commands the game has, and spelling one in a `bind` or a
/// `long` row is how a button gets it — in a layer, and on a hold, as any command can be.
fn action_target(name: &str) -> Option<Target> {
    match name.trim().to_ascii_lowercase().as_str() {
        "radial" => Some(Target::Radial),
        "turn180" => Some(Target::Turn180),
        "smart" => Some(Target::Smart),
        _ => None,
    }
}

/// One row of the mapping: in `layer`, `button` does `target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PadRow {
    layer: String,
    button: GamepadButton,
    target: Target,
}

/// One `long` row: holding `button` past `secs` in `layer` runs `target` instead of the button's
/// own binding. A button may hold in more than one layer, as a `bind`/`key` row can: the press
/// resolves its hold in the layer it was pressed in, and no other layer's hold answers it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LongRow {
    /// The layer the hold resolves in; [`BASE_LAYER`] when the row names none.
    layer: String,
    button: GamepadButton,
    /// The hold that turns the press into the long one, in seconds.
    secs: f32,
    target: Target,
}

/// The pad's mapping: both sticks' dead zones, the layer threshold, and what each button does.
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
    /// The button that toggles the pad's own pointer, if the player gives one.
    pub(crate) pointer_button: Option<GamepadButton>,
    /// The button that turns the character around, if the player gives one.
    pub(crate) turn180_button: Option<GamepadButton>,
    /// The button that runs the smart action ([`SMART_ACTION`]): talk to the nearest NPC, loot the
    /// corpse at hand, or swing at the nearest enemy, whichever the scene offers.
    pub(crate) smart_button: Option<GamepadButton>,
    /// The buttons whose hold means something else, by layer and button.
    pub(crate) longs: Vec<LongRow>,
    /// How many times the file has been read: `profileRevision()` in `Benilla.gp` compares it to
    /// notice an edit landed.
    pub(crate) revision: u64,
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
            layer: BASE_LAYER.to_string(),
            button,
            target: Target::Command(command.to_string()),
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
            // And so is the pointer. It used to default to the right stick's click, but that click
            // is a button like any other — a player who maps it to the world map found the pointer
            // coming up instead, with no way to tell why. A `pointer <button>` row is the only way
            // to raise it now; the hint in [`Self::to_text`] shows where the row goes.
            pointer_button: None,
            turn180_button: None,
            smart_button: None,
            longs: Vec::new(),
            // No file read yet; [`load_profile`] counts the first.
            revision: 0,
        }
    }
}


impl PadProfile {
    /// Applies one line of the profile: `stick`, `turn`, `trigger`, `bind`, `key`, `mouse`,
    /// `switch`, `radial`, `pointer`; anything else is skipped.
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
            // `bind <button> <COMMAND>`, or `bind <layer> <button> <COMMAND>`.
            "bind" => {
                let Some((layer, button, tail)) = split_slot(rest) else {
                    return;
                };
                let Some(command) = tail.first() else {
                    return;
                };
                // `radial`, `turn180` and `smart` are the three actions the client adds on top of
                // the game's commands, so a `bind` row can put any of them on any button.
                let target = match action_target(command) {
                    Some(target) => target,
                    None => Target::Command(command.to_ascii_uppercase()),
                };
                self.set(layer, button, target);
            }
            // `key <button> <key|chord>`, or `key <layer> <button> <key|chord>`.
            "key" => {
                let Some((layer, button, tail)) = split_slot(rest) else {
                    return;
                };
                let Some(keys) = parse_chord(&tail.join("-")) else {
                    return;
                };
                if keys.is_empty() {
                    return;
                }
                self.set(layer, button, Target::Keys(keys));
            }
            // `mouse <button> <left|right|middle>`, or with a layer.
            "mouse" => {
                let Some((layer, button, tail)) = split_slot(rest) else {
                    return;
                };
                let Some(target) = mouse_target(&tail.join(" ")) else {
                    return;
                };
                self.set(layer, button, target);
            }
            // `switch <button> <layer>`, or `switch <button> <layer> <chord>`.
            "switch" => {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                let [button, layer, chord @ ..] = parts.as_slice() else {
                    return;
                };
                let Some(button) = pad_button(button) else {
                    return;
                };
                let Some(keys) = parse_chord(&chord.join("-")) else {
                    return;
                };
                // From the base layer, as `steamlike` takes a layer switch: the switch has to be
                // reachable in every layer it is not itself a part of.
                self.set(
                    BASE_LAYER.to_string(),
                    button,
                    Target::Held {
                        layer: (*layer).to_string(),
                        keys,
                    },
                );
            }
            "radial" => {
                if let Some(button) = pad_button(rest.trim()) {
                    self.radial_button = Some(button);
                }
            }
            "pointer" => {
                if let Some(button) = pad_button(rest.trim()) {
                    self.pointer_button = Some(button);
                }
            }
            "turn180" => {
                if let Some(button) = pad_button(rest.trim()) {
                    self.turn180_button = Some(button);
                }
            }
            // `smart <button>`: the one button that asks the scene what to do — see [`SMART_ACTION`].
            "smart" => {
                if let Some(button) = pad_button(rest.trim()) {
                    self.smart_button = Some(button);
                }
            }
            // `long [<layer>] <secs> <button> <COMMAND|key <chord>|mouse <left|right|middle>>`: the
            // hold that means something else, taken on a shorter press by the button's own binding.
            // The layer leads, as it does on `bind`, `key` and `mouse`; left out, the row is base's.
            "long" => {
                let mut parts: Vec<&str> = rest.split_whitespace().collect();
                // A leading token that is not a number names the layer; the hold is always one.
                let layer = match parts.first().map(|token| token.parse::<f32>().is_err()) {
                    Some(true) => parts.remove(0).to_string(),
                    _ => BASE_LAYER.to_string(),
                };
                let [secs, button, tail @ ..] = parts.as_slice() else {
                    return;
                };
                let (Ok(secs), Some(button)) = (secs.parse::<f32>(), pad_button(button)) else {
                    return;
                };
                let Some(target) = long_target(tail) else {
                    return;
                };
                self.longs
                    .retain(|row| !(row.layer.eq_ignore_ascii_case(&layer) && row.button == button));
                self.longs.push(LongRow {
                    layer,
                    button,
                    secs: secs.clamp(0.1, 5.0),
                    target,
                });
            }
            _ => {}
        }
    }

    /// Writes `target` into `(layer, button)`, replacing what was there: a later line for the same
    /// slot wins, so a hand edit's last word is the one that stands.
    fn set(&mut self, layer: String, button: GamepadButton, target: Target) {
        self.rows
            .retain(|r| !(r.layer.eq_ignore_ascii_case(&layer) && r.button == button));
        self.rows.push(PadRow {
            layer,
            button,
            target,
        });
    }

    /// What `button` does with `layers` active, highest priority first and [`BASE_LAYER`] last: the
    /// first layer that remaps the button, as a button a layer does not remap keeps working.
    fn binding(&self, layers: &[String], button: GamepadButton) -> Option<&Target> {
        layers.iter().find_map(|l| {
            self.rows
                .iter()
                .find(|r| r.layer.eq_ignore_ascii_case(l) && r.button == button)
                .map(|r| &r.target)
        })
    }

    /// The layers a press resolves in, highest priority first: the held `switch` rows, the most
    /// recently activated one ahead of the rest, then [`BASE_LAYER`].
    fn layers(&self, held: &[(GamepadButton, String)]) -> Vec<String> {
        let mut out: Vec<String> = held.iter().rev().map(|(_, l)| l.clone()).collect();
        out.push(BASE_LAYER.to_string());
        out
    }

    /// The long press `button` answers in `layers` (highest priority first, [`BASE_LAYER`] last):
    /// the top layer's own row for it, never one inherited from below. A hold is the layer's own
    /// meaning for the button — a layer that names none does not borrow base's, it simply has no
    /// long press, and the button runs its short one on release. Base is not special here: a press
    /// made on the base layer *is* the base layer's, and base's holds answer it.
    fn long_press(&self, layers: &[String], button: GamepadButton) -> Option<&LongRow> {
        let layer = layers.first()?;
        self.longs
            .iter()
            .find(|row| row.layer.eq_ignore_ascii_case(layer) && row.button == button)
    }

    /// Replace a base-layer button's command for the rest of the session
    /// (`Benilla.gp.setBinding`); `None` unbinds it. The file is left as it was — the edit is a
    /// runtime one, and a reload brings the file's row back.
    pub(crate) fn set_binding(&mut self, button: GamepadButton, command: Option<&str>) {
        self.rows
            .retain(|row| !(row.layer == BASE_LAYER && row.button == button));
        if let Some(command) = command {
            self.rows.push(PadRow {
                layer: BASE_LAYER.to_string(),
                button,
                target: Target::Command(command.to_string()),
            });
        }
    }

    /// The profile as the file's lines, the shape [`Self::apply_line`] reads back: the header a
    /// player needs to edit it, then the numbers, the ring's and the pointer's buttons, and every
    /// row by layer.
    fn to_text(&self) -> String {
        let mut out = String::from(
            "# benilla pad profile: re-read a second after an edit.\n\
             # `stick`/`turn`/`trigger` are fractions of full travel, 0..1.\n\
             # `bind [<layer>] <button> <COMMAND>` presses a Bindings.xml command,\n\
             # `key [<layer>] <button> <key|ctrl-3>` a keyboard key or chord, and\n\
             # `mouse [<layer>] <button> <left|right|middle>` a click at the pointer.\n\
             # `switch <button> <layer> [<chord>]` holds a layer while the button is down;\n\
             # `radial <button>` opens the ring and `pointer <button>` the pad's pointer;\n\
             # `turn180 <button>` half-turns the character, and\n\
             # `smart <button>` talks to the nearest npc, loots the corpse at hand, or attacks the\n\
             # nearest enemy, whichever the scene offers, and\n\
             # `long [<layer>] <secs> <button> <COMMAND|key <chord>|mouse <left|right|middle>|radial|turn180|smart>`\n\
             # runs another target when the button is held that long in that layer — never one\n\
             # borrowed from the layer below it.\n",
        );
        out.push_str(&format!("stick {:.2}\n", self.stick_dead_zone));
        out.push_str(&format!("turn {:.2}\n", self.turn_dead_zone));
        out.push_str(&format!("trigger {:.2}\n", self.trigger_dead_zone));
        match self.radial_button.and_then(button_name) {
            Some(name) => out.push_str(&format!("radial {name}\n")),
            // Left in as the hint it is: removing the `#` gives that button to the ring.
            None => out.push_str("# radial start\n"),
        }
        match self.pointer_button.and_then(button_name) {
            Some(name) => out.push_str(&format!("pointer {name}\n")),
            None => out.push_str("# pointer rightthumb\n"),
        }
        if let Some(name) = self.turn180_button.and_then(button_name) {
            out.push_str(&format!("turn180 {name}\n"));
        }
        match self.smart_button.and_then(button_name) {
            Some(name) => out.push_str(&format!("smart {name}\n")),
            None => out.push_str("# smart select\n"),
        }
        for layer in self.layer_names() {
            let mut seated = false;
            for row in self
                .rows
                .iter()
                .filter(|r| r.layer.eq_ignore_ascii_case(&layer))
            {
                let Some(button) = button_name(row.button) else {
                    continue;
                };
                if !seated {
                    out.push('\n');
                    seated = true;
                }
                let slot = if layer.eq_ignore_ascii_case(BASE_LAYER) {
                    button.to_string()
                } else {
                    format!("{layer} {button}")
                };
                match &row.target {
                    Target::Command(command) => {
                        out.push_str(&format!("bind {slot} {command}\n"));
                    }
                    Target::Keys(keys) => {
                        out.push_str(&format!("key {slot} {}\n", chord_text(keys)));
                    }
                    Target::Mouse(button) => {
                        let name = mouse_name(*button);
                        out.push_str(&format!("mouse {slot} {name}\n"));
                    }
                    // A `switch` is a base row by construction, so it prints whole here.
                    Target::Held { layer, keys } => {
                        let chord = chord_text(keys);
                        match chord.is_empty() {
                            true => out.push_str(&format!("switch {button} {layer}\n")),
                            false => out.push_str(&format!("switch {button} {layer} {chord}\n")),
                        }
                    }
                    // The three actions print as the words they are read back by, in any layer.
                    Target::Radial => out.push_str(&format!("bind {slot} radial\n")),
                    Target::Turn180 => out.push_str(&format!("bind {slot} turn180\n")),
                    Target::Smart => out.push_str(&format!("bind {slot} smart\n")),
                }
            }
        }
        for long in &self.longs {
            let Some(button) = button_name(long.button) else {
                continue;
            };
            let target = match &long.target {
                Target::Command(command) => command.clone(),
                Target::Keys(keys) => format!("key {}", chord_text(keys)),
                Target::Mouse(button) => format!("mouse {}", mouse_name(*button)),
                // The three actions, by the word a `bind` row spells them with too.
                Target::Radial => "radial".to_string(),
                Target::Turn180 => "turn180".to_string(),
                Target::Smart => "smart".to_string(),
                Target::Held { .. } => continue,
            };
            // The layer leads when it is not base's, the head the parser reads back.
            let head = if long.layer.eq_ignore_ascii_case(BASE_LAYER) {
                format!("long {:.2}", long.secs)
            } else {
                format!("long {} {:.2}", long.layer, long.secs)
            };
            out.push_str(&format!("{head} {button} {target}\n"));
        }
        out
    }

    /// Every layer the rows name, [`BASE_LAYER`] first and the rest in the order they first
    /// appear: the order the file is written in.
    fn layer_names(&self) -> Vec<String> {
        let mut out = vec![BASE_LAYER.to_string()];
        for row in &self.rows {
            if !out.iter().any(|l| l.eq_ignore_ascii_case(&row.layer)) {
                out.push(row.layer.clone());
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

/// A row's head, `[<layer>] <button>`: the layer it seats in, the button, and the tokens after it.
/// The form is told apart by the button name, so a layer may be called anything — `base`, `lt`,
/// `rt` and `both` are the built-ins, not a closed list.
fn split_slot(rest: &str) -> Option<(String, GamepadButton, Vec<&str>)> {
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if let Some(button) = parts.first().and_then(|name| pad_button(name)) {
        return Some((BASE_LAYER.to_string(), button, parts[1..].to_vec()));
    }
    let button = pad_button(parts.get(1)?)?;
    Some((parts[0].to_string(), button, parts[2..].to_vec()))
}

/// A chord as the file spells it, `ctrl-3` or `shift-f1`: a `-` between keys, split into them in
/// the order written. `""` is the empty chord (a switch with no key).
fn parse_chord(text: &str) -> Option<Vec<KeyCode>> {
    text.split('-')
        .filter(|token| !token.is_empty())
        .map(key_by_name)
        .collect()
}

/// A chord as [`parse_chord`] reads it back.
fn chord_text(keys: &[KeyCode]) -> String {
    keys.iter()
        .map(|k| key_name(*k).unwrap_or("?").to_string())
        .collect::<Vec<_>>()
        .join("-")
}

/// A mouse button a `mouse` row names, as a click target.
fn mouse_target(name: &str) -> Option<Target> {
    let button = match name.trim().to_ascii_lowercase().as_str() {
        "left" => MouseButton::Left,
        "right" => MouseButton::Right,
        "middle" => MouseButton::Middle,
        _ => return None,
    };
    Some(Target::Mouse(button))
}

/// The target a `long` row's tail names, in the spellings `key` and `mouse` take.
fn long_target(tail: &[&str]) -> Option<Target> {
    match tail {
        ["key", rest @ ..] => {
            let keys = parse_chord(&rest.join("-"))?;
            (!keys.is_empty()).then_some(Target::Keys(keys))
        }
        ["mouse", rest @ ..] => mouse_target(&rest.join(" ")),
        [word, ..] => match action_target(word) {
            Some(target) => Some(target),
            None => Some(Target::Command(word.to_ascii_uppercase())),
        },
        [] => None,
    }
}

/// A mouse button as the file spells it.
fn mouse_name(button: MouseButton) -> &'static str {    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        _ => "left",
    }
}

/// The keys a `key`/`switch` row may name, and the only place their spelling lives: the parser and
/// the file it writes ([`to_text`]) read the same table. The names are the client's own for the
/// common keys (`BINDING_NAME`'s `SPACE`, `NUMLOCK`) where it has one, and `a`..`z`/`1`..`9` for the
/// rest, so a hand-typed chord reads like the one a `Bindings.xml` uses.
const KEY_NAMES: &[(KeyCode, &str)] = &[
    (KeyCode::KeyA, "a"),
    (KeyCode::KeyB, "b"),
    (KeyCode::KeyC, "c"),
    (KeyCode::KeyD, "d"),
    (KeyCode::KeyE, "e"),
    (KeyCode::KeyF, "f"),
    (KeyCode::KeyG, "g"),
    (KeyCode::KeyH, "h"),
    (KeyCode::KeyI, "i"),
    (KeyCode::KeyJ, "j"),
    (KeyCode::KeyK, "k"),
    (KeyCode::KeyL, "l"),
    (KeyCode::KeyM, "m"),
    (KeyCode::KeyN, "n"),
    (KeyCode::KeyO, "o"),
    (KeyCode::KeyP, "p"),
    (KeyCode::KeyQ, "q"),
    (KeyCode::KeyR, "r"),
    (KeyCode::KeyS, "s"),
    (KeyCode::KeyT, "t"),
    (KeyCode::KeyU, "u"),
    (KeyCode::KeyV, "v"),
    (KeyCode::KeyW, "w"),
    (KeyCode::KeyX, "x"),
    (KeyCode::KeyY, "y"),
    (KeyCode::KeyZ, "z"),
    (KeyCode::Digit0, "0"),
    (KeyCode::Digit1, "1"),
    (KeyCode::Digit2, "2"),
    (KeyCode::Digit3, "3"),
    (KeyCode::Digit4, "4"),
    (KeyCode::Digit5, "5"),
    (KeyCode::Digit6, "6"),
    (KeyCode::Digit7, "7"),
    (KeyCode::Digit8, "8"),
    (KeyCode::Digit9, "9"),
    (KeyCode::F1, "f1"),
    (KeyCode::F2, "f2"),
    (KeyCode::F3, "f3"),
    (KeyCode::F4, "f4"),
    (KeyCode::F5, "f5"),
    (KeyCode::F6, "f6"),
    (KeyCode::F7, "f7"),
    (KeyCode::F8, "f8"),
    (KeyCode::F9, "f9"),
    (KeyCode::F10, "f10"),
    (KeyCode::F11, "f11"),
    (KeyCode::F12, "f12"),
    (KeyCode::Space, "space"),
    (KeyCode::Enter, "enter"),
    (KeyCode::Tab, "tab"),
    (KeyCode::Escape, "escape"),
    (KeyCode::Backspace, "backspace"),
    (KeyCode::Delete, "delete"),
    (KeyCode::Insert, "insert"),
    (KeyCode::Home, "home"),
    (KeyCode::End, "end"),
    (KeyCode::PageUp, "pageup"),
    (KeyCode::PageDown, "pagedown"),
    (KeyCode::ArrowUp, "up"),
    (KeyCode::ArrowDown, "down"),
    (KeyCode::ArrowLeft, "left"),
    (KeyCode::ArrowRight, "right"),
    (KeyCode::ShiftLeft, "shift"),
    (KeyCode::ControlLeft, "ctrl"),
    (KeyCode::AltLeft, "alt"),
    (KeyCode::Minus, "minus"),
    (KeyCode::Equal, "equal"),
    (KeyCode::BracketLeft, "bracketleft"),
    (KeyCode::BracketRight, "bracketright"),
    (KeyCode::Semicolon, "semicolon"),
    (KeyCode::Quote, "quote"),
    (KeyCode::Backslash, "backslash"),
    (KeyCode::Comma, "comma"),
    (KeyCode::Period, "period"),
    (KeyCode::Slash, "slash"),
    (KeyCode::Backquote, "backquote"),
    (KeyCode::CapsLock, "capslock"),
    (KeyCode::NumLock, "numlock"),
    (KeyCode::ScrollLock, "scrolllock"),
    (KeyCode::PrintScreen, "printscreen"),
    (KeyCode::Pause, "pause"),
    (KeyCode::Numpad0, "num0"),
    (KeyCode::Numpad1, "num1"),
    (KeyCode::Numpad2, "num2"),
    (KeyCode::Numpad3, "num3"),
    (KeyCode::Numpad4, "num4"),
    (KeyCode::Numpad5, "num5"),
    (KeyCode::Numpad6, "num6"),
    (KeyCode::Numpad7, "num7"),
    (KeyCode::Numpad8, "num8"),
    (KeyCode::Numpad9, "num9"),
    (KeyCode::NumpadDivide, "numdivide"),
    (KeyCode::NumpadMultiply, "nummultiply"),
    (KeyCode::NumpadSubtract, "numsubtract"),
    (KeyCode::NumpadAdd, "numadd"),
    (KeyCode::NumpadDecimal, "numdecimal"),
    (KeyCode::NumpadEnter, "numenter"),
];

/// A key as the file spells it.
fn key_by_name(name: &str) -> Option<KeyCode> {
    let name = name.to_ascii_lowercase();
    KEY_NAMES
        .iter()
        .find(|(_, n)| *n == name)
        .map(|(key, _)| *key)
}

/// A key as the profile file spells it.
fn key_name(key: KeyCode) -> Option<&'static str> {
    KEY_NAMES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, name)| *name)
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
pub(crate) fn pad_button(name: &str) -> Option<GamepadButton> {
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
        profile.revision += 1;
        return;
    };
    for line in text.lines() {
        profile.apply_line(line);
    }
    profile.revision += 1;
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
    let revision = profile.revision + 1;
    *profile = PadProfile::default();
    for line in text.lines() {
        profile.apply_line(line);
    }
    profile.revision = revision;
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
    /// What the held buttons do, each resolved at its press.
    held: Vec<Target>,
    /// What goes down and up inside one frame: a button pressed and released between two frames,
    /// and a ring's pick.
    taps: Vec<Target>,
    /// The left stick's deflection, dead zone applied, `-1..=1` with `+y` forward. Spent as the
    /// keyboard's own W/A/S/D edges ([`apply_stick`]), not as the touch stick's movement bits.
    analog: Option<Vec2>,
    /// A press the smart button's ([`SMART_ACTION`]) asked for this frame.
    smart: bool,
    /// A half-turn was asked for this frame (`turn180`, or a `bind`/`long` row naming it).
    turn: bool,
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

/// A press waiting to see whether it becomes a long press: the button's own target runs on the
/// release only if the hold threshold is not reached first.
#[derive(Clone, Debug)]
struct PendingLong {
    button: GamepadButton,
    /// How long it has been down, seconds.
    held: f32,
    /// The hold that makes it the long press.
    secs: f32,
    /// What a shorter press runs, on the release.
    normal: Target,
    /// What a longer one ran already, at the threshold.
    long: Target,
    fired: bool,
}

/// The per-frame mapper: one pad, from the frame a backend reports to the commands it asks for,
/// with the press-time layer resolution and the ring's state carried between frames.
#[derive(Resource, Default)]
pub(crate) struct PadMapper {
    /// What each held button resolved to at its press, by button. A `Held` target's layer sits
    /// here too, so a switch's layer lives exactly as long as its button does.
    latched: Vec<(GamepadButton, Target)>,
    /// The keys the pad holds down this frame, last frame's, in the order the rows wrote them, so
    /// a chord's keys go down in that order and come up in the reverse.
    keys: Vec<KeyCode>,
    /// The direction keys the left stick holds this frame, last frame's. Kept apart from [`Self::
    /// keys`] — the stick restates itself every frame while a row holds what its press resolved to
    /// — and both sets end in the same [`key_edge`] calls.
    stick_keys: Vec<KeyCode>,
    radial: Option<Radial>,
    /// The touch layer's pick of the wheel ([`Self::radial_touch_pick`]): the wedge index to run
    /// when the next poll comes around, `None` when nothing is owed. Spent where the command
    /// layer lives, so a touch pick runs the same path a stick pick does.
    touch_pick: Option<usize>,
    /// The buttons an add-on owns this frame (`Benilla.gp.consume`): their presses resolve to
    /// nothing, and a hold already running is let go as the add-on takes them.
    consumed: std::collections::HashSet<GamepadButton>,
    /// The presses still deciding whether they are long ones.
    pending: Vec<PendingLong>,
    /// Whether each trigger (`lt`, `rt`) was past its dead zone last frame, so its travel's
    /// crossing is the button edge [`Self::poll`] hands the rows.
    triggers: [bool; 2],
}

impl PadMapper {
    /// Let go of everything held: something else took the pad (the ring, the pointer), and the
    /// holds a button was standing for are over.
    ///
    /// A held `switch` is not one of them: it is the layer the player put themselves in by pressing
    /// that button, not a binding the pad is running, and taking the pad away must not drop the
    /// player back to `base` while their finger is still on the switch.
    fn let_go(&mut self) {
        self.latched.retain(|(_, target)| matches!(target, Target::Held { .. }));
        self.radial = None;
        self.pending.clear();
    }

    /// The layers a press resolves in this frame, highest priority first: the held `switch` rows,
    /// then [`BASE_LAYER`]. `Benilla.gp`'s `layer()` answers the first and `bindings()` resolves
    /// every button against the list.
    fn layer_stack(&self, profile: &PadProfile) -> Vec<String> {
        let held: Vec<(GamepadButton, String)> = self
            .latched
            .iter()
            .filter_map(|(b, t)| match t {
                Target::Held { layer, .. } => Some((*b, layer.clone())),
                _ => None,
            })
            .collect();
        profile.layers(&held)
    }

    /// The ring's highlight while it is up, for `Benilla.gp`'s `radial()` and the wheel's paint
    /// ([`crate::ui_radial`]).
    pub(crate) fn radial_state(&self) -> Option<Option<usize>> {
        self.radial.as_ref().map(|r| r.selected)
    }

    /// Drops the ring without picking anything: the keyboard's Escape, which a player reaches for
    /// when a wheel is in the way and they would rather not choose from it.
    pub(crate) fn cancel_radial(&mut self) {
        self.radial = None;
    }

    /// The touch layer aims the ring: `dir` is the finger's offset from the wheel's centre in the
    /// pad's own y-up convention, and the highlight follows it with the stick aim's hysteresis.
    /// A thumb resting near a wedge boundary holds the highlight still, as on the stick.
    pub(crate) fn radial_touch_aim(&mut self, dir: Vec2) {
        if let Some(radial) = self.radial.as_mut() {
            radial.selected = Some(radial_aim(dir, RADIAL_ITEMS.len(), radial.selected));
            radial.moved = true;
        }
    }

    /// The touch layer's tap on the wheel: the wedge the finger last aimed at is picked, spent by
    /// the next [`Self::poll`] where the command layer lives. A finger that never aimed (a tap on
    /// the hub) closes the wheel without a command, as a pick of nothing.
    pub(crate) fn radial_touch_pick(&mut self) {
        if let Some(radial) = self.radial.take() {
            self.touch_pick = radial.selected;
        }
    }

    /// The touch layer's lift outside the wheel: the finger's own exit, exactly [`Self::
    /// cancel_radial`].
    pub(crate) fn radial_touch_cancel(&mut self) {
        self.cancel_radial();
    }

    /// Advance one frame. `dt` is the frame time in seconds.
    fn poll(&mut self, sample: &PadSample, profile: &PadProfile, dt: f32) -> PadFrame {
        // A trigger's press is its travel: a pad that reports the trigger on an axis alone — the
        // Android sampler folds `AXIS_L2` into `lt` and need not send the button at all — would
        // otherwise latch no `switch ltrigger <layer>` row, while the same row on a shoulder button
        // held and released as expected. Crossing the dead zone is the press, falling back under it
        // the release, so holding a trigger holds a layer exactly as a shoulder button does, and a
        // pad that sends the key edge too sees one edge: the list is the sample's, deduplicated.
        let mut sample = sample.clone();
        for (side, button, travel) in [
            (0usize, GamepadButton::LeftTrigger, sample.lt),
            (1, GamepadButton::RightTrigger, sample.rt),
        ] {
            let engaged = travel >= profile.trigger_dead_zone;
            if engaged != self.triggers[side] {
                self.triggers[side] = engaged;
                let edges = if engaged {
                    &mut sample.pressed
                } else {
                    &mut sample.released
                };
                if !edges.contains(&button) {
                    // At the front: the trigger was already squeezed when the frame's other
                    // presses happened, so its layer is in force for them.
                    edges.insert(0, button);
                }
            }
        }
        let sample = &sample;
        let mut out = PadFrame::default();
        let left = crate::synth::dead_zone_rescale(sample.left, profile.stick_dead_zone);
        if left != Vec2::ZERO {
            out.analog = Some(left);
        }
        let right = crate::synth::dead_zone_rescale(sample.right, profile.turn_dead_zone);

        // The ring owns the sticks and the buttons while it is up; movement keeps working under it,
        // so a player can walk the ring.
        // The touch layer's pick spends here, before the wheel's own frame: it closed the ring by
        // taking it, and its command runs in this frame's taps, exactly a stick pick's.
        if let Some(i) = self.touch_pick.take() {
            out.taps
                .push(Target::Command(RADIAL_ITEMS[i].1.to_string()));
        }
        if self.radial.is_some() {
            self.step_radial(left, sample, profile, dt, &mut out);
            return out;
        }

        // The right stick is the camera, whole: one frame's worth of mouse travel on both axes.
        // Pushing right turns right; pushing forward looks up (the look channel counts a downward
        // move as positive). See `PadFrame::look` for why this is not the keyboard's turn pair.
        out.look = Vec2::new(right.x, -right.y) * LOOK_PX_PER_SEC * dt;

        // The buttons: resolve at the press, and hold what the press resolved to until the button
        // comes up, so a trigger let go first still releases the layer's binding.
        for button in &self.consumed {
            self.latched.retain(|(b, _)| b != button);
        }
        // An add-on taking a button also takes the press still deciding whether it is a long one.
        let consumed = &self.consumed;
        self.pending.retain(|p| !consumed.contains(&p.button));
        for button in &sample.released {
            self.latched.retain(|(b, _)| b != button);
        }
        // The long presses: a hold that reaches its threshold fires its own target once, and a
        // release before it runs the button's own binding instead.
        let mut fired_long = Vec::new();
        for p in &mut self.pending {
            p.held += dt;
            if !p.fired && p.held >= p.secs {
                fired_long.push(p.long.clone());
                p.fired = true;
            }
        }
        // A hold may name any of the three actions, exactly as a short press can; each is spent
        // here rather than in the taps, where a target means "a command to run".
        for target in fired_long {
            match target {
                Target::Turn180 => out.turn = true,
                Target::Smart => out.smart = true,
                Target::Radial => {
                    self.radial = Some(Radial {
                        button: None,
                        held_for: 0.0,
                        selected: None,
                        moved: false,
                    });
                    self.pending.clear();
                }
                target => out.taps.push(target),
            }
        }
        self.pending.retain(|p| {
            if sample.released.contains(&p.button) {
                if !p.fired {
                    out.taps.push(p.normal.clone());
                }
                false
            } else {
                true
            }
        });
        for button in &sample.pressed {
            // The add-on owns this button: its press is the add-on's to read from the events, and
            // the pad runs none of its bindings.
            if self.consumed.contains(button) {
                continue;
            }
            if profile.radial_button == Some(*button) {
                self.radial = Some(Radial {
                    button: Some(*button),
                    held_for: 0.0,
                    selected: None,
                    moved: false,
                });
                // The press that opens the ring is the ring's, not a binding's, and a hold still
                // waiting for its threshold is let go — but a held `switch` is not: the ring's
                // picks run in the layer the player is holding.
                self.pending.clear();
                return out;
            }
            // The smart action is the press's whole meaning: nothing of the button's own rows runs,
            // and a hold still waiting for its threshold is let go, exactly as the ring's press
            // does it. The held layers stay: a `switch` under the press is the layer it acts in.
            if profile.smart_button == Some(*button) {
                out.smart = true;
                self.pending.clear();
                continue;
            }
            // The layer stack is read fresh per press, so a switch pressed earlier in this frame
            // is already in force for a button pressed after it.
            let held: Vec<(GamepadButton, String)> = self
                .latched
                .iter()
                .filter_map(|(b, t)| match t {
                    Target::Held { layer, .. } => Some((*b, layer.clone())),
                    _ => None,
                })
                .collect();
            let layers = profile.layers(&held);
            let Some(target) = profile.binding(&layers, *button) else {
                continue;
            };
            // A switch's own layer is not a press: its target is the layer, and the layer is held
            // by the latch like any other target. A mouse row is a click, though — down and up in
            // the frame it was pressed, as the reference's mouse button click is.
            let target = target.clone();
            // A `long` row holds the button's own binding until the hold is decided: the release
            // runs it, unless the threshold fires the long target first. The hold is the layer's
            // own — a layer that names none has no hold, and never borrows base's.
            if let Some(long) = profile.long_press(&layers, *button) {
                self.pending.push(PendingLong {
                    button: *button,
                    held: 0.0,
                    secs: long.secs,
                    normal: target,
                    long: long.target.clone(),
                    fired: false,
                });
                continue;
            }
            // The three actions the client adds on top of the game's commands, whether a row names
            // them or a whole-file directive does: each is the press's whole meaning, so none of
            // them outlives the frame as a held target.
            match target {
                Target::Radial => {
                    // The ring takes the sticks and the buttons, not the player's holds: a `switch`
                    // still held is the layer the ring's picks run in, and clearing the latches
                    // here dropped it to `base` the moment the ring opened.
                    self.radial = Some(Radial {
                        button: Some(*button),
                        held_for: 0.0,
                        selected: None,
                        moved: false,
                    });
                    self.pending.clear();
                    return out;
                }
                // A half-turn leaves the holds running: it moves the camera, not the pad.
                Target::Turn180 => {
                    out.turn = true;
                    continue;
                }
                // The smart action leaves the holds alone: it presses a verb, it does not take the
                // pad. Clearing the latches here dropped a held `switch` with it, so a player
                // holding L2 while pressing the smart button fell back to `base` mid-hold and the
                // next press of the same button resolved in the wrong layer.
                Target::Smart => {
                    out.smart = true;
                    continue;
                }
                _ => {}
            }
            match target {
                Target::Mouse(_) => out.taps.push(target),
                _ if sample.released.contains(button) => match target {
                    // A switch with a chord, pressed and let go inside one frame: the chord's own
                    // press and release, not a layer that outlives it.
                    Target::Held { keys, .. } if !keys.is_empty() => {
                        out.taps.push(Target::Keys(keys));
                    }
                    Target::Held { .. } => {}
                    other => out.taps.push(other),
                },
                _ => self.latched.push((*button, target)),
            }
        }
        for (_, target) in &self.latched {
            match target {
                // A switch's chord is a key hold like any other; a switch of its own is nothing
                // but the layer it already is.
                Target::Held { keys, .. } if keys.is_empty() => {}
                Target::Held { keys, .. } => out.held.push(Target::Keys(keys.clone())),
                // The three actions are spent at the press, never held.
                Target::Radial | Target::Turn180 | Target::Smart => {}
                other => out.held.push(other.clone()),
            }
        }
        out
    }

    /// Advance the ring one frame: the aim, the d-pad's steps, and the pick or the cancel.
    fn step_radial(
        &mut self,
        left: Vec2,
        sample: &PadSample,
        profile: &PadProfile,
        dt: f32,
        out: &mut PadFrame,
    ) {
        let Some(radial) = self.radial.as_mut() else {
            return;
        };
        // The character stands still while the ring is up: the left stick is aiming the wheel, and
        // a ring that also walked the player crossed the camp one press at a time. This frame's
        // movement is dropped here rather than never read, so the stick resumes the moment the
        // ring closes (the same sample carries the release).
        out.analog = None;
        radial.held_for += dt;
        // Only the left stick aims the ring. The right one is the camera, and a wheel that also
        // answered it swung its highlight every time the player glanced around — the ring is read
        // while the world keeps moving, so the hand that turns the camera must not steer the pick.
        if left.length() > RADIAL_AIM {
            radial.selected = Some(radial_aim(left, RADIAL_ITEMS.len(), radial.selected));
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
            out.taps
                .push(Target::Command(RADIAL_ITEMS[i].1.to_string()));
        }
    }
}

/// Which logical key exits the ring: the desktop's Escape, and — its Android stand-in — the
/// phone's back key, which winit maps to `BrowserBack` with no physical key code.
fn is_ring_exit(key: &Key) -> bool {
    matches!(
        key,
        Key::Escape | Key::BrowserBack
    )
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

/// How far past a wedge's own edge the stick must go before the highlight leaves it, radians.
/// A wedge is 30° of the ring with twelve entries, so eight degrees of slack still lets a player
/// reach the neighbour, and holds the highlight still while a thumb rests near a boundary.
const RADIAL_HYSTERESIS: f32 = 0.14;

/// [`radial_index`], but keeping the wedge already under the highlight until the stick is
/// `RADIAL_HYSTERESIS` outside it — the difference between a wheel that snaps and one whose
/// highlight flickers between two entries while the thumb sits on their border.
fn radial_aim(v: Vec2, n: usize, current: Option<usize>) -> usize {
    let n = n.max(1);
    let Some(prev) = current.filter(|&p| p < n) else {
        return radial_index(v, n);
    };
    let wedge = std::f32::consts::TAU / n as f32;
    let mut a = v.x.atan2(v.y);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    // The held wedge's centre, and how far the stick is from it the short way round.
    let centre = (prev as f32 + 0.5) * wedge;
    let mut delta = (a - centre).abs();
    if delta > std::f32::consts::TAU - delta {
        delta = std::f32::consts::TAU - delta;
    }
    if delta <= wedge / 2.0 + RADIAL_HYSTERESIS {
        return prev;
    }
    radial_index(v, n)
}

/// How far a stick or a trigger must move between frames before `GAMEPAD_STICK`/`GAMEPAD_TRIGGER`
/// fires again: a worn stick's jitter would otherwise raise one event a frame.
const AXIS_EVENT_DELTA: f32 = 0.05;

/// One frame's snapshot and the edges it moved past, waiting for [`publish_pad_ui`].
type PadOutgoing = (GamepadView, Vec<(&'static str, Vec<ScriptValue>)>);

/// The buttons an add-on owns (`Benilla.gp.consume`): the pad runs none of their bindings while
/// they are here, and their `GAMEPAD_BUTTON_*` events still fire, so the add-on can act on them.
#[derive(Resource, Default)]
pub(crate) struct PadConsumed(std::collections::HashSet<GamepadButton>);

impl PadConsumed {
    /// Give the button to the add-on (`true`) or back to the pad (`false`).
    pub(crate) fn set(&mut self, button: GamepadButton, on: bool) {
        if on {
            self.0.insert(button);
        } else {
            self.0.remove(&button);
        }
    }
}

/// The taps `Benilla.gp.press` queued: the next poll replays each as a press edge, so a synthetic
/// press resolves through the same layer stack and bindings a player's does.
#[derive(Resource, Default)]
pub(crate) struct PadPresses(pub(crate) Vec<GamepadButton>);

/// The pad's write-side resources, one `SystemParam`: the poll already sits at bevy's sixteen-arg
/// limit, and these two travel together.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct PadWrites<'w> {
    consumed: Res<'w, PadConsumed>,
    presses: ResMut<'w, PadPresses>,
}

/// The pad as `Benilla.gp` sees it: the last snapshot pushed to the VM, the buttons down and the
/// desktop pad's name, so the host raises one `GAMEPAD_*` event per edge rather than per frame.
#[derive(Resource, Default)]
pub(crate) struct PadUi {
    last: GamepadView,
    /// Every button down now, by its profile name; copied into each snapshot.
    down: Vec<&'static str>,
    /// The desktop pad's name from its connection event; the phone's bridge names nothing.
    device: Option<String>,
    /// The profile file's path, read once: it follows `BENILLA_HOME`, which does not move.
    profile: Option<Option<String>>,
    /// This frame's snapshot and edges, pushed by [`publish_pad_ui`] once the poll is done.
    outgoing: Option<PadOutgoing>,
    /// A turn-around was asked for this frame (`turn180 <button>`): [`publish_pad`] spends it as
    /// one 180° step on the camera's yaw, where the speed law is known.
    turn: bool,
    /// The smart action was asked for this frame (`smart <button>`): [`publish_pad`] runs it as
    /// [`SMART_ACTION`], a script of the reference's own verbs — the selection decides what a
    /// right-click would do, and an empty selection picks the nearest thing to do it to.
    smart: bool,
}

impl PadUi {
    /// The layer the pad is standing in — the top of the stack the last poll resolved — for the
    /// HUD pill ([`crate::android_hud`]); `None` with no pad, where the pill shows no layer.
    pub(crate) fn layer(&self) -> Option<&str> {
        self.last.connected.then_some(self.last.layer.as_str())
    }
}

/// What a row's target is called in `bindings()`: the command's own name, its chord, or the
/// `mouse:`/`layer:` prefix for the two targets that are not a command.
fn target_text(target: &Target) -> String {
    match target {
        Target::Command(command) => command.clone(),
        Target::Keys(keys) => chord_text(keys),
        Target::Mouse(button) => format!("mouse:{}", mouse_name(*button)),
        Target::Radial => "radial".to_string(),
        Target::Turn180 => "turn180".to_string(),
        Target::Smart => "smart".to_string(),
        Target::Held { layer, .. } => format!("layer:{layer}"),
    }
}

/// The profile file's path, `$BENILLA_HOME/pad.txt`; `None` with no config root.
fn profile_path() -> Option<String> {
    std::env::var("BENILLA_HOME")
        .ok()
        .map(|dir| {
            std::path::Path::new(&dir)
                .join(FILE_NAME)
                .to_string_lossy()
                .into_owned()
        })
}

/// This frame's snapshot and the edges it moved past: a connection, a button, a stick past
/// [`AXIS_EVENT_DELTA`], a trigger, the resolved layer, the ring's state. The host's
/// [`publish_pad_ui`] hands them to the VM, which is why this pass holds no Lua state.
fn snapshot_pad(
    profile: &PadProfile,
    mapper: &PadMapper,
    sample: Option<&PadSample>,
    ui: &mut PadUi,
) -> PadOutgoing {
    // The buttons down: the sample's edges, or none once the pad is gone.
    match sample {
        Some(s) => {
            for button in &s.released {
                if let Some(name) = button_name(*button) {
                    ui.down.retain(|d| *d != name);
                }
            }
            for button in &s.pressed {
                if let Some(name) = button_name(*button) {
                    if !ui.down.contains(&name) {
                        ui.down.push(name);
                    }
                }
            }
        }
        None => ui.down.clear(),
    }
    let (left, right, raw_left, raw_right, lt, rt) = match sample {
        Some(s) => (
            crate::synth::dead_zone_rescale(s.left, profile.stick_dead_zone),
            crate::synth::dead_zone_rescale(s.right, profile.turn_dead_zone),
            s.left,
            s.right,
            s.lt,
            s.rt,
        ),
        None => (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO, Vec2::ZERO, 0.0, 0.0),
    };
    let stack = mapper.layer_stack(profile);
    let layer = stack.first().cloned().unwrap_or_else(|| BASE_LAYER.to_string());
    let bindings = BUTTON_NAMES
        .iter()
        .filter_map(|(button, name)| {
            profile
                .binding(&stack, *button)
                .map(|target| (*name, target_text(target)))
        })
        .collect();
    let profile_file = ui.profile.get_or_insert_with(profile_path).clone();
    let view = GamepadView {
        connected: sample.is_some(),
        device: ui.device.clone(),
        down: ui.down.clone(),
        left: (left.x, left.y),
        right: (right.x, right.y),
        raw_left: (raw_left.x, raw_left.y),
        raw_right: (raw_right.x, raw_right.y),
        lt,
        rt,
        layer,
        bindings,
        profile: profile_file,
        revision: profile.revision,
        radial: mapper.radial_state().map(|selected| RadialView {
            selected,
            count: RADIAL_ITEMS.len(),
        }),
    };
    // The edges, one event each, where the value actually moved.
    let edges = pad_edges(&ui.last, &view);
    ui.last = view.clone();
    (view, edges)
}

/// The `GAMEPAD_*` edges between two snapshots: one event where a value moved, quiet where it did
/// not, so a stick held still raises nothing.
fn pad_edges(prev: &GamepadView, view: &GamepadView) -> Vec<(&'static str, Vec<ScriptValue>)> {
    let mut out = Vec::new();
    if view.connected != prev.connected {
        if view.connected {
            out.push((
                "GAMEPAD_CONNECTED",
                vec![match &view.device {
                    Some(name) => ScriptValue::Str(name.clone()),
                    None => ScriptValue::Nil,
                }],
            ));
        } else {
            out.push(("GAMEPAD_DISCONNECTED", vec![]));
        }
    }
    for name in &view.down {
        if !prev.down.contains(name) {
            out.push((
                "GAMEPAD_BUTTON_DOWN",
                vec![ScriptValue::Str((*name).to_string())],
            ));
        }
    }
    for name in &prev.down {
        if !view.down.contains(name) {
            out.push((
                "GAMEPAD_BUTTON_UP",
                vec![ScriptValue::Str((*name).to_string())],
            ));
        }
    }
    for (axis, now, before) in [
        ("left", view.left, prev.left),
        ("right", view.right, prev.right),
    ] {
        if (now.0 - before.0).abs() > AXIS_EVENT_DELTA || (now.1 - before.1).abs() > AXIS_EVENT_DELTA
        {
            out.push((
                "GAMEPAD_STICK",
                vec![
                    ScriptValue::Str(axis.to_string()),
                    ScriptValue::Number(f64::from(now.0)),
                    ScriptValue::Number(f64::from(now.1)),
                ],
            ));
        }
    }
    for (name, now, before) in [("lt", view.lt, prev.lt), ("rt", view.rt, prev.rt)] {
        if (now - before).abs() > AXIS_EVENT_DELTA {
            out.push((
                "GAMEPAD_TRIGGER",
                vec![
                    ScriptValue::Str(name.to_string()),
                    ScriptValue::Number(f64::from(now)),
                ],
            ));
        }
    }
    if view.layer != prev.layer {
        out.push((
            "GAMEPAD_LAYER_CHANGED",
            vec![ScriptValue::Str(view.layer.clone())],
        ));
    }
    match (&prev.radial, &view.radial) {
        (None, Some(r)) => out.push((
            "GAMEPAD_RADIAL_OPEN",
            vec![ScriptValue::Int(r.count as i64)],
        )),
        (Some(_), None) => out.push((
            "GAMEPAD_RADIAL_CLOSE",
            vec![match prev.radial.and_then(|r| r.selected) {
                Some(i) => ScriptValue::Int(i as i64 + 1),
                None => ScriptValue::Nil,
            }],
        )),
        (Some(p), Some(r)) if p.selected != r.selected => out.push((
            "GAMEPAD_RADIAL_SELECT",
            vec![
                match r.selected {
                    Some(i) => ScriptValue::Int(i as i64 + 1),
                    None => ScriptValue::Nil,
                },
                match r.selected {
                    Some(i) => ScriptValue::Str(RADIAL_ITEMS[i].0.to_string()),
                    None => ScriptValue::Nil,
                },
            ],
        )),
        _ => {}
    }
    out
}

/// The ring's keyboard exits: the desktop's Escape, and — its Android stand-in — the phone's
/// back key, whose press arrives as a key event with no physical key code and the logical key
/// `BrowserBack` (winit's Android mapping). One system of their own, ahead of [`poll_pad`]:
/// a message's reader and writer cannot share one system, and the poll already writes the key
/// edges its `key` rows ask for.
///
/// Nothing else consumes a back press, so cancelling the wheel is the whole of what it does
/// here; on the desktop the ESC ladder runs its own course on the same press, as it always did.
fn ring_exit(
    mapper: Option<ResMut<PadMapper>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut key_back: MessageReader<KeyboardInput>,
) {
    let Some(mut mapper) = mapper else {
        return;
    };
    // The wheel owns the screen only while it stands; the read below spends its cursor either
    // way, so an early return would strand the first frames' presses unread — read, then gate.
    let back = key_back
        .read()
        .any(|ev| ev.state == ButtonState::Pressed && is_ring_exit(&ev.logical_key));
    if mapper.radial_state().is_none() {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) || back {
        mapper.cancel_radial();
    }
}

/// Publish this frame's pad input: the command layer's holds and taps, the keyboard edges a
/// `key` row asks for, and the mouse clicks a `mouse` row or the pad's own pointer asks for.
#[allow(clippy::too_many_arguments)]
fn poll_pad(
    profile: Res<PadProfile>,
    mut mapper: ResMut<PadMapper>,
    mut pointer: ResMut<PadPointer>,
    mut ui: ResMut<PadUi>,
    axis: Option<Res<Axis<GamepadAxis>>>,
    buttons: Option<Res<ButtonInput<GamepadButton>>>,
    gamepads: Query<Entity, With<Gamepad>>,
    mut connections: MessageReader<GamepadConnectionEvent>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    time: Res<Time>,
    mut synth: ResMut<Synth>,
    mut look: ResMut<crate::touch::TouchLook>,
    mut vm: ResMut<crate::touch::vmouse::VirtualMouse>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut key_events: MessageWriter<KeyboardInput>,
    mut writes: PadWrites,
) {
    // The desktop pad names itself once, at its connection; the phone's bridge has no name.
    for event in connections.read() {
        match &event.connection {
            GamepadConnection::Connected { name, .. } => ui.device = Some(name.clone()),
            GamepadConnection::Disconnected => ui.device = None,
        }
    }
    // The desktop pair when Bevy has a pad entity, else the phone's bridge: the axis resources
    // exist on every desktop whether or not a pad is plugged in, so the entity is what says "a
    // pad". Either may report none, which keeps the command layer untouched — a pad that is not
    // there asks for nothing.
    let sample = if gamepads.is_empty() {
        crate::android_pad::sample()
    } else {
        desktop_sample(axis.as_deref(), buttons.as_deref())
    };
    let Some(mut sample) = sample else {
        // No pad this frame — unplugged, or the phone's bridge reporting nothing: the stick's keys
        // are let go exactly as a centred stick's are, so a pad torn out mid-run does not leave
        // the character walking.
        apply_stick(&mut mapper, Vec2::ZERO, &mut keys, &mut key_events);
        ui.outgoing = Some(snapshot_pad(&profile, &mapper, None, &mut ui));
        return;
    };
    // The add-on's buttons, and the taps it asked for: `Benilla.gp.press` replays through the same
    // press path a player's edge takes, layers and all.
    mapper.consumed = writes.consumed.0.clone();
    sample.pressed.append(&mut writes.presses.0);
    // The turn-around is spent where the camera's speed law lives, not here: one 180° step is
    // `π / yaw_rate` of the look channel's pixels, and that rate is the cvars' to set.
    if profile
        .turn180_button
        .is_some_and(|button| sample.pressed.contains(&button))
    {
        ui.turn = true;
    }
    let win = windows
        .single()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));
    // What `Benilla.gp.pointer` asked of the pad, applied where the window is known: an add-on's
    // own ring raises the hand its stick steers, so the player need not press its button first.
    match pointer.take_request() {
        Some(true) => pointer.raise(win),
        Some(false) => pointer.lower(&mut vm),
        None => {}
    }
    if pointer.step(&profile, &sample, time.delta_secs(), win, &mut vm) {
        // The pointer has the pad: the right stick aims it and south/east click at it, so no
        // binding runs this frame. The left stick keeps walking, as it does under the ring — and
        // any key a row was holding comes up, since nothing restates it from here on.
        //
        // The pad's own bookkeeping still runs, and its frame is thrown away: `poll` is where the
        // layer stack lives, and skipping it entirely — as this branch used to — left a held
        // `switch` naming nothing while the hand was up, so squeezing L2 with the pointer out
        // switched no layer at all. No binding can run from a frame nobody reads, and the ring is
        // the one thing it may still set as a side effect, so a press of the ring's own button
        // while the pointer is up is undone here.
        let had_ring = mapper.radial_state().is_some();
        let _ = mapper.poll(&sample, &profile, time.delta_secs());
        if !had_ring && mapper.radial_state().is_some() {
            mapper.cancel_radial();
        }
        for key in std::mem::take(&mut mapper.keys).iter().rev() {
            key_edge(*key, false, &mut keys, &mut key_events);
        }
        mapper.let_go();
        let left = crate::synth::dead_zone_rescale(sample.left, profile.stick_dead_zone);
        apply_stick(&mut mapper, left, &mut keys, &mut key_events);
        ui.outgoing = Some(snapshot_pad(&profile, &mapper, Some(&sample), &mut ui));
        return;
    }
    // The ring's keyboard exits live in [`ring_exit`], a system of their own: a message's reader
    // and writer cannot share one system, and the poll already writes the key edges.
    let frame = mapper.poll(&sample, &profile, time.delta_secs());
    if frame.smart {
        ui.smart = true;
    }
    if frame.turn {
        ui.turn = true;
    }
    if let Some(v) = frame.analog {
        apply_stick(&mut mapper, v, &mut keys, &mut key_events);
    } else {
        // A centred stick is still a frame of the diff: skipping the call here left the last
        // direction key held and the character running on after the stick came back.
        apply_stick(&mut mapper, Vec2::ZERO, &mut keys, &mut key_events);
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
    // A `mouse` row without the pad's pointer clicks at the OS cursor, which is where a desktop
    // player sees it; with no cursor there is no point to click, so the row does nothing.
    let click_at = windows.single().ok().and_then(|w| w.cursor_position());
    let mut now: Vec<KeyCode> = Vec::new();
    for target in &frame.held {
        match target {
            Target::Command(command) => synth.hold(command),
            Target::Keys(keys) => now.extend(keys.iter().copied()),
            Target::Held { keys, .. } => now.extend(keys.iter().copied()),
            Target::Mouse(_) | Target::Radial | Target::Turn180 | Target::Smart => {}
        }
    }
    for target in &frame.taps {
        match target {
            Target::Command(command) => synth.tap(command),
            // A click inside one frame is the chord's press and release: down in the order
            // written, up in the reverse, as `steamlike` injects a chord.
            Target::Keys(chord) | Target::Held { keys: chord, .. } => {
                for key in chord {
                    key_edge(*key, true, &mut keys, &mut key_events);
                }
                for key in chord.iter().rev() {
                    key_edge(*key, false, &mut keys, &mut key_events);
                }
            }
            Target::Mouse(button) => {
                if let Some(at) = click_at {
                    vm.tap(at, *button);
                }
            }
            // Spent at the press (or at the hold's threshold), never left in the taps.
            Target::Radial | Target::Turn180 | Target::Smart => {}
        }
    }
    // The held keys' edges: what the pad let go of this frame comes up (in the reverse of the
    // order it went down), what it took comes down, and a key it kept holding sends nothing (the
    // dispatch latches its own held state).
    for key in mapper
        .keys
        .iter()
        .rev()
        .filter(|k| !now.contains(k))
        .copied()
        .collect::<Vec<_>>()
    {
        key_edge(key, false, &mut keys, &mut key_events);
    }
    for key in now
        .iter()
        .filter(|k| !mapper.keys.contains(*k))
        .copied()
        .collect::<Vec<_>>()
    {
        key_edge(key, true, &mut keys, &mut key_events);
    }
    mapper.keys = now;
    ui.outgoing = Some(snapshot_pad(&profile, &mapper, Some(&sample), &mut ui));
}

/// Hand this frame's pad snapshot to `Benilla.gp` and fire the edges it moved past, with the
/// `World` lent: a `GAMEPAD_*` handler may call any verb, as the reference's handler can. Called by
/// [`crate::synth::apply`], which already lends the `World` this frame — so the pad adds no holder
/// and no order of its own. A host with no VM lends nothing and drops the snapshot.
pub(crate) fn publish_pad(world: &mut World) {
    if world
        .get_resource_mut::<PadUi>()
        .map(|mut ui| std::mem::take(&mut ui.turn))
        .unwrap_or(false)
    {
        turn_around(world);
    }
    if world
        .get_resource_mut::<PadUi>()
        .map(|mut ui| std::mem::take(&mut ui.smart))
        .unwrap_or(false)
    {
        run_smart(world);
    }
    let Some((view, edges)) = world
        .get_resource_mut::<PadUi>()
        .and_then(|mut ui| ui.outgoing.take())
    else {
        return;
    };
    crate::ui_host::script::safe_world::lend(world, |script| {
        for (event, args) in edges {
            script.fire_event(event, args);
        }
        script.set_gamepad(view);
    });
}

/// The smart action: one button, and the scene decides what a right-click on it would do.
///
/// The selection is re-read on every press, not carried: `TargetNearestInteractable()` keeps the
/// current target only while it is still in reach and usable, and otherwise takes the nearest unit
/// in front of the character. The old script asked "is anything selected?" alone, so a player who
/// walked away from a quest giver and pressed the button got `InteractUnit` on the unit behind them
/// and nothing happened — the button looked dead instead of picking the NPC at their feet.
///
/// Every step is one of the reference's own verbs, so nothing here invents gameplay: `AttackTarget`
/// is the attack validator (which itself falls back to `TargetNearestEnemy` when the selection is
/// empty or friendly), `InteractUnit` is the world right-click — the NPC's greeting, the corpse's
/// loot window, the game object's use — and `TargetNearestInteractable` is this client's own
/// nearest-unusable-target pick ([`crate::target::scan`]'s `interact_pick`), which owns the ranges,
/// the facing and the friendly/enemy order.
///
/// A dead selection is asked for the corpse's loot before the attack check: `UnitCanAttack` is the
/// reputation/at-war question and says nothing about health, so a freshly killed mob was sent to
/// `AttackTarget` and the body could never be looted with this button.
///
/// A game object (a chest, a herb node) is the thing the unit scan cannot select — the reference
/// picks those with the mouse — so after the unit scan answers nothing, the smart key's second
/// pick is the nearest GameObject the use gate admits, used by the same path DeclineQuest's
/// object use rides ([`crate::target::scan::interact_object_pick`]); an object cannot hold the
/// selection, so the script's own `UnitExists` answers false on the object path and the use has
/// already happened inside the scan call.
const SMART_ACTION: &str = "\
TargetNearestInteractable()
if UnitExists(\"target\") then
  if UnitIsDead(\"target\") or not UnitCanAttack(\"player\", \"target\") then
    InteractUnit(\"target\")
  else
    AttackTarget()
  end
end";

/// Runs [`SMART_ACTION`] in the VM. A failure is the script's report and nothing else: the button
/// then does nothing this press, which is what every other refused action does.
fn run_smart(world: &mut World) {
    let error = crate::ui_host::script::safe_world::lend(world, |script| script.run(SMART_ACTION).err())
        .flatten();
    if let Some(error) = error {
        warn!("pad: smart action: {error}");
    }
}

/// One 180° step on the look channel: `π / yaw_rate` logical pixels, the unit
/// [`crate::touch::TouchLook`] and the camera's speed law share, so the turn lands exactly half a
/// circle whatever `cameraYawMoveSpeed` and the sensitivity are set to.
fn turn_around(world: &mut World) {
    let Some(rate) = world
        .get_resource::<crate::player::camera::LookConfig>()
        .map(|config| config.yaw_rate())
        .filter(|rate| *rate > 0.0)
    else {
        return;
    };
    if let Some(mut look) = world.get_resource_mut::<crate::touch::TouchLook>() {
        // `turn_by_move` turns `-delta.x * yaw_rate`, so a left half-turn is `-π / rate`.
        look.delta.x -= std::f32::consts::PI / rate;
        look.active = true;
        look.finger_count = look.finger_count.max(1);
    }
}

/// The keys a stick deflection stands for: the keyboard's own W/A/S/D, one per direction
/// [`crate::synth::directions`] lights. Pressed as key edges rather than written into
/// [`crate::touch::TouchMove`], because the movement bits are silent to everything except the
/// mover — a binding's `Start`/`Stop` body and the rest of the keyboard's readers never saw the
/// stick walk.
fn stick_keys(v: Vec2) -> Vec<KeyCode> {
    let d = crate::synth::directions(v);
    let mut out = Vec::new();
    if d.forward {
        out.push(KeyCode::KeyW);
    }
    if d.backward {
        out.push(KeyCode::KeyS);
    }
    if d.strafe_left {
        out.push(KeyCode::KeyA);
    }
    if d.strafe_right {
        out.push(KeyCode::KeyD);
    }
    out
}

/// Holds the keys the deflection names and lets go of the ones it stopped naming, as a `key` row's
/// set is diffed. A centred stick (`Vec2::ZERO`) releases everything.
fn apply_stick(
    mapper: &mut PadMapper,
    v: Vec2,
    keys: &mut ButtonInput<KeyCode>,
    events: &mut MessageWriter<KeyboardInput>,
) {
    let now = stick_keys(v);
    for key in mapper
        .stick_keys
        .iter()
        .rev()
        .filter(|k| !now.contains(k))
        .copied()
        .collect::<Vec<_>>()
    {
        key_edge(key, false, keys, events);
    }
    for key in now
        .iter()
        .filter(|k| !mapper.stick_keys.contains(*k))
        .copied()
        .collect::<Vec<_>>()
    {
        key_edge(key, true, keys, events);
    }
    mapper.stick_keys = now;
}

/// One keyboard key's edge, as the OS would send it: the [`KeyboardInput`] message the binding
/// dispatch's edges read, and the [`ButtonInput`] state the held-state readers read.
fn key_edge(
    key: KeyCode,
    down: bool,
    keys: &mut ButtonInput<KeyCode>,
    events: &mut MessageWriter<KeyboardInput>,
) {
    if down {
        keys.press(key);
    } else {
        keys.release(key);
    }
    events.write(KeyboardInput {
        key_code: key,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state: if down {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        },
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
}

/// How fast a fully deflected stick walks the pad's pointer, in logical px per second.
const POINTER_PX_PER_SEC: f32 = 1400.0;

/// The pad's own pointer: the hand a profile's `mouse` rows click with, and the one a `pointer`
/// row raises. It is the same synthetic mouse a touch tap is ([`crate::touch::vmouse`]), so the
/// world's pick, an interface button and an add-on's frame all answer it alike; a device that
/// shows no cursor of its own draws it with the game's art ([`crate::ui_host::cursor`]).
#[derive(Resource, Debug, Default)]
pub(crate) struct PadPointer {
    /// Where it is, window logical px, y-down. `None` until it is first raised.
    pub(crate) pos: Option<Vec2>,
    /// It is up: the right stick aims it instead of the camera, and south/east click at it.
    pub(crate) engaged: bool,
    /// An add-on raised it (`Benilla.gp.pointer(true)`), not the player's button: a profile that
    /// loses its button must not lower a hand its owner still wants.
    requested: bool,
    /// What an add-on asked for since the last poll, taken there where the window is known.
    pending: Option<bool>,
    /// Which of its two buttons are down, south then east: a toggle-off mid-drag has to let go of
    /// them, or the game keeps the button pressed with no hand behind it.
    down: [bool; 2],
}

impl PadPointer {
    /// An add-on asked for the hand (`Benilla.gp.pointer`): kept until the next poll applies it,
    /// inside the call that asked, so a ring raises its cursor as it opens.
    pub(crate) fn request(&mut self, on: bool) {
        self.pending = Some(on);
    }

    /// What an add-on asked since the last poll, taken.
    fn take_request(&mut self) -> Option<bool> {
        self.pending.take()
    }

    /// Raise it where the player left it, or the middle of the window the first time.
    fn raise(&mut self, win: Vec2) {
        self.requested = true;
        self.engaged = true;
        self.pos.get_or_insert(win * 0.5);
    }

    /// One frame of the pointer — the toggle, the aim and the clicks — and whether it holds the pad
    /// this frame.
    fn step(
        &mut self,
        profile: &PadProfile,
        sample: &PadSample,
        dt: f32,
        win: Vec2,
        vm: &mut crate::touch::vmouse::VirtualMouse,
    ) -> bool {
        match profile.pointer_button {
            Some(toggle) => {
                if sample.pressed.contains(&toggle) {
                    self.engaged = !self.engaged;
                    if self.engaged {
                        // Raised at the middle of the screen the first time, then wherever it was
                        // left.
                        self.pos.get_or_insert(win * 0.5);
                    } else {
                        // The hand is gone, so the pointer it stood for is too — the same exit a
                        // touch finger's lift queues.
                        self.lower(vm);
                    }
                }
            }
            // A profile that lost its button also loses the pointer — unless an add-on raised it,
            // which owns its hand until it says otherwise.
            None if self.engaged && !self.requested => self.lower(vm),
            None => {}
        }
        if !self.engaged {
            return false;
        }
        let pole = self.pos.get_or_insert(win * 0.5);
        let stick = crate::synth::dead_zone_rescale(sample.right, profile.turn_dead_zone);
        if stick != Vec2::ZERO {
            // The right stick's `+y` is up; the pointer's is down the screen.
            *pole = (*pole + Vec2::new(stick.x, -stick.y) * POINTER_PX_PER_SEC * dt)
                .clamp(Vec2::ZERO, win);
            vm.aim(*pole);
        }
        // The clicks: south is the left button, east the right. A press holds it down until the
        // release, so a drag (a click-and-hold) is a button held, as it is on a mouse.
        for (i, (pad, button)) in [
            (GamepadButton::South, MouseButton::Left),
            (GamepadButton::East, MouseButton::Right),
        ]
        .into_iter()
        .enumerate()
        {
            if sample.pressed.contains(&pad) {
                self.down[i] = true;
                vm.press(*pole, button, true);
            }
            if sample.released.contains(&pad) {
                self.down[i] = false;
                vm.press(*pole, button, false);
            }
        }
        true
    }

    /// A finger dragged across the glass while the hand is up: the pointer goes the way the finger
    /// goes, a trackpad's drag. The pad's pointer is raised to click things with, and on a phone
    /// the right stick is not the only hand — the same pointer, moved from either place, with the
    /// clicks still the pad's buttons.
    pub(crate) fn drag_by(
        &mut self,
        d: Vec2,
        win: Vec2,
        vm: &mut crate::touch::vmouse::VirtualMouse,
    ) {
        let pole = self.pos.get_or_insert(win * 0.5);
        *pole = (*pole + d).clamp(Vec2::ZERO, win);
        vm.aim(*pole);
    }

    /// Put the pointer down: let go of any button it was holding, then queue its exit. A drag cut
    /// short by the toggle would otherwise leave the game's button pressed for ever.
    fn lower(&mut self, vm: &mut crate::touch::vmouse::VirtualMouse) {
        self.engaged = false;
        self.requested = false;
        let at = self.pos.unwrap_or(Vec2::ZERO);
        for (i, button) in [MouseButton::Left, MouseButton::Right].into_iter().enumerate() {
            if std::mem::take(&mut self.down[i]) {
                vm.press(at, button, false);
            }
        }
        vm.clear();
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

    /// A command target, the common case in these tests.
    fn cmd(command: &str) -> Target {
        Target::Command(command.to_string())
    }

    /// The layer list a press with nothing held resolves in.
    fn base() -> Vec<String> {
        vec![BASE_LAYER.to_string()]
    }

    /// A connected snapshot with one button down, a leaned stick, a layer and the ring up.
    fn ui_view() -> GamepadView {
        GamepadView {
            connected: true,
            down: vec!["south"],
            left: (0.6, 0.0),
            layer: "lt".to_string(),
            radial: Some(RadialView {
                selected: Some(2),
                count: RADIAL_ITEMS.len(),
            }),
            ..GamepadView::default()
        }
    }

    /// One snapshot to the next raises one event an edge, in a fixed order, and nothing where the
    /// value did not move — a held stick and a pad standing still are the same frame twice.
    #[test]
    fn the_snapshots_edges_are_one_event_each() {
        let names = |edges: &[(&'static str, Vec<ScriptValue>)]| -> Vec<&'static str> {
            edges.iter().map(|(event, _)| *event).collect()
        };
        let off = GamepadView::default();
        let on = ui_view();
        assert_eq!(
            names(&pad_edges(&off, &on)),
            vec![
                "GAMEPAD_CONNECTED",
                "GAMEPAD_BUTTON_DOWN",
                "GAMEPAD_STICK",
                "GAMEPAD_LAYER_CHANGED",
                "GAMEPAD_RADIAL_OPEN",
            ]
        );
        assert!(pad_edges(&on, &on).is_empty());
        let back = pad_edges(&on, &off);
        assert_eq!(
            names(&back),
            vec![
                "GAMEPAD_DISCONNECTED",
                "GAMEPAD_BUTTON_UP",
                "GAMEPAD_STICK",
                "GAMEPAD_LAYER_CHANGED",
                "GAMEPAD_RADIAL_CLOSE",
            ]
        );
        // The close names the entry the ring was on, 1-based as Lua indexes it.
        assert_eq!(back[4].1, vec![ScriptValue::Int(3)]);
    }

    /// A stick's jitter and a trigger's tremor under the threshold raise nothing; a real move
    /// raises one event.
    #[test]
    fn a_value_inside_the_event_delta_raises_nothing() {
        let a = ui_view();
        let mut b = a.clone();
        b.left = (0.62, 0.03);
        assert!(pad_edges(&a, &b).is_empty());
        b.lt = 0.6;
        let edges = pad_edges(&a, &b);
        assert_eq!(edges.len(), 1, "only the trigger moved: {edges:?}");
        assert_eq!(edges[0].0, "GAMEPAD_TRIGGER");
    }

    /// What `layer()` answers is the press's own stack: the held `switch` first, `base` last.
    #[test]
    fn the_layer_stack_is_what_gp_answers() {
        let mut profile = PadProfile::default();
        profile.apply_line("switch dpadup layerone");
        let mut mapper = PadMapper::default();
        let mut pressed = sample();
        pressed.pressed.push(GamepadButton::DPadUp);
        mapper.poll(&pressed, &profile, 0.016);
        assert_eq!(
            mapper.layer_stack(&profile),
            vec!["layerone".to_string(), BASE_LAYER.to_string()]
        );
        let mut released = sample();
        released.released.push(GamepadButton::DPadUp);
        mapper.poll(&released, &profile, 0.016);
        assert_eq!(mapper.layer_stack(&profile), base());
    }

    /// A trigger's travel is its press: `switch ltrigger <layer>` holds the layer while the trigger
    /// is past its dead zone and lets it go when the trigger comes back up — on a pad that sends no
    /// key event for the trigger at all, which is what a phone's own pad does.
    #[test]
    fn a_trigger_holds_its_switch_layer_by_its_travel() {
        let mut profile = PadProfile::default();
        profile.apply_line("switch ltrigger L2层");
        let mut mapper = PadMapper::default();
        mapper.poll(&sample(), &profile, 0.016);
        assert_eq!(mapper.layer_stack(&profile), base());
        // Pulled past the dead zone with no button edge in the sample: the switch latches.
        let pulled = PadSample {
            lt: 0.8,
            ..sample()
        };
        mapper.poll(&pulled, &profile, 0.016);
        assert_eq!(
            mapper.layer_stack(&profile),
            vec!["L2层".to_string(), BASE_LAYER.to_string()]
        );
        // Let go: the travel falls back under the dead zone and base is the top again.
        mapper.poll(&sample(), &profile, 0.016);
        assert_eq!(mapper.layer_stack(&profile), base());
    }

    /// An add-on's `Benilla.gp.pointer(true)` raises the pointer, and the pad button's absence
    /// must not lower it: a ring that wants a cursor keeps its hand until it says otherwise.
    #[test]
    fn an_addons_pointer_holds_the_stick_without_a_profile_button() {
        let mut pointer = PadPointer::default();
        let mut vm = crate::touch::vmouse::VirtualMouse::default();
        let win = Vec2::new(1280.0, 720.0);
        pointer.raise(win);
        let profile = PadProfile {
            pointer_button: None,
            ..PadProfile::default()
        };
        let sample = sample();
        assert!(
            pointer.step(&profile, &sample, 0.016, win, &mut vm),
            "the add-on's hand holds the pad with no button behind it"
        );
        assert_eq!(pointer.pos, Some(win * 0.5));
        pointer.lower(&mut vm);
        assert!(!pointer.engaged);
        assert!(!pointer.step(&profile, &sample, 0.016, win, &mut vm));
    }

    /// A consumed button (`Benilla.gp.consume`) resolves to nothing, and a hold already running
    /// under it is let go.
    #[test]
    fn a_consumed_button_resolves_to_nothing() {
        let profile = PadProfile::default();
        let mut mapper = PadMapper::default();
        let pressed = PadSample {
            pressed: vec![GamepadButton::South],
            ..sample()
        };
        assert_eq!(poll(&mut mapper, &profile, &pressed).held, vec![cmd("JUMP")]);
        mapper.consumed.insert(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &pressed);
        assert!(frame.held.is_empty(), "the add-on's button runs no binding");
        assert!(frame.taps.is_empty());
    }

    /// `Benilla.gp.setBinding` replaces a base-layer command, and `None` unbinds the button.
    #[test]
    fn a_rebound_button_runs_the_new_command() {
        let mut profile = PadProfile::default();
        profile.set_binding(GamepadButton::South, Some("TOGGLESHEATH"));
        let mut mapper = PadMapper::default();
        let pressed = PadSample {
            pressed: vec![GamepadButton::South],
            ..sample()
        };
        assert_eq!(
            poll(&mut mapper, &profile, &pressed).held,
            vec![cmd("TOGGLESHEATH")]
        );
        poll(
            &mut mapper,
            &profile,
            &PadSample {
                released: vec![GamepadButton::South],
                ..sample()
            },
        );
        profile.set_binding(GamepadButton::South, None);
        let frame = poll(&mut mapper, &profile, &pressed);
        assert!(frame.held.is_empty(), "an unbound button asks for nothing");
    }

    /// A `long` row holds the press: the release runs the button's own binding, and the long
    /// target fires only if the hold reaches the threshold.
    #[test]
    fn a_long_row_turns_a_hold_into_its_own_target() {
        let mut profile = PadProfile::default();
        profile.apply_line("long 0.1 south TOGGLEAUTORUN");
        let mut mapper = PadMapper::default();
        let pressed = PadSample {
            pressed: vec![GamepadButton::South],
            ..sample()
        };
        assert!(
            poll(&mut mapper, &profile, &pressed).taps.is_empty(),
            "a press waits for the hold's decision"
        );
        let released = PadSample {
            released: vec![GamepadButton::South],
            ..sample()
        };
        assert_eq!(
            poll(&mut mapper, &profile, &released).taps,
            vec![cmd("JUMP")],
            "a short press runs the button's own binding"
        );

        // The same press held past the threshold: the long target fires once, and the release
        // does not run the short one too.
        poll(&mut mapper, &profile, &pressed);
        let mut fired = Vec::new();
        for _ in 0..10 {
            fired.extend(poll(&mut mapper, &profile, &sample()).taps);
        }
        assert_eq!(fired, vec![cmd("TOGGLEAUTORUN")]);
        assert!(
            poll(&mut mapper, &profile, &released).taps.is_empty(),
            "the release after a long press is silent"
        );
    }

    /// A `long` row names the layer it holds in: the same button may hold differently per layer,
    /// and a layer that names no hold has none — it does not borrow base's. One row per (layer,
    /// button).
    #[test]
    fn a_long_row_names_the_layer_it_holds_in() {
        let mut profile = PadProfile::default();
        profile.apply_line("long 0.1 south TOGGLEAUTORUN");
        profile.apply_line("long lt 0.1 south key ctrl");
        assert_eq!(profile.longs.len(), 2, "the same button holds in two layers");

        fn held(profile: &PadProfile, layers: &[String]) -> Option<Target> {
            profile
                .long_press(layers, GamepadButton::South)
                .map(|row| row.target.clone())
        }
        let with = |layer: &str| vec![layer.to_string(), BASE_LAYER.to_string()];
        assert_eq!(held(&profile, &base()), Some(cmd("TOGGLEAUTORUN")));
        assert_eq!(
            held(&profile, &with("lt")),
            Some(Target::Keys(vec![KeyCode::ControlLeft])),
            "the press resolves in lt, so its hold is lt's"
        );
        assert_eq!(
            held(&profile, &with("rt")),
            None,
            "a layer naming no hold has none: base's is not inherited"
        );

        // A later row for the same slot wins, and the other layer's stays as it was.
        profile.apply_line("long lt 0.2 south key shift");
        assert_eq!(profile.longs.len(), 2, "one row per (layer, button)");
        assert_eq!(
            held(&profile, &with("lt")),
            Some(Target::Keys(vec![KeyCode::ShiftLeft]))
        );
        let text = profile.to_text();
        assert!(
            text.contains("long 0.10 south TOGGLEAUTORUN"),
            "base's head carries no layer: {text}"
        );
        assert!(
            text.contains("long lt 0.20 south key shift"),
            "a layer's head leads with it: {text}"
        );
        // The written file reads back as the row it came from.
        let mut back = PadProfile::default();
        for line in text.lines() {
            back.apply_line(line);
        }
        assert_eq!(back.longs, profile.longs);
    }

    /// The triggers select no layer of their own any more: the same hold, on a trigger the profile
    /// gives a `switch`, is a layer like any other — held by travel, released by it.
    #[test]
    fn a_layer_long_press_takes_over_its_hold() {
        let mut profile = PadProfile::default();
        profile.apply_line("long 0.1 south TOGGLEAUTORUN");
        profile.apply_line("long L2层 0.1 south key ctrl");
        profile.apply_line("switch ltrigger L2层");
        let mut mapper = PadMapper::default();
        let pressed = PadSample {
            lt: 1.0,
            pressed: vec![GamepadButton::South],
            ..sample()
        };
        assert!(
            poll(&mut mapper, &profile, &pressed).taps.is_empty(),
            "a press waits for the hold's decision"
        );
        let held = PadSample {
            lt: 1.0,
            ..sample()
        };
        let mut fired = Vec::new();
        for _ in 0..10 {
            fired.extend(poll(&mut mapper, &profile, &held).taps);
        }
        assert_eq!(
            fired,
            vec![Target::Keys(vec![KeyCode::ControlLeft])],
            "past the threshold the L2层 hold fires, not base's"
        );
    }

    /// `radial`, `turn180` and `smart` are targets a row may name, like a command: a `bind` row in
    /// any layer, a `long` row on its hold, and the file writes each back as the word it reads.
    #[test]
    fn a_row_may_name_the_three_actions() {
        let mut profile = PadProfile::default();
        profile.apply_line("bind L2层 north radial");
        profile.apply_line("bind east turn180");
        profile.apply_line("long 0.3 west smart");
        assert_eq!(
            profile.binding(
                &profile.layers(&[(GamepadButton::DPadUp, "L2层".to_string())]),
                GamepadButton::North
            ),
            Some(&Target::Radial)
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::East),
            Some(&Target::Turn180)
        );
        assert_eq!(
            profile
                .long_press(&base(), GamepadButton::West)
                .map(|row| &row.target),
            Some(&Target::Smart)
        );
        let text = profile.to_text();
        for line in ["bind L2层 north radial", "bind east turn180", "long 0.30 west smart"] {
            assert!(text.contains(line), "{line} is missing from:\n{text}");
        }
        let mut back = PadProfile::default();
        for line in text.lines() {
            back.apply_line(line);
        }
        assert_eq!(back.to_text(), text, "the actions round-trip as words");
    }

    /// A hold that names an action spends it where the short press would: `smart` in the frame the
    /// threshold passes, `turn180` as one half-turn — and neither leaves a command in the taps.
    #[test]
    fn a_hold_may_name_an_action() {
        let mut profile = PadProfile::default();
        profile.apply_line("long 0.1 south smart");
        profile.apply_line("long 0.1 east turn180");
        let mut mapper = PadMapper::default();
        let mut pressed = sample();
        pressed.pressed.push(GamepadButton::South);
        pressed.pressed.push(GamepadButton::East);
        let frame = poll(&mut mapper, &profile, &pressed);
        assert!(
            !frame.smart && !frame.turn,
            "a hold waits for its threshold before it means anything"
        );
        let mut smart = false;
        let mut turn = false;
        for _ in 0..10 {
            let frame = poll(&mut mapper, &profile, &sample());
            smart |= frame.smart;
            turn |= frame.turn;
            assert!(frame.taps.is_empty(), "an action is no command: {:?}", frame.taps);
        }
        assert!(smart, "the south hold runs the smart action");
        assert!(turn, "the east hold half-turns the character");
    }

    /// `turn180 <button>` names the button, and the profile writes it back.
    #[test]
    fn a_turn180_row_names_the_button() {
        let mut profile = PadProfile::default();
        profile.apply_line("turn180 dpadleft");
        assert_eq!(profile.turn180_button, Some(GamepadButton::DPadLeft));
        assert!(profile.to_text().contains("turn180 dpadleft"));
    }

    /// A turn-around is exactly half a circle on the look channel, whatever the speed cvars say:
    /// the step is `π / yaw_rate` of the pixels the camera integrates.
    #[test]
    fn a_turn_around_is_half_a_circle_on_the_look_channel() {
        let mut world = World::new();
        world.init_resource::<crate::player::camera::LookConfig>();
        world.init_resource::<crate::touch::TouchLook>();
        let rate = world
            .resource::<crate::player::camera::LookConfig>()
            .yaw_rate();
        turn_around(&mut world);
        let look = *world.resource::<crate::touch::TouchLook>();
        assert!((look.delta.x + std::f32::consts::PI / rate).abs() < 1e-4);
        assert!(look.active);
        assert_eq!(look.finger_count, 1);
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
            assert_eq!(profile.binding(&base(), button), Some(&cmd(command)));
        }
        assert_eq!(profile.binding(&base(), GamepadButton::DPadUp), None);
        assert_eq!(profile.radial_button, None);
        assert_eq!(
            profile.pointer_button, None,
            "the pointer is opt-in: the right stick's click belongs to whatever the player binds"
        );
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
            "bind lt nosuchbutton JUMP",
        ] {
            profile.apply_line(line);
        }
        assert!((profile.stick_dead_zone - 0.3).abs() < f32::EPSILON);
        assert!((profile.turn_dead_zone - 0.25).abs() < f32::EPSILON);
        assert!((profile.trigger_dead_zone - 0.5).abs() < f32::EPSILON);
        assert_eq!(
            profile.binding(&base(), GamepadButton::South),
            Some(&cmd("TARGETNEARESTENEMY")),
            "the last line for a button wins, upper-cased"
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::East),
            Some(&cmd("TOGGLESHEATH"))
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::DPadUp),
            Some(&cmd("TOGGLEAUTHORMBARPLACEHOLDER"))
        );
    }

    /// A layered bind answers in its own layer only; the other layers and the base layer keep what
    /// they had.
    #[test]
    fn a_layered_bind_leaves_the_other_layers_alone() {
        let mut profile = PadProfile::default();
        profile.apply_line("bind L2层 west MULTIACTIONBAR1BUTTON3");
        profile.apply_line("radial start");
        let l2 = profile.layers(&[(GamepadButton::LeftTrigger, "L2层".to_string())]);
        assert_eq!(
            profile.binding(&l2, GamepadButton::West),
            Some(&cmd("MULTIACTIONBAR1BUTTON3"))
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::West),
            Some(&cmd("SITORSTAND"))
        );
        let other = profile.layers(&[(GamepadButton::LeftTrigger, "other".to_string())]);
        assert_eq!(
            profile.binding(&other, GamepadButton::West),
            Some(&cmd("SITORSTAND")),
            "an unremapped layer falls back to base"
        );
        assert_eq!(profile.radial_button, Some(GamepadButton::Start));
    }

    /// `key` rows take a key or a chord, `mouse` rows a button, and a layer is whatever name a
    /// `switch` row holds up.
    #[test]
    fn key_mouse_and_named_layers_parse() {
        let mut profile = PadProfile::default();
        for line in [
            "key north f1",
            "key L2层 north ctrl-shift-3",
            "mouse west left",
            "mouse L2层 west right",
            "pointer rightthumb",
            // A name of the player's own, seated by a switch.
            "switch dpadup Layer1",
            "switch ltrigger L2层",
            "key Layer1 south num1",
        ] {
            profile.apply_line(line);
        }
        assert_eq!(
            profile.binding(&base(), GamepadButton::North),
            Some(&Target::Keys(vec![KeyCode::F1]))
        );
        let l2 = profile.layers(&[(GamepadButton::LeftTrigger, "L2层".to_string())]);
        assert_eq!(
            profile.binding(&l2, GamepadButton::North),
            Some(&Target::Keys(vec![
                KeyCode::ControlLeft,
                KeyCode::ShiftLeft,
                KeyCode::Digit3
            ]))
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::West),
            Some(&Target::Mouse(MouseButton::Left))
        );
        assert_eq!(profile.pointer_button, Some(GamepadButton::RightThumb));
        let switched = profile.layers(&[(GamepadButton::DPadUp, "Layer1".to_string())]);
        assert_eq!(switched, vec!["Layer1".to_string(), BASE_LAYER.to_string()]);
        assert_eq!(
            profile.binding(&switched, GamepadButton::South),
            Some(&Target::Keys(vec![KeyCode::Numpad1])),
            "a switched layer's own row wins over the base layer's"
        );
        assert_eq!(
            profile.binding(&switched, GamepadButton::West),
            Some(&Target::Mouse(MouseButton::Left)),
            "a button a layer does not remap keeps working"
        );
        assert_eq!(
            profile.binding(&base(), GamepadButton::South),
            Some(&cmd("JUMP")),
            "the base layer is still the base layer"
        );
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
    /// [`PadProfile::apply_line`] reads back — layer tags, upper-cased commands, keys, chords,
    /// mouse clicks, switches, and the ring's and pointer's buttons included — and the commented
    /// hints of an unbound ring and pointer read as nothing.
    #[test]
    fn the_profile_round_trips_through_its_text() {
        let mut profile = PadProfile::default();
        for line in [
            "stick 0.25",
            "turn 0.3",
            "trigger 0.4",
            "bind lt west ACTIONBUTTON1",
            "bind both dpadup ACTIONBUTTON2",
            "key north f1",
            "key lt north ctrl-shift-3",
            "key Layer1 south num1",
            "mouse west left",
            "mouse lt west right",
            "switch dpadup Layer1",
            "switch dpadleft Layer2 ctrl",
            "radial start",
            "pointer rightthumb",
        ] {
            profile.apply_line(line);
        }
        let mut back = PadProfile::default();
        for line in profile.to_text().lines() {
            back.apply_line(line);
        }
        assert_eq!(
            back.to_text(),
            profile.to_text(),
            "the file the profile writes is the file it reads"
        );
        assert!((back.stick_dead_zone - 0.25).abs() < f32::EPSILON);
        assert!((back.turn_dead_zone - 0.3).abs() < f32::EPSILON);
        assert!((back.trigger_dead_zone - 0.4).abs() < f32::EPSILON);
        assert_eq!(back.radial_button, Some(GamepadButton::Start));
        assert_eq!(back.pointer_button, Some(GamepadButton::RightThumb));

        let defaults = PadProfile::default();
        let mut back = PadProfile::default();
        for line in defaults.to_text().lines() {
            back.apply_line(line);
        }
        assert_eq!(back.to_text(), defaults.to_text());
        assert_eq!(back.radial_button, None, "the hint is a comment, not a bind");
        assert_eq!(back.pointer_button, defaults.pointer_button);
    }

    /// The `switch` rows are the layers, base always last and the most recently activated first;
    /// the ring's wedges run clockwise from the top.
    #[test]
    fn layers_and_wedges_follow_the_pad() {
        let profile = PadProfile::default();
        assert_eq!(profile.layers(&[]), base());
        // The most recently activated layer is resolved first.
        assert_eq!(
            profile.layers(&[
                (GamepadButton::DPadUp, "Layer1".to_string()),
                (GamepadButton::DPadLeft, "Layer2".to_string()),
            ]),
            vec![
                "Layer2".to_string(),
                "Layer1".to_string(),
                BASE_LAYER.to_string()
            ]
        );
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
        profile.apply_line("bind L2层 west MULTIACTIONBAR1BUTTON3");
        profile.apply_line("switch ltrigger L2层");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.lt = 0.9;
        s.pressed.push(GamepadButton::West);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(
            frame.held,
            vec![cmd("MULTIACTIONBAR1BUTTON3")],
            "the trigger's travel is its press, so its layer is up before west's"
        );
        s.lt = 0.0;
        s.pressed.clear();
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(
            frame.held,
            vec![cmd("MULTIACTIONBAR1BUTTON3")],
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
        assert_eq!(frame.taps, vec![cmd("JUMP")]);
        assert!(frame.held.is_empty());
    }

    /// Holding the ring button and pointing picks the pointed entry when the button comes up, and
    /// the aim is the left stick's alone: the right one is the camera and never steers the ring.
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
        // The camera stick swung the highlight on every glance around, so it is not read here: a
        // ring held open while the world keeps moving must not answer the look stick.
        s.right = Vec2::new(-1.0, 0.0);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.taps.is_empty(), "the right stick picks nothing");
        assert_eq!(frame.look, Vec2::ZERO, "and the ring's frame turns no camera");
        s.right = Vec2::ZERO;
        s.left = Vec2::new(1.0, 0.0);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(
            frame.analog, None,
            "the character stands still while the ring is up"
        );
        assert!(frame.held.is_empty(), "the ring owns the sticks, it presses nothing");
        s.right = Vec2::ZERO;
        s.left = Vec2::ZERO;
        s.released.push(GamepadButton::Start);
        let frame = poll(&mut mapper, &profile, &s);
        let n = RADIAL_ITEMS.len();
        assert_eq!(frame.taps, vec![cmd(RADIAL_ITEMS[n / 4].1)]);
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
        assert_eq!(frame.held, Vec::<Target>::new(), "a step presses nothing");
        s.pressed.push(GamepadButton::East);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.taps.is_empty(), "east cancels without picking");
        // The ring is down, so the next press is a binding again.
        s.pressed.clear();
        s.released.push(GamepadButton::East);
        s.pressed.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec![cmd("JUMP")]);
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
        assert_eq!(frame.taps, vec![cmd(RADIAL_ITEMS[0].1)]);
    }

    /// A `switch` row holds its layer for as long as its button is down: a button pressed under it
    /// resolves there, and letting the switch go does not take a press it already made with it.
    #[test]
    fn a_switch_holds_its_layer_while_the_button_is_down() {
        let mut profile = PadProfile::default();
        profile.apply_line("switch dpadup Layer1");
        profile.apply_line("key Layer1 south num1");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::DPadUp);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(
            frame.held.is_empty() && frame.taps.is_empty(),
            "a switch is a layer, not a press"
        );
        s.pressed.clear();
        s.pressed.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec![Target::Keys(vec![KeyCode::Numpad1])]);
        // The switch comes up first: the key it was pressed under keeps its resolution.
        s.pressed.clear();
        s.released.push(GamepadButton::DPadUp);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec![Target::Keys(vec![KeyCode::Numpad1])]);
        // A press made after the switch is gone is the base layer's again.
        s.released.clear();
        s.released.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.held.is_empty(), "the key came up with its button");
        s.released.clear();
        s.pressed.push(GamepadButton::South);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.held, vec![cmd("JUMP")]);
    }

    /// A `switch` row's chord is held for as long as the layer is, which is how a profile spells
    /// a held modifier: the layer arrives with `ctrl` down and leaves with it up.
    #[test]
    fn a_switch_chord_is_held_with_its_layer() {
        let mut profile = PadProfile::default();
        profile.apply_line("switch dpadleft Layer2 ctrl");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::DPadLeft);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(
            frame.held,
            vec![Target::Keys(vec![KeyCode::ControlLeft])],
            "the switch's chord is a key hold, not a layer entry of its own"
        );
        s.pressed.clear();
        s.released.push(GamepadButton::DPadLeft);
        let frame = poll(&mut mapper, &profile, &s);
        assert!(frame.held.is_empty(), "the modifier comes up with the layer");
    }

    /// A `mouse` row is a click: the frame it is pressed in, both halves, never a hold — the
    /// hold form is the pad's own pointer, where a button held is a drag.
    #[test]
    fn a_mouse_row_is_a_click_not_a_hold() {
        let mut profile = PadProfile::default();
        profile.apply_line("mouse west left");
        let mut mapper = PadMapper::default();
        let mut s = sample();
        s.pressed.push(GamepadButton::West);
        let frame = poll(&mut mapper, &profile, &s);
        assert_eq!(frame.taps, vec![Target::Mouse(MouseButton::Left)]);
        assert!(frame.held.is_empty(), "a click is both halves, not a hold");
    }

    /// The pointer's button toggles it, the right stick walks it inside the window, and a second
    /// press puts it down again.
    #[test]
    fn the_pointer_toggles_and_the_right_stick_aims_it() {
        let mut profile = PadProfile::default();
        profile.apply_line("pointer rightthumb");
        let mut pointer = PadPointer::default();
        let mut vm = crate::touch::vmouse::VirtualMouse::default();
        let win = Vec2::new(1000.0, 500.0);
        let mut s = sample();
        assert!(
            !pointer.step(&profile, &s, 0.016, win, &mut vm),
            "nothing holds the pad until the toggle"
        );
        s.pressed.push(GamepadButton::RightThumb);
        assert!(
            pointer.step(&profile, &s, 0.016, win, &mut vm),
            "the toggle raises it"
        );
        assert_eq!(pointer.pos, Some(win * 0.5), "raised at the middle");
        s.pressed.clear();
        s.right = Vec2::new(1.0, 0.0);
        pointer.step(&profile, &s, 0.5, win, &mut vm);
        let at = pointer.pos.expect("up");
        assert!(at.x > win.x * 0.5, "the stick walks it right");
        assert!(at.x <= win.x && at.y <= win.y, "and it stays in the window");
        s.right = Vec2::ZERO;
        s.pressed.push(GamepadButton::RightThumb);
        assert!(!pointer.step(&profile, &s, 0.016, win, &mut vm), "and back down");
    }
}
