//! The pad's ring, drawn: `pad.txt`'s `radial` button opens a wheel, [`crate::pad`] resolves the
//! pick, and this shows the wheel the pick is made from.
//!
//! Drawn **not** through the FrameXML/Lua engine, for [`crate::touch::joystick`]'s reasons: the
//! ring is part of the pad, not of the game's interface. It must survive TOGGLEUI, an addon must
//! not be able to move or break it, and a finger must never have to reach it through the Lua
//! hit-test. It is the device layer's own surface, so it draws in the same append lane
//! ([`crate::ui_host::pass::UiQuads::overlays`], cleared every frame) and in the same visual language as
//! the stick and the overlay buttons: translucent discs, the game's own sun-gold for the pick.
//!
//! The shape is a dark wheel with a gold rim carrying one disc per entry — the entry's mark drawn
//! from geometry, its name written radially outside it — with the pick's disc grown and rimmed in
//! gold and the pick's name repeating in the middle where a thumb does not cover it. Nothing is
//! emitted while the ring is down — "the ring is not up" is the lane's clear, exactly as the
//! stick's fade-out is.
//!
//! The z band sits under the touch layer's (the stick's `u64::MAX - 4`, the buttons' `MAX - 7`):
//! while the ring is up it owns the pad, so the stick has no finger and the two never show at once,
//! and the ordering is decided rather than accidental.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use benilla_ui::script::{JustifyH, JustifyV, Outline, TextWrap};

use crate::pad::{PadMapper, RADIAL_ITEMS};
use crate::ui_host::pass::{UiQuad, UiQuads};
use benilla_ui::text::layout::FontSpec;
use crate::ui_host::text::{layout_text_quads, Justify, TextSeat, UiFontAtlas};

/// The ring's radius, a fraction of the window's shorter side: a third of the screen, so twelve
/// names sit clear of each other and of a thumb resting at the middle.
const RING_FRACTION: f32 = 0.33;

/// Where an entry's disc sits: a fraction of the radius, inside the rim and clear of the middle.
const SLOT_FRACTION: f32 = 0.62;

/// An entry disc's radius, a fraction of the wheel's. Twelve of them stand around the ring: the
/// chord between two neighbours is `2 · SLOT_FRACTION · sin(π/12)` ≈ `0.32`, and two discs need
/// `2 · SLOT_RADIUS` — the discs never meet.
const SLOT_RADIUS: f32 = 0.115;

/// The pick's disc, a size up: the wheel says which entry a release would take without the gold
/// rim having to carry it alone.
const SLOT_PICK_GROW: f32 = 1.12;

/// An entry's mark, its half-size as a fraction of the wheel's radius.
const ICON_FRACTION: f32 = 0.052;

/// Where an entry's name sits: a fraction of the radius, radially outside its disc.
const LABEL_FRACTION: f32 = 0.86;

/// The rim's width, logical px — [`crate::touch::joystick`]'s `RING_PX` convention.
const RIM_PX: f32 = 2.0;

/// An entry's name size, a fraction of the radius: the wheel scales as one thing, so the names do
/// too, and the band keeps them legible on a phone and a desktop window alike.
const LABEL_SCALE: f32 = 0.055;
const LABEL_MIN: f32 = 10.0;
const LABEL_MAX: f32 = 22.0;

/// The middle's name is the entry's own, a size up: the one line a thumb never covers.
const TITLE_SCALE: f32 = 1.35;

/// The world dims behind the wheel, so the names read over grass and sky alike.
const WASH: [f32; 4] = [0.0, 0.0, 0.0, 0.20];
/// The wheel's face, under the rim and under the entry discs.
const DISC: [f32; 4] = [0.0, 0.0, 0.0, 0.45];
/// An entry disc no stick points at: the wheel's face, lifted just enough to read as a button.
const SLOT: [f32; 4] = [0.06, 0.06, 0.07, 0.72];
/// The pick's disc: warm, the way a lit button is.
const SLOT_PICKED: [f32; 4] = [0.20, 0.15, 0.04, 0.85];
/// The rim and the pick: the game's selection gold (`ffd100`).
const GOLD: [f32; 4] = [1.0, 0.82, 0.0, 1.0];
/// The rim is a trim, not a highlight.
const RIM: [f32; 4] = [1.0, 0.82, 0.0, 0.55];
/// An entry disc's own edge, a shade under the wheel's rim: twelve of them at full strength would
/// read as a gold cage.
const SLOT_RIM: [f32; 4] = [1.0, 0.82, 0.0, 0.28];
/// A mark or a name no stick points at.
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
                .after(crate::game_world::cinematic::FadeLayer)
                .before(crate::ui_host::cursor::SoftwareCursorPaint)
                .in_set(crate::ui_host::screen_layer::LayerPaints)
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
        let slot = slot_centre(i, n, centre, r * SLOT_FRACTION);
        // Every entry is its own disc: a mark on the wheel's face alone was a word to read, and a
        // word is what a thumb covers and an eye skips — the pick has to be a thing to aim at.
        let radius = r * SLOT_RADIUS * if picked { SLOT_PICK_GROW } else { 1.0 };
        let edge = if picked { GOLD } else { SLOT_RIM };
        quads.overlays.push(disc(slot, radius * 2.0, edge, RING_Z + 2));
        quads
            .overlays
            .push(disc(slot, radius * 2.0 - RIM_PX * 2.0, if picked { SLOT_PICKED } else { SLOT }, RING_Z + 3));
        mark(
            i,
            slot,
            radius * (ICON_FRACTION / SLOT_RADIUS),
            RING_Z + 4,
            if picked { GOLD } else { NAME },
            &mut quads,
        );
        // The name, radially outside its disc and clear of the icons: a name written across the
        // mark it belongs to is the one thing a wheel of small discs cannot afford.
        quads.overlays.extend(layout_text_quads(
            &mut e,
            name,
            one_line(slot_centre(i, n, centre, r * LABEL_FRACTION), label_px),
            if picked { GOLD } else { NAME },
            Justify {
                h: JustifyH::Center,
                v: JustifyV::Middle,
            },
            RING_Z + if picked { 6 } else { 5 },
            font(label_px),
            TextSeat::Exact,
        ));
    }
    if let Some(i) = selected {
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
            RING_Z + 7,
            font(label_px * TITLE_SCALE),
            TextSeat::Exact,
        ));
    }
}

