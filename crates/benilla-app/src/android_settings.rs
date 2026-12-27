//! The native settings screen: a translucent panel the touch layer's settings button
//! ([`crate::touch::overlay::OverlayTap::Settings`]) opens, and — on the device — the screen
//! the app *starts* on: the logon server's address goes here, with the saved-address history, a
//! dropdown to pick one, the HUD monitor's switch, the floating layer's size step, and the
//! **Start Game** button that is the only way into the login screen. Nothing in the client
//! reaches the login screen until that button is tapped, so a wrong address is fixed before the
//! first connection attempt instead of after a failed one.
//!
//! Nothing here goes through FrameXML, for the same reasons the overlay buttons and the stick
//! ([`crate::touch::joystick`]) don't: the panel must be reachable on every screen the client
//! can sit on (the login screen has no settings entry of its own in the glue we cannot edit),
//! and its input must not fight the glue's own EditBox focus system for the keyboard's
//! characters. While it is open it is the keyboard's **sole** consumer: the touch arbiter
//! ([`crate::touch::classify_touches`]) routes every finger to it as a modal
//! [`crate::touch::Role::Settings`], and the input pass ([`crate::bindings::run_input_pass`])
//! skips key messages whole — the field reads the same [`KeyboardInput`] messages itself.
//! Nothing else does.
//!
//! The soft keyboard is the field's, not the panel's: the panel opens without it (its other
//! controls — the history, the switches — want a clear screen), and a tap on the field raises
//! it. A tap on any other control lowers it: a switch never fires while the IME covers it.
//!
//! Saving (Start Game) retargets the session's [`Realmlist`] (`retarget`, which outranks the
//! `$WOW_HOST` pin: the env var is the *previous* save, not a lock on this one), rewrites the
//! `$WOW_HOST_FILE` so the address survives a restart, and records the address at the head of
//! [`crate::android_prefs::UiPrefs::history`]. The address travels on each login attempt at
//! send time, so a save repoints the *next* attempt and never one in flight. An address that
//! fails [`realmlist::normalize`] leaves the panel open with the text as it was — the player
//! fixes it and starts again; the connect-error dialog is the wrong place to learn an address
//! was mistyped.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use benilla_ui::script::{JustifyH, JustifyV, Outline};

use crate::android_prefs::{UiPrefs, SCALE_STEPS};
use crate::realmlist;
use crate::touch::overlay::OverlayTap;
use crate::ui_pass::{UiQuad, UiQuads};
use crate::ui_text::{layout_text_quads, FontSpec, Justify, UiFontAtlas};

pub(crate) struct AndroidSettingsPlugin;

impl Plugin for AndroidSettingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AndroidSettings>()
            .add_message::<SettingsTap>()
            .add_systems(
                Update,
                // The three inputs chained in the press pass's slot, in the same band the
                // frame's other press-pass work occupies (`0x47f149`'s drain first, `0x47f12d`'s
                // input second): behind the touch arbiter (`TouchInputSet`) and the cast-edge
                // drain, ahead of the input pass (`BindingSet`). The arbiter reads
                // `AndroidSettings` to route a modal finger and writes the `OverlayTap` the
                // open tap reads, so each pair needs exactly one declared order. The paint
                // reads whatever state the frame settled on.
                (
                    open_from_overlay
                        .in_set(crate::ui_script::UiPress)
                        .after(crate::touch::TouchInputSet)
                        .after(crate::ui_tradeskill::drain_trade_skill)
                        .before(take_typed)
                        .before(crate::bindings::BindingSet),
                    take_typed
                        .in_set(crate::ui_script::UiPress)
                        .before(take_taps)
                        .before(crate::bindings::BindingSet),
                    take_taps
                        .in_set(crate::ui_script::UiPress)
                        .before(crate::android_keyboard::toggle_keyboard)
                        .before(crate::bindings::BindingSet),
                ),
            )
            .add_systems(
                PostUpdate,
                paint
                    .after(crate::cinematic::FadeLayer)
                    .before(crate::cursor::SoftwareCursorPaint)
                    .in_set(crate::screen_layer::LayerPaints)
                    .in_set(crate::game_loop::RenderStep::Layers),
            );
        // The device boots into the panel: the server address, the HUD switch and the size step
        // are all player choices to make *before* the client dials anything. A desktop build
        // keeps the old posture — the panel exists only when its overlay button opens it, and
        // the tests rely on `open` starting false.
        if cfg!(target_os = "android") {
            app.add_systems(Startup, open_as_entry);
        }
    }
}

