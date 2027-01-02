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
//! [`crate::touch::Role::Settings`], and the input pass ([`crate::host::bindings::run_input_pass`])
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
use benilla_session::realmlist;
use crate::touch::overlay::OverlayTap;
use crate::ui_host::pass::{UiQuad, UiQuads};
use benilla_ui::text::layout::FontSpec;
use crate::ui_host::text::{layout_text_quads, Justify, UiFontAtlas};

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
                        .in_set(crate::ui_host::script::UiPress)
                        .after(crate::touch::TouchInputSet)
                        .after(crate::windows::tradeskill::drain_trade_skill)
                        .before(take_typed)
                        .before(crate::host::bindings::BindingSet),
                    take_typed
                        .in_set(crate::ui_host::script::UiPress)
                        .before(take_taps)
                        .before(crate::host::bindings::BindingSet),
                    take_taps
                        .in_set(crate::ui_host::script::UiPress)
                        .before(crate::android_keyboard::toggle_keyboard)
                        .before(crate::host::bindings::BindingSet),
                    // Its own order against every system it shares `AndroidSettings` with: last
                    // in the modal band, ahead of the input pass, so the tap handlers settle
                    // `open` before it reads it and the pass sees the height the frame chose.
                    track_ime
                        .in_set(crate::ui_host::script::UiPress)
                        .after(open_from_overlay)
                        .after(take_typed)
                        .after(take_taps)
                        .after(crate::touch::TouchInputSet)
                        .after(crate::windows::tradeskill::drain_trade_skill)
                        .after(crate::synth::apply)
                        .before(crate::host::bindings::BindingSet),
                ),
            )
            .add_systems(
                PostUpdate,
                paint
                    .after(crate::game_world::cinematic::FadeLayer)
                    .before(crate::ui_host::cursor::SoftwareCursorPaint)
                    .in_set(crate::ui_host::screen_layer::LayerPaints)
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
/// read; `buffer` is the address field's text, seeded from the current realmlist on open;
/// `account`/`password` the credentials the player types, seeded from the saved ones — the
/// password's only show is as dots, never back; `focus` is which field the keyboard is typing
/// into; `dropdown_open` is the history dropdown.
#[derive(Resource, Default)]
pub(crate) struct AndroidSettings {
    pub(crate) open: bool,
    buffer: String,
    account: String,
    password: String,
    focus: Field,
    dropdown_open: bool,
    /// The column's scroll, in content px from the top: the rows live in content coordinates and
    /// the paint draws them `scroll` higher, so a short panel's viewport moves down the column.
    /// Written by the arbiter's drag ([`crate::touch`]), clamped to [`max_scroll`].
    pub(crate) scroll: f32,
    /// The soft keyboard's height in logical px, zero when it is down. The IME draws over the
    /// game's window rather than resizing it, so the panel lays itself out in what the keyboard
    /// leaves — the reason this module has to know the number at all: a Start Game button under a
    /// keyboard cannot be tapped, and a tap the system eats looks exactly like a broken button.
    pub(crate) ime: f32,
    /// The last Start Game tap found the address unusable. The field stays as typed and the panel
    /// says why: a tap that closes nothing and says nothing reads as "the button does not work".
    invalid: bool,
}

/// Which of the panel's fields the soft keyboard is typing into. One keyboard, one focus: the
/// field a tap raised is the field the key messages fill until the panel closes.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Field {
    #[default]
    Address,
    Account,
    Password,
}

/// The password field's bound. A truncated address just fails to dial; a truncated password
/// fails to *authenticate* against a hash the player never typed, so it gets room to spare.
const PASSWORD_MAX: usize = 64;

/// The saved credentials, `(user, pass)`, from `$BENILLA_HOME/credentials.txt`: the first two
/// lines, a missing file or a blank account reading as none.
fn load_credentials() -> Option<(String, String)> {
    let dir = std::env::var("BENILLA_HOME").ok()?;
    let text = std::fs::read_to_string(std::path::Path::new(&dir).join("credentials.txt")).ok()?;
    let mut lines = text.lines();
    let user = lines.next()?.trim().to_string();
    let pass = lines.next().unwrap_or("").trim().to_string();
    (!user.is_empty()).then_some((user, pass))
}

