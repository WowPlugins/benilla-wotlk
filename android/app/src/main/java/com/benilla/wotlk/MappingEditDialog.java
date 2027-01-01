package com.benilla.wotlk;

import android.content.Context;
import android.graphics.drawable.ColorDrawable;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;

import androidx.appcompat.app.AppCompatDialog;

/**
 * The pad mapping page as a dialog over the running client: what the game's settings panel opens.
 *
 * <p>A dialog and not an activity, for one reason: an activity that takes the foreground pauses the
 * game, the client's update loop stops, and a client that stops reading the world is dropped by the
 * server after a minute. A dialog leaves the game's activity resumed, so a mapping can be edited
 * with a match still on screen and nothing on the wire notices.
 *
 * <p>The body is {@link MappingEditPage}: this class is the window it stands in, which is how the
 * same page is shown both here and in {@link MappingEditActivity}.
 */
public class MappingEditDialog extends AppCompatDialog {

    /** The panel's own near-black, opaque: the live game runs behind this window. */
    private static final int PANEL = 0xFF1C1C1C;

    private MappingEditPage page;

    MappingEditDialog(Context context) {
        super(context, R.style.PadTheme);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        View root = getLayoutInflater().inflate(R.layout.activity_mapping_edit, null);
        setContentView(root);
        page = new MappingEditPage(getContext(), root, this::dismiss);

        // The page carries its own title bar and draws edge to edge, so the window takes the whole
        // screen; the theme's own background is all that shows around it. It is drawn solid here
        // because the game keeps running underneath: the panel's own `#F2` alpha would let live
        // frames show through the page.
        Window window = getWindow();
        if (window != null) {
            window.setLayout(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
            window.setBackgroundDrawable(new ColorDrawable(PANEL));
            // The game draws edge to edge; a status bar over the page would be the only system
            // chrome on screen.
            window.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        }

        setOnKeyListener((dialog, keyCode, event) -> {
            if (keyCode != KeyEvent.KEYCODE_BACK) {
                return false;
            }
            if (event.getAction() == KeyEvent.ACTION_UP) {
                return page.onBack();
            }
            return true;
        });
    }
}
