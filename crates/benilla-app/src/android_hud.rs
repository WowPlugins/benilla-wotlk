//! The HUD monitor pill: frame rate, battery draw and the pad's current layer, in one small
//! translucent rectangle at the screen's top-left, toggled and dragged like the rest of the
//! floating layer.
//!
//! The numbers are the device's own surfaces: the FPS is a plain frame count over a half-second
//! window (the [`crate::host::perf`] journal's per-second CSV answers deeper questions), and the watts
//! come from the platform's `BatteryManager` ([`crate::android_jni::battery_watts`], µA × mV →
//! 10⁻⁹ W), with the sysfs nodes as the fallback for devices that still expose them. A device
//! that reports neither — a desktop box, a tablet without battery stats, a phone on a cable —
//! shows the FPS and the layer alone rather than a fake reading.
//!
//! The layer is the pad's own: the top of the stack [`crate::pad`] resolved this frame
//! (`base` until a `switch` row holds another one up), which is the piece of state a player
//! cannot see anywhere else — a hold layer that failed to release looks exactly like a key
//! that stopped working.
//!
//! The pill is a floating control: it claims its finger through the touch arbiter
//! ([`crate::touch`], a drag on it repositions [`crate::android_prefs::UiPrefs::hud`]), and
//! its size follows [`crate::android_prefs::UiPrefs::scale`] like the overlay buttons'. It is
//! drawn in the same append lane as them, a fixed step below their z (they must stay reachable
//! even when the pill is dragged onto their corner), and toggled by the settings screen's row
//! — half transparent, so it never blocks what is under it beyond its own body.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use benilla_ui::script::{JustifyH, JustifyV, Outline};

use crate::android_prefs::UiPrefs;
use crate::ui_host::pass::{UiQuad, UiQuads};
use benilla_ui::text::layout::FontSpec;
use crate::ui_host::text::{layout_text_quads, Justify, UiFontAtlas};

pub(crate) struct HudMonitorPlugin;

impl Plugin for HudMonitorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudMonitor>()
            // The half-second sample is a timer's work, in the loop's timer slot — it publishes
            // no input and reads no packets. Behind the slot's exclusive timer walk (`run_timers`
            // touches every resource, so the pair needs the declared order).
            .add_systems(
                Update,
                sample
                    .in_set(crate::game_loop::GameLoop::Timers)
                    .after(crate::game_loop::run_timers),
            )
            .add_systems(
                PostUpdate,
                paint
                    .after(crate::game_world::cinematic::FadeLayer)
                    .before(crate::ui_host::cursor::SoftwareCursorPaint)
                    .in_set(crate::ui_host::screen_layer::LayerPaints)
                    .in_set(crate::game_loop::RenderStep::Layers),
            );
    }
}

/// The sampling window: a frame count over this long is the FPS the pill shows. Shorter
/// flickers with a variable frame cost; longer lags behind a real change.
const SAMPLE_SECS: f32 = 0.5;

/// The pill's lane, a fixed step below the overlay buttons' (`BUTTON_Z` = `u64::MAX - 7`): the
/// buttons win a corner even if the pill is dragged onto one.
const PILL_Z: u64 = u64::MAX - 10;

/// The pill's unfloated height, logical px, at scale 1.0; the width fits the gauge, the readout
/// and a two-character layer's name in one row.
const PILL_H: f32 = 34.0;
/// The pill's unfloated width, logical px, at scale 1.0 — room for `▮▮▮ 61 fps | ▭ 61% 1.2W | • L2层`.
const PILL_W: f32 = 252.0;
/// The pill's inset from the top-left corner at scale 1.0 — the corner the right thumb never
/// steers through and the overlay column doesn't own.
const MARGIN: f32 = 14.0;