/// Rewrites the credentials file whole. No `$BENILLA_HOME` (desktop) is a silent no-op, the
/// same posture [`crate::android_prefs::UiPrefs::save`] takes; a failed write is the volume's
/// problem.
fn save_credentials(user: &str, pass: &str) {
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let path = std::path::Path::new(&dir).join("credentials.txt");
    if let Err(e) = std::fs::write(&path, format!("{user}\n{pass}\n")) {
        eprintln!("android: could not write {}: {e}", path.display());
    }
}

/// The blank account's off switch: the saved file goes, and this session's auto-submit ask
/// drops with it. A missing file is nothing to do.
fn delete_credentials() {
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let _ = std::fs::remove_file(std::path::Path::new(&dir).join("credentials.txt"));
}

/// A tap the touch arbiter delivered to the open panel: where the finger lifted (logical px,
/// y-down). The panel's own hit tests resolve it — the arbiter knows nothing of the panel's
/// geometry, and the panel's buttons are free to move.
#[derive(Message, Clone, Copy, Debug)]
pub(crate) struct SettingsTap {
    pub(crate) pos: Vec2,
}

impl AndroidSettings {
    /// Opens the panel (no keyboard — the field's tap raises it); the overlay button's path.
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
        self.focus = Field::Address;
        self.scroll = 0.0;
        requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
    }
}

/// The device's boot posture: the panel opens on the login screen as the entry page, its field
/// seeded from the staged realmlist (`$WOW_HOST`, itself the last save's `$WOW_HOST_FILE`) and
/// the credentials from the saved ones.
fn open_as_entry(
    mut settings: ResMut<AndroidSettings>,
    realmlist: Res<benilla_session::realmlist::Realmlist>,
) {
    settings.buffer = realmlist.address().to_string();
    if let Some((user, pass)) = load_credentials() {
        settings.account = user;
        settings.password = pass;
    }
    settings.open = true;
}

/// The overlay settings button: opens the panel (seeding the field from the session's
/// realmlist). When the panel is already open the arbiter never routes a finger here — the
/// modal claims them all — so this only ever opens.
fn open_from_overlay(
    mut settings: ResMut<AndroidSettings>,
    realmlist: Res<benilla_session::realmlist::Realmlist>,
    mut taps: MessageReader<OverlayTap>,
) {
    for tap in taps.read() {
        if matches!(tap, OverlayTap::Settings) && !settings.open {
            settings.buffer = realmlist.address().to_string();
            if let Some((user, pass)) = load_credentials() {
                settings.account = user;
                settings.password = pass;
            }
            settings.open_as_overlay();
        }
    }
}

/// The open panel's field: every key message is ours while the panel is up (the input pass
/// skips them whole — see the module doc), so the buffer takes the characters and the editing
/// keys directly. Press edges only, repeats included: a held Backspace erases steadily, as it
/// would in any field.
pub(crate) fn take_typed(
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
        // The player is fixing the address (or the credentials): the complaint goes.
        settings.invalid = false;
        match &ev.logical_key {
            Key::Character(s) => {
                // The focused field takes the characters, bounded — `MAX_LETTERS` is the address
                // bound the login screen's own fields use; a soft keyboard's repeat can outrun
                // a bound fast, so the cut is a truncate and not an error. The password's bound
                // is its own ([`PASSWORD_MAX`]).
                let (target, max) = match settings.focus {
                    Field::Address => (&mut settings.buffer, realmlist::MAX_LETTERS),
                    Field::Account => (&mut settings.account, realmlist::MAX_LETTERS),
                    Field::Password => (&mut settings.password, PASSWORD_MAX),
                };
                let room = max.saturating_sub(target.chars().count());
                let s: String = s.chars().take(room).collect();
                target.push_str(&s);
            }
            Key::Backspace => {
                let target = match settings.focus {
                    Field::Address => &mut settings.buffer,
                    Field::Account => &mut settings.account,
                    Field::Password => &mut settings.password,
                };
                target.pop();
            }
            Key::Escape => settings.close(&mut requests),
            _ => {}
        }
    }
}

