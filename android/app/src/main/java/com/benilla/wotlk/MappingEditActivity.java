package com.benilla.wotlk;

import android.os.Bundle;
import android.view.View;

import androidx.appcompat.app.AppCompatActivity;

/**
 * The pad mapping page in a window of its own.
 *
 * <p>What the app icon's long-press shortcut opens — the page is reachable with the client not
 * running at all. The page's body is {@link MappingEditPage}; this class is only the window it
 * stands in. The game opens {@link MappingEditDialog} instead, because a second activity would
 * pause the client and a paused client is dropped from the world.
 */
public class MappingEditActivity extends AppCompatActivity {

    private MappingEditPage page;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        View root = getLayoutInflater().inflate(R.layout.activity_mapping_edit, null);
        setContentView(root);
        page = new MappingEditPage(this, root, this::finish);
    }

    @Override
    public void onBackPressed() {
        page.onBack();
    }
}
