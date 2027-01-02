//! The touch-layer overlay buttons: small translucent circles fixed to the top-right corner,
//! each standing for one device-level control. The first is the soft-keyboard toggle — the
//! keyboard is a device surface, not part of the game's interface, so its switch lives beside
//! the stick's layer, not inside FrameXML (the same reasoning [`super::joystick`] records for
//! the stick itself: it must survive TOGGLEUI, must not be reachable by an addon, and must not
//! go through the Lua hit-test).
//!
//! The tap lifecycle rides the arbiter ([`super::classify_touches`]): a finger that comes down
//! inside a button's circle is claimed as [`super::Role::Overlay`] — driving nothing while held
//! — and, if it lifts as a tap (the arbiter's same age/travel test a world tap uses), publishes
//! [`OverlayTap`]. Consumers flip their device state on the message; the keyboard's is
//! [`crate::android_keyboard`]. A finger that moves *past* the tap budget instead drags the
//! button: the column is the player's to place, and the offsets and the size step live in
//! [`crate::android_prefs::UiPrefs`].
//!
//! Drawing copies [`super::joystick`]'s two-disc ring, in the same append lane (`UiQuads::
//! overlays`, rebuilt every frame) one z-step below the stick's — the stick only exists while a
//! thumb holds it, so the two can never actually collide, and a fixed lane relationship keeps
//! the order decided rather than accidental. Pressing lights the button up (the inner disc's
//! alpha rises) the same way the stick's knob brightens under a thumb.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::android_prefs::UiPrefs;

/// Which overlay button a tap landed on. Grows with the buttons; the settings entry the native
/// settings screen will hang off lands here as another variant.
#[derive(Message, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum OverlayTap {
    /// Toggle the soft keyboard.
    Keyboard,
    /// Open the native settings screen ([`crate::android_settings`]).
    Settings,
}

/// Button radius, logical px. Sized to a thumb: comfortably over the arbiter's tap-distance
/// budget (`JoystickCfg::tap_max_px`), so a finger landing anywhere in the circle lifts inside
/// it too — the tap test measures travel, not containment, and a button this size makes the
/// distinction moot.
const BUTTON_R: f32 = 34.0;
/// Inset from the top-right corner, logical px, to the first button's rim.
const MARGIN: f32 = 14.0;
/// Vertical gap between buttons' circles.
const SPACING: f32 = 10.0;
/// The white ring's width, the same convention [`super::joystick::RING_PX`] uses.
const RING_PX: f32 = 2.0;

/// The paint lane, one step below the stick's ([`super::joystick::STICK_Z`] = `u64::MAX - 4`):
/// ring at `MAX - 7`, disc at `MAX - 6`.
const BUTTON_Z: u64 = u64::MAX - 7;

/// The centre of button `n` (0 = topmost), logical px, y-down — the space `Touch::position()`
/// reports. Top-right column, forced-landscape client: the corner a thumb doesn't reach while
/// steering (the stick owns the bottom-left) and the login screen's fields don't cover. The
/// player's drag offset ([`UiPrefs`]) moves the whole column's members individually; the size
/// step scales radius, inset and gap together.
fn button_centre(n: usize, win: Vec2, prefs: &UiPrefs) -> Vec2 {
    let r = BUTTON_R * prefs.scale;
    let m = MARGIN * prefs.scale;
    let sp = SPACING * prefs.scale;
    let default = Vec2::new(
        win.x - m - r,
        m + r + n as f32 * (r * 2.0 + sp),
    );
    default + button_offset(n, prefs)
}

/// The player's drag offset for button `n`.
fn button_offset(n: usize, prefs: &UiPrefs) -> Vec2 {
    match n {
        0 => prefs.keyboard,
        _ => prefs.settings,
    }
}

/// Does a touchdown at `pos` (y-down logical px) land on overlay button `n`? `win` is the
/// window's logical size. A pure function so the arbiter's claim and the tests share one
/// definition of "on the button".
fn hits_button(n: usize, pos: Vec2, win: Vec2, prefs: &UiPrefs) -> bool {
    (pos - button_centre(n, win, prefs)).length() <= BUTTON_R * prefs.scale
}

