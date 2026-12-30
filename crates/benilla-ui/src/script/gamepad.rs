//! `Benilla.gp`: the pad's read-only surface for add-ons.
//!
//! 3.3.5a has no pad, as it has no touch (see `crate::pad`), so this table is ours — it hangs off
//! the same `Benilla` root the other deviations share. The host pushes one snapshot a frame
//! ([`super::UiScript::set_gamepad`]) before the UI tick, and the verbs read the last one, so a
//! handler answering an event sees the state that raised it.
//!
//! The edges arrive as events, fired by the host as the pad reports them: `GAMEPAD_CONNECTED`,
//! `GAMEPAD_DISCONNECTED`, `GAMEPAD_BUTTON_DOWN`, `GAMEPAD_BUTTON_UP`, `GAMEPAD_STICK`,
//! `GAMEPAD_TRIGGER`, `GAMEPAD_LAYER_CHANGED`, `GAMEPAD_RADIAL_OPEN`, `GAMEPAD_RADIAL_SELECT` and
//! `GAMEPAD_RADIAL_CLOSE`. The names in their arguments are the ones the profile file spells
//! (`south`, `dpadup`, `ltrigger`, ...).
//!
//! Read-only: an add-on can observe the pad but not remap it. `consume`, `press` and
//! `setBinding` are the write half, not built.

use mlua::{Lua, Value};

use super::calls::ScriptCall;

/// The pad's state as the host last pushed it: one frame of what the verbs answer.
#[derive(Clone, Debug, PartialEq)]
pub struct GamepadView {
    /// A pad is speaking: a desktop `Gamepad` entity or the phone's bridge has seen one.
    pub connected: bool,
    /// The desktop's name for it (`gilrs`); the phone's bridge names nothing.
    pub device: Option<String>,
    /// Every button down now, by its profile name.
    pub down: Vec<&'static str>,
    /// The left stick, dead zone applied, `-1..=1` with `+y` forward.
    pub left: (f32, f32),
    /// The right stick, dead zone applied.
    pub right: (f32, f32),
    /// The left stick as the backend reports it, dead zone and all.
    pub raw_left: (f32, f32),
    /// The right stick as the backend reports it.
    pub raw_right: (f32, f32),
    /// Trigger travel, `0..=1`.
    pub lt: f32,
    pub rt: f32,
    /// The layer a press resolves in: the most recently held `switch`, else the trigger's layer,
    /// else `base`.
    pub layer: String,
    /// What each button does in `layer`, as `(button, target)`: a command name, a chord, or
    /// `mouse:<button>`/`layer:<name>` for the two other targets.
    pub bindings: Vec<(&'static str, String)>,
    /// The profile file's path, when the mount exists.
    pub profile: Option<String>,
    /// How many times the profile has been read: it moves on the file's first read and on every
    /// reload, so a verb's cached answer can tell an edit landed.
    pub revision: u64,
    /// The ring, while it is up.
    pub radial: Option<RadialView>,
}

impl Default for GamepadView {
    fn default() -> Self {
        Self {
            connected: false,
            device: None,
            down: Vec::new(),
            left: (0.0, 0.0),
            right: (0.0, 0.0),
            raw_left: (0.0, 0.0),
            raw_right: (0.0, 0.0),
            lt: 0.0,
            rt: 0.0,
            layer: "base".to_string(),
            bindings: Vec::new(),
            profile: None,
            revision: 0,
            radial: None,
        }
    }
}

/// The ring while it is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialView {
    /// The highlighted entry, 0-based; `None` until a stick or the d-pad picks one.
    pub selected: Option<usize>,
    /// The ring's entry count, so a caller can render the wedges without knowing the layout.
    pub count: usize,
}

/// The snapshot behind `Benilla.gp`, in `lua.app_data`: the host writes it once a frame, and the
/// verbs read it under a short immutable borrow, so no verb moves the model's mutation count.
pub(crate) struct GamepadFeed(std::cell::RefCell<GamepadView>);

impl Default for GamepadFeed {
    fn default() -> Self {
        Self(std::cell::RefCell::new(GamepadView::default()))
    }
}

impl GamepadFeed {
    /// Replace the snapshot.
    pub(crate) fn set(&self, view: GamepadView) {
        *self.0.borrow_mut() = view;
    }

    /// The last snapshot.
    pub(crate) fn get(&self) -> std::cell::Ref<'_, GamepadView> {
        self.0.borrow()
    }
}

/// Run `f` over the last snapshot.
fn with_view<R>(lua: &Lua, f: impl FnOnce(&GamepadView) -> R) -> R {
    let feed = lua
        .app_data_ref::<GamepadFeed>()
        .expect("gamepad feed app_data");
    let view = feed.get();
    f(&view)
}

