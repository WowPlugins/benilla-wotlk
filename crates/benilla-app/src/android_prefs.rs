//! The touch layer's user-adjustable state: where the floating controls sit, how big they are,
//! whether the HUD monitor shows, and the logon-server history. One [`UiPrefs`] resource,
//! persisted as a flat text file so a restart puts everything back where the player left it.
//!
//! The file lives beside the other Android-side settings the entry point already stages
//! (`$BENILLA_HOME`, which the `benilla-android` crate's `main` sets before `run()`):
//! `android-ui.txt`, one `key value…` line
//! each, read once at `Startup` and rewritten whole on every change. A desktop build has no
//! `$BENILLA_HOME`, so there the resource is the defaults and the writes are no-ops — the touch
//! layer barely exists there (`WOW_TOUCH=1`), and the tests exercise the text form, not the
//! file.
//!
//! The offsets are each control's centre, in logical px, relative to where its module draws it
//! by default ([`crate::touch::overlay`] for the buttons, [`crate::android_hud`] for the pill):
//! the drag gesture adds the finger's travel to the snapshot taken at touchdown, so a control
//! never jumps under the thumb.

use bevy::prelude::*;

/// The size steps the settings screen's row picks between. Index 1 is the default.
pub(crate) const SCALE_STEPS: [f32; 3] = [0.8, 1.0, 1.25];

/// The UI scale steps the settings screen's own row picks between. Index 0 is `None` — the
/// client's own rule (auto screen-size scale) stands; the rest pin the UI parent's scale
/// ([`crate::ui_host::script::UiScaleSetting`]), a phone's answer to dialogs laid out for a monitor.
pub(crate) const UI_SCALE_STEPS: [Option<f32>; 5] = [None, Some(0.8), Some(1.0), Some(1.25), Some(1.5)];

/// The dialogue-text steps the settings screen's text row picks between: the multiplier on the
/// reading text's font height — the gossip dialog, the quest descriptions and the chat frame,
/// where a phone's small stock faces need a bigger run of words. Index 0 is the client's own size.
pub(crate) const DIALOG_STEPS: [f32; 3] = [1.0, 1.25, 1.5];

/// How many addresses the history keeps, most recent first.
pub(crate) const HISTORY_MAX: usize = 8;

/// The file name under `$BENILLA_HOME`.
const FILE_NAME: &str = "android-ui.txt";

pub(crate) struct UiPrefsPlugin;

impl Plugin for UiPrefsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UiPrefs>().add_systems(Startup, load);
        // The scale override rides the prefs file; the UI reads it through the cvar resource
        // every frame, so the row's pick lands the moment the panel closes. In the input slot,
        // the same band the panel's taps ran in ([`crate::game_loop::GameLoop::Input`]).
        app.add_systems(
            Update,
            apply_ui_scale
                .in_set(crate::game_loop::GameLoop::Input)
                // The input band's UiPress members are the prefs' writers and the scale cvar's
                // other hands: the arbiter's drag and the panel's taps write the prefs, the pass
                // and the tradeskill drain run the frame's Lua. The pin reads whatever the frame
                // settled on, so one declared edge after the whole set, not one per member.
                .after(crate::ui_host::script::UiPress),
        );
    }
}

/// The floating layer's persisted state. Offsets default to `ZERO` (the controls sit where
/// their modules draw them), the HUD shows by default, and the scale is the middle step.
#[derive(Resource, Debug, Clone)]
pub(crate) struct UiPrefs {
    /// The overlay keyboard button's centre, offset from [`crate::touch::overlay`]'s default.
    pub(crate) keyboard: Vec2,
    /// The overlay settings button's centre, likewise.
    pub(crate) settings: Vec2,
    /// The HUD pill's centre, offset from [`crate::android_hud`]'s default.
    pub(crate) hud: Vec2,
    /// The HUD monitor shows.
    pub(crate) hud_enabled: bool,
    /// The floating layer's size, one of [`SCALE_STEPS`].
    pub(crate) scale: f32,
    /// The UI parent's scale the player pinned, one of [`UI_SCALE_STEPS`]' `Some` values; `None`
    /// (the default) leaves the client's own scale rule standing.
    pub(crate) ui_scale: Option<f32>,
    /// The reading text's size multiplier, one of [`DIALOG_STEPS`]; `1.0` is the client's own size.
    pub(crate) dialog_font: f32,
    /// Saved logon addresses, most recent first, deduplicated on write.
    pub(crate) history: Vec<String>,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            keyboard: Vec2::ZERO,
            settings: Vec2::ZERO,
            hud: Vec2::ZERO,
            hud_enabled: true,
            scale: SCALE_STEPS[1],
            ui_scale: None,
            dialog_font: DIALOG_STEPS[0],
            history: Vec::new(),
        }
    }
}

