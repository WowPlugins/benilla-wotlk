//! The hand-written JNI shims for the Android device surfaces `android-activity` does not bind:
//! the IME's real visibility and the display-cutout letterbox.
//!
//! `AndroidApp` gives out two raw handles — the `JavaVM` ([`bevy::android::android_activity::
//! AndroidApp::vm_as_ptr`]) and the activity instance as a JNI global reference the caller does
//! not own ([`AndroidApp::activity_as_ptr`]). Everything here runs inside
//! `attach_current_thread` against those: the activity pointer is wrapped for the length of one
//! call only, and **never dropped as a `JObject`** — a `JObject`'s drop deletes it as a *local*
//! reference, and deleting the crate's *global* reference out from under `android-activity`
//! breaks every later `show_soft_input`. `ManuallyDrop` keeps the wrapper from running its drop.
//!
//! Two things live here, both read at the moments a frame can afford:
//!
//! * [`soft_input_visible`] — `WindowInsets.isVisible(WindowInsets.Type.ime())`, API 30+ (the
//!   insets-type API itself). The keyboard toggle reads it before each flip: the system can put
//!   the IME away on its own (the user's collapse button, the back gesture), and a blind toggle
//!   then spends one press un-flipping stale state before the second press finally shows the
//!   keyboard. `None` below API 30 — the toggle falls back to its own tracked flag there.
//! * [`set_cutout_short_edges`] — `WindowAttributes.layoutInDisplayCutoutMode = short_edges`,
//!   API 28+. The stock-client fullscreen look — content under the notch, no black pillar at the
//!   camera cutout — is set on the window at startup, on the window the client actually draws
//!   into, rather than as a theme item (the item is API 28's, and the manifest that carries the
//!   theme was generated back when this call was written).

//! * [`battery_watts`] — the battery draw through the platform API: `BatteryManager
//!   .getIntProperty(BATTERY_PROPERTY_CURRENT_NOW)` (µA) times the sticky
//!   `ACTION_BATTERY_CHANGED` broadcast's `voltage` extra (mV). The sysfs nodes
//!   (`/sys/class/power_supply/battery/`) the desktop path reads are **root-only on modern
//!   devices** — MIUI denies them even to `adb shell` — so the pill would show only the FPS
//!   without this. `None` on any failure; the caller hides the watts, never fakes them.
//!
//! * [`clipboard_set_text`] / [`clipboard_get_text`] — the activity's `ClipboardManager`
//!   (`Context.CLIPBOARD_SERVICE`), the OS pasteboard `textinput/clipboard.rs` binds on Android:
//!   arboard has no Android backend at all, so the JNI shim is the backend. Android 10+ lets only
//!   the foreground app read a clip — the game is the foreground app whenever its UI asks — so a
//!   copy typed in game reads back in game.

#[cfg(target_os = "android")]
mod imp {
    use jni::objects::{JObject, JValue};
    use jni::{JNIEnv, JavaVM};

    /// Runs `f` with a live env and the activity instance, once. `None` before `#[bevy_main]`
    /// has set the handle, or on any JNI failure — every caller treats `None` as "unknown, keep
    /// the previous plan", never as a fact about the device.
    fn with_activity_env<T>(
        f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
    ) -> Option<T> {
        let app = bevy::android::ANDROID_APP.get()?;
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.ok()?;
        let activity = app.activity_as_ptr() as jni::sys::jobject;
        // jni 0.21's attach is closure-free: it hands back an `AttachGuard` whose deref is this
        // thread's env, for as long as the guard lives.
        let mut guard = match vm.attach_current_thread() {
            Ok(guard) => guard,
            Err(attach_error) => {
                eprintln!("android-jni: could not attach thread: {attach_error:?}");
                return None;
            }
        };
        let env: &mut JNIEnv = &mut guard;
        // The global reference is the crate's, not this wrapper's: see the module doc for why
        // the wrapper's drop must never run.
        let activity = std::mem::ManuallyDrop::new(unsafe { JObject::from_raw(activity) });
        match f(env, &activity) {
            Ok(value) => Some(value),
            Err(e) => {
                eprintln!("android-jni: call failed: {e:?}");
                // A pending Java exception poisons every later JNI call on the thread, so the
                // failure path clears it before the answer becomes `None`.
                let _ = env.exception_clear();
                None
            }
        }
    }