/// One entry's mark, drawn from geometry quads inside `at`'s `2h × 2h` box.
///
/// The wheel owns no textures — it is a device surface, and a mark that had to wait on an asset
/// would blink out exactly when the player opens the ring. So each of the twelve is a handful of
/// discs and bars, in the same language the overlay buttons' icons speak: a shape a thumb-sized
/// eye can name at a glance.
fn mark(i: usize, at: Vec2, h: f32, z: u64, colour: [f32; 4], quads: &mut UiQuads) {
    match i {
        // Character: a head over a pair of shoulders.
        0 => {
            quads.overlays.push(disc(at + Vec2::new(0.0, -0.45 * h), h * 0.85, colour, z));
            bar(quads, at + Vec2::new(0.0, 0.55 * h), Vec2::new(h * 1.5, h * 0.85), z, colour);
        }
        // Bags: a satchel's body under its handle.
        1 => {
            frame(
                quads,
                Rect::from_center_size(at + Vec2::new(0.0, 0.20 * h), Vec2::new(h * 1.6, h * 1.3)),
                h * 0.22,
                z,
                colour,
            );
            bar(quads, at + Vec2::new(0.0, -0.65 * h), Vec2::new(h * 0.8, h * 0.22), z, colour);
        }
        // Spellbook: a closed cover, its spine, and two lines of a page.
        2 => {
            frame(
                quads,
                Rect::from_center_size(at, Vec2::new(h * 1.5, h * 1.8)),
                h * 0.2,
                z,
                colour,
            );
            bar(quads, at + Vec2::new(-0.10 * h, 0.0), Vec2::new(h * 0.16, h * 1.8), z, colour);
            for dy in [-0.35, 0.15] {
                bar(quads, at + Vec2::new(0.32 * h, dy * h), Vec2::new(h * 0.5, h * 0.14), z, colour);
            }
        }
        // Talents: three branches of a tree, rising to the right.
        3 => {
            for (k, tall) in [0.7_f32, 1.1, 1.5].iter().enumerate() {
                let x = (k as f32 - 1.0) * 0.55 * h;
                bar(
                    quads,
                    at + Vec2::new(x, (0.85 - tall) * h),
                    Vec2::new(h * 0.32, tall * h),
                    z,
                    colour,
                );
            }
        }
        // Quest log: a page and its lines.
        4 => {
            frame(
                quads,
                Rect::from_center_size(at, Vec2::new(h * 1.4, h * 1.8)),
                h * 0.18,
                z,
                colour,
            );
            for dy in [-0.45, 0.0, 0.45] {
                bar(quads, at + Vec2::new(0.0, dy * h), Vec2::new(h * 0.85, h * 0.14), z, colour);
            }
        }
        // Map: a sheet folded twice, the creases standing as rules.
        5 => {
            frame(
                quads,
                Rect::from_center_size(at, Vec2::new(h * 1.8, h * 1.3)),
                h * 0.18,
                z,
                colour,
            );
            for dx in [-0.3, 0.3] {
                bar(quads, at + Vec2::new(dx * h, 0.0), Vec2::new(h * 0.14, h * 1.3), z, colour);
            }
        }
        // Social: two heads over one shoulder line.
        6 => {
            for dx in [-0.42, 0.42] {
                quads.overlays.push(disc(at + Vec2::new(dx * h, -0.30 * h), h * 0.8, colour, z));
            }
            bar(quads, at + Vec2::new(0.0, 0.55 * h), Vec2::new(h * 1.6, h * 0.5), z, colour);
        }
        // Chat: a speech bubble and its tail.
        7 => {
            frame(
                quads,
                Rect::from_center_size(at + Vec2::new(0.0, -0.15 * h), Vec2::new(h * 1.7, h * 1.2)),
                h * 0.18,
                z,
                colour,
            );
            bar(quads, at + Vec2::new(-0.30 * h, 0.62 * h), Vec2::new(h * 0.4, h * 0.35), z, colour);
        }
        // Reputation: a banner on its pole.
        8 => {
            bar(quads, at + Vec2::new(-0.55 * h, 0.0), Vec2::new(h * 0.18, h * 1.8), z, colour);
            quads.overlays.push(fill(
                Rect::new(
                    at.x - 0.46 * h,
                    at.y - 0.85 * h,
                    at.x + 0.65 * h,
                    at.y + 0.15 * h,
                ),
                z,
                colour,
            ));
        }
        // Skills: a dial's face — the ring the overlay buttons' settings key wears.
        9 => {
            quads.overlays.push(disc(at, h * 1.6, colour, z));
            quads.overlays
                .push(disc(at, (h * 1.6 - h * 0.48).max(0.0), [0.0, 0.0, 0.0, 0.0], z + 1));
            quads.overlays.push(disc(at, h * 0.5, colour, z + 2));
        }
        // Pet: a paw — a pad under three toes.
        10 => {
            quads.overlays.push(disc(at + Vec2::new(0.0, 0.35 * h), h * 0.9, colour, z));
            for dx in [-0.55, 0.0, 0.55] {
                quads.overlays.push(disc(at + Vec2::new(dx * h, -0.55 * h), h * 0.5, colour, z));
            }
        }
        // Game menu: three rules, a list.
        11 => {
            for dy in [-0.5, 0.0, 0.5] {
                bar(quads, at + Vec2::new(0.0, dy * h), Vec2::new(h * 1.5, h * 0.22), z, colour);
            }
        }
        _ => {}
    }
}