impl UiPrefs {
    /// The saved text form, one `key value…` line per field. The offsets are the raw `x y`
    /// floats; a line the parser does not know is skipped on read, so an older file (or a hand
    /// edit) degrades to defaults per line rather than failing whole.
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        let kv = |out: &mut String, k: &str, v: String| out.push_str(&format!("{k} {v}\n"));
        kv(&mut out, "kb", format!("{} {}", self.keyboard.x, self.keyboard.y));
        kv(&mut out, "set", format!("{} {}", self.settings.x, self.settings.y));
        kv(&mut out, "hud", format!("{} {}", self.hud.x, self.hud.y));
        kv(&mut out, "hud_on", if self.hud_enabled { "1" } else { "0" }.into());
        kv(&mut out, "scale", format!("{}", self.scale));
        kv(
            &mut out,
            "uiscale",
            match self.ui_scale {
                Some(v) => format!("{v}"),
                None => "auto".into(),
            },
        );
        kv(&mut out, "dlgfont", format!("{}", self.dialog_font));
        for addr in &self.history {
            kv(&mut out, "hist", addr.clone());
        }
        out
    }

    /// Applies one line of [`Self::to_text`]. The address carries no whitespace
    /// ([`crate::glue::realmlist::normalize`] rejects it), so a two-token split is the whole line.
    pub(crate) fn apply_line(&mut self, line: &str) {
        let Some((key, rest)) = line.split_once(' ') else {
            return;
        };
        let vals = || -> Option<(f32, f32)> {
            let mut it = rest.split_whitespace();
            let x = it.next()?.parse().ok()?;
            let y = it.next()?.parse().ok()?;
            Some((x, y))
        };
        match key {
            "kb" => {
                if let Some((x, y)) = vals() {
                    self.keyboard = Vec2::new(x, y);
                }
            }
            "set" => {
                if let Some((x, y)) = vals() {
                    self.settings = Vec2::new(x, y);
                }
            }
            "hud" => {
                if let Some((x, y)) = vals() {
                    self.hud = Vec2::new(x, y);
                }
            }
            "hud_on" => self.hud_enabled = rest.trim() != "0",
            "scale" => {
                if let Ok(s) = rest.trim().parse() {
                    self.scale = s;
                }
            }
            "uiscale" => {
                self.ui_scale = match rest.trim() {
                    "auto" => None,
                    v => v.parse().ok().map(|v: f32| v.clamp(0.5, 1.5)),
                };
            }
            "dlgfont" => {
                if let Ok(v) = rest.trim().parse::<f32>() {
                    self.dialog_font = v.clamp(1.0, 2.0);
                }
            }
            "hist" => {
                let addr = rest.trim().to_string();
                if !addr.is_empty() && !self.history.contains(&addr) {
                    self.history.push(addr);
                }
            }
            _ => {}
        }
    }

    /// Records an address as the most recent one, deduplicated and capped at [`HISTORY_MAX`].
    pub(crate) fn push_history(&mut self, address: &str) {
        self.history.retain(|h| h != address);
        self.history.insert(0, address.to_string());
        self.history.truncate(HISTORY_MAX);
    }

    /// Rewrites the file whole. No `$BENILLA_HOME` (desktop, or the entry point not staging it)
    /// is a silent no-op — the session state still lives in the resource.
    pub(crate) fn save(&self) {
        let Ok(dir) = std::env::var("BENILLA_HOME") else {
            return;
        };
        let path = std::path::Path::new(&dir).join(FILE_NAME);
        // A failed write is the volume's problem (a read-only mount); the session runs on the
        // resource's values either way.
        if let Err(e) = std::fs::write(&path, self.to_text()) {
            eprintln!("android: could not write {}: {e}", path.display());
        }
    }
}