    /// The window of the activity, as a local ref owned by the calling env's frame (`jni` 0.21
    /// allocates the call's output in the env's local frame, so the returned ref outlives with
    /// the env, not with the activity ref).
    fn activity_window<'env_local>(
        env: &mut JNIEnv<'env_local>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<JObject<'env_local>> {
        let window = env.call_method(
            activity,
            "getWindow",
            "()Landroid/view/Window;",
            &[],
        )?;
        window.l()
    }

    pub fn soft_input_visible() -> Option<bool> {
        with_activity_env(|env, activity| {
            let sdk = env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()?;
            if sdk < 30 {
                // The insets-type API (`WindowInsets.Type.ime`) joined at 30; below it there is
                // no readable answer, and the caller falls back to its tracked flag.
                return Ok(None);
            }
            let window = activity_window(env, activity)?;
            let decor = env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?;
            let decor = decor.l()?;
            let insets = env.call_method(
                &decor,
                "getRootWindowInsets",
                "()Landroid/view/WindowInsets;",
                &[],
            )?;
            let insets = insets.l()?;
            // No window attached yet: the IME's state is unknowable, not false.
            if insets.is_null() {
                return Ok(None);
            }
            let ime = env.call_static_method(
                "android/view/WindowInsets$Type",
                "ime",
                "()I",
                &[],
            )?.i()?;
            let visible = env.call_method(
                &insets,
                "isVisible",
                "(I)Z",
                &[JValue::Int(ime)],
            )?.z()?;
            Ok(Some(visible))
        })
        .flatten()
    }

    /// The soft keyboard's height in logical px, `None` when it cannot be read — below API 30, or
    /// before the window has insets. The panel lays itself out above the keyboard with it: the IME
    /// covers the game's window without resizing it, so a row inside that band looks live and
    /// answers nothing, because the system's own window takes the tap first.
    pub fn ime_height() -> Option<f32> {
        with_activity_env(|env, activity| {
            let sdk = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                .i()?;
            if sdk < 30 {
                return Ok(None);
            }
            let window = activity_window(env, activity)?;
            let decor = env
                .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
                .l()?;
            let insets = env
                .call_method(
                    &decor,
                    "getRootWindowInsets",
                    "()Landroid/view/WindowInsets;",
                    &[],
                )?
                .l()?;
            if insets.is_null() {
                return Ok(None);
            }
            let ime = env
                .call_static_method("android/view/WindowInsets$Type", "ime", "()I", &[])?
                .i()?;
            let bottom = env
                .call_method(
                    &insets,
                    "getInsets",
                    "(I)Landroid/graphics/Insets;",
                    &[JValue::Int(ime)],
                )?
                .l()?;
            let px = env.get_field(&bottom, "bottom", "I")?.i()?;
            // The game's logical pixels are density-scaled ones (`Window::height` is physical over
            // the same factor), so the inset is priced the same way.
            let resources = env
                .call_method(activity, "getResources", "()Landroid/content/res/Resources;", &[])?
                .l()?;
            let metrics = env
                .call_method(
                    &resources,
                    "getDisplayMetrics",
                    "()Landroid/util/DisplayMetrics;",
                    &[],
                )?
                .l()?;
            let density = env.get_field(&metrics, "density", "F")?.f()?;
            Ok(Some(px as f32 / density.max(0.1)))
        })
        .flatten()
    }

