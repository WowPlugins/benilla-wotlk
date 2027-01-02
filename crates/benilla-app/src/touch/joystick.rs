//! The on-screen stick, drawn as [`crate::ui_host::pass::UiQuad`]s in the UI pass's append lane.
//!
//! Drawn **not** through the FrameXML/Lua engine, deliberately. The stick is part of the device's
//! input hardware, not part of the game's interface: it must survive TOGGLEUI, it must not be
//! reachable (or breakable) by an addon, it must not consume a click through the UI hit-test — if
//! it did, [`super::classify_touches`] would classify the thumb as [`super::Role::Ui`] and the
//! stick could never claim its own finger — and it must draw before the Lua VM is even alive, since
//! you can steer on the character screen. Every one of those is a reason not to be a Frame.
//!
//! It is a **floating** stick: the base appears centred wherever the thumb lands inside the zone
//! and fades out when it lifts, so there is no fixed target to hunt for.
//!
//! The paint rides the append lane's per-frame rebuild (`UiQuads::overlays`, cleared every frame
//! in [`crate::ui_host::pass::OverlayClear`]), so "hide the stick" is simply "emit no quads this frame" —
//! there is nothing to park off-screen and nothing to fade back in. Two circular quads (a white
//! ring over a black disc) make the base; the knob is a third above them. The z key sits one below
//! the capture's cursor icon ([`crate::ui_host::script::extract`]'s `u64::MAX`), above every FrameXML
//! frame's key, in the UI's layer.

use bevy::prelude::*;

use super::{JoystickAnchor, JoystickCfg, TouchMove};

/// Above every FrameXML frame's key, below the held-cursor icon's `u64::MAX`: the base and the
/// knob's keys step up from here, the topmost landing two below the cursor's own.
const STICK_Z: u64 = u64::MAX - 4;

/// Base diameter as a multiple of the deflection radius. The ring is drawn a little larger than
/// the radius at which the stick reads full travel, so "pushed all the way" happens *inside* the
/// ring rather than at its rim — hitting full deflection with thumb to spare feels correct;
/// hitting it exactly at the edge feels like the stick ran out. Two, the reference touch port's
/// own reading (`inilla-core`'s ring rides `stick_radius` itself): the rim stands where the
/// deflection runs out, which at `56`'s radius holds the whole stick inside a ~120-logical-px
/// circle, a third of the phone's width.
const BASE_SCALE: f32 = 2.0;
const KNOB_SCALE: f32 = 0.9;

/// The white ring's width, logical px, the inner black disc stands 2× in from the base's rim.
const RING_PX: f32 = 2.0;

pub(super) struct JoystickVisualsPlugin;

impl Plugin for JoystickVisualsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            // No ordering anchor needed against `classify_touches`: it runs in `Update` and this
            // reads what it wrote, and `PostUpdate` is already after `Update` — a cross-schedule
            // `.after(TouchInputSet)` would name a set that does not exist in this schedule, and
            // the build dies on the dangling reference (0 cycles, `FlatDependencySort(Cycle)`).
            //
            // The paint sits in the layer chain between the fading screen's and the device
            // cursor's, the order its z keys read: the stick's quads ride `u64::MAX`'s lane under
            // the cursor's icon and over every FrameXML frame's key, so its write lands after the
            // layers' (`FadeLayer`, whose members append under it) and before the cursor's, whose
            // icon is the lane's top.
            drive_stick
                .after(crate::game_world::cinematic::FadeLayer)
                .before(crate::ui_host::cursor::SoftwareCursorPaint)
                .in_set(crate::ui_host::screen_layer::LayerPaints)
                .in_set(crate::game_loop::RenderStep::Layers),
        );
    }
}

/// A circular quad filling `rect`, the pass's inscribed-circle mask (`UiQuad::circular`).
fn disc(centre: Vec2, diameter: f32, color: [f32; 4], z_key: u64) -> crate::ui_host::pass::UiQuad {
    let r = diameter * 0.5;
    crate::ui_host::pass::UiQuad {
        rect: Rect::from_corners(centre - Vec2::splat(r), centre + Vec2::splat(r)),
        z_key,
        color,
        circular: true,
        ..default()
    }
}

/// The stick's paint: the base where the thumb is holding it, the knob at its deflection.
fn drive_stick(
    cfg: Res<JoystickCfg>,
    anchor: Res<JoystickAnchor>,
    mv: Res<TouchMove>,
    mut quads: ResMut<crate::ui_host::pass::UiQuads>,
) {
    if !cfg.enabled {
        return;
    }
    let Some(centre) = anchor.centre else {
        // No finger on the stick: the append lane's clear drops last frame's quads, which is the
        // whole fade-out.
        return;
    };
    let base = cfg.radius * BASE_SCALE;
    let knob = cfg.radius * KNOB_SCALE;

    // The deflection, y-up in the movement model, back to the screen's y-down.
    let offset = Vec2::new(mv.analog.x, -mv.analog.y) * (cfg.radius * 0.5);

    // The white ring over the black disc: the inner disc stands `RING_PX` in from the rim, so the
    // ring reads `RING_PX` wide.
    quads.overlays.push(disc(
        centre,
        base,
        [1.0, 1.0, 1.0, 0.25],
        STICK_Z,
    ));
    quads.overlays.push(disc(
        centre,
        base - RING_PX * 2.0,
        [0.0, 0.0, 0.0, 0.18],
        STICK_Z + 1,
    ));
    quads.overlays.push(disc(
        centre + offset,
        knob,
        [1.0, 1.0, 1.0, 0.35],
        STICK_Z + 2,
    ));
}
