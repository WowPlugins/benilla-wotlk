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

/// Subdirectory names inside the app's external files dir. Matched to what a player finds if
/// they browse there with a file manager — kept identical in spirit to the desktop
/// `WOW_DATA`/`benilla-config` names so the two platforms document the same way.
const WOWDATA_DIRNAME: &str = "WOWDATA";
const CONFIG_DIRNAME: &str = "benilla-config";

#[bevy::prelude::bevy_main]
fn main() {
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
    let package = "com.benilla.wotlk"; // must match benilla-android/Cargo.toml's [package.metadata.android] package id
    let base = std::path::PathBuf::from(format!("/sdcard/Android/media/{package}"));

    let wow_data = base.join(WOWDATA_DIRNAME);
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

    let _ = benilla_app::run(BuildId {
        version: env!("CARGO_PKG_VERSION"),
        describe: env!("BENILLA_GIT_DESCRIBE"),
        sha: env!("BENILLA_GIT_SHA"),
        short: env!("BENILLA_GIT_SHORT"),
        date: env!("BENILLA_GIT_DATE"),
        profile: env!("BENILLA_PROFILE"),
        project_dir: env!("BENILLA_PROJECT_DIR"),
        ..Default::default()
    });
}