/// The panel's state. `open` is what the touch arbiter, the input pass and the paint all
/// read; `buffer` is the field's text, seeded from the current realmlist on open; `entry` is
/// the startup posture (no Cancel row — the way out is Start Game); `dropdown_open` is the
/// history dropdown.
#[derive(Resource, Default)]
pub(crate) struct AndroidSettings {
    pub(crate) open: bool,
    buffer: String,
    entry: bool,
    dropdown_open: bool,
}

/// A tap the touch arbiter delivered to the open panel: where the finger lifted (logical px,
/// y-down). The panel's own hit tests resolve it — the arbiter knows nothing of the panel's
/// geometry, and the panel's buttons are free to move.
#[derive(Message, Clone, Copy, Debug)]
pub(crate) struct SettingsTap {
    pub(crate) pos: Vec2,
}

impl AndroidSettings {
    /// Opens the panel (no keyboard — the field's tap raises it) without touching the entry
    /// posture; the overlay button's path.
    fn open_as_overlay(&mut self) {
        self.open = true;
        self.dropdown_open = false;
    }

    /// Closes the panel and lowers the keyboard. Only Start Game, Cancel or Escape close it —
    /// the overlay button re-opens, it never toggles, so a stray tap cannot drop the player
    /// back into the world with no way back in.
    fn close(&mut self, requests: &mut MessageWriter<crate::android_keyboard::SoftKeyboardRequest>) {
        self.open = false;
        self.dropdown_open = false;
        requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
    }
}

/// The device's boot posture: the panel opens on the login screen as the entry page, its field
/// seeded from the staged realmlist (`$WOW_HOST`, itself the last save's `$WOW_HOST_FILE`).
fn open_as_entry(
    mut settings: ResMut<AndroidSettings>,
    realmlist: Res<crate::realmlist::Realmlist>,
) {
    settings.buffer = realmlist.address().to_string();
    settings.entry = true;
    settings.open = true;
}

/// The overlay settings button: opens the panel (seeding the field from the session's
/// realmlist). When the panel is already open the arbiter never routes a finger here — the
/// modal claims them all — so this only ever opens.
fn open_from_overlay(
    mut settings: ResMut<AndroidSettings>,
    realmlist: Res<crate::realmlist::Realmlist>,
    mut taps: MessageReader<OverlayTap>,
) {
    for tap in taps.read() {
        if matches!(tap, OverlayTap::Settings) && !settings.open {
            settings.buffer = realmlist.address().to_string();
            settings.open_as_overlay();
        }
    }
}

/// The open panel's field: every key message is ours while the panel is up (the input pass
/// skips them whole — see the module doc), so the buffer takes the characters and the editing
/// keys directly. Press edges only, repeats included: a held Backspace erases steadily, as it
/// would in any field.
fn take_typed(
    mut settings: ResMut<AndroidSettings>,
    mut keys: MessageReader<KeyboardInput>,
    mut requests: MessageWriter<crate::android_keyboard::SoftKeyboardRequest>,
) {
    if !settings.open {
        keys.clear();
        return;
    }
    for ev in keys.read() {
        if ev.state != ButtonState::Pressed {
            continue;
        }
        match &ev.logical_key {
            Key::Character(s) => {
                // `MAX_LETTERS` is the address bound the login screen's own fields use; a soft
                // keyboard's repeat can outrun it fast, so the cut is a truncate and not an error.
                let room = realmlist::MAX_LETTERS.saturating_sub(settings.buffer.chars().count());
                let s: String = s.chars().take(room).collect();
                settings.buffer.push_str(&s);
            }
            Key::Backspace => {
                settings.buffer.pop();
            }
            Key::Escape => settings.close(&mut requests),
            _ => {}
        }
    }
}