/// One centred bar — the marks are built from these.
fn bar(quads: &mut UiQuads, at: Vec2, size: Vec2, z: u64, colour: [f32; 4]) {
    quads
        .overlays
        .push(fill(Rect::from_center_size(at, size), z, colour));
}

/// A rectangle's four edges, `t` thick.
fn frame(quads: &mut UiQuads, rect: Rect, t: f32, z: u64, colour: [f32; 4]) {
    for r in [
        Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.min.y + t),
        Rect::new(rect.min.x, rect.max.y - t, rect.max.x, rect.max.y),
        Rect::new(rect.min.x, rect.min.y, rect.min.x + t, rect.max.y),
        Rect::new(rect.max.x - t, rect.min.y, rect.max.x, rect.max.y),
    ] {
        quads.overlays.push(fill(r, z, colour));
    }
}

/// The wheel's radius for a window.
fn ring_radius(win: Vec2) -> f32 {
    RING_FRACTION * win.x.min(win.y)
}

/// The wheel's centre and radius for a window: the touch arbiter's hit test reads the same
/// numbers this paint draws, so a finger and a wheel never disagree about where an entry sits.
pub(crate) fn ring_geometry(win: Vec2) -> (Vec2, f32) {
    (win * 0.5, ring_radius(win))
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

    /// The wheel fits the window: its disc lands inside the shorter side, the entry discs and their
    /// names inside the rim.
    #[test]
    fn the_wheel_fits_the_window() {
        let w = win();
        let r = ring_radius(w);
        assert!(r * 2.0 < w.y, "the disc fits the short side");
        assert!(r * LABEL_FRACTION + LABEL_MAX < r, "a name sits inside the rim");
        assert!(
            r * SLOT_FRACTION + r * SLOT_RADIUS * SLOT_PICK_GROW < r,
            "an entry disc sits inside the rim"
        );
        // A phone held upright is no window this draws in, but a square one still answers a radius.
        assert!(ring_radius(Vec2::splat(800.0)) > 0.0);
    }

    /// Twelve discs stand around the ring without meeting: neighbours are a chord of
    /// `2 · SLOT_FRACTION · sin(π/12)` apart, and two radii must fit inside it.
    #[test]
    fn the_entry_discs_never_meet() {
        let w = win();
        let r = ring_radius(w);
        let n = RADIAL_ITEMS.len();
        assert!(n > 1);
        let chord = 2.0 * r * SLOT_FRACTION * (std::f32::consts::PI / n as f32).sin();
        assert!(
            chord > 2.0 * r * SLOT_RADIUS * SLOT_PICK_GROW,
            "discs of {:.1} px need {:.1}, neighbours are {:.1} apart",
            r * SLOT_RADIUS * SLOT_PICK_GROW,
            2.0 * r * SLOT_RADIUS * SLOT_PICK_GROW,
            chord
        );
        // A mark stays inside its own disc.
        assert!(ICON_FRACTION < SLOT_RADIUS * 0.9);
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
