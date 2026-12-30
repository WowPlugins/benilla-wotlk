//! The pad's ring, drawn: `pad.txt`'s `radial` button opens a wheel, [`crate::pad`] resolves the
//! pick, and this shows the wheel the pick is made from.
//!
//! Drawn **not** through the FrameXML/Lua engine, for [`crate::touch::joystick`]'s reasons: the
//! ring is part of the pad, not of the game's interface. It must survive TOGGLEUI, an addon must
//! not be able to move or break it, and a finger must never have to reach it through the Lua
//! hit-test. It is the device layer's own surface, so it draws in the same append lane
//! ([`crate::ui_pass::UiQuads::overlays`], cleared every frame) and in the same visual language as
//! the stick and the overlay buttons: translucent discs, the game's own sun-gold for the pick.
//!
//! The shape is a dark wheel with a gold rim, every entry's name on its wedge, the highlighted
//! entry's name repeating in the middle where a thumb does not cover it. Nothing is emitted while
//! the ring is down — "the ring is not up" is the lane's clear, exactly as the stick's fade-out is.
//!
//! The z band sits under the touch layer's (the stick's `u64::MAX - 4`, the buttons' `MAX - 7`):
//! while the ring is up it owns the pad, so the stick has no finger and the two never show at once,
//! and the ordering is decided rather than accidental.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use benilla_ui::script::{JustifyH, JustifyV, Outline, TextWrap};

use crate::pad::{PadMapper, RADIAL_ITEMS};
use crate::ui_pass::{UiQuad, UiQuads};
use crate::ui_text::{layout_text_quads, FontSpec, Justify, TextSeat, UiFontAtlas};

/// The ring's radius, a fraction of the window's shorter side: a wheel that fills the screen's
/// middle without meeting the action bars at its rim.
const RING_FRACTION: f32 = 0.26;

/// Where an entry's name sits: a fraction of the radius, inside the disc and clear of the middle.
const LABEL_FRACTION: f32 = 0.70;

/// The picked entry's marker, a fraction of the radius out: just inside the rim, at its wedge.
const MARKER_FRACTION: f32 = 0.90;

/// The rim's width, logical px — [`crate::touch::joystick`]'s `RING_PX` convention.
const RIM_PX: f32 = 2.0;

/// An entry's name size, a fraction of the radius: the wheel scales as one thing, so the names do
/// too, and the band keeps them legible on a phone and a desktop window alike.
const LABEL_SCALE: f32 = 0.055;
const LABEL_MIN: f32 = 10.0;
const LABEL_MAX: f32 = 22.0;

/// The middle's name is the entry's own, a size up: the one line a thumb never covers.
const TITLE_SCALE: f32 = 1.35;

/// The marker's diameter, a fraction of the radius.
const MARKER_SCALE: f32 = 0.05;

/// The world dims behind the wheel, so the names read over grass and sky alike.
const WASH: [f32; 4] = [0.0, 0.0, 0.0, 0.20];
/// The wheel's face, under the rim.
const DISC: [f32; 4] = [0.0, 0.0, 0.0, 0.45];
/// The rim and the pick: the game's selection gold (`ffd100`).
const GOLD: [f32; 4] = [1.0, 0.82, 0.0, 1.0];
/// The rim is a trim, not a highlight.
const RIM: [f32; 4] = [1.0, 0.82, 0.0, 0.55];
/// An entry no stick points at.
const NAME: [f32; 4] = [1.0, 1.0, 1.0, 0.95];

/// The ring's paint lane, under the touch layer's keys (the stick's and the buttons').
const RING_Z: u64 = u64::MAX - 16;

pub(crate) struct RadialHudPlugin;

impl Plugin for RadialHudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            // The touch layer's own slot ([`crate::touch::joystick`]): the append lane's per-frame
            // rebuild, between the fading screen's layer and the cursor's. No cross-schedule
            // `.after` for the pad's poll — that runs in `Update`, and this in `PostUpdate`.
            drive_radial
                .after(crate::cinematic::FadeLayer)
                .before(crate::cursor::SoftwareCursorPaint)
                .in_set(crate::screen_layer::LayerPaints)
                .in_set(crate::game_loop::RenderStep::Layers),
        );
    }
}