/// The open panel's taps: the field raises the keyboard; the history button and its rows pick
/// an address; the HUD row and the size step persist through [`UiPrefs`]; Start Game saves and
/// enters; Cancel (game mode only) closes. A tap anywhere else is nothing — the field never
/// loses focus, because the keyboard never rises for another control.
fn take_taps(
    mut settings: ResMut<AndroidSettings>,
    mut realmlist: ResMut<crate::realmlist::Realmlist>,
    mut prefs: ResMut<UiPrefs>,
    mut taps: MessageReader<SettingsTap>,
    mut requests: MessageWriter<crate::android_keyboard::SoftKeyboardRequest>,
    window: Query<&Window, With<PrimaryWindow>>,
) {
    for tap in taps.read() {
        if !settings.open {
            continue;
        }
        let Ok(window) = window.single() else {
            continue;
        };
        let l = layout(Vec2::new(window.width(), window.height()));

        // The history dropdown sits over whatever is beneath it; while it is open it eats
        // every tap inside its area — an off-the-rows tap closes it and lands nowhere else.
        if settings.dropdown_open && l.dropdown_area(prefs.history.len()).contains(tap.pos) {
            if let Some(i) = l.dropdown_row_index(tap.pos, prefs.history.len()) {
                settings.buffer = prefs.history[i].clone();
            }
            settings.dropdown_open = false;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
            continue;
        }

        if l.field.contains(tap.pos) {
            // The keyboard is the field's: a tap on it raises the IME (already up stays up —
            // the request's edge rule lives in the keyboard module).
            requests.write(crate::android_keyboard::SoftKeyboardRequest(true));
        } else if l.history.contains(tap.pos) {
            settings.dropdown_open = !settings.dropdown_open;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if l.hud_row.contains(tap.pos) {
            prefs.hud_enabled = !prefs.hud_enabled;
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if let Some(i) = l.size_index(tap.pos) {
            prefs.scale = SCALE_STEPS[i];
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if l.start.contains(tap.pos) {
            if let Some(address) = realmlist::normalize(&settings.buffer) {
                realmlist.retarget(&address);
                if let Ok(path) = std::env::var("WOW_HOST_FILE") {
                    // A failed write is the volume's problem (a read-only mount); the session
                    // still runs on the retargeted address, so nothing is fatal here.
                    if let Err(e) = std::fs::write(&path, format!("{address}\n")) {
                        eprintln!("android: could not write {path}: {e}");
                    }
                }
                prefs.push_history(&address);
                prefs.save();
                settings.entry = false;
                settings.close(&mut requests);
            }
            // An unusable address keeps the panel open with the text as typed: fix it and start.
        } else if !settings.entry && l.cancel.contains(tap.pos) {
            settings.close(&mut requests);
        }
    }
}

// ── Geometry ────────────────────────────────────────────────────────────────────────────────────

/// One row's height and the gap the dropdown rows leave between themselves.
const ROW_H: f32 = 40.0;
const ROW_GAP: f32 = 4.0;

/// The panel's rect (y-down logical px): centred, a little above middle, tall enough for the
/// field, the history, the two switches and the big Start button in one column.
fn panel_rect(win: Vec2) -> Rect {
    let w = (win.x * 0.62).clamp(340.0, 760.0);
    Rect::from_center_size(Vec2::new(win.x * 0.5, win.y * 0.42), Vec2::new(w, 470.0))
}

/// Every control's rect, laid out in the panel's one column. Pure, so the paint and the taps
/// agree by construction.
struct Layout {
    panel: Rect,
    field: Rect,
    history: Rect,
    hud_row: Rect,
    size: [Rect; 3],
    start: Rect,
    cancel: Rect,
}

fn layout(win: Vec2) -> Layout {
    let panel = panel_rect(win);
    let w = panel.width() - 44.0;
    let x = panel.center().x;
    let row = |cy: f32, h: f32| Rect::from_center_size(Vec2::new(x, panel.min.y + cy), Vec2::new(w, h));
    let size_w = (w - 2.0 * 12.0) / 3.0;
    let size_y = panel.min.y + 262.0;
    let mut size = [Rect::from_center_size(Vec2::ZERO, Vec2::ZERO); 3];
    for (i, r) in size.iter_mut().enumerate() {
        let cx = panel.min.x + 22.0 + size_w / 2.0 + i as f32 * (size_w + 12.0);
        *r = Rect::from_center_size(Vec2::new(cx, size_y), Vec2::new(size_w, ROW_H));
    }
    Layout {
        panel,
        field: row(84.0, 54.0),
        history: row(150.0, ROW_H),
        hud_row: row(206.0, ROW_H),
        size,
        start: row(334.0, 60.0),
        cancel: row(410.0, ROW_H),
    }
}

impl Layout {
    /// The dropdown's full area: the rows below the history button, one per saved address.
    /// Collapses to a one-row area when the history is empty, so an off-rows tap still closes
    /// it rather than falling through to the switches underneath.
    fn dropdown_area(&self, count: usize) -> Rect {
        let count = count.max(1);
        let rows = count as f32 * (ROW_H + ROW_GAP) - ROW_GAP;
        Rect::new(
            self.history.min.x,
            self.history.max.y + ROW_GAP,
            self.history.max.x,
            self.history.max.y + ROW_GAP + rows,
        )
    }

    /// Which dropdown row a tap landed on, `None` past the saved rows (a tap inside the area
    /// but not on one closes the dropdown and lands nowhere).
    fn dropdown_row_index(&self, pos: Vec2, count: usize) -> Option<usize> {
        let area = self.dropdown_area(count);
        if !area.contains(pos) || count == 0 {
            return None;
        }
        let i = ((pos.y - area.min.y) / (ROW_H + ROW_GAP)) as usize;
        (i < count).then_some(i)
    }

    /// Which size step's button a tap landed on.
    fn size_index(&self, pos: Vec2) -> Option<usize> {
        self.size.iter().position(|r| r.contains(pos))
    }
}

// ── Paint ───────────────────────────────────────────────────────────────────────────────────────

/// Above the overlay buttons' column ([`crate::touch::overlay::BUTTON_Z`]) but below the
/// loading screen's cover: the modal reads as above everything the world has, and the boot's
/// own cover still wins while it holds.
const Z_PANEL: u64 = u64::MAX - 20;

/// The panel's paint. Every frame, like every overlay quad; with no atlas (headless, or the
/// fonts not yet read) the boxes paint and the labels wait a frame.
fn paint(
    settings: Res<AndroidSettings>,
    prefs: Res<UiPrefs>,
    atlas: Option<Res<UiFontAtlas>>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut quads: ResMut<UiQuads>,
    time: Res<Time>,
) {
    if !settings.open {
        return;
    }
    let Ok(window) = window.single() else {
        return;
    };
    let win = Vec2::new(window.width(), window.height());
    let l = layout(win);
    let panel = l.panel;

    // The wash dims the screen behind the panel — the modal's "nothing else is live" read.
    quads.overlays.push(UiQuad {
        rect: Rect::from_center_size(win * 0.5, win),
        z_key: Z_PANEL,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: panel,
        z_key: Z_PANEL + 1,
        color: [0.12, 0.12, 0.13, 0.88],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: l.field,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.60],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: l.history,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: l.hud_row,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    });
    for r in &l.size {
        quads.overlays.push(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.45],
            ..default()
        });
    }
    quads.overlays.push(UiQuad {
        rect: l.start,
        z_key: Z_PANEL + 2,
        color: [0.22, 0.30, 0.20, 0.92],
        ..default()
    });
    if !settings.entry {
        quads.overlays.push(UiQuad {
            rect: l.cancel,
            z_key: Z_PANEL + 2,
            color: [0.28, 0.28, 0.30, 0.92],
            ..default()
        });
    }

    let Some(atlas) = atlas else {
        return;
    };
    let text = |quads: &mut UiQuads, t: &str, rect: Rect, h: f32, color: [f32; 4], z: u64| {
        let mut e = atlas.lock();
        let glyphs = layout_text_quads(
            &mut e,
            t,
            rect,
            color,
            Justify {
                h: JustifyH::Center,
                v: JustifyV::Middle,
            },
            z,
            FontSpec {
                path: None,
                height: Some(h),
                outline: Outline::None,
                alpha_gradient: None,
                spacing: 0.0,
                wrap: benilla_ui::script::TextWrap::default(),
            },
            crate::ui_text::TextSeat::Exact,
        );
        drop(e);
        quads.overlays.extend(glyphs);
    };
    let inset = |r: Rect, d: f32| Rect::new(r.min.x + d, r.min.y + d, r.max.x - d, r.max.y - d);
    let dim = |enabled: bool| if enabled { 0.95 } else { 0.45 };

    // The title, over the field.
    let title = Rect::from_center_size(
        Vec2::new(panel.center().x, panel.min.y + 24.0),
        Vec2::new(panel.width(), 32.0),
    );
    text(&mut quads, "Logon Server", title, 18.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
    // The field's text, with a caret that blinks once a second — the field is always focused
    // while the panel is up, and the caret is how that reads.
    let caret = if (time.elapsed_secs() % 1.0) < 0.5 { "_" } else { " " };
    let shown = format!("{}{caret}", settings.buffer);
    text(
        &mut quads,
        &shown,
        inset(l.field, 6.0),
        24.0,
        [0.95, 0.95, 0.95, 1.0],
        Z_PANEL + 3,
    );
    // The history button, and — open — one row per saved address (or the empty note).
    text(
        &mut quads,
        if settings.dropdown_open { "History \u{25B4}" } else { "History \u{25BE}" },
        inset(l.history, 8.0),
        20.0,
        [0.92, 0.92, 0.92, 1.0],
        Z_PANEL + 3,
    );
    if settings.dropdown_open {
        let area = l.dropdown_area(prefs.history.len());
        if prefs.history.is_empty() {
            text(
                &mut quads,
                "(no saved servers)",
                Rect::new(area.min.x, area.min.y, area.max.x, area.min.y + ROW_H),
                18.0,
                [0.70, 0.70, 0.70, 0.80],
                Z_PANEL + 5,
            );
        }
        for (i, addr) in prefs.history.iter().enumerate() {
            let r = Rect::new(
                area.min.x,
                area.min.y + i as f32 * (ROW_H + ROW_GAP),
                area.max.x,
                area.min.y + i as f32 * (ROW_H + ROW_GAP) + ROW_H,
            );
            quads.overlays.push(UiQuad {
                rect: r,
                z_key: Z_PANEL + 4,
                color: [0.16, 0.16, 0.18, 0.95],
                ..default()
            });
            text(&mut quads, addr, inset(r, 8.0), 19.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 5);
        }
    }
    // The HUD row: the switch's state, right-aligned where a toggle's knob would sit.
    let knob = Rect::new(
        l.hud_row.max.x - 70.0,
        l.hud_row.min.y,
        l.hud_row.max.x - 8.0,
        l.hud_row.max.y,
    );
    text(&mut quads, "HUD monitor", inset(l.hud_row, 8.0), 20.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
    text(
        &mut quads,
        if prefs.hud_enabled { "On" } else { "Off" },
        knob,
        20.0,
        [0.55, 0.85, 0.55, dim(prefs.hud_enabled)],
        Z_PANEL + 3,
    );
    // The size step: three buttons, the picked one bright.
    let steps = ["0.8", "1.0", "1.25"];
    for (i, r) in l.size.iter().enumerate() {
        let picked = (prefs.scale - SCALE_STEPS[i]).abs() < 0.01;
        text(
            &mut quads,
            steps[i],
            inset(*r, 6.0),
            20.0,
            [0.92, 0.92, 0.92, dim(picked)],
            Z_PANEL + 3,
        );
    }
    text(
        &mut quads,
        "Start Game",
        inset(l.start, 8.0),
        26.0,
        [0.92, 0.95, 0.92, 1.0],
        Z_PANEL + 3,
    );
    if !settings.entry {
        text(&mut quads, "Cancel", inset(l.cancel, 8.0), 20.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win() -> Vec2 {
        Vec2::new(2366.0, 1156.0)
    }

    /// The panel holds the field, the history, the switches and both buttons — the geometry the
    /// paint draws is the geometry the taps resolve against, and no two controls overlap.
    #[test]
    fn the_layout_fits_the_panel_without_overlaps() {
        let w = win();
        let l = layout(w);
        assert!(l.panel.contains(l.field.center()));
        assert!(l.panel.contains(l.history.center()));
        assert!(l.panel.contains(l.hud_row.center()));
        for r in &l.size {
            assert!(l.panel.contains(r.center()));
            assert!(l.field.intersect(*r).area() <= 0.0);
            assert!(l.hud_row.intersect(*r).area() <= 0.0);
        }
        assert!(l.panel.contains(l.start.center()));
        assert!(l.history.intersect(l.hud_row).area() <= 0.0);
        assert!(l.hud_row.intersect(l.start).area() <= 0.0);
        assert!(l.start.intersect(l.cancel).area() <= 0.0);
        // The dropdown rows start under the history button and clear it.
        let area = l.dropdown_area(3);
        assert!(area.min.y >= l.history.max.y);
        let row2 = Vec2::new(area.center().x, area.min.y + 2.0 * (ROW_H + ROW_GAP) + ROW_H / 2.0);
        assert!(area.contains(row2));
    }

    /// The dropdown's rows resolve their index, and a tap past the saved rows resolves none.
    #[test]
    fn the_dropdown_rows_map_to_indices() {
        let w = win();
        let l = layout(w);
        let area = l.dropdown_area(3);
        let row = |i: usize| Vec2::new(area.center().x, area.min.y + i as f32 * (ROW_H + ROW_GAP) + ROW_H / 2.0);
        assert_eq!(l.dropdown_row_index(row(0), 3), Some(0));
        assert_eq!(l.dropdown_row_index(row(2), 3), Some(2));
        // Inside the area but past the rows (a 4th row's slot, past the 3 saved).
        assert_eq!(
            l.dropdown_row_index(
                Vec2::new(area.center().x, area.min.y + 3.0 * (ROW_H + ROW_GAP)),
                3
            ),
            None
        );
        // Outside the area entirely.
        assert_eq!(l.dropdown_row_index(Vec2::new(area.center().x, area.max.y + 50.0), 3), None);
        // No history: nothing resolves.
        assert_eq!(l.dropdown_row_index(row(0), 0), None);
    }

    /// The size buttons resolve their step; a tap between them resolves none.
    #[test]
    fn the_size_buttons_map_to_steps() {
        let w = win();
        let l = layout(w);
        for i in 0..3 {
            assert_eq!(l.size_index(l.size[i].center()), Some(i));
        }
        assert_eq!(l.size_index(Vec2::new(w.x * 0.5, w.y * 0.5)), None);
    }

    /// A save tap on Start Game and a cancel tap resolve; taps in the field, in the title or
    /// far outside the panel are neither.
    #[test]
    fn only_the_buttons_own_their_taps() {
        let w = win();
        let l = layout(w);
        assert!(l.start.contains(l.start.center()));
        assert!(l.cancel.contains(l.cancel.center()));
        assert!(!l.start.contains(l.field.center()));
        assert!(!l.cancel.contains(l.field.center()));
        assert!(!l.start.contains(l.panel.min));
        assert!(!l.cancel.contains(Vec2::ZERO));
    }
}
