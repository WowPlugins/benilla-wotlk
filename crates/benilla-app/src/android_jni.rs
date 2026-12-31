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
            let battery_service = env.new_string("battery")?;
            const SERVICE_SIG: &str = "(Ljava/lang/String;)Ljava/lang/Object;";
            // The service map answered null on the device (MIUI 14, Android 14) — the activity's
            // context and the application's alike, with no exception behind it: the vendor hides
            // the battery service from an untrusted app outright. The manager is then `None` and
            // the watts come from the sticky broadcast alone ([`charge_diff_ua`]).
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
                        // that the map answered null.
                        let thrown = env
                            .exception_occurred()
                            .map(|e| !e.is_null())
                            .unwrap_or(false);
                        let _ = env.exception_clear();
                        eprintln!(
                            "android-jni: battery: no BatteryManager service from either context (exception thrown: {thrown}) — falling back to the broadcast's charge counter"
                        );
                        None
                    } else {
                        Some(m)
                    }
                }
            };
            // BatteryManager.BATTERY_PROPERTY_CURRENT_NOW == 1 (µA; charging is positive).
            let current_ua = match &manager {
                Some(m) => env
                    .call_method(m, "getIntProperty", "(I)I", &[JValue::Int(1)])?
                    .i()?,
                None => 0,
            };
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
            eprintln!("android-jni: battery: {current_ua} µA, {voltage_mv} mV, counter {charge_uah} µAh");
            if voltage_mv <= 0 {
                return Ok(None);
            }
            // The service's own µA when the skin permits it; else the charge counter's two
            // samples a half-second apart — its drain over the gap, priced against the voltage.
            let current_ua = if current_ua != 0 {
                current_ua
            } else {
                match charge_diff_ua(charge_uah as i64) {
                    Some(a) => a as i32,
                    // No two samples to price yet (or charging): the watts wait for the next.
                    None => return Ok(None),
                }
            };
            let watts = (current_ua.abs() as f64 * voltage_mv as f64) / 1e9;
            Ok(Some(watts as f32))
        });
        match read {
            Some(value) => Some(value).flatten(),
            // `with_activity_env`'s own failure printed; the sysfs fallback runs next.
            None => None,
        }
    }

    /// The sticky broadcast's `charge_counter` (µAh remaining), sampled each `battery_watts`
    /// call. The drain across two samples prices the draw where the service's own µA is
    /// unavailable.
    static LAST_CHARGE_UAH: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    static LAST_CHARGE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The current the two last charge-counter samples imply, in µA, or `None` while the samples
    /// span nothing (the first call, a counter that did not move, or a counter that went *up* —
    /// charging, which is a full battery's problem, not a draw's).
    fn charge_diff_ua(charge_uah: i64) -> Option<f64> {
        use std::sync::atomic::Ordering;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as u64;
        let last_uah = LAST_CHARGE_UAH.swap(charge_uah, Ordering::Relaxed);
        let last_ms = LAST_CHARGE_MS.swap(now_ms, Ordering::Relaxed);
        let dt_ms = now_ms.checked_sub(last_ms)?;
        if dt_ms < 100 || last_uah == 0 {
            return None;
        }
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

    /// Nothing to open off Android: the settings panel that calls this is Android's own.
    pub fn open_mapping_page() {}
}

pub use imp::*;
