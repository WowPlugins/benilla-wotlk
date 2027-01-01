package com.benilla.wotlk;

import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.google.androidgamesdk.GameActivity;

/**
 * The activity the APK starts: the game, and the way into the pad mapping page.
 *
 * <p>It exists for one reason: a gamepad. Android hands a pad's keys and axes to the focused
 * {@code Activity} as key and motion events, and the client's game loop runs in Rust on another
 * thread, so something has to carry the events across. That something cannot be native code: a
 * {@code NativeActivity} attaches its own native input queue and the Java side never sees the
 * events at all, while a {@code GameActivity} routes them through the Java methods this class
 * overrides. Hence GameActivity, and hence a Gradle build ({@code docs/android-port.md}).
 *
 * <p>This class is a forwarder, not a mapper. It names no button, applies no dead zone and holds
 * no state: it passes Android's own key codes and axis ids across, and
 * {@code crates/benilla-app/src/android_pad.rs} decides what they mean (which is also where the
 * JNI names below are bound — {@code Java_com_benilla_wotlk_MainActivity_<method>}).
 *
 * <p>Everything that is not a pad is handed straight to {@code super}: touch stays the primary
 * input on a phone, and the on-screen keyboard's keys are keyboard events, not pad events.
 */
public class MainActivity extends GameActivity {
    /**
     * The axes the pad mapping reads, by {@code MotionEvent.AXIS_*} id. A pad reports each axis it
     * has on every motion event; one it does not have reads 0.
     */
    private static final int[] PAD_AXES = {
        MotionEvent.AXIS_X,
        MotionEvent.AXIS_Y,
        MotionEvent.AXIS_Z,
        MotionEvent.AXIS_RZ,
        MotionEvent.AXIS_RX,
        MotionEvent.AXIS_RY,
        MotionEvent.AXIS_LTRIGGER,
        MotionEvent.AXIS_RTRIGGER,
        MotionEvent.AXIS_BRAKE,
        MotionEvent.AXIS_GAS,
        MotionEvent.AXIS_HAT_X,
        MotionEvent.AXIS_HAT_Y,
    };

    /** One pad key event; {@code action} is {@code KeyEvent.ACTION_DOWN} or {@code ACTION_UP}. */
    private static native void nativePadKey(int keyCode, int action);
    /** One axis of one pad motion event, in Android's own units. */
    private static native void nativePadAxis(int axis, float value);

    /** Let go of everything: centred sticks, triggers up, every held button released. */
    private static native void nativePadReset();

    /** The pad mapping page while it is up, so a second tap raises nothing new; `null` otherwise. */
    private MappingEditDialog mappingDialog;

    /**
     * Whether an input source is a pad. A pad's d-pad arrives as {@code KEYCODE_DPAD_*} with the
     * {@code DPAD} bit set, its face buttons as {@code KEYCODE_BUTTON_*} with the {@code GAMEPAD}
     * bit, and every stick and trigger as an axis of a {@code JOYSTICK} motion event.
     */
    private static boolean isPad(int source) {
        return (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                || (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (source & InputDevice.SOURCE_DPAD) == InputDevice.SOURCE_DPAD;
    }

    /**
     * A pad's key, passed on and consumed. Consumed matters: an unconsumed pad button falls through
     * to {@code GameActivity.onKeyDown}, which forwards it to the game as a keyboard press, and a
     * pad's "A" would land in the client as whatever key the keyboard layout gives that code.
     * Every key a pad sends is consumed, including the ones the mapping ignores — a pad's back key
     * must not close the client mid-play.
     */
    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (isPad(event.getSource())) {
            nativePadKey(event.getKeyCode(), event.getAction());
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    /**
     * Opens the pad mapping page.
     *
     * <p>Called across JNI by {@code crates/benilla-app/src/android_jni.rs} when the settings
     * panel's row is tapped, so it runs on the game thread and hands the launch to the UI thread.
     * The page stands on top of a running client: it only rewrites `pad.txt`, and the pad's watcher
     * re-reads that a second later, so a save is live without stopping the game.
     *
     * <p>A dialog rather than an activity: an activity would pause this one, the client's update
     * loop would stop, and the server would drop the world session a minute later. Only one is ever
     * open — a second tap while the page is up is not a second page.
     */
    public void openMappingPage() {
        runOnUiThread(() -> {
            if (mappingDialog != null && mappingDialog.isShowing()) {
                return;
            }
            mappingDialog = new MappingEditDialog(this);
            mappingDialog.setOnDismissListener(dialog -> mappingDialog = null);
            mappingDialog.show();
        });
    }

    /**
     * A pad's sticks, triggers and hat, passed on and consumed — all of them on every motion event,
     * so the native side always holds a complete picture rather than a delta it has to guess at.
     * Consuming these keeps them out of the touch path, where a stick's axis would otherwise be
     * read as a finger dragging across the screen.
     */
    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (isPad(event.getSource())) {
            for (int axis : PAD_AXES) {
                nativePadAxis(axis, event.getAxisValue(axis));
            }
            return true;
        }
        return super.dispatchGenericMotionEvent(event);
    }

    /**
     * Let go of the pad when the client leaves the foreground.
     *
     * <p>A pad reports an axis only when it changes, so a stick left pushed sends nothing more — and
     * once another window has the focus, the release that would have centred it goes there instead.
     * Without this the last sample would stand for ever and the character would keep walking while
     * the player is somewhere else. (A time-based timeout in the native side cannot do this job: it
     * cannot tell "held still" from "gone silent", and would stop anyone holding the stick.)
     */
    @Override
    protected void onPause() {
        nativePadReset();
        super.onPause();
    }
}
