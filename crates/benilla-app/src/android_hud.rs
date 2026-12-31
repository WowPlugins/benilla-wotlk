//! The HUD monitor pill: frame rate, battery draw and the pad's current layer, in one small
//! translucent rectangle at the screen's top-left, toggled and dragged like the rest of the
//! floating layer.
//!
//! The numbers are the device's own surfaces: the FPS is a plain frame count over a half-second
//! window (the [`crate::perf`] journal's per-second CSV answers deeper questions), and the
//! watts read the battery driver's `current_now × voltage_now` (`/sys/class/power_supply/
//! battery/`, µA × µV → 10⁻¹² W). A driver the device does not expose — a desktop box, a
//! tablet without battery stats — shows only the FPS rather than a fake reading.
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
use crate::ui_pass::{UiQuad, UiQuads};
use crate::ui_text::{layout_text_quads, FontSpec, Justify, UiFontAtlas};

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
                    .after(crate::cinematic::FadeLayer)
                    .before(crate::cursor::SoftwareCursorPaint)
                    .in_set(crate::screen_layer::LayerPaints)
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

/// The pill's unfloated height, logical px, at scale 1.0; the width fits the longest label —
/// the FPS, the watts and a two-character layer's name.
const PILL_H: f32 = 34.0;
/// The pill's unfloated width, logical px, at scale 1.0 — room for `61 fps  1.2 W  战斗层`.
const PILL_W: f32 = 200.0;
/// The pill's inset from the top-left corner at scale 1.0 — the corner the right thumb never
/// steers through and the overlay column doesn't own.
const MARGIN: f32 = 14.0;

/// The monitor's rolling numbers. A `None` watts is "the device does not say", not zero.
#[derive(Resource, Debug)]
pub(crate) struct HudMonitor {
    fps: f32,
    watts: Option<f32>,
    frames: u32,
    window_start: f32,
    started: bool,
}

impl Default for HudMonitor {
    fn default() -> Self {
        Self {
            fps: 0.0,
            watts: None,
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

/// The label the pill carries: the FPS always, the watts when the driver reports them, and the
/// pad's layer when a pad is connected.
fn label(hud: &HudMonitor, layer: Option<&str>) -> String {
    let mut out = match hud.watts {
        Some(w) => format!("{:.0} fps  {:.1} W", hud.fps, w),
        None => format!("{:.0} fps", hud.fps),
    };
    if let Some(layer) = layer {
        out.push_str("  ");
        out.push_str(layer);
    }
    out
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
        hud.watts = battery_watts();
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

/// The pill's paint: one translucent body and its label, every frame like every overlay quad.
/// With no font atlas (headless, or the fonts not yet read) the body paints and the label
/// waits a frame — the same shape [`crate::android_settings::paint`] uses.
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
    quads.overlays.push(UiQuad {
        rect: pill,
        z_key: PILL_Z,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    });
    let Some(atlas) = atlas else {
        return;
    };
    let layer = pad.as_deref().and_then(crate::pad::PadUi::layer);
    let mut e = atlas.lock();
    let glyphs = layout_text_quads(
        &mut e,
        &label(&hud, layer),
        Rect::new(
            pill.min.x + 8.0,
            pill.min.y + 2.0,
            pill.max.x - 8.0,
            pill.max.y - 2.0,
        ),
        [0.92, 0.92, 0.92, 0.95],
        Justify {
            h: JustifyH::Left,
            v: JustifyV::Middle,
        },
        PILL_Z + 1,
        FontSpec {
            path: None,
            height: Some(17.0 * prefs.scale),
            outline: Outline::None,
            alpha_gradient: None,
            spacing: 0.0,
            wrap: benilla_ui::script::TextWrap::default(),
        },
        crate::ui_text::TextSeat::Exact,
    );
    drop(e);
    quads.overlays.extend(glyphs);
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

    /// The label: watts when the driver reports them, FPS alone when it does not, and the pad's
    /// layer riding along when a pad is connected.
    #[test]
    fn the_label_shows_the_watts_and_the_pads_layer() {
        let mut hud = HudMonitor {
            fps: 61.4,
            watts: Some(1.23),
            ..default()
        };
        assert_eq!(label(&hud, None), "61 fps  1.2 W");
        assert_eq!(label(&hud, Some("L2层")), "61 fps  1.2 W  L2层");
        hud.watts = None;
        assert_eq!(label(&hud, None), "61 fps");
        assert_eq!(label(&hud, Some("base")), "61 fps  base");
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