/// Which overlay button, if any, a touchdown at `pos` claims. The arbiter calls this before the
/// FrameXML hit-test — a button must be clickable even when an addon parks a full-screen frame
/// over the corner (the same full-screen-frame failure mode the joystick zone documents).
pub(crate) fn hit(pos: Vec2, win: Vec2, prefs: &UiPrefs) -> Option<OverlayTap> {
    if hits_button(0, pos, win, prefs) {
        Some(OverlayTap::Keyboard)
    } else if hits_button(1, pos, win, prefs) {
        Some(OverlayTap::Settings)
    } else {
        None
    }
}

pub(super) struct OverlayButtonPlugin;

impl Plugin for OverlayButtonPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OverlayTap>().add_systems(
            PostUpdate,
            // Same lane and slot shape as the stick's paint ([`super::joystick`]): the append
            // lane's per-frame rebuild, ordered between the fading screen's and the cursor's
            // layer writes. No cross-schedule `.after` — the arbiter runs in `Update`, this in
            // `PostUpdate`, which is already after it.
            drive_overlay_paint
                .after(crate::game_world::cinematic::FadeLayer)
                .before(crate::ui_host::cursor::SoftwareCursorPaint)
                .in_set(crate::ui_host::screen_layer::LayerPaints)
                .in_set(crate::game_loop::RenderStep::Layers),
        );
    }
}

/// The buttons' paint. Cleared-and-rebuilt each frame like every overlay quad: "no touch layer"
/// (`JoystickCfg::enabled` off — desktop without `WOW_TOUCH=1`) is simply "emit nothing", the
/// same shape that makes the stick fade out on lift. A finger holding a button brightens *that
/// button's* inner disc, giving the press feedback a real toggle button owes.
///
/// The icons are a few geometry quads each (the text engine is not loaded here, and the buttons
/// must survive TOGGLEUI): the keyboard is three keycap rows' bars, the settings a ring around a
/// dot — a dial's face, close enough at 34 px of translucent circle.
fn drive_overlay_paint(
    cfg: Res<super::JoystickCfg>,
    prefs: Res<UiPrefs>,
    // An `Option` like the arbiter's: the settings plugin is not in every test app's build.
    // While the settings panel is open the modal owns the screen — the buttons hide, or their
    // corner column would float above the panel's wash.
    settings: Option<Res<crate::android_settings::AndroidSettings>>,
    fingers: Res<super::Fingers>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut quads: ResMut<crate::ui_host::pass::UiQuads>,
) {
    if !cfg.enabled || settings.as_deref().is_some_and(|s| s.open) {
        return;
    }
    let Ok(window) = window.single() else {
        return;
    };
    let win = Vec2::new(window.width(), window.height());
    // Which button (if any) an overlay finger is holding: the finger's *current* position, not
    // its claim — a slide off the button lights neither, matching the tap rule where a slide
    // never fires the control.
    let held = fingers
        .active
        .iter()
        .filter(|f| f.role == super::Role::Overlay)
        .find_map(|f| hit(f.pos, win, &prefs));

    button(0, held == Some(OverlayTap::Keyboard), win, &prefs, &mut quads);
    // Three bars across the disc's middle: the keyboard's keycap rows.
    let c = button_centre(0, win, &prefs);
    let r = BUTTON_R * prefs.scale;
    for (i, (w, dy)) in [(0.62, -0.30), (0.62, 0.0), (0.62, 0.30)].iter().enumerate() {
        let w = r * w;
        quads.overlays.push(quad(
            Rect::from_center_size(c + Vec2::new(0.0, r * dy), Vec2::new(w, 3.0)),
            BUTTON_Z + 2 + i as u64,
            [1.0, 1.0, 1.0, 0.55],
        ));
    }

    button(1, held == Some(OverlayTap::Settings), win, &prefs, &mut quads);
    // A ring and a centre dot: the dial face.
    let c = button_centre(1, win, &prefs);
    quads.overlays.push(disc(c, BUTTON_R * prefs.scale, [1.0, 1.0, 1.0, 0.55], BUTTON_Z + 2));
    quads.overlays.push(disc(c, BUTTON_R * prefs.scale * 0.55, [0.1, 0.1, 0.1, 0.30], BUTTON_Z + 3));
    quads.overlays.push(disc(c, BUTTON_R * prefs.scale * 0.30, [1.0, 1.0, 1.0, 0.60], BUTTON_Z + 4));
}

