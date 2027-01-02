//! The Android entry point — a `#[bevy_main] fn main()`, not a hand-written `android_main`.
//!
//! Hand-writing `android_main` is wrong two ways over (benilla-twow failed to compile doing
//! exactly that, and recorded the lesson): the `AndroidApp` type is `bevy::android::
//! android_activity::AndroidApp`, not anything under `bevy::winit`, and there is no static to
//! set by hand. `#[bevy_main]` generates ALL of the plumbing from a plain `fn main()` — the
//! `no_mangle` export, the `AndroidApp` handle, and the `bevy::android::ANDROID_APP` static —
//! per bevy_derive 0.18.1's own macro source:
//!
//! ```ignore
//! #[unsafe(no_mangle)]
//! #[cfg(target_os = "android")]
//! fn android_main(android_app: bevy::android::android_activity::AndroidApp) {
//!     let _ = bevy::android::ANDROID_APP.set(android_app);
//!     main();
//! }
//! ```
//!
//! There is nothing to get right about the signature, because none of that is this file's job.
//! This file's only real job is the two env vars (see below) — set inside `main()`, before
//! anything that reads them.
//!
//! `#[bevy_main]` requires the function be named exactly `main` (it asserts this and fails to
//! compile otherwise), and it does not forward a return type the way desktop's
//! `fn main() -> AppExit` (`crates/benilla/src/main.rs`) does — `benilla_app::run()`'s `AppExit`
//! is discarded explicitly (`let _ =`), since there is no real process exit code to report it to
//! on Android and returning it would fail to compile against what the macro generates.

use benilla_app::BuildId;

/// Kills the process the way both exits here mean to. `std::process::exit` first runs the C
/// runtime's atexit sweep, and the sweep tears down the first run's statics on *this* thread:
/// `bevy::android::ANDROID_APP` holds the first `AndroidApp`, whose teardown frees the first
/// activity's global reference through the JNIEnv recorded on another thread — the JNI check
/// aborts on exactly that (`in call to DeleteGlobalRef`), and the process dies as a crash
/// instead of the clean exit the relaunch guard means to be. `_exit` skips the sweep: the
/// process dies here and the kernel reclaims everything, which is what this exit says anyway —
/// there is no state worth flushing (stderr goes nowhere on the device, the run loop has
/// already returned).
fn kill_process(code: i32) -> ! {
    #[cfg(target_os = "android")]
    {
        unsafe extern "C" {
            fn _exit(status: i32) -> !;
        }
        unsafe { _exit(code) }
    }
    #[cfg(not(target_os = "android"))]
    {
        std::process::exit(code)
    }
}

/// Subdirectory names inside the app's external files dir. Matched to what a player finds if
/// they browse there with a file manager — kept identical in spirit to the desktop
/// `WOW_DATA`/`benilla-config` names so the two platforms document the same way.
const WOWDATA_DIRNAME: &str = "WOWDATA";
const CONFIG_DIRNAME: &str = "benilla-config";

/// Optional one-line config files in the app's media dir (`/sdcard/Android/media/<package>/`,
/// browsable and editable in any file manager — that is the whole point: the player retargets
/// the client without a PC or adb). Read before anything consumes the values they configure;
/// a missing or blank file just leaves the default in place.
const ROOT_FILE: &str = "wow-root.txt";
const HOST_FILE: &str = "wow-host.txt";

/// TEMP-DIAG (on-device debugging): `<base>/debug-env.txt`, one `KEY=VALUE` per line, exported
/// into the process environment at startup. Android has no shell to hand a process an env var,
/// so every `WOW_UI_*` instrument (the cost lines, the pick probe) is otherwise unreachable on
/// the device; this file makes them reachable without a rebuild per measurement. Blank lines and
/// `#` comments are skipped, a malformed line is logged and ignored. Remove with the
/// instruments.
const DEBUG_ENV_FILE: &str = "debug-env.txt";

/// Export [`DEBUG_ENV_FILE`]'s lines. Called before anything reads the environment.
fn apply_debug_env(base: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(base.join(DEBUG_ENV_FILE)) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => {
                std::env::set_var(k.trim(), v.trim());
                eprintln!("android: debug-env {}={}", k.trim(), v.trim());
            }
            _ => eprintln!("android: {DEBUG_ENV_FILE}: not KEY=VALUE: {line:?}"),
        }
    }
}

