//! The host OS pasteboard, the one place benilla talks to the platform clipboard. One handle is
//! held for the whole run because on X11 the owning connection is the clipboard: arboard drops the
//! selection with its last handle. A Wayland window goes through `smithay-clipboard`'s standard
//! `wl_data_device` on our own `wl_display`, since arboard here speaks only X11.

use std::ffi::c_void;

use bevy::prelude::*;
use bevy::window::RawHandleWrapper;

/// One platform pasteboard; a trait object so the Wayland half stays inside one `cfg` block.
trait Pasteboard {
    /// The pasteboard's text; `Ok(None)` when it holds no text, `Err` for a real failure.
    fn read_text(&mut self) -> Result<Option<String>, String>;

    fn write_text(&mut self, text: &str) -> Result<(), String>;

    /// The backend's name for log lines.
    fn name(&self) -> &'static str;
}

/// The desktop pasteboards: macOS, Windows, and Linux/X11 (the Wayland half is below). arboard
/// has no Android backend at all, so a phone build never compiles this leg; the phone binds
/// [`AndroidClipboard`] instead, and iOS runs [`NoClipboard`].
#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Pasteboard for arboard::Clipboard {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        // `ContentNotAvailable` is arboard's empty clipboard, not a failure.
        match self.get_text() {
            Ok(text) if text.is_empty() => Ok(None),
            Ok(text) => Ok(Some(text)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        self.set_text(text.to_string()).map_err(|e| e.to_string())
    }

    fn name(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "arboard/NSPasteboard"
        } else if cfg!(windows) {
            "arboard/win32"
        } else {
            "arboard/x11"
        }
    }
}

/// Android: the activity's ClipboardManager over the JNI shim ([`crate::android_jni`]; arboard
/// has no Android backend at all). Android 10+ lets only the foreground app read a clip — the
/// game is the foreground app whenever its UI asks, so an in-game copy reads back in game.
#[cfg(target_os = "android")]
struct AndroidClipboard;

#[cfg(target_os = "android")]
impl Pasteboard for AndroidClipboard {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        // `None` is an empty (or declined) clip, a real failure is the shim's absent activity.
        match crate::android_jni::clipboard_get_text() {
            Some(text) => Ok(Some(text)),
            None => Err("the activity's clipboard read failed".to_string()),
        }
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        if crate::android_jni::clipboard_set_text(text) {
            Ok(())
        } else {
            Err("the activity's clipboard write failed".to_string())
        }
    }

    fn name(&self) -> &'static str {
        "jni/ClipboardManager"
    }
}

/// iOS: no OS clipboard backend yet (no JNI shim to borrow, and no UIPasteboard binding). A
/// no-op backend stands in, so EditBox copy/cut/paste chords log a name and do nothing instead
/// of failing to compile.
#[cfg(target_os = "ios")]
struct NoClipboard;

#[cfg(target_os = "ios")]
impl Pasteboard for NoClipboard {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn write_text(&mut self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn name(&self) -> &'static str {
        "none (no OS clipboard on this platform)"
    }
}

/// The Wayland half; the gate must match `smithay-clipboard`'s target in `Cargo.toml`.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod wl {
    use super::Pasteboard;

    impl Pasteboard for smithay_clipboard::Clipboard {
        fn read_text(&mut self) -> Result<Option<String>, String> {
            match self.load() {
                Ok(text) if text.is_empty() => Ok(None),
                Ok(text) => Ok(Some(text)),
                // Nothing offered for this seat: an empty clipboard.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }

        fn write_text(&mut self, text: &str) -> Result<(), String> {
            // `store` hands the text to the clipboard thread, which serves it while we hold the
            // seat.
            self.store(text.to_string());
            Ok(())
        }

        fn name(&self) -> &'static str {
            "smithay/wl_data_device"
        }
    }
}