/// Writes the pinned UI scale into the cvar resource ([`crate::ui_host::script::UiScaleSetting`]):
/// `useUiScale` on and the row's value in, the client's own scale rule otherwise. A frame's
/// `Option`-guarded compare-and-set — the row lands the moment the panel closes, and the env
/// pin (`$WOW_UI_SCALE`) keeps outranking everything by never being touched.
fn apply_ui_scale(prefs: Res<UiPrefs>, mut setting: Option<ResMut<crate::ui_host::script::UiScaleSetting>>) {
    let Some(v) = prefs.ui_scale else {
        return;
    };
    let Some(setting) = setting.as_deref_mut() else {
        return;
    };
    if !setting.use_ui_scale || (setting.ui_scale - v).abs() > 0.01 {
        setting.ui_scale = v;
        setting.use_ui_scale = true;
    }
}

/// Reads the file once at boot. A missing file, a missing mount or a torn line all degrade to
/// defaults per line — the player's first run simply has nothing to read.
fn load(mut prefs: ResMut<UiPrefs>) {
    let Ok(dir) = std::env::var("BENILLA_HOME") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(FILE_NAME);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    for line in text.lines() {
        prefs.apply_line(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The saved text round-trips: every field survives a write and a read, including an
    /// address list that must come back in order.
    #[test]
    fn the_text_form_round_trips() {
        let mut prefs = UiPrefs {
            keyboard: Vec2::new(-40.5, 12.0),
            settings: Vec2::new(0.0, -8.25),
            hud: Vec2::new(30.0, 60.0),
            hud_enabled: false,
            scale: SCALE_STEPS[2],
            ui_scale: UI_SCALE_STEPS[3],
            dialog_font: DIALOG_STEPS[2],
            history: vec!["logon.example.org:3724".into(), "127.0.0.1".into()],
        };
        prefs.push_history("first.example.org"); // newest first, at the head
        let text = prefs.to_text();

        let mut back = UiPrefs::default();
        for line in text.lines() {
            back.apply_line(line);
        }
        assert_eq!(back.keyboard, prefs.keyboard);
        assert_eq!(back.settings, prefs.settings);
        assert_eq!(back.hud, prefs.hud);
        assert!(!back.hud_enabled);
        assert!((back.scale - SCALE_STEPS[2]).abs() < f32::EPSILON);
        assert_eq!(back.ui_scale, prefs.ui_scale);
        assert!((back.dialog_font - DIALOG_STEPS[2]).abs() < f32::EPSILON);
        assert_eq!(back.history, prefs.history);
        assert_eq!(back.history[0], "first.example.org");

        // And the auto form: `auto` reads back as `None`.
        prefs.ui_scale = None;
        let mut auto = UiPrefs::default();
        for line in prefs.to_text().lines() {
            auto.apply_line(line);
        }
        assert_eq!(auto.ui_scale, None);
    }

    /// A line the parser does not know — an older file's, or a hand edit's — is skipped, not an
    /// error: the rest of the file still applies.
    #[test]
    fn an_unknown_line_is_skipped() {
        let mut prefs = UiPrefs::default();
        for line in ["wat 1 2", "hud_on 0", "", "hist a.example.org"] {
            prefs.apply_line(line);
        }
        assert_eq!(prefs.keyboard, Vec2::ZERO);
        assert!(!prefs.hud_enabled);
        assert_eq!(prefs.history, vec!["a.example.org".to_string()]);
    }

    /// The history deduplicates and caps: re-saving an address moves it to the head, and the
    /// oldest falls off past [`HISTORY_MAX`].
    #[test]
    fn the_history_deduplicates_and_caps() {
        let mut prefs = UiPrefs::default();
        for i in 0..(HISTORY_MAX + 2) {
            prefs.push_history(&format!("host{i}.example.org"));
        }
        assert_eq!(prefs.history.len(), HISTORY_MAX);
        assert_eq!(prefs.history[0], format!("host{}.example.org", HISTORY_MAX + 1));
        prefs.push_history("host0.example.org");
        assert_eq!(prefs.history[0], "host0.example.org");
        assert_eq!(prefs.history.len(), HISTORY_MAX);
    }
}