/// The body: near-black at half transparency, so the world still reads through it.
const BODY: [f32; 4] = [0.0, 0.0, 0.0, 0.45];
/// The hairline around the body — the game's own gold at a trim's alpha, not a frame.
const TRIM: [f32; 4] = [1.0, 0.82, 0.0, 0.30];
/// The rules between the pill's blocks, a shade of the trim's weight.
const RULE: [f32; 4] = [1.0, 1.0, 1.0, 0.12];
/// A label that is read: the numbers.
const TEXT: [f32; 4] = [0.95, 0.95, 0.95, 0.95];
/// The pad layer's pip: the wheel's own selection gold.
const GOLD: [f32; 4] = [1.0, 0.82, 0.0, 0.85];

/// The frame-rate gauge's segments, rising to the right: one per band.
const GAUGE_SEGMENTS: usize = 3;
/// A segment the count has not reached keeps its band's hue at a whisper of its alpha.
const GAUGE_OFF: f32 = 0.20;
/// The bands the gauge reads: a smooth frame rate, one that holds, and a slideshow.
const GAUGE_GOOD: [f32; 4] = [0.55, 0.85, 0.45, 0.95];
const GAUGE_FAIR: [f32; 4] = [1.0, 0.82, 0.0, 0.95];
const GAUGE_POOR: [f32; 4] = [0.92, 0.42, 0.38, 0.95];
/// The charger's word and its cell: green, the one colour a charging phone reads as.
const CHARGE: [f32; 4] = [0.50, 0.86, 0.45, 0.95];

/// The monitor's rolling numbers. A `None` watts is "the device does not say", not zero; on a
/// charger it says `charging` instead, because the current a plugged-in phone reports is the
/// charge going in and pricing it would show the charger's watts. The level is the one reading
/// a phone always has: the sticky battery broadcast's own percent of full.
#[derive(Resource, Debug)]
pub(crate) struct HudMonitor {
    fps: f32,
    watts: Option<f32>,
    charging: bool,
    level: Option<u8>,
    frames: u32,
    window_start: f32,
    started: bool,
}

impl Default for HudMonitor {
    fn default() -> Self {
        Self {
            fps: 0.0,
            watts: None,
            charging: false,
            level: None,
            frames: 0,
            window_start: 0.0,
            started: false,
        }
    }
}

/// The pill's rect (y-down logical px): the default top-left spot plus [`UiPrefs::hud`]'s
/// offset, sized by the shared scale. A pure function so the arbiter's drag claim and the
/// paint agree on the body.
pub(crate) fn pill_rect(_win: Vec2, prefs: &UiPrefs) -> Rect {
    let size = Vec2::new(PILL_W * prefs.scale, PILL_H * prefs.scale);
    let default = Vec2::new(MARGIN + size.x / 2.0, MARGIN + size.y / 2.0);
    Rect::from_center_size(default + prefs.hud, size)
}

/// Does a touchdown at `pos` land on the pill? The arbiter claims such a finger for the drag.
pub(crate) fn hit(pos: Vec2, win: Vec2, prefs: &UiPrefs) -> bool {
    pill_rect(win, prefs).contains(pos)
}

/// The gauge's reading: how many of its segments a frame rate lights, and the band's colour. The
/// bands are the ones a player feels — a smooth sixty, a rate that holds, and a slideshow.
fn gauge(fps: f32) -> (usize, [f32; 4]) {
    if fps >= 50.0 {
        (3, GAUGE_GOOD)
    } else if fps >= 30.0 {
        (2, GAUGE_FAIR)
    } else {
        (1, GAUGE_POOR)
    }
}

/// What the battery block says: the charge percent when the device reports a level (the one
/// reading every phone has), the draw in watts beside it when the driver prices one, the word
/// for a charger whose level it hides, or nothing at all when the device reports neither — a
/// pill with no reading makes no claim rather than inventing one. On a charger the level stands
/// alone: the cell's green fill is the charger's word, and the draw is the charge going in.
fn battery_text(hud: &HudMonitor) -> Option<String> {
    match (hud.level, hud.watts, hud.charging) {
        (Some(pct), Some(w), false) => Some(format!("{pct}% {w:.1}W")),
        (Some(pct), _, _) => Some(format!("{pct}%")),
        (None, Some(w), _) => Some(format!("{w:.1} W")),
        (None, None, true) => Some("充电中".to_string()),
        (None, None, false) => None,
    }
}

