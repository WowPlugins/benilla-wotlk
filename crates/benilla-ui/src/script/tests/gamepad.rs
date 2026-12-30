//! `Benilla.gp`: the pad's read-only verbs answer the snapshot the host last pushed, and nothing
//! before the first push.

use super::common::script;
use crate::script::{GamepadView, RadialView};

/// A snapshot with every field set to something distinguishable.
fn pushed() -> GamepadView {
    GamepadView {
        connected: true,
        device: Some("Test Pad".to_string()),
        down: vec!["south", "ltrigger"],
        left: (0.5, -0.25),
        right: (0.0, 0.75),
        raw_left: (0.62, -0.31),
        raw_right: (0.0, 0.9),
        lt: 0.8,
        rt: 0.0,
        layer: "lt".to_string(),
        bindings: vec![("south", "ACTIONBUTTON1".to_string()), ("north", "ctrl-3".to_string())],
        profile: Some("C:/benilla/pad.txt".to_string()),
        revision: 7,
        radial: Some(RadialView {
            selected: Some(3),
            count: 12,
        }),
    }
}

#[test]
fn the_snapshot_is_what_the_verbs_answer() {
    let s = script();
    s.set_gamepad(pushed());
    assert!(s.eval::<bool>("return Benilla.gp.connected()").unwrap());
    assert_eq!(
        s.eval::<String>("return Benilla.gp.deviceName()").unwrap(),
        "Test Pad"
    );
    // The names are the profile file's, and a caller may spell them any way.
    assert!(s.eval::<bool>(r#"return Benilla.gp.buttonDown("south")"#).unwrap());
    assert!(s.eval::<bool>(r#"return Benilla.gp.buttonDown("LTrigger")"#).unwrap());
    assert!(!s.eval::<bool>(r#"return Benilla.gp.buttonDown("east")"#).unwrap());
    let left: (f64, f64) = s
        .eval("local l = Benilla.gp.sticks().left return l.x, l.y")
        .unwrap();
    assert!((left.0 - 0.5).abs() < 1e-6 && (left.1 + 0.25).abs() < 1e-6);
    let right: (f64, f64) = s
        .eval("local r = Benilla.gp.sticks().right return r.x, r.y")
        .unwrap();
    assert!(right.0.abs() < 1e-6 && (right.1 - 0.75).abs() < 1e-6);
    // The raw pair keeps the travel the dead zone took off.
    let raw: (f64, f64) = s
        .eval("local l = Benilla.gp.rawSticks().left return l.x, l.y")
        .unwrap();
    assert!((raw.0 - 0.62).abs() < 1e-6 && (raw.1 + 0.31).abs() < 1e-6);
    assert!((s.eval::<f64>("return Benilla.gp.triggers().lt").unwrap() - 0.8).abs() < 1e-6);
    assert_eq!(
        s.eval::<String>("return Benilla.gp.layer()").unwrap(),
        "lt"
    );
    assert_eq!(
        s.eval::<String>(r#"return Benilla.gp.bindings().south"#).unwrap(),
        "ACTIONBUTTON1"
    );
    assert_eq!(
        s.eval::<String>(r#"return Benilla.gp.bindings().north"#).unwrap(),
        "ctrl-3"
    );
    assert!(s
        .eval::<bool>(r#"return Benilla.gp.bindings().east == nil"#)
        .unwrap());
    assert_eq!(
        s.eval::<String>("return Benilla.gp.profilePath()").unwrap(),
        "C:/benilla/pad.txt"
    );
    assert_eq!(
        s.eval::<f64>("return Benilla.gp.profileRevision()").unwrap(),
        7.0
    );
    assert!(s.eval::<bool>("return Benilla.gp.radial().open").unwrap());
    // The ring's entries are 1-based, as Lua indexes them.
    assert_eq!(
        s.eval::<f64>("return Benilla.gp.radial().selected").unwrap(),
        4.0
    );
    assert_eq!(s.eval::<f64>("return Benilla.gp.radial().count").unwrap(), 12.0);
}

#[test]
fn before_the_first_push_the_pad_is_absent() {
    let s = script();
    assert!(!s.eval::<bool>("return Benilla.gp.connected()").unwrap());
    assert!(s
        .eval::<bool>("return Benilla.gp.deviceName() == nil")
        .unwrap());
    assert!(!s.eval::<bool>(r#"return Benilla.gp.buttonDown("south")"#).unwrap());
    assert_eq!(
        s.eval::<String>("return Benilla.gp.layer()").unwrap(),
        "base"
    );
    assert!(s
        .eval::<bool>("return next(Benilla.gp.bindings()) == nil")
        .unwrap());
    assert!(s
        .eval::<bool>("return Benilla.gp.radial() == nil")
        .unwrap());
}

#[test]
fn a_pad_snapshot_does_not_move_the_models_mutation_count() {
    // A stick moves every frame: if the snapshot lived in `Model`, every frame would re-extract
    // the whole UI. It lives beside the model instead.
    let s = script();
    let before = s.visual_epoch();
    s.set_gamepad(pushed());
    assert_eq!(s.visual_epoch(), before);
}

#[test]
fn the_write_verbs_reach_the_host_as_calls() {
    use crate::script::{set_apply, world_loan, ScriptCall};
    use std::cell::RefCell;
    thread_local! { static TAKEN: RefCell<Vec<ScriptCall>> = const { RefCell::new(Vec::new()) }; }
    fn take(_: &mlua::Lua, call: ScriptCall) -> bool {
        TAKEN.with(|t| t.borrow_mut().push(call));
        true
    }
    let s = script();
    set_apply(s.lua(), take);
    let mut host = ();
    world_loan::lend(s.lua(), &mut host, || {
        s.run(
            "Benilla.gp.consume('south') Benilla.gp.consume('east', false) \
             Benilla.gp.press('west') Benilla.gp.setBinding('north', 'TOGGLEAUTORUN') \
             Benilla.gp.setBinding('north', nil)",
        )
        .unwrap();
    });
    assert_eq!(
        TAKEN.with(|t| t.borrow().clone()),
        vec![
            ScriptCall::PadConsume("south".into(), true),
            ScriptCall::PadConsume("east".into(), false),
            ScriptCall::PadPress("west".into()),
            ScriptCall::PadSetBinding("north".into(), Some("TOGGLEAUTORUN".into())),
            ScriptCall::PadSetBinding("north".into(), None),
        ]
    );
}

#[test]
fn pointer_asks_the_host_for_the_pads_hand() {
    use crate::script::{set_apply, world_loan, ScriptCall};
    use std::cell::RefCell;
    thread_local! { static TAKEN: RefCell<Vec<ScriptCall>> = const { RefCell::new(Vec::new()) }; }
    fn take(_: &mlua::Lua, call: ScriptCall) -> bool {
        TAKEN.with(|t| t.borrow_mut().push(call));
        true
    }
    let s = script();
    set_apply(s.lua(), take);
    // The request is applied inside the call, as every verb's is, so a ring raises its cursor the
    // frame it opens; `nil` and `false` lower it, anything else raises it.
    let mut host = ();
    world_loan::lend(s.lua(), &mut host, || {
        s.run("Benilla.gp.pointer(true) Benilla.gp.pointer(nil) Benilla.gp.pointer(1)")
            .unwrap();
    });
    assert_eq!(
        TAKEN.with(|t| t.borrow().clone()),
        vec![
            ScriptCall::PadPointer(true),
            ScriptCall::PadPointer(false),
            ScriptCall::PadPointer(true),
        ]
    );
}