    pub fn set_cutout_short_edges() {        let _ = with_activity_env(|env, activity| {
            let sdk = env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()?;
            if sdk < 28 {
                // `layoutInDisplayCutoutMode` joined at 28; below it there is no cutout policy
                // to set (and no cutout on most such devices).
                return Ok(());
            }
            let window = activity_window(env, activity)?;
            let attrs = env.call_method(
                &window,
                "getAttributes",
                "()Landroid/view/WindowManager$LayoutParams;",
                &[],
            )?;
            let attrs = attrs.l()?;
            // 1 == WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES: render
            // into the cutout's corners. The constant predates the attribute's annotation at 28.
            env.set_field(
                &attrs,
                "layoutInDisplayCutoutMode",
                "I",
                JValue::Int(1),
            )?;
            env.call_method(
                &window,
                "setAttributes",
                "(Landroid/view/WindowManager$LayoutParams;)V",
                &[JValue::Object(&attrs)],
            )?;
            Ok(())
        });
    }

    /// The text the soft keyboard has committed since the last call, taken from the activity's own
    /// `TextInputState` — the surface an Android IME types into.
    ///
    /// winit's Android backend raises no `Ime` events at all (its `set_ime_allowed` only shows or
    /// hides the keyboard), so a phone's keyboard had nowhere to hand its characters to: the chat
    /// box, the login fields and the settings panel all stayed empty, Chinese and English alike.
    /// This is the missing read.
    ///
    /// The composition region is left out: while a pinyin syllable is under way that span holds the
    /// IME's preview, not text the player accepted. The field is emptied after each read, so every
    /// commit arrives as its own string instead of piling onto the one before, and the IME's own
    /// buffer cannot grow without bound across a session.
    pub fn ime_text() -> Option<String> {
        let app = bevy::android::ANDROID_APP.get()?;
        let state = app.text_input_state();
        let chars: Vec<char> = state.text.chars().collect();
        let committed: String = match state.compose_region {
            Some(span) => {
                let start = span.start.min(chars.len());
                let end = span.end.min(chars.len()).max(start);
                chars[..start].iter().chain(chars[end..].iter()).collect()
            }
            None => state.text.clone(),
        };
        if committed.is_empty() {
            return None;
        }
        use bevy::android::android_activity::input::{TextInputState, TextSpan};
        app.set_text_input_state(TextInputState {
            text: String::new(),
            selection: TextSpan { start: 0, end: 0 },
            compose_region: None,
        });
        Some(committed)
    }

    /// Opens the pad mapping page: the settings panel's one jump out of the game and into a screen
    /// Java draws.
    ///
    /// <p>The page lives in `android/app/src/main/java/com/benilla/wotlk/MappingEditActivity.java`
    /// and edits `$BENILLA_HOME/pad.txt` only, so nothing here has to be told about the mapping —
    /// the pad's file watcher picks the save up a second later. A failure (no activity handle yet,
    /// or the binding missing on an older APK) is logged and dropped: a panel row that does nothing
    /// is better than one that kills the client.
    pub fn open_mapping_page() {
        let _ = with_activity_env(|env, activity| {
            env.call_method(activity, "openMappingPage", "()V", &[])?;
            Ok(())
        });
    }

