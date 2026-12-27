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
//!   API 28+. The generated manifest cannot carry the attribute (cargo-apk emits no arbitrary
//!   manifest XML), so the stock-client fullscreen look — content under the notch, no black
//!   pillar at the camera cutout — is set on the window at startup instead.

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

    pub fn set_cutout_short_edges() {
        let _ = with_activity_env(|env, activity| {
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
}

pub use imp::*;
