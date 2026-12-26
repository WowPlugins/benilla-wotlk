//! The native settings screen: a translucent modal panel the touch layer's settings button
//! ([`crate::touch::overlay::OverlayTap::Settings`]) opens, hosting the logon server's address
//! (`host[:port]`) as one text field.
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
//! Saving retargets the session's [`Realmlist`] (`retarget`, which outranks the `$WOW_HOST`
//! pin: the env var is the *previous* save, not a lock on this one) and, when the entry point
//! set `$WOW_HOST_FILE`, rewrites that file so the address survives a restart. The address
//! travels on each login attempt at send time, so a save repoints the *next* attempt and never
//! one in flight. An address that fails [`realmlist::normalize`] leaves the panel open with the
//! text as it was — the player fixes it and saves again; the connect-error dialog is the wrong
//! place to learn an address was mistyped.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use benilla_ui::script::{JustifyH, JustifyV, Outline};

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
                    open_or_close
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
    }
}

/// The modal panel's state. `open` is what the touch arbiter, the input pass and the paint all
/// read; `buffer` is the field's text, seeded from the current realmlist on open.
#[derive(Resource, Default)]
pub(crate) struct AndroidSettings {
    pub(crate) open: bool,
    buffer: String,
}

/// A tap the touch arbiter delivered to the open panel: where the finger lifted (logical px,
/// y-down). The panel's own hit tests resolve it — the arbiter knows nothing of the panel's
/// geometry, and the panel's buttons are free to move.
#[derive(Message, Clone, Copy, Debug)]
pub(crate) struct SettingsTap {
    pub(crate) pos: Vec2,
}

impl AndroidSettings {
    /// Opens the panel, keyboard up; closes it, keyboard down. The request goes through the
    /// keyboard module's own message, whose edge rule (a repeat matching the current state is a
    /// no-op) lives in one place.
    fn flip(&mut self, requests: &mut MessageWriter<crate::android_keyboard::SoftKeyboardRequest>) {
        self.open = !self.open;
        requests.write(crate::android_keyboard::SoftKeyboardRequest(self.open));
    }
}

/// The overlay settings button: opens the panel (seeding the field from the session's
/// realmlist) or closes it. Closing never saves — only the panel's Save does.
fn open_or_close(
    mut settings: ResMut<AndroidSettings>,
    realmlist: Res<crate::realmlist::Realmlist>,
    mut taps: MessageReader<OverlayTap>,
    mut requests: MessageWriter<crate::android_keyboard::SoftKeyboardRequest>,
) {
    for tap in taps.read() {
        if matches!(tap, OverlayTap::Settings) {
            if !settings.open {
                settings.buffer = realmlist.address().to_string();
            }
            settings.flip(&mut requests);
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
            Key::Escape => settings.flip(&mut requests),
            _ => {}
        }
    }
}

/// The open panel's taps: the Save and Cancel buttons' verdicts. A tap anywhere else is nothing
/// — the field never loses focus, because the soft keyboard never leaves while the panel is up.
fn take_taps(
    mut settings: ResMut<AndroidSettings>,
    mut realmlist: ResMut<crate::realmlist::Realmlist>,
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
        let [save, cancel] = button_rects(Vec2::new(window.width(), window.height()));
        if save.contains(tap.pos) {
            if let Some(address) = realmlist::normalize(&settings.buffer) {
                realmlist.retarget(&address);
                if let Ok(path) = std::env::var("WOW_HOST_FILE") {
                    // A failed write is the volume's problem (a read-only mount); the session
                    // still runs on the retargeted address, so nothing is fatal here.
                    if let Err(e) = std::fs::write(&path, format!("{address}\n")) {
                        eprintln!("android: could not write {path}: {e}");
                    }
                }
                settings.flip(&mut requests);
            }
            // An unusable address keeps the panel open with the text as typed: fix it and save.
        } else if cancel.contains(tap.pos) {
            settings.flip(&mut requests);
        }
    }
}

// ── Geometry ────────────────────────────────────────────────────────────────────────────────────