/// The first non-blank line of `<dir>/<name>`, trimmed; `None` when absent or empty.
fn read_line(dir: &std::path::Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(name)).ok()?;
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// The device-window posture, set once at startup, before the first frame:
///
/// * `FLAG_KEEP_SCREEN_ON` — the client is a game played with both thumbs; the screen going dark
///   mid-play is not a state it can ride through. On the first device run, the screen's own
///   timeout fired while the client sat in the background-load lull, the pause handoff outlived
///   the system's 5-second focus-event budget, and the system killed the process as an ANR. The
///   flag removes the trigger: while the window is visible the screen stays on, exactly as the
///   stock client (and every game) does. A deliberate power press still pauses the app.
/// * `layoutInDisplayCutoutMode = short_edges` ([`benilla_app::android_jni::
///   set_cutout_short_edges`]) — draw under the camera notch instead of leaving the system's
///   black pillar at one screen edge.
#[cfg(target_os = "android")]
fn set_device_window_mode() {
    use bevy::android::android_activity::WindowManagerFlags;
    if let Some(app) = bevy::android::ANDROID_APP.get() {
        app.set_window_flags(WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());
    }
    benilla_app::android_jni::set_cutout_short_edges();
}

/// Desktop has no device window posture; the split keeps `main()` free of cfg noise.
#[cfg(not(target_os = "android"))]
fn set_device_window_mode() {}