/// Samples the soft keyboard's height, a few times a second.
///
/// The IME draws over the game's window instead of resizing it, so `Window::height` never learns it
/// is there: a Start Game row in the keyboard's band looks live and answers nothing, because the
/// system's own window eats the tap. Asking the platform for the inset is the only way to put the
/// panel's rows where a thumb can reach them — and it is asked on a clock rather than per frame
/// because it crosses JNI, which is not a per-frame surface.
fn track_ime(time: Res<Time>, mut settings: ResMut<AndroidSettings>, mut clock: Local<f32>) {
    if !settings.open {
        settings.ime = 0.0;
        return;
    }
    *clock += time.delta_secs();
    if *clock < 0.2 {
        return;
    }
    *clock = 0.0;
    if let Some(ime) = crate::android_jni::ime_height() {
        settings.ime = ime;
    }
}

/// The open panel's taps: the field raises the keyboard; the history button and its rows pick
/// an address; the HUD row and the size step persist through [`UiPrefs`]; Start Game saves and
/// enters; Cancel (game mode only) closes. A tap anywhere else is nothing — the field never
/// loses focus, because the keyboard never rises for another control.
fn take_taps(
    mut settings: ResMut<AndroidSettings>,
    mut realmlist: ResMut<benilla_session::realmlist::Realmlist>,
    mut prefs: ResMut<UiPrefs>,
    mut taps: MessageReader<SettingsTap>,
    mut requests: MessageWriter<crate::android_keyboard::SoftKeyboardRequest>,
    window: Query<&Window, With<PrimaryWindow>>,
    // An `Option`: the cvars plugin is not in every test app's build, the same shape the
    // arbiter's settings read takes.
    mut cvars: Option<ResMut<crate::host::cvars::Cvars>>,
    // An `Option`, the same posture: the login plugin is not in every test app's build either.
    mut auto: Option<ResMut<crate::glue::login::AutoSubmit>>,
) {
    for tap in taps.read() {
        if !settings.open {
            continue;
        }
        let Ok(window) = window.single() else {
            continue;
        };
        let l = layout(Vec2::new(window.width(), window.height()), settings.ime);
        // The arbiter's taps are screen points; the rows live in content coordinates, so the
        // scroll puts the tap where the finger actually pointed. The whole hit-test below runs
        // in content space.
        let at = Vec2::new(tap.pos.x, tap.pos.y + settings.scroll);

        // The history dropdown sits over whatever is beneath it; while it is open it eats
        // every tap inside its area — an off-the-rows tap closes it and lands nowhere else.
        if settings.dropdown_open && l.dropdown_area(prefs.history.len()).contains(at) {
            if let Some(i) = l.dropdown_row_index(at, prefs.history.len()) {
                settings.buffer = prefs.history[i].clone();
            }
            settings.dropdown_open = false;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
            continue;
        }

        if l.field.contains(at) {
            // The keyboard is the tapped field's: a tap raises the IME (already up stays up —
            // the request's edge rule lives in the keyboard module) and points it at the field.
            settings.focus = Field::Address;
            settings.invalid = false;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(true));
        } else if l.acct_pass[0].contains(at) {
            settings.focus = Field::Account;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(true));
        } else if l.acct_pass[1].contains(at) {
            settings.focus = Field::Password;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(true));
        } else if l.history.contains(at) {
            settings.dropdown_open = !settings.dropdown_open;
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
            settings.invalid = false;
        } else if l.hud_row.contains(at) {
            prefs.hud_enabled = !prefs.hud_enabled;
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if let Some(i) = l.size_index(at) {
            prefs.scale = SCALE_STEPS[i];
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if let Some(i) = l.ui_scale_index(at) {
            prefs.ui_scale = crate::android_prefs::UI_SCALE_STEPS[i];
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if let Some(i) = l.render_index(at) {
            // The world's render scale rides the `renderScale` CVar whole: the set persists into
            // Config.wtf and the observer ([`crate::ui_host::world_backdrop::on_cvar`]) retargets the
            // world camera the same flush, so a pick is live before the panel closes.
            if let Some(cvars) = cvars.as_mut() {
                let outcome = cvars.set("renderScale", &format!("{:.2}", RENDER_STEPS[i]));
                eprintln!("android-settings: renderScale -> {} ({outcome:?})", RENDER_STEPS[i]);
            }
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if let Some(i) = l.dialog_index(at) {
            prefs.dialog_font = crate::android_prefs::DIALOG_STEPS[i];
            prefs.save();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        } else if l.start.contains(at) {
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
                // The credentials the panel holds, saved whole — a blank account clears the
                // file, the player's off switch — and handed to the login's one announced
                // submit ([`crate::glue::login::AutoSubmit`]), so the stock screen runs its connecting
                // dialog the way a typed login does.
                if let Some(auto) = auto.as_mut() {
                    if settings.account.is_empty() {
                        delete_credentials();
                        auto.0 = None;
                    } else {
                        save_credentials(&settings.account, &settings.password);
                        auto.0 = Some((settings.account.clone(), settings.password.clone()));
                    }
                }
                settings.invalid = false;
                settings.close(&mut requests);
            } else {
                // An unusable address keeps the panel open with the text as typed — and says so.
                // A tap that closes nothing and prints nothing is indistinguishable from a button
                // that does not work.
                settings.invalid = true;
            }
        } else if l.cancel.contains(at) {
            // Cancel stands on the entry page too: the panel is not the login screen, it is a
            // sheet over it, and a sheet a player cannot put down is a trap. What lies under it
            // is the stock glue login, and the overlay column's settings button — hidden while
            // the panel covers the corner — comes back to raise it again.
            settings.close(&mut requests);
        } else if l.mapping.contains(at) {
            // Out of the panel and into Java's own screen. The panel stays as it is underneath —
            // coming back from the page lands here again, on the same address and size picks.
            crate::android_jni::open_mapping_page();
            requests.write(crate::android_keyboard::SoftKeyboardRequest(false));
        }
    }
}

// ── Geometry ────────────────────────────────────────────────────────────────────────────────────

/// One row's height and the gap the dropdown rows leave between themselves.
const ROW_H: f32 = 40.0;
const ROW_GAP: f32 = 4.0;
/// The command buttons' height: Start Game, Cancel and the pad mapping row stand the same, as do
/// their labels — a column whose last row is a different height reads as a different kind of
/// control, and the mapping row is a button like the two above it.
const BUTTON_H: f32 = 48.0;

/// The render-scale steps the panel offers: the world renders at window × step while the
/// interface stays native ([`crate::ui_host::world_backdrop::RenderScale`]'s range, the picks a thumb
/// can hit). The `renderScale` CVar holds the value, whatever the step list knows.
const RENDER_STEPS: [f32; 4] = [1.0, 0.8, 0.65, 0.5];

/// The column's content height: the last row's bottom plus the bottom margin. The panel shows
/// this much through its viewport; the rest scrolls ([`max_scroll`]).
const CONTENT_H: f32 = 800.0;

/// The panel's viewport: centred in what the soft keyboard leaves, its height at most 88% of that
/// and never past it — the `430` floor is a phone-landscape reading, and a shorter window (a small
/// floating window, a split screen, the keyboard's own band) must shrink the panel below it instead
/// of standing the column's head past the screen's top edge, where the title would clip. A short
/// screen gets a shorter panel and the column scrolls ([`max_scroll`]); a tall one caps at the
/// column's own height and never scrolls.
fn panel_rect(win: Vec2, ime: f32) -> Rect {
    // The keyboard is a hole in the screen, and the panel is laid out in what is left of it: a
    // Start Game row behind the keyboard cannot be tapped, and a tap the system eats reads exactly
    // like a button that does not work. The 30% floor keeps the panel on screen if a device
    // reports a nonsensical inset.
    let visible = (win.y - ime).max(win.y * 0.3);
    let w = (win.x * 0.55).clamp(320.0, 640.0);
    let h = ((visible * 0.88).clamp(430.0, CONTENT_H)).min(visible);
    Rect::from_center_size(Vec2::new(win.x * 0.5, visible * 0.5), Vec2::new(w, h))
}

/// How far the column can scroll for this window's panel: zero on a tall screen, the surplus on
/// a short one. Shared with the arbiter, whose drag writes the scroll.
pub(crate) fn max_scroll(win: Vec2, ime: f32) -> f32 {
    (CONTENT_H - panel_rect(win, ime).height()).max(0.0)
}

/// Every control's rect, laid out in the panel's one column. Pure, so the paint and the taps
/// agree by construction.
struct Layout {
    panel: Rect,
    field: Rect,
    /// The account and the password, one row, two half-width fields.
    acct_pass: [Rect; 2],
    history: Rect,
    hud_row: Rect,
    size: [Rect; 3],
    ui_scale: [Rect; 5],
    render: [Rect; 4],
    /// The dialogue-text size row ([`crate::android_prefs::DIALOG_STEPS`]).
    dialog: [Rect; 3],
    /// The row that leaves the game for the pad mapping page.
    mapping: Rect,
    start: Rect,
    cancel: Rect,
}

fn layout(win: Vec2, ime: f32) -> Layout {
    let panel = panel_rect(win, ime);
    let w = panel.width() - 44.0;
    let x = panel.center().x;
    let row = |cy: f32, h: f32| Rect::from_center_size(Vec2::new(x, panel.min.y + cy), Vec2::new(w, h));
    let n_way = |n: usize, cy: f32, gap: f32| -> Vec<Rect> {
        let bw = (w - (n - 1) as f32 * gap) / n as f32;
        (0..n)
            .map(|i| {
                Rect::from_center_size(
                    Vec2::new(panel.min.x + 22.0 + bw / 2.0 + i as f32 * (bw + gap), panel.min.y + cy),
                    Vec2::new(bw, ROW_H),
                )
            })
            .collect()
    };
    let size: [Rect; 3] = n_way(3, 544.0, 12.0).try_into().unwrap();
    let ui_scale: [Rect; 5] = n_way(5, 620.0, 8.0).try_into().unwrap();
    let render: [Rect; 4] = n_way(4, 696.0, 8.0).try_into().unwrap();
    let dialog: [Rect; 3] = n_way(3, 772.0, 12.0).try_into().unwrap();
    let acct_pass: [Rect; 2] = {
        let bw = (w - 12.0) / 2.0;
        [
            Rect::from_center_size(
                Vec2::new(panel.min.x + 22.0 + bw / 2.0, panel.min.y + 356.0),
                Vec2::new(bw, ROW_H),
            ),
            Rect::from_center_size(
                Vec2::new(panel.min.x + 22.0 + bw * 1.5 + 12.0, panel.min.y + 356.0),
                Vec2::new(bw, ROW_H),
            ),
        ]
    };
    Layout {
        panel,
        // The three command buttons lead the column: Start Game, Cancel and the pad mapping row
        // are what a player opens the panel for, and having them at the bottom meant scrolling
        // past every setting before the first tap of a session.
        field: row(276.0, 44.0),
        acct_pass,
        history: row(424.0, ROW_H),
        hud_row: row(476.0, ROW_H),
        size,
        ui_scale,
        render,
        dialog,
        mapping: row(204.0, BUTTON_H),
        start: row(84.0, BUTTON_H),
        cancel: row(144.0, BUTTON_H),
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

    /// Which UI-scale step's button a tap landed on ([`crate::android_prefs::UI_SCALE_STEPS`]).
    fn ui_scale_index(&self, pos: Vec2) -> Option<usize> {
        self.ui_scale.iter().position(|r| r.contains(pos))
    }

    /// Which render-scale step's button a tap landed on ([`RENDER_STEPS`]).
    fn render_index(&self, pos: Vec2) -> Option<usize> {
        self.render.iter().position(|r| r.contains(pos))
    }

    /// Which dialogue-text step's button a tap landed on
    /// ([`crate::android_prefs::DIALOG_STEPS`]).
    fn dialog_index(&self, pos: Vec2) -> Option<usize> {
        self.dialog.iter().position(|r| r.contains(pos))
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
    // An `Option`: the cvars plugin is not in every test app's build.
    cvars: Option<Res<crate::host::cvars::Cvars>>,
) {
    if !settings.open {
        return;
    }
    let Ok(window) = window.single() else {
        return;
    };
    let win = Vec2::new(window.width(), window.height());
    let l = layout(win, settings.ime);
    let panel = l.panel;
    // The column scrolls: the rows live in content coordinates and the paint draws them
    // `scroll` higher, clipped to the panel's viewport ([`UiQuad::clip`], the pass's CPU clip).
    // The wash and the panel itself are the viewport, not the column — they stay put.
    let scroll = settings.scroll;
    let view = |q: UiQuad| UiQuad {
        rect: Rect::new(
            q.rect.min.x,
            q.rect.min.y - scroll,
            q.rect.max.x,
            q.rect.max.y - scroll,
        ),
        clip: Some(panel),
        ..q
    };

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
    quads.overlays.push(view(UiQuad {
        rect: l.field,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.60],
        ..default()
    }));
    for r in &l.acct_pass {
        quads.overlays.push(view(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.60],
            ..default()
        }));
    }
    quads.overlays.push(view(UiQuad {
        rect: l.history,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    }));
    quads.overlays.push(view(UiQuad {
        rect: l.hud_row,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    }));
    quads.overlays.push(view(UiQuad {
        rect: l.mapping,
        z_key: Z_PANEL + 2,
        color: [0.0, 0.0, 0.0, 0.45],
        ..default()
    }));
    for r in &l.size {
        quads.overlays.push(view(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.45],
            ..default()
        }));
    }
    for r in &l.ui_scale {
        quads.overlays.push(view(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.45],
            ..default()
        }));
    }
    for r in &l.render {
        quads.overlays.push(view(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.45],
            ..default()
        }));
    }
    for r in &l.dialog {
        quads.overlays.push(view(UiQuad {
            rect: *r,
            z_key: Z_PANEL + 2,
            color: [0.0, 0.0, 0.0, 0.45],
            ..default()
        }));
    }
    quads.overlays.push(view(UiQuad {
        rect: l.start,
        z_key: Z_PANEL + 2,
        color: [0.22, 0.30, 0.20, 0.92],
        ..default()
    }));
    quads.overlays.push(view(UiQuad {
        rect: l.cancel,
        z_key: Z_PANEL + 2,
        color: [0.28, 0.28, 0.30, 0.92],
        ..default()
    }));

    let Some(atlas) = atlas else {
        return;
    };
    let text = |quads: &mut UiQuads, t: &str, rect: Rect, h: f32, color: [f32; 4], z: u64| {
        // The rect stays in content coordinates: the glyphs ride the same [`view`] shift and
        // clip as every quad, one shift — a shift here too would scroll the letters twice as
        // fast as the buttons they label.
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
            crate::ui_host::text::TextSeat::Exact,
        );
        drop(e);
        quads.overlays.extend(glyphs.into_iter().map(view));
    };
    let inset = |r: Rect, d: f32| Rect::new(r.min.x + d, r.min.y + d, r.max.x - d, r.max.y - d);
    let dim = |enabled: bool| if enabled { 0.95 } else { 0.45 };

    // The title, over the field.
    let title = Rect::from_center_size(
        Vec2::new(panel.center().x, panel.min.y + 24.0),
        Vec2::new(panel.width(), 32.0),
    );
    text(&mut quads, "Logon Server", title, 18.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
    // The fields draw their text bare — no caret glyph: on the panel's CPU-painted run a
    // trailing `_` read as part of the value (the address's most of all), and the focused field
    // is already the one the keyboard types into.
    let addr_text = settings.buffer.clone();
    let acct_text = settings.account.clone();
    let dots = "\u{2022}".repeat(settings.password.chars().count());
    let pass_text = dots;
    text(
        &mut quads,
        &addr_text,
        inset(l.field, 6.0),
        22.0,
        [0.95, 0.95, 0.95, 1.0],
        Z_PANEL + 3,
    );
    // Why the last Start Game did nothing: the address it would have dialled is not one. The row
    // sits between the field and the credentials, where the eye already is.
    if settings.invalid {
        text(
            &mut quads,
            "地址无效：写 IP 或域名，可带 :端口，例如 127.0.0.1",
            Rect::new(
                panel.min.x + 22.0,
                panel.min.y + 302.0,
                panel.max.x - 22.0,
                panel.min.y + 320.0,
            ),
            15.0,
            [0.95, 0.45, 0.42, 1.0],
            Z_PANEL + 3,
        );
    }
    text(
        &mut quads,
        &acct_text,
        inset(l.acct_pass[0], 6.0),
        19.0,
        [0.95, 0.95, 0.95, 1.0],
        Z_PANEL + 3,
    );    text(
        &mut quads,
        &pass_text,
        inset(l.acct_pass[1], 6.0),
        19.0,
        [0.95, 0.95, 0.95, 1.0],
        Z_PANEL + 3,
    );
    // The rows' captions: what each button run is for — a column of bare switches must name
    // itself, or the player is guessing which scale scales what.
    let caption = |quads: &mut UiQuads, t: &str, r: Rect| {
        let c = Rect::new(r.min.x, r.min.y - 24.0, r.max.x, r.min.y - 2.0);
        text(quads, t, c, 14.0, [0.70, 0.70, 0.70, 0.95], Z_PANEL + 3);
    };
    caption(&mut quads, "Account / Password", l.acct_pass[0].union(l.acct_pass[1]));
    caption(&mut quads, "Button Size", l.size[0]);
    caption(&mut quads, "UI Scale", l.ui_scale[0]);
    caption(&mut quads, "World Render", l.render[0]);
    caption(&mut quads, "Text Size", l.dialog[0]);
    // The history button, and — open — one row per saved address (or the empty note). No arrow
    // glyph: the face the atlas carries has no ▾/▴, and the missing glyph printed as a hollow box.
    text(
        &mut quads,
        "History",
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
            quads.overlays.push(view(UiQuad {
                rect: r,
                z_key: Z_PANEL + 4,
                color: [0.16, 0.16, 0.18, 0.95],
                ..default()
            }));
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
    // The pad mapping page: a row of its own rather than a step button, because it leaves the
    // panel for a screen the client does not draw — the arrow says "this goes somewhere".
    text(&mut quads, "Pad mapping", inset(l.mapping, 8.0), 20.0, [0.92, 0.92, 0.92, 1.0], Z_PANEL + 3);
    text(
        &mut quads,
        "›",
        Rect::new(
            l.mapping.max.x - 30.0,
            l.mapping.min.y,
            l.mapping.max.x - 8.0,
            l.mapping.max.y,
        ),
        22.0,
        [0.92, 0.92, 0.92, 1.0],
        Z_PANEL + 3,
    );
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
    // The UI scale step: five buttons, "Auto" first — the client's own scale rule. The picked
    // one bright; none bright when the player is on auto and none of the numeric steps is it.
    let ui_labels = ["Auto", "0.8", "1.0", "1.25", "1.5"];
    for (i, r) in l.ui_scale.iter().enumerate() {
        let picked = prefs.ui_scale == crate::android_prefs::UI_SCALE_STEPS[i];
        text(
            &mut quads,
            ui_labels[i],
            inset(*r, 5.0),
            18.0,
            [0.92, 0.92, 0.92, dim(picked)],
            Z_PANEL + 3,
        );
    }
    // The render scale step: four buttons, the picked one bright. The value lives in the
    // `renderScale` CVar, so the highlight reads it back — a step none of ours names (the CVar
    // set by hand) lights nothing, as the UI scale's off-step posture does.
    let render_now = cvars
        .as_deref()
        .and_then(|c| c.get("renderScale"))
        .and_then(|v| v.parse::<f32>().ok());
    let render_labels = ["100%", "80%", "65%", "50%"];
    for (i, r) in l.render.iter().enumerate() {
        let picked = render_now.map_or(RENDER_STEPS[i] == 1.0, |s| {
            (s - RENDER_STEPS[i]).abs() < 0.01
        });
        text(
            &mut quads,
            render_labels[i],
            inset(*r, 5.0),
            18.0,
            [0.92, 0.92, 0.92, dim(picked)],
            Z_PANEL + 3,
        );
    }
    // The dialogue-text step: three buttons, the picked one bright.
    let dialog_labels = ["100%", "125%", "150%"];
    for (i, r) in l.dialog.iter().enumerate() {
        let picked = (prefs.dialog_font - crate::android_prefs::DIALOG_STEPS[i]).abs() < 0.01;
        text(
            &mut quads,
            dialog_labels[i],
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
        22.0,
        [0.92, 0.95, 0.92, 1.0],
        Z_PANEL + 3,
    );
    text(
        &mut quads,
        "Cancel",
        inset(l.cancel, 8.0),
        22.0,
        [0.92, 0.92, 0.92, 1.0],
        Z_PANEL + 3,
    );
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
        let l = layout(w, 0.0);
        assert!(l.panel.contains(l.field.center()));
        assert!(l.panel.contains(l.history.center()));
        assert!(l.panel.contains(l.hud_row.center()));
        for r in &l.acct_pass {
            assert!(l.panel.contains(r.center()));
            assert!(l.field.intersect(*r).area() <= 0.0);
            assert!(l.history.intersect(*r).area() <= 0.0);
        }
        assert!(l.acct_pass[0].intersect(l.acct_pass[1]).area() <= 0.0);
        for r in &l.size {
            assert!(l.panel.contains(r.center()));
            assert!(l.field.intersect(*r).area() <= 0.0);
            assert!(l.hud_row.intersect(*r).area() <= 0.0);
        }
        assert!(l.panel.contains(l.start.center()));
        assert!(l.history.intersect(l.hud_row).area() <= 0.0);
        assert!(l.hud_row.intersect(l.start).area() <= 0.0);
        assert!(l.start.intersect(l.cancel).area() <= 0.0);
        for r in &l.render {
            assert!(l.panel.contains(r.center()));
            assert!(l.ui_scale.iter().all(|u| u.intersect(*r).area() <= 0.0));
            assert!(l.start.intersect(*r).area() <= 0.0);
        }
        for r in &l.dialog {
            assert!(l.panel.contains(r.center()));
            assert!(l.render.iter().all(|u| u.intersect(*r).area() <= 0.0));
            assert!(l.start.intersect(*r).area() <= 0.0);
        }
        // The command buttons stand the same height — Start Game, Cancel and the mapping row, so
        // the column reads as one control run — and a caption's band clears the row above it (the
        // caption sits `24..2` above its row's top).
        assert_eq!(l.start.height(), l.cancel.height());
        assert_eq!(l.start.height(), l.mapping.height());
        assert!(l.panel.contains(l.mapping.center()));
        assert!(l.start.intersect(l.mapping).area() <= 0.0);
        assert!(l.cancel.intersect(l.mapping).area() <= 0.0);
        for (above, label_row) in [(&l.field, l.acct_pass[0]), (&l.hud_row, l.size[0])] {
            assert!(above.max.y <= label_row.min.y - 24.0 + f32::EPSILON);
        }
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
        let l = layout(w, 0.0);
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

    /// The panel's viewport rides the window: a tall screen holds the whole column and cannot
    /// scroll, a short one gets a surplus — and the scroll's clamp never leaves the content.
    #[test]
    fn the_scroll_follows_the_window_height() {
        let tall = Vec2::new(2366.0, 1156.0);
        assert_eq!(max_scroll(tall, 0.0), 0.0, "the whole column fits");
        let short = Vec2::new(2366.0, 640.0);
        assert!(
            max_scroll(short, 0.0) > 20.0,
            "a short screen has rows below the fold"
        );
        // The clamp's ceiling is the scroll's upper bound and the bottom row stays reachable:
        // content top plus scroll reaches the column's full height within the clamp.
        let bounds = max_scroll(short, 0.0);
        let panel = panel_rect(short, 0.0);
        assert!(panel.min.y + CONTENT_H - bounds <= panel.max.y + f32::EPSILON);
    }

    /// The size buttons resolve their step; a tap between them resolves none.
    #[test]
    fn the_size_buttons_map_to_steps() {
        let w = win();
        let l = layout(w, 0.0);
        for i in 0..3 {
            assert_eq!(l.size_index(l.size[i].center()), Some(i));
        }
        // Below the panel — the panel rides the window's centre now, so the screen's bottom
        // edge is the guaranteed-outside point (the old centre probe now lands *in* the panel).
        assert_eq!(l.size_index(Vec2::new(w.x * 0.5, w.y - 10.0)), None);
    }

    /// The render-scale buttons resolve their step; a tap outside the row resolves none.
    #[test]
    fn the_render_buttons_map_to_steps() {
        let w = win();
        let l = layout(w, 0.0);
        for i in 0..4 {
            assert_eq!(l.render_index(l.render[i].center()), Some(i));
        }
        assert_eq!(l.render_index(Vec2::new(w.x * 0.5, w.y - 10.0)), None);
    }

    /// A save tap on Start Game and a cancel tap resolve; taps in the field, in the title or
    /// far outside the panel are neither.
    #[test]
    fn only_the_buttons_own_their_taps() {
        let w = win();
        let l = layout(w, 0.0);
        assert!(l.start.contains(l.start.center()));
        assert!(l.cancel.contains(l.cancel.center()));
        assert!(!l.start.contains(l.field.center()));
        assert!(!l.cancel.contains(l.field.center()));
        assert!(!l.start.contains(l.panel.min));
        assert!(!l.cancel.contains(Vec2::ZERO));
    }
}