/// The panel's rect (y-down logical px): centred, a little above middle, wide enough for a 64
/// character address in one comfortable row.
fn panel_rect(win: Vec2) -> Rect {
    let w = (win.x * 0.62).clamp(320.0, 720.0);
    Rect::from_center_size(Vec2::new(win.x * 0.5, win.y * 0.42), Vec2::new(w, 190.0))
}

/// The field's rect, inside the panel under the title.
fn field_rect(win: Vec2) -> Rect {
    let panel = panel_rect(win);
    Rect::from_center_size(
        Vec2::new(panel.center().x, panel.min.y + 70.0),
        Vec2::new(panel.width() - 44.0, 52.0),
    )
}

/// The Save and Cancel buttons' rects, side by side at the panel's foot.
fn button_rects(win: Vec2) -> [Rect; 2] {
    let panel = panel_rect(win);
    let pad = 22.0;
    let gap = 16.0;
    let w = (panel.width() - pad * 2.0 - gap) / 2.0;
    let y = panel.max.y - 42.0;
    [
        Rect::from_center_size(Vec2::new(panel.min.x + pad + w / 2.0, y), Vec2::new(w, 48.0)),
        Rect::from_center_size(Vec2::new(panel.max.x - pad - w / 2.0, y), Vec2::new(w, 48.0)),
    ]
}

// ── Paint ───────────────────────────────────────────────────────────────────────────────────────

/// Above the overlay buttons' column ([`crate::touch::overlay::BUTTON_Z`] is `u64::MAX - 7`),
/// below the stick's lane (`u64::MAX - 4` and up — a stick finger cannot exist while the panel
/// owns every touch, so the two never meet) and every packed WoW z_key.
const Z_PANEL: u64 = u64::MAX - 5;

/// The dim wash, the panel, the field, the two buttons and their texts. Text rides
/// [`layout_text_quads`] on the shared font atlas, exactly [`crate::perf::hud`]'s pill; with no
/// atlas (headless, or the fonts not yet read) the boxes paint and the labels wait a frame.
fn paint(
    settings: Res<AndroidSettings>,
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
    let panel = panel_rect(win);
    let field = field_rect(win);
    let [save, cancel] = button_rects(win);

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
        rect: field,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.60],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: save,
        z_key: Z_PANEL + 2,
        color: [0.22, 0.30, 0.20, 0.92],
        ..default()
    });
    quads.overlays.push(UiQuad {
        rect: cancel,
        z_key: Z_PANEL + 2,
        color: [0.28, 0.28, 0.30, 0.92],
        ..default()
    });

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
        inset(field, 6.0),
        24.0,
        [0.95, 0.95, 0.95, 1.0],
        Z_PANEL + 3,
    );
    // The buttons' labels.
    text(&mut quads, "Save", inset(save, 8.0), 20.0, [0.92, 0.95, 0.92, 1.0], Z_PANEL + 3);
    text(&mut quads, "Cancel", inset(cancel, 8.0), 20.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win() -> Vec2 {
        Vec2::new(2366.0, 1156.0)
    }

    /// The panel sits inside the window, the field inside the panel, and both buttons inside the
    /// panel too — the geometry the paint draws is the geometry the taps resolve against.
    #[test]
    fn the_panel_holds_the_field_and_the_buttons() {
        let w = win();
        let panel = panel_rect(w);
        let field = field_rect(w);
        assert!(panel.contains(field.center()));
        for b in button_rects(w) {
            assert!(panel.contains(b.center()));
            assert!(field.intersect(b).area() <= 0.0, "field and buttons never overlap");
        }
    }

    /// A save tap inside the Save button and a cancel tap inside Cancel resolve; a tap in the
    /// field, in the title or far outside the panel is neither.
    #[test]
    fn only_the_buttons_own_their_taps() {
        let w = win();
        let [save, cancel] = button_rects(w);
        let field = field_rect(w);
        assert!(save.contains(save.center()));
        assert!(cancel.contains(cancel.center()));
        assert!(!save.contains(field.center()));
        assert!(!cancel.contains(field.center()));
        assert!(!save.contains(panel_rect(w).min));
        assert!(!cancel.contains(Vec2::ZERO));
    }
}