/// One button's two-disc ring at slot `n`, the inner disc's alpha raised while `pressed`.
fn button(
    n: usize,
    pressed: bool,
    win: Vec2,
    prefs: &UiPrefs,
    quads: &mut crate::ui_host::pass::UiQuads,
) {
    let disc_alpha = if pressed { 0.40 } else { 0.22 };
    let centre = button_centre(n, win, prefs);
    let r = BUTTON_R * prefs.scale;
    quads.overlays.push(disc(centre, r * 2.0, [1.0, 1.0, 1.0, 0.25], BUTTON_Z));
    quads.overlays.push(disc(
        centre,
        r * 2.0 - RING_PX * 2.0,
        [0.0, 0.0, 0.0, disc_alpha],
        BUTTON_Z + 1,
    ));
}

/// One circular quad filling `diameter` at `centre` — [`super::joystick`]'s `disc`, local so the
/// button's geometry stays self-contained.
fn disc(centre: Vec2, diameter: f32, color: [f32; 4], z_key: u64) -> crate::ui_host::pass::UiQuad {
    crate::ui_host::pass::UiQuad {
        rect: Rect::from_center_size(centre, Vec2::splat(diameter)),
        z_key,
        color,
        circular: true,
        ..default()
    }
}

/// One rectangular quad — the bars the icons draw their lines with (`circular` off: a 3 px bar
/// under the inscribed-circle mask would be clipped to nothing).
fn quad(rect: Rect, z_key: u64, color: [f32; 4]) -> crate::ui_host::pass::UiQuad {
    crate::ui_host::pass::UiQuad {
        rect,
        z_key,
        color,
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win() -> Vec2 {
        Vec2::new(2366.0, 1156.0)
    }

    /// Button 0 sits at the top-right corner: the centre hits, a point far from the corner
    /// doesn't, and neither does the extreme opposite corner.
    #[test]
    fn the_keyboard_button_is_hit_at_its_centre_only() {
        let w = win();
        let p = UiPrefs::default();
        let c = button_centre(0, w, &p);
        assert_eq!(hit(c, w, &p), Some(OverlayTap::Keyboard));
        assert_eq!(
            hit(c + Vec2::splat(BUTTON_R * 0.5), w, &p),
            Some(OverlayTap::Keyboard)
        );
        assert_eq!(hit(Vec2::new(w.x * 0.5, w.y * 0.5), w, &p), None);
        assert_eq!(hit(Vec2::ZERO, w, &p), None);
    }

    /// The centre formula: first button top-right, `MARGIN` in from each edge, column going
    /// down with a `SPACING` gap — the geometry the paint and the arbiter must agree on. A drag
    /// offset moves the button, and the scale step scales its reach.
    #[test]
    fn the_first_button_sits_margin_inset_from_the_top_right() {
        let w = win();
        let p = UiPrefs::default();
        let c = button_centre(0, w, &p);
        assert!((c.x - (w.x - MARGIN - BUTTON_R)).abs() < f32::EPSILON);
        assert!((c.y - (MARGIN + BUTTON_R)).abs() < f32::EPSILON);
        // A second button, when one lands, must clear the first's circle.
        let c1 = button_centre(1, w, &p);
        assert!(c1.y - c.y >= BUTTON_R * 2.0 + SPACING - f32::EPSILON);

        // The player's offset moves the button by exactly that much.
        let moved = UiPrefs {
            keyboard: Vec2::new(-60.0, 40.0),
            ..Default::default()
        };
        let c = button_centre(0, w, &moved);
        assert!((c.x - (w.x - MARGIN - BUTTON_R + moved.keyboard.x)).abs() < f32::EPSILON);
        assert!((c.y - (MARGIN + BUTTON_R + moved.keyboard.y)).abs() < f32::EPSILON);

        // A smaller scale pulls the radius in with it.
        let small = UiPrefs {
            scale: 0.8,
            ..Default::default()
        };
        let c_small = button_centre(0, w, &small);
        let reach = BUTTON_R * small.scale;
        assert!(
            (c_small - Vec2::new(w.x - MARGIN * small.scale - BUTTON_R * small.scale, MARGIN * small.scale + BUTTON_R * small.scale)).length() < f32::EPSILON,
            "the small step's default spot scales inset and radius together"
        );
        assert!(hits_button(0, c_small, w, &small));
        assert!(!hits_button(0, c_small + Vec2::splat(reach + 1.0), w, &small));
    }
}