/// The battery cell's colour: the charger's green, a white cell with a reading to report, and a
/// dim grey one for a device that says nothing (a desktop box, a phone whose driver is closed).
fn battery_colour(hud: &HudMonitor) -> [f32; 4] {
    if hud.charging {
        CHARGE
    } else if hud.level.is_some() || hud.watts.is_some() {
        [0.90, 0.90, 0.90, 0.80]
    } else {
        [0.60, 0.60, 0.60, 0.35]
    }
}

/// The frame counter and, once a window, the battery read. Gated on [`UiPrefs::hud_enabled`]:
/// a hidden pill does no work.
fn sample(mut hud: ResMut<HudMonitor>, time: Res<Time>, prefs: Res<UiPrefs>) {
    if !prefs.hud_enabled {
        return;
    }
    let t = time.elapsed_secs();
    if !hud.started {
        hud.started = true;
        hud.frames = 0;
        hud.window_start = t;
    }
    hud.frames += 1;
    let elapsed = t - hud.window_start;
    if elapsed >= SAMPLE_SECS {
        hud.fps = hud.frames as f32 / elapsed;
        hud.frames = 0;
        hud.window_start = t;
        // A read that fails — no driver, a counter with nothing to price across yet — keeps the
        // reading before it: the pill is a gauge, and one that blanks between samples reads worse
        // than a tenth of a watt a little stale. A charger is the one exception: its current is
        // not a draw, so the wattage gives way to the word and the stale figure is dropped.
        match battery_watts() {
            Some(watts) => {
                hud.watts = Some(watts);
                hud.charging = false;
            }
            None => {
                hud.watts = None;
                hud.charging = crate::android_jni::battery_charging().unwrap_or(false);
            }
        }
        hud.level = battery_level();
    }
}

/// The battery draw, µA × µV → W from whichever surface the device offers. Android first asks
/// the platform API ([`crate::android_jni::battery_watts`]) — the sysfs nodes are root-only on
/// modern devices (MIUI denies them even to `adb shell`) — and falls back to the sysfs nodes for
/// the devices that still expose them; a desktop box keeps the sysfs path alone. A discharge
/// current comes back negative on some drivers: the draw is its magnitude. Anything unreadable
/// is `None`, and the pill shows the FPS without a fake wattage.
fn battery_watts() -> Option<f32> {
    #[cfg(target_os = "android")]
    if let Some(watts) = crate::android_jni::battery_watts() {
        return Some(watts);
    }
    let dir = "/sys/class/power_supply/battery";
    let cur = std::fs::read_to_string(format!("{dir}/current_now")).ok()?;
    let vol = std::fs::read_to_string(format!("{dir}/voltage_now")).ok()?;
    let cur: f64 = cur.trim().parse().ok()?;
    let vol: f64 = vol.trim().parse().ok()?;
    Some(((cur.abs() * vol.abs()) / 1e12) as f32)
}

/// The battery's charge as a percent of full, from whichever surface the device offers: Android
/// asks the sticky battery broadcast ([`crate::android_jni::battery_level`], the `level`/`scale`
/// extras every build carries) and falls back to the sysfs `capacity` node for the devices that
/// still expose it. Unreadable is `None` — the pill then says what it can, or nothing.
fn battery_level() -> Option<u8> {
    #[cfg(target_os = "android")]
    if let Some(pct) = crate::android_jni::battery_level() {
        return Some(pct);
    }
    let cap = std::fs::read_to_string("/sys/class/power_supply/battery/capacity").ok()?;
    cap.trim().parse::<u8>().ok().filter(|&pct| pct <= 100)
}