/// The wheel's paint for this frame: the wash, the discs, the names, and the pick's marker.
fn drive_radial(
    // An `Option` like the touch layer's settings read: not every test app builds the pad.
    mapper: Option<Res<PadMapper>>,
    // An `Option` for the touch overlay's reason: the settings plugin is not in every test app.
    // The panel is a modal device surface, so the wheel stays off it as the overlay buttons do.
    settings: Option<Res<crate::android_settings::AndroidSettings>>,
    // The text engine first owns the client's fonts; with none there is no name to draw, and a
    // blank wheel says nothing.
    atlas: Option<Res<UiFontAtlas>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut quads: ResMut<UiQuads>,
) {
    if settings.as_deref().is_some_and(|s| s.open) {
        return;
    }
    let Some(selected) = mapper.as_ref().and_then(|m| m.radial_state()) else {
        return; // no ring: the lane's clear drops last frame's wheel
    };
    let (Some(atlas), Ok(window)) = (atlas, windows.single()) else {
        return;
    };
    let win = Vec2::new(window.width(), window.height());
    let centre = win * 0.5;
    let r = ring_radius(win);

    // The dim, then the gold rim under a black disc `RIM_PX` in from its edge: what is left of the
    // rim is the ring the wheel reads as.
    quads
        .overlays
        .push(fill(Rect::from_corners(Vec2::ZERO, win), RING_Z, WASH));
    quads
        .overlays
        .push(disc(centre, r * 2.0, RIM, RING_Z + 1));
    quads
        .overlays
        .push(disc(centre, r * 2.0 - RIM_PX * 2.0, DISC, RING_Z + 2));

    let n = RADIAL_ITEMS.len();
    let label_px = (r * LABEL_SCALE).clamp(LABEL_MIN, LABEL_MAX);
    let mut e = atlas.lock();
    for (i, (name, _)) in RADIAL_ITEMS.iter().enumerate() {
        let picked = selected == Some(i);
        let colour = if picked { GOLD } else { NAME };
        // The picked name is one key up, so a long name crossing its neighbour still reads.
        let z = RING_Z + if picked { 4 } else { 3 };
        quads.overlays.extend(layout_text_quads(
            &mut e,
            name,
            one_line(slot_centre(i, n, centre, r * LABEL_FRACTION), label_px),
            colour,
            Justify {
                h: JustifyH::Center,
                v: JustifyV::Middle,
            },
            z,
            font(label_px),
            TextSeat::Exact,
        ));
    }
    if let Some(i) = selected {
        quads.overlays.push(disc(
            slot_centre(i, n, centre, r * MARKER_FRACTION),
            r * MARKER_SCALE,
            GOLD,
            RING_Z + 4,
        ));
        let name = RADIAL_ITEMS.get(i).map_or("", |item| item.0);
        quads.overlays.extend(layout_text_quads(
            &mut e,
            name,
            one_line(centre, label_px * TITLE_SCALE),
            GOLD,
            Justify {
                h: JustifyH::Center,
                v: JustifyV::Middle,
            },
            RING_Z + 5,
            font(label_px * TITLE_SCALE),
            TextSeat::Exact,
        ));
    }
}

/// The wheel's radius for a window.
fn ring_radius(win: Vec2) -> f32 {
    RING_FRACTION * win.x.min(win.y)
}

/// The centre of entry `i` of `n` on a wheel of `radius` about `centre`: clockwise from straight
/// up, the order [`crate::pad`]'s `radial_index` picks in. Screen y is down, so up is `-y`.
fn slot_centre(i: usize, n: usize, centre: Vec2, radius: f32) -> Vec2 {
    let step = std::f32::consts::TAU / n.max(1) as f32;
    let a = i as f32 * step;
    centre + Vec2::new(a.sin(), -a.cos()) * radius
}