#[bevy::prelude::bevy_main]
fn main() {
    // The OS keeps this process alive across icon taps. A tap while the first `run()` is still
    // live in the background — the player left via Home, the process kept running, its audio
    // loop still logs — rebuilds the activity in the *same* process, and the second
    // `android_main` would ask bevy_winit for a second event loop: a `RecreationAttempt` panic
    // the android-activity glue catches and answers with a silent `ANativeActivity_finish`
    // (glue.rs: `catch_unwind(..).unwrap_or_else(log_panic)`, where `log_panic`'s `log::error!`
    // reaches nothing with no subscriber installed). The result is the endless tap-and-blink:
    // every tap flashes the activity and dies, the live run never dies, the loop never ends.
    // The first run's loop cannot hand over, so the relaunch exits the process: this tap's
    // activity dies with it (a clean exit, no crash dialog) and the next tap starts a fresh
    // process — one blink, then the game.
    static RUN_LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUN_LIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        eprintln!("android: relaunched over a live run — exiting the process for a fresh start");
        kill_process(0);
    }

    set_device_window_mode();
    // Desktop has a real shell environment; Android has none. `std::env::set_var` still works —
    // it's process-local state, not a shell feature — so setting it here, first thing, is
    // sufficient; nothing downstream needs to know it's running on Android instead of reading a
    // real env var a launcher script set.
    //
    // IMPORTANT: this deliberately does NOT use `Android/data/<package>/files/...`
    // (`AndroidApp::external_data_path()`), despite that being the "obvious" no-permission app
    // storage dir and despite benilla-twow's EARLIER version using exactly that. Confirmed by
    // hands-on device testing there: as of Android 11 (API 30), `Android/data/<pkg>/...` is
    // blocked at the storage layer for every app except the owner — no file manager, including
    // third-party ones, can browse into it, regardless of manifest permissions or a
    // DocumentsProvider. `Android/obb` and `Android/media` are the only two subtrees Android
    // exempted from that lockdown. `Android/media/<package>/...` is used here — still no runtime
    // storage permission required, and actually visible and browsable in real file managers.
    //
    // The path is constructed directly (`/sdcard/Android/media/<package>`) rather than queried
    // via `Context.getExternalMediaDirs()`, because `android-activity` 0.6.1 does not expose that
    // call — only `external_data_path()`/`internal_data_path()`/`obb_path()` are bound. Getting
    // the OS-reported path instead of this constructed one would mean a manual JNI call through
    // `app.vm_as_ptr()` — flagged as a follow-up, not done here, since it needs a new `jni` crate
    // dependency and cannot be compile-verified without real device/CI access.
    // `Android/media/<package>` (no `/files` suffix — that's an `Android/data`-specific
    // convention, not shared by `Android/media`) is the standard, documented layout on the
    // primary external volume on the overwhelming majority of real devices.
    let package = "com.benilla.wotlk"; // must match applicationId in android/app/build.gradle.kts
    let base = std::path::PathBuf::from(format!("/sdcard/Android/media/{package}"));
    apply_debug_env(&base);

    let wow_data = read_line(&base, ROOT_FILE)
        .filter(|root| std::path::Path::new(root).is_dir())
        .map(|root| {
            // The configured name is the client's *root*: its `Data` subdirectory is what
            // `$WOW_DATA` must name when the layout is a real install, and the folder itself
            // when the player copied only the loose MPQs (the layout the default WOWDATA dir
            // documents). An install root without `Data` cannot be told apart from a bare
            // MPQ folder, so `Data` existing decides.
            let data = std::path::Path::new(&root).join("Data");
            if data.is_dir() { data } else { root.into() }
        })
        .unwrap_or_else(|| base.join(WOWDATA_DIRNAME));
    let benilla_home = base.join(CONFIG_DIRNAME);

    for dir in [&wow_data, &benilla_home] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            // No logger is guaranteed set up this early — eprintln! reaches logcat on Android
            // (stdout/stderr are captured), unlike a bare `log::error!` with no subscriber
            // installed, which would silently do nothing.
            eprintln!("android: could not create {}: {e}", dir.display());
        }
    }

    // `wow_data()`'s first candidate is `$WOW_DATA`, and `$BENILLA_HOME` pins the state folder —
    // the desktop resolver answers both from the environment alone, so the Android build needs
    // no resolver changes at all (docs/android-port.md).
    std::env::set_var("WOW_DATA", &wow_data);
    std::env::set_var("BENILLA_HOME", &benilla_home);

    // The logon server, one `host[:port]` per line: `$WOW_HOST` owns the session's realmlist
    // verbatim (`realmlist.rs`), never persisted anywhere. An IPv6 literal is written bare —
    // `2001:db8::1:3724` splits on the *last* colon, so a bare literal with a port works — or
    // without a port, where the protocol's `AUTH_PORT` applies.
    //
    // `$WOW_HOST_FILE` names this file for the native settings screen (`android_settings.rs`),
    // whose Save rewrites it: the screen edits exactly what this startup read. Set before
    // `run()`, unconditionally — the screen only writes when it saves, and the path existing
    // costs nothing on a desktop test where the screen is unreachable anyway.
    let host_file = base.join(HOST_FILE);
    std::env::set_var("WOW_HOST_FILE", &host_file);
    if let Some(host) = read_line(&base, HOST_FILE) {
        std::env::set_var("WOW_HOST", host);
    }

    // `$BENILLA_PIPELINE_CACHE` names the persistent driver pipeline cache bevy_render seeds at
    // device creation and the warm pass re-exports once its queue drains: Android's Vulkan
    // driver leaves shader-cache persistence to the application, and without it every launch
    // cold-compiles the entry's thousands of pipelines over minutes. The desktop drivers keep
    // their own caches, so the env var stays unset there and nothing changes.
    std::env::set_var("BENILLA_PIPELINE_CACHE", base.join("pipeline-cache.bin"));

    let exit = benilla_app::run(BuildId {
        version: env!("CARGO_PKG_VERSION"),
        describe: env!("BENILLA_GIT_DESCRIBE"),
        sha: env!("BENILLA_GIT_SHA"),
        short: env!("BENILLA_GIT_SHORT"),
        date: env!("BENILLA_GIT_DATE"),
        profile: env!("BENILLA_PROFILE"),
        project_dir: env!("BENILLA_PROJECT_DIR"),
        ..Default::default()
    });
    // Android keeps the process alive after `run` returns — the OS reuses it on the next icon
    // tap, `android_main` runs again, and `bevy_winit`'s event loop panics (`RecreationAttempt`:
    // one loop per process), which reads as a crash. A quit is a quit: kill the process so the
    // next launch starts fresh. (An in-game `Quit` that only logged out returns through here on
    // a real exit too; the desktop `main` never reaches this `cfg`.)
    let code = match exit {
        benilla_app::AppExit::Success => 0,
        _ => 1,
    };
    kill_process(code);
}