/// A stick pair as the table `{left = {x, y}, right = {x, y}}`.
fn sticks_table(lua: &Lua, left: (f32, f32), right: (f32, f32)) -> mlua::Result<mlua::Table> {
    let out = lua.create_table()?;
    for (key, (x, y)) in [("left", left), ("right", right)] {
        let stick = lua.create_table()?;
        stick.set("x", x)?;
        stick.set("y", y)?;
        out.set(key, stick)?;
    }
    Ok(out)
}

/// Install `Benilla.gp` under the `Benilla` root, reusing that table when it is already there.
pub(crate) fn install(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    let benilla = match globals.raw_get::<Value>("Benilla")? {
        Value::Table(t) => t,
        _ => lua.create_table()?,
    };
    let gp = lua.create_table()?;
    gp.set(
        "connected",
        lua.create_function(|lua, ()| Ok(with_view(lua, |v| v.connected)))?,
    )?;
    gp.set(
        "deviceName",
        lua.create_function(|lua, ()| Ok(with_view(lua, |v| v.device.clone())))?,
    )?;
    gp.set(
        "buttonDown",
        lua.create_function(|lua, name: Value| {
            let name = match name {
                Value::String(s) => s.to_string_lossy().to_ascii_lowercase(),
                _ => return Ok(false),
            };
            Ok(with_view(lua, |v| v.down.contains(&name.as_str())))
        })?,
    )?;
    gp.set(
        "sticks",
        lua.create_function(|lua, ()| {
            with_view(lua, |v| sticks_table(lua, v.left, v.right))
        })?,
    )?;
    gp.set(
        "rawSticks",
        lua.create_function(|lua, ()| {
            with_view(lua, |v| sticks_table(lua, v.raw_left, v.raw_right))
        })?,
    )?;
    gp.set(
        "triggers",
        lua.create_function(|lua, ()| {
            with_view(lua, |v| {
                let out = lua.create_table()?;
                out.set("lt", v.lt)?;
                out.set("rt", v.rt)?;
                Ok(out)
            })
        })?,
    )?;
    gp.set(
        "layer",
        lua.create_function(|lua, ()| Ok(with_view(lua, |v| v.layer.clone())))?,
    )?;
    gp.set(
        "bindings",
        lua.create_function(|lua, ()| {
            with_view(lua, |v| {
                let out = lua.create_table()?;
                for (button, target) in &v.bindings {
                    out.set(*button, target.clone())?;
                }
                Ok(out)
            })
        })?,
    )?;
    gp.set(
        "profilePath",
        lua.create_function(|lua, ()| Ok(with_view(lua, |v| v.profile.clone())))?,
    )?;
    gp.set(
        "profileRevision",
        lua.create_function(|lua, ()| Ok(with_view(lua, |v| v.revision as i64)))?,
    )?;
    gp.set(
        "radial",
        lua.create_function(|lua, ()| {
            with_view(lua, |v| match v.radial {
                None => Ok(Value::Nil),
                Some(r) => {
                    let out = lua.create_table()?;
                    out.set("open", true)?;
                    out.set("count", r.count as i64)?;
                    match r.selected {
                        // 1-based, as Lua indexes a ring of entries.
                        Some(i) => out.set("selected", i as i64 + 1)?,
                        None => out.set("selected", Value::Nil)?,
                    }
                    Ok(Value::Table(out))
                }
            })
        })?,
    )?;
    // The first verb of the write half: a ring an add-on draws itself asks the pad for the hand a
    // stick can steer. `nil` and `false` lower it; anything else raises it, as a Lua condition
    // reads a value.
    gp.set(
        "pointer",
        lua.create_function(|lua, on: Value| {
            let on = !matches!(on, Value::Nil | Value::Boolean(false));
            super::calls::make(lua, ScriptCall::PadPointer(on));
            Ok(())
        })?,
    )?;
    // The write half: a ring an add-on draws itself owns buttons the pad would otherwise press.
    // `consume` takes a button away from the pad (its events still fire), `press` runs its binding
    // once, and `setBinding` replaces its command for the rest of the session.
    gp.set(
        "consume",
        lua.create_function(|lua, (name, on): (String, Option<Value>)| {
            let on = match on {
                None => true,
                Some(Value::Boolean(on)) => on,
                Some(Value::Nil) => false,
                Some(_) => true,
            };
            super::calls::make(lua, ScriptCall::PadConsume(name, on));
            Ok(())
        })?,
    )?;
    gp.set(
        "press",
        lua.create_function(|lua, name: String| {
            super::calls::make(lua, ScriptCall::PadPress(name));
            Ok(())
        })?,
    )?;
    gp.set(
        "setBinding",
        lua.create_function(|lua, (name, command): (String, Option<String>)| {
            super::calls::make(lua, ScriptCall::PadSetBinding(name, command));
            Ok(())
        })?,
    )?;
    benilla.set("gp", gp)?;
    globals.set("Benilla", benilla)?;
    Ok(())
}