/// The primary window's `wl_display`, or `None` off Wayland, which selects [`arboard`]. Read from
/// the window handle, not `WAYLAND_DISPLAY`, because `smithay-clipboard` needs winit's own
/// connection.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
pub(crate) fn wayland_display(handle: Option<&RawHandleWrapper>) -> Option<*mut c_void> {
    match handle?.get_display_handle() {
        raw_window_handle::RawDisplayHandle::Wayland(wl) => Some(wl.display.as_ptr()),
        _ => None,
    }
}

/// Off the Wayland-capable platforms the backend is [`arboard`] (desktop), [`AndroidClipboard`]
/// (the phone's JNI shim), or [`NoClipboard`] (iOS).
#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "android")))))]
pub(crate) fn wayland_display(_handle: Option<&RawHandleWrapper>) -> Option<*mut c_void> {
    None
}

/// Build the Wayland backend for `display`.
///
/// # Safety
/// `display` must be a live `wl_display` that outlives the returned backend; the window handle's
/// `Arc` keeps the connection alive until app teardown drops the backend.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
fn open_wayland(display: *mut c_void) -> Box<dyn Pasteboard> {
    // SAFETY: `display` is winit's own live `wl_display`, per the doc comment.
    Box::new(unsafe { smithay_clipboard::Clipboard::new(display) })
}

#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "android")))))]
fn open_wayland(_display: *mut c_void) -> Box<dyn Pasteboard> {
    unreachable!("wayland_display() only yields Some on Wayland-capable platforms")
}

/// The session's display-server variables, appended to the clipboard log lines, since a Linux
/// paste failure depends on them.
fn session_note() -> String {
    if !cfg!(unix) || cfg!(target_os = "macos") {
        return String::new();
    }
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| "unset".to_string());
    format!(
        " [XDG_SESSION_TYPE={}, WAYLAND_DISPLAY={}, DISPLAY={}]",
        var("XDG_SESSION_TYPE"),
        var("WAYLAND_DISPLAY"),
        var("DISPLAY"),
    )
}

/// The process-wide handle on the OS pasteboard, a `NonSend` resource held for the whole run.
#[derive(Default)]
pub(crate) struct HostClipboard {
    backend: Option<Box<dyn Pasteboard>>,
    /// Opening is attempted once; a failure is not retried on every keystroke.
    opened: bool,
}

impl HostClipboard {
    /// Resolve the backend on first use, once the window gives the Wayland pointer.
    fn ensure(&mut self, wl_display: Option<*mut c_void>) {
        if self.opened {
            return;
        }
        self.opened = true;
        self.backend = match wl_display {
            Some(display) => Some(open_wayland(display)),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            None => match arboard::Clipboard::new() {
                Ok(clipboard) => Some(Box::new(clipboard)),
                Err(e) => {
                    warn!("clipboard: unavailable — {e}{}", session_note());
                    None
                }
            },
            #[cfg(target_os = "android")]
            None => Some(Box::new(AndroidClipboard)),
            #[cfg(target_os = "ios")]
            None => Some(Box::new(NoClipboard)),
        };
        if let Some(backend) = &self.backend {
            info!("clipboard: {}{}", backend.name(), session_note());
        }
    }

    /// The pasteboard's text, or `None` if it is empty, non-text or unavailable.
    pub(crate) fn read(&mut self, wl_display: Option<*mut c_void>) -> Option<String> {
        self.ensure(wl_display);
        let backend = self.backend.as_mut()?;
        match backend.read_text() {
            Ok(text) => text,
            Err(e) => {
                warn!(
                    "clipboard: read failed via {} — {e}{}",
                    backend.name(),
                    session_note()
                );
                None
            }
        }
    }

    /// Put `text` on the pasteboard.
    pub(crate) fn write(&mut self, wl_display: Option<*mut c_void>, text: &str) {
        self.ensure(wl_display);
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        if let Err(e) = backend.write_text(text) {
            warn!(
                "clipboard: write failed via {} — {e}{}",
                backend.name(),
                session_note()
            );
        }
    }
}