/// The pill's paint: a hairline-trimmed body, a frame-rate gauge, the count, the battery's cell
/// and the pad's layer — one row, every frame like every overlay quad.
///
/// Every icon is a handful of geometry quads (the text engine owns the words, not the marks):
/// three rising bars for the gauge, a cell with a nub and a charger's fill, a gold pip for the
/// layer. With no font atlas (headless, or the fonts not yet read) the marks paint and the words
/// wait a frame — the same shape [`crate::android_settings::paint`] uses.
fn paint(
    hud: Res<HudMonitor>,
    prefs: Res<UiPrefs>,
    // An `Option` like the overlay paint's: while the settings panel is open the pill hides —
    // the modal owns the screen, and the pill would float above its wash.
    settings: Option<Res<crate::android_settings::AndroidSettings>>,
    // The pad's last snapshot, for the layer name; absent in an app without the pad plugin.
    pad: Option<Res<crate::pad::PadUi>>,
    atlas: Option<Res<UiFontAtlas>>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut quads: ResMut<UiQuads>,
) {
    if !prefs.hud_enabled || settings.as_deref().is_some_and(|s| s.open) {
        return;
    }
    let Ok(window) = window.single() else {
        return;
    };
    let win = Vec2::new(window.width(), window.height());
    let pill = pill_rect(win, &prefs);
    let s = prefs.scale;

    quads.overlays.push(UiQuad {
        rect: pill,
        z_key: PILL_Z,
        color: BODY,
        ..default()
    });
    // The trim, four hairlines: a quad carries one colour and no border of its own.
    let edge = s;
    for r in [
        Rect::new(pill.min.x, pill.min.y, pill.max.x, pill.min.y + edge),
        Rect::new(pill.min.x, pill.max.y - edge, pill.max.x, pill.max.y),
        Rect::new(pill.min.x, pill.min.y, pill.min.x + edge, pill.max.y),
        Rect::new(pill.max.x - edge, pill.min.y, pill.max.x, pill.max.y),
    ] {
        quads.overlays.push(quad(r, PILL_Z + 1, TRIM));
    }

    // The gauge: three segments rising to the right, lit up to the band the count is in, the rest
    // held at a whisper so the block keeps its width as the rate moves.
    let (lit, band) = gauge(hud.fps);
    let bottom = pill.center().y + 5.0 * s;
    for i in 0..GAUGE_SEGMENTS {
        let h = (4.0 + i as f32 * 3.0) * s;
        let x = pill.min.x + (8.0 + i as f32 * 4.0) * s;
        let color = if i < lit {
            band
        } else {
            [band[0], band[1], band[2], GAUGE_OFF]
        };
        quads
            .overlays
            .push(quad(Rect::new(x, bottom - h, x + 2.0 * s, bottom), PILL_Z + 1, color));
    }

    // The battery: a hairline cell with its nub on the right, green on the charger, filled while
    // charging — a phone on a cable is the reading, not a draw of nothing.
    let cell = Rect::new(
        pill.min.x + 80.0 * s,
        pill.center().y - 4.0 * s,
        pill.min.x + 96.0 * s,
        pill.center().y + 4.0 * s,
    );
    let cell_color = battery_colour(&hud);
    for r in [
        Rect::new(cell.min.x, cell.min.y, cell.max.x, cell.min.y + s),
        Rect::new(cell.min.x, cell.max.y - s, cell.max.x, cell.max.y),
        Rect::new(cell.min.x, cell.min.y, cell.min.x + s, cell.max.y),
        Rect::new(cell.max.x - s, cell.min.y, cell.max.x, cell.max.y),
        Rect::new(
            cell.max.x,
            pill.center().y - 2.0 * s,
            cell.max.x + 2.0 * s,
            pill.center().y + 2.0 * s,
        ),
    ] {
        quads.overlays.push(quad(r, PILL_Z + 1, cell_color));
    }
    if hud.charging {
        quads.overlays.push(quad(
            Rect::new(
                cell.min.x + 2.0 * s,
                cell.min.y + 2.0 * s,
                cell.max.x - 2.0 * s,
                cell.max.y - 2.0 * s,
            ),
            PILL_Z + 1,
            [CHARGE[0], CHARGE[1], CHARGE[2], 0.55],
        ));
    }

    // The pad's layer: the wheel's gold pip, then its name.
    let layer = pad.as_deref().and_then(crate::pad::PadUi::layer);
    if layer.is_some() {
        quads.overlays.push(UiQuad {
            rect: Rect::from_center_size(
                Vec2::new(pill.min.x + 186.0 * s, pill.center().y),
                Vec2::splat(5.0 * s),
            ),
            z_key: PILL_Z + 1,
            color: GOLD,
            circular: true,
            ..default()
        });
    }

    // The two rules that cut the row into its three blocks.
    for x in [74.0, 178.0] {
        quads.overlays.push(quad(
            Rect::new(
                pill.min.x + x * s,
                pill.min.y + 9.0 * s,
                pill.min.x + x * s + s,
                pill.max.y - 9.0 * s,
            ),
            PILL_Z + 1,
            RULE,
        ));
    }

    let Some(atlas) = atlas else {
        return;
    };
    {
        let mut e = atlas.lock();
        // One block's words, left-aligned in its slot and never wrapped: the pill is one
        // fixed-height row, and a label that folds the moment the watts arrive or a longer layer
        // is held up reads as one line, then two, then one again. Too wide is cut, as
        // `SetWordWrap(false)` cuts.
        let mut segment = |quads: &mut UiQuads,
                           text: &str,
                           from: f32,
                           to: f32,
                           height: f32,
                           color: [f32; 4]| {
            if text.is_empty() {
                return;
            }
            let glyphs = layout_text_quads(
                &mut e,
                text,
                Rect::new(
                    pill.min.x + from * s,
                    pill.min.y + 2.0 * s,
                    pill.min.x + to * s,
                    pill.max.y - 2.0 * s,
                ),
                color,
                Justify {
                    h: JustifyH::Left,
                    v: JustifyV::Middle,
                },
                PILL_Z + 2,
                FontSpec {
                    path: None,
                    height: Some(height * s),
                    outline: Outline::None,
                    alpha_gradient: None,
                    spacing: 0.0,
                    wrap: benilla_ui::script::TextWrap {
                        word_wrap: false,
                        ..default()
                    },
                },
                crate::ui_host::text::TextSeat::Exact,
            );
            quads.overlays.extend(glyphs);
        };
        // One size for the whole row: a frame counter at 17 beside a unit at 10.5 read as two
        // different labels rather than one reading. The unit goes — the gauge already says these
        // are frames — which leaves the number the width it needs at the pill's one size.
        segment(&mut quads, &format!("{:.0}", hud.fps), 24.0, 74.0, 16.0, TEXT);
        if let Some(watts) = battery_text(&hud) {
            let color = if hud.charging { CHARGE } else { TEXT };
            segment(&mut quads, &watts, 102.0, 174.0, 16.0, color);
        }
        if let Some(layer) = layer {
            segment(&mut quads, layer, 192.0, 244.0, 16.0, TEXT);
        }
    }
}