/// One line of text seated on `at`: a zero-width rect keeps `Center` at `at.x` (the line shifts by
/// half its width), and the rect is one line tall, so `Middle` centres the block on `at.y`.
fn one_line(at: Vec2, px: f32) -> Rect {
    Rect::new(at.x, at.y - px * 0.5, at.x, at.y + px * 0.5)
}

/// The face and size a name draws with: the client's own Friz Quadrata, outlined so it reads over
/// the world, as a tooltip's does.
fn font(px: f32) -> FontSpec<'static> {
    FontSpec {
        path: None,
        height: Some(px),
        outline: Outline::Normal,
        alpha_gradient: None,
        spacing: 0.0,
        wrap: TextWrap::default(),
    }
}

/// One circular quad of `diameter` at `centre` ([`crate::touch::joystick`]'s disc).
fn disc(centre: Vec2, diameter: f32, color: [f32; 4], z_key: u64) -> UiQuad {
    let r = diameter * 0.5;
    UiQuad {
        rect: Rect::from_corners(centre - Vec2::splat(r), centre + Vec2::splat(r)),
        z_key,
        color,
        circular: true,
        ..default()
    }
}

/// One rectangular quad.
fn fill(rect: Rect, z_key: u64, color: [f32; 4]) -> UiQuad {
    UiQuad {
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

    /// Entry 0 is the top of the wheel and the rest run clockwise, the order the pad's
    /// `radial_index` resolves a stick into: the two must agree or a stick points at one name and
    /// picks another.
    #[test]
    fn the_slots_run_clockwise_from_the_top() {
        let c = Vec2::splat(100.0);
        let r = 50.0;
        let top = slot_centre(0, 4, c, r);
        assert!((top - Vec2::new(100.0, 50.0)).length() < 1e-3);
        let right = slot_centre(1, 4, c, r);
        assert!((right - Vec2::new(150.0, 100.0)).length() < 1e-3);
        let bottom = slot_centre(2, 4, c, r);
        assert!((bottom - Vec2::new(100.0, 150.0)).length() < 1e-3);
        let left = slot_centre(3, 4, c, r);
        assert!((left - Vec2::new(50.0, 100.0)).length() < 1e-3);
        // Every slot stands on the ring.
        for i in 0..RADIAL_ITEMS.len() {
            let d = (slot_centre(i, RADIAL_ITEMS.len(), c, r) - c).length();
            assert!((d - r).abs() < 1e-3, "slot {i} is off the ring");
        }
    }

    /// The wheel fits the window: its disc lands inside the shorter side, with the names inside the
    /// disc and the marker inside the rim.
    #[test]
    fn the_wheel_fits_the_window() {
        let w = win();
        let r = ring_radius(w);
        assert!(r * 2.0 < w.y, "the disc fits the short side");
        assert!(r * LABEL_FRACTION + LABEL_MAX < r, "a name sits inside the rim");
        assert!(r * MARKER_FRACTION + r * MARKER_SCALE * 0.5 < r, "the marker sits inside the rim");
        // A phone held upright is no window this draws in, but a square one still answers a radius.
        assert!(ring_radius(Vec2::splat(800.0)) > 0.0);
    }

    /// The names are sized off the wheel, inside the legible band at both extremes.
    #[test]
    fn the_names_scale_with_the_wheel() {
        for (w, want) in [
            (Vec2::new(2366.0, 1156.0), (ring_radius(win()) * LABEL_SCALE)),
            (Vec2::new(320.0, 240.0), LABEL_MIN),
            (Vec2::new(4000.0, 3000.0), LABEL_MAX),
        ] {
            let got = (ring_radius(w) * LABEL_SCALE).clamp(LABEL_MIN, LABEL_MAX);
            assert!((got - want).abs() < 1e-3, "{w:?}: {got} != {want}");
        }
    }

    /// A name's rect is one line tall and no wider, so `Center`/`Middle` seat it on the point.
    #[test]
    fn a_name_is_seated_on_its_point() {
        let at = Vec2::new(40.0, 70.0);
        let rect = one_line(at, 12.0);
        assert_eq!(rect.width(), 0.0);
        assert_eq!(rect.height(), 12.0);
        assert_eq!(rect.center(), at);
    }
}