    /// The battery draw in watts: µA × mV → 10⁻⁹ W, through `BatteryManager` and the sticky
    /// battery broadcast — the surfaces an unprivileged app may read where the sysfs nodes are
    /// root-only. Either half missing (an emulator without battery stats) is `None`.
    pub fn battery_watts() -> Option<f32> {
        let read = with_activity_env(|env, activity| {
            // `Context.BATTERY_SERVICE` is `"batterymanager"`. This used to ask for `"battery"`,
            // which is the *system's* internal service (BatteryService's registration, gated on
            // BATTERY_STATS): an untrusted app gets null for it with no exception behind it, and the
            // pill spent every discharge with no watts because the manager was always `None`.
            let battery_service = env.new_string("batterymanager")?;
            const SERVICE_SIG: &str = "(Ljava/lang/String;)Ljava/lang/Object;";
            let manager = {
                let m = env.call_method(
                    activity,
                    "getSystemService",
                    SERVICE_SIG,
                    &[JValue::Object(&battery_service)],
                )?.l()?;
                if !m.is_null() {
                    Some(m)
                } else {
                    let ctx = env
                        .call_method(
                            activity,
                            "getApplicationContext",
                            "()Landroid/content/Context;",
                            &[],
                        )?
                        .l()?;
                    let m = env.call_method(
                        &ctx,
                        "getSystemService",
                        SERVICE_SIG,
                        &[JValue::Object(&battery_service)],
                    )?.l()?;
                    if m.is_null() {
                        // A pending exception poisons every later call on the thread; report and
                        // clear it, so the log says whether a refusal was thrown and not just
                        // that the map answered null. Logged once: this runs every half second.
                        let thrown = env
                            .exception_occurred()
                            .map(|e| !e.is_null())
                            .unwrap_or(false);
                        let _ = env.exception_clear();
                        static LOGGED: std::sync::Once = std::sync::Once::new();
                        LOGGED.call_once(|| {
                            eprintln!(
                                "android-jni: battery: no BatteryManager service from either context (exception thrown: {thrown}) — falling back to the broadcast's charge counter"
                            );
                        });
                        None
                    } else {
                        Some(m)
                    }
                }
            };
            // BatteryManager.BATTERY_PROPERTY_CURRENT_NOW == 1 (µA; charging is positive), and
            // CURRENT_AVERAGE == 2 — a skin that refuses the first usually still answers the second.
            // Both are read, not just the fallback: the diagnostic line needs to say what the ROM
            // actually answered, which is the one thing no document states, and the two disagree
            // far more than the names suggest.
            let (now_ua, avg_ua) = match &manager {
                Some(m) => (
                    env.call_method(m, "getIntProperty", "(I)I", &[JValue::Int(1)])?
                        .i()?,
                    env.call_method(m, "getIntProperty", "(I)I", &[JValue::Int(2)])?
                        .i()?,
                ),
                None => (0, 0),
            };
            // The platform's own average first, its instant only as the fallback: this MIUI ROM
            // answers `CURRENT_NOW` with 4 984 000 µA — a 5 A rail's ceiling, left behind by the
            // last fast charge — while `CURRENT_AVERAGE` tracks what the phone is actually
            // spending (1.8 A on this game, ≈ 7.7 W at 4.2 V). Pricing the instant made the pill
            // read 22.5 W on a phone that spends a few.
            let current_ua = if avg_ua != 0 { avg_ua } else { now_ua };
            // The sticky broadcast needs no receiver registration: `null` as the receiver
            // returns the last `ACTION_BATTERY_CHANGED` intent, whose `voltage` extra is mV.
            let action = env.new_string("android.intent.action.BATTERY_CHANGED")?;
            let filter = env.new_object(
                "android/content/IntentFilter",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?;
            let intent = env
                .call_method(
                    activity,
                    "registerReceiver",
                    "(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;",
                    &[JValue::Object(&JObject::null()), JValue::Object(&filter)],
                )?
                .l()?;
            if intent.is_null() {
                eprintln!("android-jni: battery: no sticky battery intent");
                return Ok(None);
            }
            let label = env.new_string("voltage")?;
            let voltage_mv = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(-1)],
                )?
                .i()?;
            let label = env.new_string("charge_counter")?;
            let charge_uah = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(0)],
                )?
                .i()?;
            let label = env.new_string("status")?;
            let status = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(-1)],
                )?
                .i()?;
            // `plugged` is `BatteryManager.BATTERY_PLUGGED_*`: on the cable at all, whatever the
            // status line says. It is the signal a skin cannot get wrong.
            let label = env.new_string("plugged")?;
            let plugged = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(0)],
                )?
                .i()?;
            // What the platform answered and what the pill will show, on one line every tenth poll
            // (the pill samples every half second, so every five seconds). Logged on purpose: a
            // ROM's battery surface is undocumented — this device once reported 22.5 W on a 5 A
            // charge — and the numbers have to be read off the device, not guessed at.
            let diag = |watts: Option<f32>, why: &str| {
                use std::sync::atomic::{AtomicU32, Ordering};
                static POLLS: AtomicU32 = AtomicU32::new(0);
                if POLLS.fetch_add(1, Ordering::Relaxed) % 10 == 0 {
                    eprintln!(
                        "battery-diag: manager={} now={now_ua}uA avg={avg_ua}uA voltage={voltage_mv}mV \
                         plugged={plugged} status={status} charge={charge_uah}uAh current={current_ua}uA \
                         -> {} ({why})",
                        manager.is_some(),
                        match watts {
                            Some(w) => format!("{w:.2} W"),
                            None => "none".to_string(),
                        }
                    );
                }
                watts
            };
            if voltage_mv <= 0 {
                return Ok(diag(None, "no voltage"));
            }
            // Status 2 is `BATTERY_STATUS_CHARGING`, 5 `BATTERY_STATUS_FULL`, and any `plugged`
            // value is a cable: the current the service reports is then the charge going *in*,
            // and pricing it against the voltage shows the charger's watts — this pill read a
            // 5 A fast charge as 22.5 W, several times what the whole phone spends. A connected
            // phone has no draw worth a pill row, so it says nothing rather than a large wrong
            // number.
            if plugged != 0 || status == 2 || status == 5 {
                return Ok(diag(None, "on a charger"));
            }
            // The service's own µA when the skin permits it; else the charge counter's samples ten
            // seconds apart — its drain over the gap, priced against the voltage.
            let current_ua = if current_ua != 0 {
                current_ua
            } else {
                match charge_diff_ua(charge_uah as i64) {
                    Some(a) => a as i32,
                    // No two samples to price yet (or charging): the watts wait for the next.
                    None => return Ok(diag(None, "no current yet")),
                }
            };
            let watts = (current_ua.abs() as f64 * voltage_mv as f64) / 1e9;
            // A phone drawing for a demanding game spends a few watts; a laptop's worth is a
            // reading gone wrong, not a spike on the pill — the counter is quantised to a
            // milliamp-hour a step, and a pair priced across a short gap turns one step into amps.
            if !(0.05..=12.0).contains(&watts) {
                return Ok(diag(None, "out of the plausible band"));
            }
            Ok(diag(Some(watts as f32), "draw"))
        });
        match read {
            Some(value) => Some(value).flatten(),
            // `with_activity_env`'s own failure printed; the sysfs fallback runs next.
            None => None,
        }
    }

    /// Whether the phone is on a charger (`BATTERY_STATUS_CHARGING` or `_FULL`), read off the same
    /// sticky broadcast [`battery_watts`] prices. `None` when the broadcast will not answer.
    ///
    /// The pill shows this instead of a wattage: plugged in, the current the service reports is the
    /// charge going *in*, and a draw priced from it would be the charger's watts, not the game's.
    pub fn battery_charging() -> Option<bool> {
        with_activity_env(|env, activity| {
            let action = env.new_string("android.intent.action.BATTERY_CHANGED")?;
            let filter = env.new_object(
                "android/content/IntentFilter",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?;
            let intent = env
                .call_method(
                    activity,
                    "registerReceiver",
                    "(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;",
                    &[JValue::Object(&JObject::null()), JValue::Object(&filter)],
                )?
                .l()?;
            if intent.is_null() {
                return Ok(None);
            }
            let label = env.new_string("status")?;
            let status = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(-1)],
                )?
                .i()?;
            Ok(Some(status == 2 || status == 5))
        })
        .flatten()
    }

    /// The battery's charge as a percentage of full, off the same sticky broadcast
    /// [`battery_watts`] prices: the `level`/`scale` extras every Android build carries.
    /// `None` when the broadcast will not answer or the extras say nothing usable.
    pub fn battery_level() -> Option<u8> {
        with_activity_env(|env, activity| {
            let action = env.new_string("android.intent.action.BATTERY_CHANGED")?;
            let filter = env.new_object(
                "android/content/IntentFilter",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?;
            let intent = env
                .call_method(
                    activity,
                    "registerReceiver",
                    "(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;",
                    &[JValue::Object(&JObject::null()), JValue::Object(&filter)],
                )?
                .l()?;
            if intent.is_null() {
                return Ok(None);
            }
            let label = env.new_string("level")?;
            let level = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(-1)],
                )?
                .i()?;
            let label = env.new_string("scale")?;
            // The scale is 100 on every build this answers on, read rather than assumed.
            let scale = env
                .call_method(
                    &intent,
                    "getIntExtra",
                    "(Ljava/lang/String;I)I",
                    &[JValue::Object(&label), JValue::Int(0)],
                )?
                .i()?;
            if level < 0 || scale <= 0 {
                return Ok(None);
            }
            // Rounded, then clamped: a driver that answers 105 has no percent worth showing.
            let pct = ((level * 100 + scale / 2) / scale).clamp(0, 100) as u8;
            Ok(Some(pct))
        })
        .flatten()
    }

    /// Put `text` on the activity's clipboard, `true` when the platform accepted it. Any JNI
    /// failure is `false` — the pasteboard is a courtesy surface, and the caller's copy note is
    /// worth a line of log, not a panic.
    pub fn clipboard_set_text(text: &str) -> bool {
        with_activity_env(|env, activity| {
            // `Context.CLIPBOARD_SERVICE`, the literal the framework's own constant names.
            let service = env.new_string("clipboard")?;
            let manager = env
                .call_method(
                    activity,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&service)],
                )?
                .l()?;
            if manager.is_null() {
                return Ok(false);
            }
            // `ClipData.newPlainText(label, text)`: a plain-text clip, the MIME the other apps'
            // paste targets all take.
            let label = env.new_string("benilla")?;
            let content = env.new_string(text)?;
            let clip = env
                .call_static_method(
                    "android/content/ClipData",
                    "newPlainText",
                    "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
                    &[JValue::Object(&label), JValue::Object(&content)],
                )?
                .l()?;
            env.call_method(
                &manager,
                "setPrimaryClip",
                "(Landroid/content/ClipData;)V",
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    /// The clipboard's text, or `None` when it holds none, holds a non-text item, or the read was
    /// declined — Android 10+ answers a background read with an *empty* clip rather than a
    /// failure, so the empty answer and the declined one are indistinguishable here and both are
    /// "nothing to paste".
    pub fn clipboard_get_text() -> Option<String> {
        with_activity_env(|env, activity| {
            let service = env.new_string("clipboard")?;
            let manager = env
                .call_method(
                    activity,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&service)],
                )?
                .l()?;
            if manager.is_null() {
                return Ok(None);
            }
            let has = env.call_method(&manager, "hasPrimaryClip", "()Z", &[])?.z()?;
            if !has {
                return Ok(None);
            }
            let clip = env
                .call_method(&manager, "getPrimaryClip", "()Landroid/content/ClipData;", &[])?
                .l()?;
            if clip.is_null() {
                return Ok(None);
            }
            let item = env
                .call_method(
                    &clip,
                    "getItemAt",
                    "(I)Landroid/content/ClipData$Item;",
                    &[JValue::Int(0)],
                )?
                .l()?;
            if item.is_null() {
                return Ok(None);
            }
            let text = env
                .call_method(&item, "getText", "()Ljava/lang/CharSequence;", &[])?
                .l()?;
            if text.is_null() {
                return Ok(None);
            }
            // The CharSequence reads back through `toString`, the one read every clip item's
            // text answers (`ClipData.Item#coerceToText` is what a paste target runs, and its
            // plain branch is this).
            let string = env
                .call_method(&text, "toString", "()Ljava/lang/String;", &[])?
                .l()?;
            // A plain local ref: the wrapper's drop deleting it is fine, nothing stores it. The
            // read binds to a local before the block tail, or the `JavaStr`'s borrow outlives
            // the temporary that drops it (E0597 on the android target only).
            let java = unsafe { jni::objects::JString::from_raw(string.as_raw()) };
            let text = env.get_string(&java)?.to_string_lossy().into_owned();
            Ok(Some(text))
        })
        .flatten()
    }

    /// The sticky broadcast's `charge_counter` (µAh remaining), sampled each `battery_watts`
    /// call. The drain across two samples prices the draw where the service's own µA is
    /// unavailable.
    static LAST_CHARGE_UAH: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    static LAST_CHARGE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The shortest gap two `charge_counter` samples are priced across. The counter moves in whole
    /// milliamp-hours on most phones, so a pair a half-second apart turns one step into amps — the
    /// occasional fanciful wattage on the pill — while ten seconds later the same step is a sane
    /// fraction of an amp.
    const CHARGE_SPAN_MS: u64 = 10_000;

    /// The current the two last charge-counter samples imply, in µA, or `None` while the samples
    /// span nothing (the first call, a gap too short to price, a counter that did not move, or a
    /// counter that went *up* — charging, which is a full battery's problem, not a draw's).
    fn charge_diff_ua(charge_uah: i64) -> Option<f64> {
        use std::sync::atomic::Ordering;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as u64;
        let last_uah = LAST_CHARGE_UAH.load(Ordering::Relaxed);
        let last_ms = LAST_CHARGE_MS.load(Ordering::Relaxed);
        let dt_ms = now_ms.checked_sub(last_ms).unwrap_or(0);
        if last_uah == 0 || dt_ms < CHARGE_SPAN_MS {
            // Nothing to price yet. The seat moves only when there is no sample at all, so the gap
            // keeps growing from a real reading rather than restarting on every half-second poll.
            if last_uah == 0 {
                LAST_CHARGE_UAH.store(charge_uah, Ordering::Relaxed);
                LAST_CHARGE_MS.store(now_ms, Ordering::Relaxed);
            }
            return None;
        }
        LAST_CHARGE_UAH.store(charge_uah, Ordering::Relaxed);
        LAST_CHARGE_MS.store(now_ms, Ordering::Relaxed);
        // µAh over the gap → µA: 1 µAh spent in 1 s is 3.6 mA; charging (a rising counter) reads
        // negative here and answers nothing — the draw is only priced on a drain.
        let drain_uah = last_uah.checked_sub(charge_uah)?;
        if drain_uah <= 0 {
            return None;
        }
        Some(drain_uah as f64 * 3_600_000.0 / dt_ms as f64)
    }
}