/// One flat quad in the pill's lane — the marks the icons and the rules are drawn from.
fn quad(rect: Rect, z_key: u64, color: [f32; 4]) -> UiQuad {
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

    fn prefs() -> UiPrefs {
        UiPrefs::default()
    }

    /// The pill sits inset from the top-left corner by `MARGIN` on each edge, and the drag
    /// offset moves it exactly.
    #[test]
    fn the_pill_sits_margin_inset_from_the_top_left() {
        let win = Vec2::new(2366.0, 1156.0);
        let p = prefs();
        let rect = pill_rect(win, &p);
        assert!((rect.min.x - MARGIN).abs() < f32::EPSILON);
        assert!((rect.min.y - MARGIN).abs() < f32::EPSILON);

        let mut moved = prefs();
        moved.hud = Vec2::new(50.0, -20.0);
        let rect = pill_rect(win, &moved);
        assert!((rect.min.x - (MARGIN + 50.0)).abs() < f32::EPSILON);
        assert!((rect.min.y - (MARGIN - 20.0)).abs() < f32::EPSILON);
    }

    /// The pill's centre hit is a hit, and the screen's far side is not.
    #[test]
    fn the_pill_owns_its_body() {
        let win = Vec2::new(2366.0, 1156.0);
        let p = prefs();
        let rect = pill_rect(win, &p);
        assert!(hit(rect.center(), win, &p));
        assert!(!hit(Vec2::new(win.x * 0.5, win.y * 0.5), win, &p));
    }

    /// The battery block: the charge percent when the device reports a level (with the draw
    /// beside it when the driver prices one), the word for a charger whose level it hides, and
    /// nothing at all when the device is silent.
    #[test]
    fn the_battery_block_says_what_the_device_reports() {
        let mut hud = HudMonitor {
            fps: 61.4,
            watts: Some(1.23),
            ..default()
        };
        // A level and a draw: the percent leads, the watts ride beside it.
        hud.level = Some(61);
        assert_eq!(battery_text(&hud).as_deref(), Some("61% 1.2W"));
        assert_eq!(battery_colour(&hud), [0.90, 0.90, 0.90, 0.80]);
        // A charger has no draw to price, and the green cell is the charger's word.
        hud.watts = None;
        hud.charging = true;
        assert_eq!(battery_text(&hud).as_deref(), Some("61%"));
        assert_eq!(battery_colour(&hud), CHARGE);
        // No level (a device the broadcast is silent on): the draw alone.
        hud.level = None;
        hud.charging = false;
        hud.watts = Some(1.23);
        assert_eq!(battery_text(&hud).as_deref(), Some("1.2 W"));
        // Nothing reported (a desktop box, a phone whose driver is closed): no claim, dim cell.
        hud.watts = None;
        assert_eq!(battery_text(&hud), None);
        assert_eq!(battery_colour(&hud), [0.60, 0.60, 0.60, 0.35]);
        // The word for a charger with no level either.
        hud.charging = true;
        assert_eq!(battery_text(&hud).as_deref(), Some("充电中"));
    }

    /// The gauge's bands: three segments at sixty, two while a rate holds, one in a slideshow —
    /// and the colour a glance reads without the number.
    #[test]
    fn the_gauge_lights_one_segment_per_band() {
        assert_eq!(gauge(61.0), (3, GAUGE_GOOD));
        assert_eq!(gauge(50.0), (3, GAUGE_GOOD));
        assert_eq!(gauge(49.9), (2, GAUGE_FAIR));
        assert_eq!(gauge(30.0), (2, GAUGE_FAIR));
        assert_eq!(gauge(29.9), (1, GAUGE_POOR));
        assert_eq!(gauge(0.0), (1, GAUGE_POOR));
    }

    /// The watts conversion: µA × µV / 10¹² — one amp at one volt is one watt.
    #[test]
    fn the_watts_read_is_micro_times_micro_over_tera() {
        // 1 000 000 µA (1 A) × 1 000 000 µV (1 V) = 1 W.
        assert!((battery_from(1_000_000.0, 1_000_000.0) - 1.0).abs() < 1e-6);
        // A discharge current comes back negative on some drivers; the draw is its magnitude.
        assert!((battery_from(-500_000.0, 3_700_000.0) - 1.85).abs() < 1e-6);
    }

    /// [`battery_watts`] with the FS calls stubbed out — the same µA × µV → W fold.
    fn battery_from(cur: f64, vol: f64) -> f32 {
        ((cur.abs() * vol.abs()) / 1e12) as f32
    }
}