/// Off Android there is nothing to query and nothing to set: the split (the same one
/// [`crate::android_keyboard`] and `textinput::clipboard` use) keeps every caller free of its
/// own `#[cfg]`.
#[cfg(not(target_os = "android"))]
mod imp {
    /// Always `None` off Android — "unknown", which every caller already treats as "keep the
    /// previous plan".
    pub fn soft_input_visible() -> Option<bool> {
        None
    }

    pub fn set_cutout_short_edges() {}

    /// Nothing to measure off Android: the panel's window is not covered by a keyboard there.
    pub fn ime_height() -> Option<f32> {
        None
    }

    pub fn battery_watts() -> Option<f32> {
        None
    }

    /// Always `None` off Android: there is no activity-owned text input to read.
    pub fn ime_text() -> Option<String> {
        None
    }

    /// Always `None` off Android: a desktop box has no battery status broadcast.
    pub fn battery_charging() -> Option<bool> {
        None
    }

    /// Always `None` off Android: a desktop box has no battery percent to report.
    pub fn battery_level() -> Option<u8> {
        None
    }

    /// Nothing to open off Android: the settings panel that calls this is Android's own.
    pub fn open_mapping_page() {}

    /// Always `false` off Android: a desktop box writes its clipboard through `textinput`'s
    /// arboard/smithay backends, not a JNI shim.
    pub fn clipboard_set_text(_text: &str) -> bool {
        false
    }

    /// Always `None` off Android: the desktop pasteboard is `textinput`'s, not the activity's.
    pub fn clipboard_get_text() -> Option<String> {
        None
    }
}

pub use imp::*;
