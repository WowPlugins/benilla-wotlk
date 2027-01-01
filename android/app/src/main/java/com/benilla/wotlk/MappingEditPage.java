package com.benilla.wotlk;

import android.content.Context;
import android.text.Editable;
import android.text.TextWatcher;
import android.util.Log;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * The pad mapping page: a native screen that edits {@code pad.txt} directly.
 *
 * <p>It exists because the client's own settings panel is drawn by the game, and a mapping is not a
 * game: it is a list of rows, a pile of dropdowns and a keyboard, all of which Android draws better
 * and reachable without the game running. The page talks to the client only through the file — it
 * writes {@code $BENILLA_HOME/pad.txt} and the client's one-second watcher picks the change up,
 * which is why a save takes effect with a match still on screen.
 *
 * <p>Two things are edited here. Phase one is the mapping itself: layers, buttons, and what each
 * button does on a tap and on a hold. Phase two is the set of mappings as a whole — every action
 * set is a file under {@code pad-sets/}, and the one selected is copied onto {@code pad.txt}.
 *
 * <p>Not an {@code Activity}: the whole page is this class, dropped onto an already inflated
 * {@code R.layout.activity_mapping_edit}. {@code MappingEditActivity} stands it in a window of its
 * own, {@code MappingEditDialog} over a running client so the game is never paused.
 */
public class MappingEditPage {

    private static final String TAG = "BenillaPad";

    /** Must match the `applicationId` the Gradle build declares. */
    private static final String PACKAGE_NAME = "com.benilla.wotlk";

    /** The state folder `crates/benilla-android` hands the client as `$BENILLA_HOME`. */
    private static final String CONFIG_DIR = "benilla-config";

    private static final String PROFILE_FILE = "pad.txt";
    private static final String SETS_DIR = "pad-sets";
    private static final String ACTIVE_FILE = "active.txt";

    /**
     * The commands a pad is likely to press — {@code {Bindings.xml name, what it does}}.
     *
     * <p>`pad.txt` stores the name, because that is what the client resolves; nobody recognises
     * `SITORSTAND` in a list, so the page shows the second column and keeps the first in brackets
     * for when a mapping has to be checked against a file by hand. Ordered by how often a pad
     * wants it: movement and bags first, then panels, then the action bar, then targeting.
     */
    private static final String[][] COMMANDS = {
        {"JUMP", "跳跃"},
        {"SITORSTAND", "坐下 / 站起"},
        {"TOGGLESHEATH", "收起 / 拔出武器"},
        {"TOGGLEAUTORUN", "自动奔跑"},
        {"TOGGLEGAMEMENU", "游戏菜单"},
        {"TOGGLEBACKPACK", "背包"},
        {"TOGGLEQUESTLOG", "任务日志"},
        {"TOGGLECHATTAB", "切换聊天频道"},
        {"TOGGLEUI", "显示 / 隐藏界面"},
        {"TOGGLERUN", "走 / 跑切换"},
        {"NAMEPLATES", "姓名板"},
        {"TOGGLESPELLBOOK", "法术书"},
        {"TOGGLETALENTS", "天赋"},
        {"TOGGLEWORLDMAP", "世界地图"},
        {"TOGGLEMINIMAP", "小地图"},
        {"TOGGLEFRIENDSTAB", "好友"},
        {"TOGGLEGUILDTAB", "公会"},
        {"TOGGLECOMBATLOG", "战斗记录"},
        {"TOGGLECHARACTER0", "角色面板"},
        {"TOGGLECHARACTER1", "法术与技能"},
        {"TOGGLECHARACTER2", "天赋面板"},
        {"TOGGLECHARACTER3", "成就"},
        {"TOGGLECHARACTER4", "声望"},
        {"ACTIONBUTTON1", "动作条 1"},
        {"ACTIONBUTTON2", "动作条 2"},
        {"ACTIONBUTTON3", "动作条 3"},
        {"ACTIONBUTTON4", "动作条 4"},
        {"ACTIONBUTTON5", "动作条 5"},
        {"ACTIONBUTTON6", "动作条 6"},
        {"ACTIONBUTTON7", "动作条 7"},
        {"ACTIONBUTTON8", "动作条 8"},
        {"ACTIONBUTTON9", "动作条 9"},
        {"ACTIONBUTTON10", "动作条 10"},
        {"ACTIONBUTTON11", "动作条 11"},
        {"ACTIONBUTTON12", "动作条 12"},
        {"TARGETNEARESTENEMY", "选最近的敌人"},
        {"TARGETPREVIOUSENEMY", "选上一个敌人"},
        {"TARGETNEARESTFRIEND", "选最近的友方 / NPC"},
        {"TARGETSELF", "选自己"},
        {"TARGETLASTTARGET", "选上一个目标"},
        {"TARGETLASTHOSTILE", "选上一个敌对目标"},
        {"TARGETMOUSEOVER", "选指针下的目标"},
        {"TARGETPARTYMEMBER1", "选队友 1"},
        {"TARGETPARTYMEMBER2", "选队友 2"},
        {"TARGETPARTYMEMBER3", "选队友 3"},
        {"TARGETPARTYMEMBER4", "选队友 4"},
        {"INTERACTTARGET", "与目标互动（对话 / 拾取 / 开箱）"},
        {"INTERACTMOUSEOVER", "与指针下的对象互动"},
        {"ATTACKTARGET", "攻击目标（没有目标时自动选最近的敌人）"},
        {"STARTATTACK", "开始攻击当前目标"},
        {"STOPATTACK", "停止攻击"},
        {"FOLLOWTARGET", "跟随目标"},
        {"ASSISTTARGET", "协助目标"},
        {"FLIPCAMERAYAW", "镜头掉头 180°"},
        {"PETATTACK", "宠物攻击"},
    };

    /** Armed while the page repopulates its own controls, so their listeners ignore the noise. */
    private boolean rebuilding;

    private PadProfile profile;
    /** The action set the page is standing on, by file name without `.txt`. */
    private String activeSet;
    /** The layer the mapping list is showing. */
    private String shownLayer = PadProfile.BASE_LAYER;
    /** The set the spinner is showing, so a selection that changes nothing does nothing. */
    private String shownSet;
    /** The layers the spinner is offering, by position — its items are the friendly labels. */
    private List<String> layers = new ArrayList<>();
    private boolean dirty;

    private Spinner spinnerSet;
    private Spinner spinnerLayer;
    private LinearLayout layoutMappings;
    private LinearLayout layoutGlobals;
    private TextView tvLayerSummary;
    private TextView tvSetHint;

    /** Where the page comes from: dialogs, toasts and dp all need it, and it is not an Activity. */
    private final Context context;
    /** What leaving the page means: {@code Activity.finish()} in a window, {@code dismiss()} here. */
    private final Runnable onLeave;

    /** Stands the page on an already inflated {@code R.layout.activity_mapping_edit}. */
    MappingEditPage(Context context, View root, Runnable onLeave) {
        this.context = context;
        this.onLeave = onLeave;

        spinnerSet = root.findViewById(R.id.spinner_action_set);
        spinnerLayer = root.findViewById(R.id.spinner_layer);
        layoutMappings = root.findViewById(R.id.layout_mappings);
        layoutGlobals = root.findViewById(R.id.layout_globals);
        tvLayerSummary = root.findViewById(R.id.tv_layer_summary);
        tvSetHint = root.findViewById(R.id.tv_set_hint);

        root.findViewById(R.id.btn_back).setOnClickListener(v -> leave());
        root.findViewById(R.id.btn_save).setOnClickListener(v -> save());
        root.findViewById(R.id.btn_set_add).setOnClickListener(v -> addSet());
        root.findViewById(R.id.btn_set_copy).setOnClickListener(v -> copySet());
        root.findViewById(R.id.btn_set_rename).setOnClickListener(v -> renameSet());
        root.findViewById(R.id.btn_set_delete).setOnClickListener(v -> deleteSet());
        root.findViewById(R.id.btn_layer_add).setOnClickListener(v -> addLayer());
        root.findViewById(R.id.btn_layer_trigger).setOnClickListener(v -> editTrigger());
        root.findViewById(R.id.btn_layer_delete).setOnClickListener(v -> deleteLayer());
        root.findViewById(R.id.btn_mapping_add).setOnClickListener(v -> addMapping());

        spinnerSet.setOnItemSelectedListener(new SelectionListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                Object item = parent.getItemAtPosition(position);
                if (rebuilding || !(item instanceof String)) {
                    return;
                }
                String name = (String) item;
                if (name.equals(shownSet)) {
                    return;
                }
                shownSet = name;
                switchToSet(name);
            }
        });

        spinnerLayer.setOnItemSelectedListener(new SelectionListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (rebuilding || position < 0 || position >= layers.size()) {
                    return;
                }
                String name = layers.get(position);
                if (name.equals(shownLayer)) {
                    return;
                }
                shownLayer = name;
                refreshMappings();
            }
        });

        load();
    }

    /** Back: the same leave the title bar's own button takes. Answers whether it was handled. */
    boolean onBack() {
        leave();
        return true;
    }

    // ===== files =====

    /** `$BENILLA_HOME` as the client computes it: the app's own folder under `Android/media`. */
    private File home() {
        File[] media = context.getExternalMediaDirs();
        if (media != null && media.length > 0 && media[0] != null) {
            return new File(media[0], CONFIG_DIR);
        }
        return new File("/sdcard/Android/media/" + PACKAGE_NAME + "/" + CONFIG_DIR);
    }

    private File profileFile() {
        return new File(home(), PROFILE_FILE);
    }

    private File setsDir() {
        return new File(home(), SETS_DIR);
    }

    private File setFile(String name) {
        return new File(setsDir(), name + ".txt");
    }

    private static String read(File file) {
        try {
            return file.isFile() ? new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8) : "";
        } catch (IOException e) {
            Log.w(TAG, "could not read " + file, e);
            return "";
        }
    }

    private boolean write(File file, String text) {
        try {
            File parent = file.getParentFile();
            if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
                throw new IOException("could not create " + parent);
            }
            Files.write(file.toPath(), text.getBytes(StandardCharsets.UTF_8));
            return true;
        } catch (IOException e) {
            Log.w(TAG, "could not write " + file, e);
            toast("写入失败：" + file.getName() + "（" + e.getMessage() + "）");
            return false;
        }
    }

    private boolean writeSet(String name, String text) {
        return name != null && write(setFile(name), text);
    }

    // ===== loading =====

    private void load() {
        profile = PadProfile.parse(read(profileFile()));
        ensureSets();
        refreshSets();
        refreshLayer();
        refreshMappings();
        refreshGlobals();
        dirty = false;
    }

    /**
     * Makes sure there is always one set to stand on: the first visit turns the live file into a
     * set named 默认, so the action-set row is never empty and nothing the player already had is
     * thrown away.
     */
    private void ensureSets() {
        File dir = setsDir();
        if (!dir.isDirectory() && !dir.mkdirs()) {
            toast("无法创建 " + dir.getPath());
        }
        activeSet = read(new File(dir, ACTIVE_FILE)).trim();
        List<String> names = setNames();
        if (names.isEmpty()) {
            String name = "默认";
            writeSet(name, profile.toText());
            activeSet = name;
            write(new File(dir, ACTIVE_FILE), name + "\n");
        } else if (activeSet.isEmpty() || !names.contains(activeSet)) {
            activeSet = names.get(0);
            write(new File(dir, ACTIVE_FILE), activeSet + "\n");
        }
    }

    /** Every set's name, by file name, in the order a file manager would list them. */
    private List<String> setNames() {
        List<String> out = new ArrayList<>();
        File[] files = setsDir().listFiles();
        if (files == null) {
            return out;
        }
        Arrays.sort(files, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
        for (File file : files) {
            String name = file.getName();
            if (file.isFile()
                    && name.toLowerCase(Locale.ROOT).endsWith(".txt")
                    && !name.equalsIgnoreCase(ACTIVE_FILE)) {
                out.add(name.substring(0, name.length() - 4));
            }
        }
        return out;
    }

    // ===== action sets =====

    private void refreshSets() {
        List<String> names = setNames();
        int at = indexOfIgnoreCase(names, activeSet);
        setItems(spinnerSet, names, at < 0 ? 0 : at);
        shownSet = activeSet;
        tvSetHint.setText("动作集放在 " + CONFIG_DIR + "/" + SETS_DIR + "，选中的一套会写成 "
                + PROFILE_FILE + "；共 " + names.size() + " 套。");
    }

    /** Copies `name`'s file onto `pad.txt` and stands the page on it. */
    private void activateSet(String name) {
        String text = read(setFile(name));
        activeSet = name;
        write(new File(setsDir(), ACTIVE_FILE), name + "\n");
        write(profileFile(), text);
        profile = PadProfile.parse(text);
        shownLayer = PadProfile.BASE_LAYER;
        dirty = false;
        refreshSets();
        refreshLayer();
        refreshMappings();
        refreshGlobals();
    }

    private void switchToSet(String name) {
        if (name == null || name.equals(activeSet)) {
            return;
        }
        // Switching away must not be a way to lose an edit: the page's own text is the set's.
        writeSet(activeSet, profile.toText());
        activateSet(name);
        toast("已切换到动作集「" + name + "」，客户端 1 秒内生效");
    }

    private void addSet() {
        promptText("添加动作集", "新动作集的名称", "", name -> {
            if (!validSetName(name)) {
                return;
            }
            if (indexOfIgnoreCase(setNames(), name) >= 0) {
                toast("已经有同名动作集");
                return;
            }
            writeSet(name, template());
            switchToSet(name);
        });
    }

    private void copySet() {
        promptText("拷贝动作集", "从「" + activeSet + "」拷贝出来的新名称", activeSet + " 副本", name -> {
            if (!validSetName(name)) {
                return;
            }
            if (indexOfIgnoreCase(setNames(), name) >= 0) {
                toast("已经有同名动作集");
                return;
            }
            writeSet(name, profile.toText());
            refreshSets();
            toast("已拷贝为「" + name + "」");
        });
    }

    private void renameSet() {
        promptText("动作集改名", "新名称", activeSet, name -> {
            if (!validSetName(name) || name.equals(activeSet)) {
                return;
            }
            if (indexOfIgnoreCase(setNames(), name) >= 0) {
                toast("已经有同名动作集");
                return;
            }
            writeSet(activeSet, profile.toText());
            if (!setFile(activeSet).renameTo(setFile(name))) {
                toast("改名失败");
                return;
            }
            activeSet = name;
            write(new File(setsDir(), ACTIVE_FILE), name + "\n");
            refreshSets();
            toast("已改名为「" + name + "」");
        });
    }

    private void deleteSet() {
        final List<String> names = setNames();
        if (names.size() <= 1) {
            toast("至少要留一套动作集");
            return;
        }
        new AlertDialog.Builder(context)
                .setTitle("删除动作集")
                .setMessage("删除「" + activeSet + "」？这一套的映射会一起消失。")
                .setPositiveButton("删除", (dialog, which) -> {
                    for (String name : names) {
                        if (!name.equals(activeSet)) {
                            setFile(activeSet).delete();
                            activateSet(name);
                            return;
                        }
                    }
                })
                .setNegativeButton("取消", null)
                .show();
    }

    /** A set file's name must be one Android's file system will take, and never empty. */
    private boolean validSetName(String name) {
        if (name == null || name.trim().isEmpty()) {
            toast("名称不能为空");
            return false;
        }
        if (name.indexOf('/') >= 0 || name.indexOf('\\') >= 0 || name.equals(".") || name.equals("..")) {
            toast("名称里不能有斜杠");
            return false;
        }
        return true;
    }

    /** A brand-new set's text: the header a hand editor needs, the dead zones, the hints. */
    private String template() {
        return "# benilla pad profile, written by the mapping page.\n"
                + "# `stick`/`turn`/`trigger` are fractions of full travel, 0..1.\n"
                + "# `bind [<layer>] <button> <COMMAND>` presses a Bindings.xml command,\n"
                + "# `key [<layer>] <button> <key|ctrl-3>` a keyboard key or chord, and\n"
                + "# `mouse [<layer>] <button> <left|right|middle>` a click at the pointer.\n"
                + "# `switch <button> <layer> [<chord>]` holds a layer while the button is down;\n"
                + "# `radial <button>` opens the ring and `pointer <button>` the pad's pointer;\n"
                + "# `turn180 <button>` half-turns the character, and\n"
                + "# `smart <button>` talks to the nearest npc, loots the corpse at hand, or attacks\n"
                + "# the nearest enemy, whichever the scene offers, and\n"
                + "# `long [<layer>] <secs> <button> <COMMAND|key <chord>|mouse <left|right|middle>>`\n"
                + "# runs another target when the button is held that long in that layer.\n"
                + String.format(Locale.ROOT, "stick %.2f\n", profile.stick())
                + String.format(Locale.ROOT, "turn %.2f\n", profile.turn())
                + String.format(Locale.ROOT, "trigger %.2f\n", profile.trigger())
                + "# pointer rightthumb\n"
                + "# smart select\n";
    }

    // ===== layers =====

    private void refreshLayer() {
        layers = profile.layerNames();
        List<String> labels = new ArrayList<>();
        for (String name : layers) {
            labels.add(layerLabel(name));
        }
        int at = indexOfIgnoreCase(layers, shownLayer);
        if (at < 0) {
            at = 0;
        }
        shownLayer = layers.get(at);
        setItems(spinnerLayer, labels, at);
    }

    private void addLayer() {
        promptText("新建层", "层名称，例如 R3层", "", name -> {
            if (name.isEmpty()) {
                toast("层名不能为空");
                return;
            }
            if (name.indexOf(' ') >= 0) {
                toast("层名不能有空格");
                return;
            }
            if (indexOfIgnoreCase(profile.layerNames(), name) >= 0) {
                toast("已经有这一层了");
                return;
            }
            pickButton("「" + name + "」用哪个键切入", null, false, button -> {
                if (button == null) {
                    toast("这一层需要一个切入键");
                    return;
                }
                setSwitch(name, button);
                shownLayer = name;
                refreshLayer();
                refreshMappings();
                toast("已新建层「" + name + "」，按住 " + buttonLabel(button) + " 生效");
            });
        });
    }

    private void editTrigger() {
        if (isBase(shownLayer)) {
            toast("基础层始终生效，不需要切入键");
            return;
        }
        List<String> holders = profile.buttonsHolding(shownLayer);
        pickButton("「" + shownLayer + "」用哪个键切入", holders.isEmpty() ? null : holders.get(0), true, button -> {
            if (button == null) {
                profile.setLayerSwitch(shownLayer, null);
                markDirty();
                refreshLayer();
                refreshMappings();
                toast("已去掉「" + shownLayer + "」的切入键");
            } else {
                setSwitch(shownLayer, button);
            }
        });
    }

    /**
     * Makes `button` hold `layer`. A button can stand for one thing only, so a plain mapping it
     * had in the base layer is lost — and a player who did not mean that is told first.
     */
    private void setSwitch(String layer, String button) {
        Map<String, PadProfile.Row> baseRows = profile.rowsIn(PadProfile.BASE_LAYER);
        PadProfile.Row taken = baseRows.get(button);
        Runnable apply = () -> {
            profile.setLayerSwitch(layer, button);
            markDirty();
            refreshLayer();
            refreshMappings();
        };
        if (taken != null && taken.target.type != PadProfile.Target.HELD) {
            new AlertDialog.Builder(context)
                    .setTitle("覆盖已有映射")
                    .setMessage("基础层里「" + buttonLabel(button) + "」现在做「" + describe(taken.target)
                            + "」。\n改成「按住切到 " + layer + "」后，原来的动作就没有了。")
                    .setPositiveButton("覆盖", (dialog, which) -> apply.run())
                    .setNegativeButton("取消", null)
                    .show();
        } else {
            apply.run();
        }
    }

    private void deleteLayer() {
        if (isBase(shownLayer)) {
            toast("基础层不能删除");
            return;
        }
        new AlertDialog.Builder(context)
                .setTitle("删除层")
                .setMessage("删除「" + shownLayer + "」的全部映射与切入键？")
                .setPositiveButton("删除", (dialog, which) -> {
                    profile.removeLayer(shownLayer);
                    shownLayer = PadProfile.BASE_LAYER;
                    markDirty();
                    refreshLayer();
                    refreshMappings();
                })
                .setNegativeButton("取消", null)
                .show();
    }

    // ===== the mapping list =====

    private void refreshMappings() {
        layoutMappings.removeAllViews();
        Map<String, PadProfile.Row> rows = profile.rowsIn(shownLayer);
        int shown = 0;
        for (String button : PadProfile.BUTTONS) {
            PadProfile.Row row = rows.get(button);
            // A hold alone is a mapping too (`long 0.45 west radial` with no `bind` row): the layer
            // names the button, so the list must show it or there is no way back into its dialog.
            if (row != null || profile.longFor(shownLayer, button) != null) {
                addMappingRow(button, row);
                shown++;
            }
        }
        if (shown == 0) {
            layoutMappings.addView(note("这一层还没有映射，点下面的「＋ 添加映射」。"));
        }
        tvLayerSummary.setText(summary());
    }

    private void addMappingRow(String button, PadProfile.Row row) {
        LinearLayout card = new LinearLayout(context);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.row_mapping);
        card.setPadding(dp(14), dp(10), dp(14), dp(10));
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.bottomMargin = dp(6);
        card.setLayoutParams(params);
        card.setClickable(true);
        card.setOnClickListener(v -> new MappingDialog(shownLayer, button).show());

        TextView title = new TextView(context);
        title.setText(buttonLabel(button));
        title.setTextSize(15);
        title.setTextColor(0xFFFFFFFF);
        card.addView(title);

        TextView body = new TextView(context);
        body.setText("短按：" + (row == null ? "未映射" : describe(row.target)));
        body.setTextSize(13);
        body.setTextColor(0xFFB0BEC5);
        card.addView(body);

        // A hold belongs to the layer it was made in and to no other: a layer that names none has
        // no long press, so the row is shown for the layer it is written in alone.
        PadProfile.LongRow hold = profile.longFor(shownLayer, button);
        if (hold != null) {
            TextView extra = new TextView(context);
            extra.setText("长按 " + seconds(hold.secs) + "s → " + describe(hold.target));
            extra.setTextSize(12);
            extra.setTextColor(0xFFFFB74D);
            card.addView(extra);
        }
        layoutMappings.addView(card);
    }

    private void addMapping() {
        Map<String, PadProfile.Row> rows = profile.rowsIn(shownLayer);
        List<String> labels = new ArrayList<>();
        List<String> values = new ArrayList<>();
        for (String button : PadProfile.BUTTONS) {
            if (!rows.containsKey(button) && profile.longFor(shownLayer, button) == null) {
                labels.add(buttonLabel(button));
                values.add(button);
            }
        }
        if (values.isEmpty()) {
            toast("这一层每个按钮都有映射了，点列表里的条目编辑");
            return;
        }
        new AlertDialog.Builder(context)
                .setTitle("给哪个按钮加映射")
                .setItems(labels.toArray(new String[0]),
                        (dialog, which) -> new MappingDialog(shownLayer, values.get(which)).show())
                .setNegativeButton("取消", null)
                .show();
    }

    private String summary() {
        String trigger;
        if (isBase(shownLayer)) {
            trigger = "基础层始终生效";
        } else {
            List<String> holders = profile.buttonsHolding(shownLayer);
            trigger = holders.isEmpty()
                    ? "还没有切入键，点「编辑触发」给这层一个按键"
                    : "切入键：" + buttonLabel(holders.get(0));
        }
        return "「" + layerLabel(shownLayer) + "」· " + mappedButtons()
                + " 条映射 · " + trigger;
    }

    /** How many buttons the layer maps at all — a hold with no short press counts as one. */
    private int mappedButtons() {
        Map<String, PadProfile.Row> rows = profile.rowsIn(shownLayer);
        int count = 0;
        for (String button : PadProfile.BUTTONS) {
            if (rows.containsKey(button) || profile.longFor(shownLayer, button) != null) {
                count++;
            }
        }
        return count;
    }

    // ===== sticks and triggers =====

    private void refreshGlobals() {
        layoutGlobals.removeAllViews();
        addGlobalRow("左摇杆死区", percent(profile.stick()), () ->
                promptNumber("左摇杆死区", "0 到 0.9 之间的小数", profile.stick(), 0.9f, value -> {
                    profile.setNumber("stick", value);
                    markDirty();
                    refreshGlobals();
                }));
        addGlobalRow("右摇杆死区（视角）", percent(profile.turn()), () ->
                promptNumber("右摇杆死区", "0 到 0.9 之间的小数", profile.turn(), 0.9f, value -> {
                    profile.setNumber("turn", value);
                    markDirty();
                    refreshGlobals();
                }));
        addGlobalRow("扳机阈值（扳机按下算触发的行程）", percent(profile.trigger()), () ->
                promptNumber("扳机阈值", "0.05 到 0.95 之间的小数", profile.trigger(), 0.95f, value -> {
                    profile.setNumber("trigger", value);
                    markDirty();
                    refreshGlobals();
                }));
        addGlobalRow("指针键", buttonOrNone(profile.pointer), () ->
                pickButton("指针键", profile.pointer, true, button -> {
                    profile.setGlobalButton("pointer", button);
                    markDirty();
                    refreshGlobals();
                }));
    }

    private void addGlobalRow(String label, String value, Runnable onTap) {
        LinearLayout card = new LinearLayout(context);
        card.setOrientation(LinearLayout.HORIZONTAL);
        card.setBackgroundResource(R.drawable.row_mapping);
        card.setGravity(Gravity.CENTER_VERTICAL);
        card.setPadding(dp(14), dp(12), dp(14), dp(12));
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.bottomMargin = dp(6);
        card.setLayoutParams(params);
        card.setClickable(true);
        card.setOnClickListener(v -> onTap.run());

        TextView name = new TextView(context);
        name.setText(label);
        name.setTextSize(14);
        name.setTextColor(0xFFDDDDDD);
        card.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView shown = new TextView(context);
        shown.setText(value);
        shown.setTextSize(14);
        shown.setTextColor(0xFFFFD54F);
        card.addView(shown);

        layoutGlobals.addView(card);
    }

    // ===== leaving and saving =====

    private void save() {
        String text = profile.toText();
        boolean ok = write(profileFile(), text);
        if (ok) {
            writeSet(activeSet, text);
            dirty = false;
            toast("已保存「" + activeSet + "」，客户端 1 秒内生效");
        }
    }

    private void leave() {
        if (!dirty) {
            onLeave.run();
            return;
        }
        new AlertDialog.Builder(context)
                .setTitle("还没保存")
                .setMessage("改动只在页面上，没有写进 " + PROFILE_FILE + "。")
                .setPositiveButton("保存并返回", (dialog, which) -> {
                    save();
                    onLeave.run();
                })
                .setNeutralButton("放弃", (dialog, which) -> onLeave.run())
                .setNegativeButton("取消", null)
                .show();
    }

    private void markDirty() {
        dirty = true;
        tvLayerSummary.setText(summary());
    }

    // ===== the one-button dialog =====

    /** The dialog that edits one button: what it does on a tap, and what it does when held. */
    private final class MappingDialog {
        private final String layer;
        private final String button;
        private final boolean base;
        /** The row the layer already has for this button, or `null`. */
        private final PadProfile.Row existing;
        /** The hold this button answers here — this layer's own, never another layer's. */
        private final PadProfile.LongRow existingLong;

        private final List<Integer> tapKinds = new ArrayList<>();
        private final List<Integer> longKinds = new ArrayList<>();
        private final List<String> keyValues = new ArrayList<>(PadProfile.KEYS);
        private final List<String> layerKeyValues = new ArrayList<>();
        private final List<String> mouseValues = new ArrayList<>(PadProfile.MOUSE_BUTTONS);
        private final List<String> layerTargets = new ArrayList<>();
        /** The commands behind the two command spinners' labels, by position. */
        private final List<String> tapCommandValues = new ArrayList<>();
        private final List<String> longCommandValues = new ArrayList<>();

        private Spinner spTapType;
        private Spinner spTapCommand;
        private EditText etTapCommand;
        private TextView tvTapCommandName;
        private Spinner spTapKey;
        private Spinner spTapMod;
        private Spinner spTapMouse;
        private Spinner spTapLayer;
        private Spinner spTapLayerKey;
        private Spinner spTapLayerMod;
        private TextView tvTapChord;

        private Spinner spLongType;
        private EditText etLongSecs;
        private Spinner spLongCommand;
        private EditText etLongCommand;
        private TextView tvLongCommandName;
        private Spinner spLongKey;
        private Spinner spLongMod;
        private TextView tvLongChord;
        private Spinner spLongMouse;

        private LinearLayout layoutTapCommand;
        private LinearLayout layoutTapKey;
        private LinearLayout layoutTapMouse;
        private LinearLayout layoutTapLayer;
        private LinearLayout layoutTapGlobal;
        private LinearLayout layoutLongSecs;
        private LinearLayout layoutLongCommand;
        private LinearLayout layoutLongKey;
        private LinearLayout layoutLongMouse;
        private TextView tvLongHint;

        MappingDialog(String layer, String button) {
            this.layer = layer;
            this.button = button;
            this.base = isBase(layer);
            this.existing = profile.rowsIn(layer).get(button);
            // A hold is the layer's own: no other layer's hold answers a press made here, so the
           // dialog shows only what this layer's file says.
            this.existingLong = profile.longFor(layer, button);
        }

        void show() {
            View content = LayoutInflater.from(context).inflate(R.layout.dialog_mapping_edit, null);
            bind(content);
            fillOptions();
            fillValues();
            syncTap();

            AlertDialog dialog = new AlertDialog.Builder(context)
                    .setView(content)
                    .setPositiveButton("保存", null)
                    .setNeutralButton("删除这条映射", null)
                    .setNegativeButton("取消", null)
                    .create();
            dialog.setOnShowListener(d -> {
                dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> apply(dialog));
                dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
                    profile.removeSlot(layer, button);
                    profile.removeLong(layer, button);
                    markDirty();
                    refreshMappings();
                    dialog.dismiss();
                });
            });
            dialog.show();
            // The form is taller than a phone held sideways: give the dialog most of the screen
            // and let its own ScrollView do the rest.
            Window window = dialog.getWindow();
            if (window != null) {
                int width = context.getResources().getDisplayMetrics().widthPixels;
                int height = context.getResources().getDisplayMetrics().heightPixels;
                window.setLayout(Math.round(width * 0.8f), Math.round(height * 0.85f));
            }
        }

        private void bind(View content) {
            ((TextView) content.findViewById(R.id.tv_button_name))
                    .setText(buttonLabel(button) + "　(" + button + ")　·　" + layerLabel(layer));

            spTapType = content.findViewById(R.id.spinner_tap_type);
            layoutTapCommand = content.findViewById(R.id.layout_tap_command);
            spTapCommand = content.findViewById(R.id.spinner_tap_command);
            etTapCommand = content.findViewById(R.id.et_tap_command);
            tvTapCommandName = content.findViewById(R.id.tv_tap_command_name);
            layoutTapKey = content.findViewById(R.id.layout_tap_key);
            spTapKey = content.findViewById(R.id.spinner_tap_key);
            spTapMod = content.findViewById(R.id.spinner_tap_mod);
            tvTapChord = content.findViewById(R.id.tv_tap_chord);
            layoutTapMouse = content.findViewById(R.id.layout_tap_mouse);
            spTapMouse = content.findViewById(R.id.spinner_tap_mouse);
            layoutTapLayer = content.findViewById(R.id.layout_tap_layer);
            layoutTapGlobal = content.findViewById(R.id.layout_tap_global);
            spTapLayer = content.findViewById(R.id.spinner_tap_layer);
            spTapLayerKey = content.findViewById(R.id.spinner_tap_layer_key);
            spTapLayerMod = content.findViewById(R.id.spinner_tap_layer_mod);

            spLongType = content.findViewById(R.id.spinner_long_type);
            layoutLongSecs = content.findViewById(R.id.layout_long_secs);
            etLongSecs = content.findViewById(R.id.et_long_secs);
            layoutLongCommand = content.findViewById(R.id.layout_long_command);
            spLongCommand = content.findViewById(R.id.spinner_long_command);
            etLongCommand = content.findViewById(R.id.et_long_command);
            tvLongCommandName = content.findViewById(R.id.tv_long_command_name);
            layoutLongKey = content.findViewById(R.id.layout_long_key);
            spLongKey = content.findViewById(R.id.spinner_long_key);
            spLongMod = content.findViewById(R.id.spinner_long_mod);
            tvLongChord = content.findViewById(R.id.tv_long_chord);
            layoutLongMouse = content.findViewById(R.id.layout_long_mouse);
            spLongMouse = content.findViewById(R.id.spinner_long_mouse);
            tvLongHint = content.findViewById(R.id.tv_long_hint);
        }

        private void fillOptions() {
            // The tap's kinds. A layer is only brought up by a base-layer switch, so only a base
            // row is offered that.
            List<String> tapLabels = new ArrayList<>();
            tapLabels.add("无（不映射）");
            tapKinds.add(-1);
            tapLabels.add("命令");
            tapKinds.add(PadProfile.Target.COMMAND);
            tapLabels.add("键盘键");
            tapKinds.add(PadProfile.Target.KEYS);
            tapLabels.add("鼠标点击");
            tapKinds.add(PadProfile.Target.MOUSE);
            // The three actions answer in any layer — the file writes `bind L2层 south radial` —
            // so every layer is offered them, the same list the hold gets.
            tapLabels.add("环形菜单");
            tapKinds.add(PadProfile.Target.RADIAL);
            tapLabels.add("180° 转身");
            tapKinds.add(PadProfile.Target.TURN180);
            tapLabels.add("一键交互 / 攻击");
            tapKinds.add(PadProfile.Target.SMART);
            // A layer is only brought up by a base-layer switch, so only a base row is offered one.
            if (base) {
                tapLabels.add("按住切层");
                tapKinds.add(PadProfile.Target.HELD);
            }
            setItems(spTapType, tapLabels, 0);

            List<String> longLabels = new ArrayList<>();
            longLabels.add("无（只是按住）");
            longKinds.add(-1);
            longLabels.add("命令");
            longKinds.add(PadProfile.Target.COMMAND);
            longLabels.add("键盘键");
            longKinds.add(PadProfile.Target.KEYS);
            longLabels.add("鼠标点击");
            longKinds.add(PadProfile.Target.MOUSE);
            // The same three actions the short press offers: a hold is a press's whole meaning too,
            // and the file writes them the same way (`long … <secs> <button> radial`).
            longLabels.add("环形菜单");
            longKinds.add(PadProfile.Target.RADIAL);
            longLabels.add("180° 转身");
            longKinds.add(PadProfile.Target.TURN180);
            longLabels.add("一键交互 / 攻击");
            longKinds.add(PadProfile.Target.SMART);
            setItems(spLongType, longLabels, 0);

            List<String> keyLabels = new ArrayList<>();
            for (String key : keyValues) {
                keyLabels.add(keyLabel(key));
            }
            setItems(spTapKey, keyLabels, 0);
            setItems(spLongKey, keyLabels, 0);

            layerKeyValues.add("");
            List<String> layerKeyLabels = new ArrayList<>();
            layerKeyLabels.add("无");
            for (String key : keyValues) {
                layerKeyValues.add(key);
                layerKeyLabels.add(keyLabel(key));
            }
            setItems(spTapLayerKey, layerKeyLabels, 0);

            List<String> modLabels = Collections.unmodifiableList(Arrays.asList("无", "Ctrl", "Shift", "Alt"));
            setItems(spTapMod, modLabels, 0);
            setItems(spLongMod, modLabels, 0);
            setItems(spTapLayerMod, modLabels, 0);

            List<String> mouseLabels = Collections.unmodifiableList(Arrays.asList("左键", "右键", "中键"));
            setItems(spTapMouse, mouseLabels, 0);
            setItems(spLongMouse, mouseLabels, 0);

            List<String> layerLabels = new ArrayList<>();
            for (String name : profile.layerNames()) {
                if (!isBase(name)) {
                    layerTargets.add(name);
                    layerLabels.add(layerLabel(name));
                }
            }
            setItems(spTapLayer, layerLabels, 0);

            // Listeners last, so the options above cannot fire them while the page is still empty.
            spTapType.setOnItemSelectedListener(new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    syncTap();
                }
            });
            spLongType.setOnItemSelectedListener(new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    syncLong();
                }
            });
            SelectionListener echo = new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    tvTapChord.setText("实际按下：" + chordLabel(tapChord()));
                }
            };
            spTapKey.setOnItemSelectedListener(echo);
            spTapMod.setOnItemSelectedListener(echo);
            SelectionListener longEcho = new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    tvLongChord.setText("实际按下：" + chordLabel(longChord()));
                }
            };
            spLongKey.setOnItemSelectedListener(longEcho);
            spLongMod.setOnItemSelectedListener(longEcho);
        }

        private void fillValues() {
            // ---- the tap ----
            int kind = existing == null ? -1 : existing.target.type;
            int tapAt = tapKinds.indexOf(kind);
            setSelection(spTapType, tapAt < 0 ? 0 : tapAt);

            String command = "";
            String mod = "";
            String key = "";
            String mouse = "left";
            String target = "";
            String layerMod = "";
            String layerChord = "";
            if (existing != null) {
                switch (existing.target.type) {
                    case PadProfile.Target.COMMAND:
                        command = existing.target.value;
                        break;
                    case PadProfile.Target.KEYS: {
                        String[] parts = splitChord(existing.target.value);
                        mod = parts[0];
                        key = parts[1];
                        break;
                    }
                    case PadProfile.Target.MOUSE:
                        mouse = existing.target.value;
                        break;
                    case PadProfile.Target.HELD: {
                        target = existing.target.value;
                        String[] parts = splitChord(existing.target.chord);
                        layerMod = parts[0];
                        layerChord = parts[1];
                        break;
                    }
                    default:
                        // The ring and the half-turn fill nothing: their line names the button and
                        // no argument besides it.
                        break;
                }
            }
            List<String> tapCommandLabels = commandOptions(tapCommandValues, command);
            setItems(spTapCommand, tapCommandLabels,
                    Math.max(0, indexOfIgnoreCase(tapCommandValues, command)));
            etTapCommand.setText(command);
            spTapCommand.setOnItemSelectedListener(new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    if (!rebuilding && position >= 0 && position < tapCommandValues.size()) {
                        etTapCommand.setText(tapCommandValues.get(position));
                    }
                }
            });
            setSelection(spTapKey, Math.max(0, indexOfIgnoreCase(keyValues, key)));
            setSelection(spTapMod, modIndex(mod));
            setSelection(spTapMouse, Math.max(0, indexOfIgnoreCase(mouseValues, mouse)));
            setSelection(spTapLayer, Math.max(0, indexOfIgnoreCase(layerTargets, target)));
            setSelection(spTapLayerKey, Math.max(0, indexOfIgnoreCase(layerKeyValues, layerChord)));
            setSelection(spTapLayerMod, modIndex(layerMod));

            // ---- the hold ----
            int longKind = existingLong == null ? -1 : existingLong.target.type;
            int longAt = longKinds.indexOf(longKind);
            setSelection(spLongType, longAt < 0 ? 0 : longAt);
            setSelection(spLongKey, 0);
            setSelection(spLongMod, 0);
            setSelection(spLongMouse, 0);
            if (existingLong != null) {
                etLongSecs.setText(seconds(existingLong.secs));
                switch (existingLong.target.type) {
                    case PadProfile.Target.COMMAND: {
                        List<String> longLabels = commandOptions(longCommandValues, existingLong.target.value);
                        setItems(
                                spLongCommand,
                                longLabels,
                                Math.max(0, indexOfIgnoreCase(longCommandValues, existingLong.target.value)));
                        etLongCommand.setText(existingLong.target.value);
                        break;
                    }
                    case PadProfile.Target.KEYS: {
                        String[] parts = splitChord(existingLong.target.value);
                        setSelection(spLongKey, Math.max(0, indexOfIgnoreCase(keyValues, parts[1])));
                        setSelection(spLongMod, modIndex(parts[0]));
                        break;
                    }
                    case PadProfile.Target.MOUSE:
                        setSelection(spLongMouse, Math.max(0, indexOfIgnoreCase(mouseValues, existingLong.target.value)));
                        break;
                    default:
                        // The three actions and a layer hold take no argument besides the seconds.
                        break;
                }
            } else {
                etLongSecs.setText("0.45");
                List<String> longLabels = commandOptions(longCommandValues, "");
                setItems(spLongCommand, longLabels, 0);
            }
            spLongCommand.setOnItemSelectedListener(new SelectionListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    if (!rebuilding && position >= 0 && position < longCommandValues.size()) {
                        etLongCommand.setText(longCommandValues.get(position));
                    }
                }
            });
            syncLong();            tvTapChord.setText("实际按下：" + chordLabel(tapChord()));
            tvLongChord.setText("实际按下：" + chordLabel(longChord()));
            Watcher echo = new Watcher() {
                @Override
                public void afterTextChanged(Editable text) {
                    updateCommandEcho();
                }
            };
            etTapCommand.addTextChangedListener(echo);
            etLongCommand.addTextChangedListener(echo);
            updateCommandEcho();
        }

        /** Keeps the line under each command field saying, in words, what the command does. */
        private void updateCommandEcho() {
            tvTapCommandName.setText(
                    echoOf(etTapCommand.getText().toString()));
            tvLongCommandName.setText(
                    echoOf(etLongCommand.getText().toString()));
        }

        private String echoOf(String command) {
            String text = command == null ? "" : command.trim();
            if (text.isEmpty()) {
                return "从上面的列表选一个，或者直接写命令";
            }
            if (!commandKnown(text)) {
                return "作用：客户端按原样执行「" + text + "」";
            }
            return "作用：" + commandLabel(text);
        }

        /**
         * Fills {@code values} with the commands a spinner offers and answers the labels to show:
         * the plain-language name, with the `Bindings.xml` spelling beside it for the file's sake.
         * A command this page has no name for is kept, marked as the player's own.
         */
        private List<String> commandOptions(List<String> values, String current) {
            values.clear();
            List<String> labels = new ArrayList<>();
            if (current != null && !current.trim().isEmpty()) {
                values.add(current.trim());
                labels.add(labelOf(current.trim()));
            }
            for (String[] row : COMMANDS) {
                if (values.contains(row[0])) {
                    continue;
                }
                values.add(row[0]);
                labels.add(row[1] + "　" + row[0]);
            }
            return labels;
        }

        private String labelOf(String command) {
            return commandKnown(command)
                    ? commandLabel(command) + "　" + command.trim().toUpperCase(Locale.ROOT)
                    : command.trim() + "（自定义）";
        }

        private void syncTap() {
            int kind = tapKind();
            layoutTapCommand.setVisibility(kind == PadProfile.Target.COMMAND ? View.VISIBLE : View.GONE);
            layoutTapKey.setVisibility(kind == PadProfile.Target.KEYS ? View.VISIBLE : View.GONE);
            layoutTapMouse.setVisibility(kind == PadProfile.Target.MOUSE ? View.VISIBLE : View.GONE);
            layoutTapLayer.setVisibility(kind == PadProfile.Target.HELD ? View.VISIBLE : View.GONE);
            layoutTapGlobal.setVisibility(
                    kind == PadProfile.Target.RADIAL
                                    || kind == PadProfile.Target.TURN180
                                    || kind == PadProfile.Target.SMART
                            ? View.VISIBLE
                            : View.GONE);
        }

        private void syncLong() {
            int kind = longKind();
            layoutLongSecs.setVisibility(kind == -1 ? View.GONE : View.VISIBLE);
            layoutLongCommand.setVisibility(kind == PadProfile.Target.COMMAND ? View.VISIBLE : View.GONE);
            layoutLongKey.setVisibility(kind == PadProfile.Target.KEYS ? View.VISIBLE : View.GONE);
            layoutLongMouse.setVisibility(kind == PadProfile.Target.MOUSE ? View.VISIBLE : View.GONE);
        }

        private int tapKind() {
            int position = spTapType.getSelectedItemPosition();
            return position >= 0 && position < tapKinds.size() ? tapKinds.get(position) : -1;
        }

        private int longKind() {
            int position = spLongType.getSelectedItemPosition();
            return position >= 0 && position < longKinds.size() ? longKinds.get(position) : -1;
        }

        /** The chord the tap's key row spells, `""` when it names no key. */
        private String tapChord() {
            return chordOf(modOf(spTapMod), selected(spTapKey, keyValues));
        }

        /** The chord held alongside a layer switch. */
        private String layerChord() {
            return chordOf(modOf(spTapLayerMod), selected(spTapLayerKey, layerKeyValues));
        }

        private String longChord() {
            return chordOf(modOf(spLongMod), selected(spLongKey, keyValues));
        }

        private void apply(AlertDialog dialog) {
            PadProfile.Target tap = null;
            int tapKind = tapKind();
            if (tapKind == PadProfile.Target.COMMAND) {
                String command = etTapCommand.getText().toString().trim();
                if (command.isEmpty()) {
                    toast("命令不能为空");
                    return;
                }
                tap = PadProfile.Target.command(command);
            } else if (tapKind == PadProfile.Target.KEYS) {
                String chord = tapChord();
                if (chord.isEmpty()) {
                    toast("请给短按选一个按键");
                    return;
                }
                tap = PadProfile.Target.keys(chord);
            } else if (tapKind == PadProfile.Target.MOUSE) {
                tap = PadProfile.Target.mouse(selected(spTapMouse, mouseValues));
            } else if (tapKind == PadProfile.Target.RADIAL) {
                tap = PadProfile.Target.radial();
            } else if (tapKind == PadProfile.Target.TURN180) {
                tap = PadProfile.Target.turnAround();
            } else if (tapKind == PadProfile.Target.SMART) {
                tap = PadProfile.Target.smart();
            } else if (tapKind == PadProfile.Target.HELD) {
                String target = selected(spTapLayer, layerTargets);
                if (target.isEmpty()) {
                    toast("没有可切到的层");
                    return;
                }
                tap = PadProfile.Target.held(target, layerChord());
            }

            PadProfile.Target hold = null;
            float secs = 0.45f;
            int longKind = longKind();
            if (longKind != -1) {
                String text = etLongSecs.getText().toString().trim();
                try {
                    secs = Float.parseFloat(text);
                } catch (NumberFormatException e) {
                    toast("长按阈值要写数字，例如 0.45");
                    return;
                }
                secs = Math.max(0.1f, Math.min(5f, secs));
                if (longKind == PadProfile.Target.COMMAND) {
                    String command = etLongCommand.getText().toString().trim();
                    if (command.isEmpty()) {
                        toast("长按命令不能为空");
                        return;
                    }
                    hold = PadProfile.Target.command(command);
                } else if (longKind == PadProfile.Target.KEYS) {
                    String chord = longChord();
                    if (chord.isEmpty()) {
                        toast("请给长按选一个按键");
                        return;
                    }
                    hold = PadProfile.Target.keys(chord);
                } else if (longKind == PadProfile.Target.MOUSE) {
                    hold = PadProfile.Target.mouse(selected(spLongMouse, mouseValues));
                } else if (longKind == PadProfile.Target.RADIAL) {
                    hold = PadProfile.Target.radial();
                } else if (longKind == PadProfile.Target.TURN180) {
                    hold = PadProfile.Target.turnAround();
                } else {
                    hold = PadProfile.Target.smart();
                }
            }

            if (tap == null) {
                profile.removeSlot(layer, button);
            } else {
                profile.setSlot(layer, button, tap);
            }
            if (hold == null) {
                profile.removeLong(layer, button);
            } else {
                profile.setLong(layer, button, secs, hold);
            }
            markDirty();
            refreshMappings();
            refreshGlobals();
            dialog.dismiss();
        }
    }

    // ===== dialogs shared by the page =====

    /** One text field, and what to do with what was typed into it. */
    private void promptText(String title, String hint, String initial, TextAction onOk) {
        EditText field = new EditText(context);
        field.setText(initial);
        field.setHint(hint);
        field.setSingleLine(true);
        field.setTextColor(0xFFFFFFFF);
        field.setHintTextColor(0xFF777777);
        field.setTextSize(16);
        field.setBackgroundResource(R.drawable.bg_input);
        field.setPadding(dp(12), dp(10), dp(12), dp(10));

        LinearLayout box = new LinearLayout(context);
        box.setPadding(dp(20), dp(8), dp(20), 0);
        box.addView(field);

        new AlertDialog.Builder(context)
                .setTitle(title)
                .setView(box)
                .setPositiveButton("确定", (dialog, which) -> onOk.run(field.getText().toString().trim()))
                .setNegativeButton("取消", null)
                .show();
    }

    private void promptNumber(String title, String hint, float initial, float high, FloatAction onOk) {
        promptText(title, hint, seconds(initial), text -> {
            float value;
            try {
                value = Float.parseFloat(text);
            } catch (NumberFormatException e) {
                toast("要写数字，例如 0.25");
                return;
            }
            if (value < 0f || value > high) {
                toast("取值在 0 到 " + seconds(high) + " 之间");
                return;
            }
            onOk.run(value);
        });
    }

    /** A list of buttons to pick from; `allowNone` adds a "nobody" choice that answers `null`. */
    private void pickButton(String title, String current, boolean allowNone, TextAction onOk) {
        List<String> labels = new ArrayList<>();
        List<String> values = new ArrayList<>();
        if (allowNone) {
            labels.add("无（不指定）");
            values.add(null);
        }
        for (String button : PadProfile.BUTTONS) {
            labels.add(buttonLabel(button));
            values.add(button);
        }
        int checked = 0;
        for (int i = 0; i < values.size(); i++) {
            if (values.get(i) != null && values.get(i).equalsIgnoreCase(current == null ? "" : current)) {
                checked = i;
            }
        }
        new AlertDialog.Builder(context)
                .setTitle(title)
                .setSingleChoiceItems(labels.toArray(new String[0]), checked, (dialog, which) -> {
                    dialog.dismiss();
                    onOk.run(values.get(which));
                })
                .setNegativeButton("取消", null)
                .show();
    }

    // ===== labels =====

    /** What a command does, as a player would name it; the command itself when it is not known. */
    private static String commandLabel(String command) {
        if (command == null || command.trim().isEmpty()) {
            return "无";
        }
        String name = command.trim().toUpperCase(Locale.ROOT);
        for (String[] row : COMMANDS) {
            if (row[0].equals(name)) {
                return row[1];
            }
        }
        return command.trim();
    }

    private static boolean commandKnown(String command) {
        String name = command == null ? "" : command.trim().toUpperCase(Locale.ROOT);
        for (String[] row : COMMANDS) {
            if (row[0].equals(name)) {
                return true;
            }
        }
        return false;
    }

    private String buttonLabel(String button) {
        if (button == null) {
            return "无";
        }
        switch (button) {
            case "south":
                return "A";
            case "east":
                return "B";
            case "west":
                return "X";
            case "north":
                return "Y";
            case "c":
                return "C";
            case "z":
                return "Z";
            case "ltrigger":
                return "L2 扳机";
            case "ltrigger2":
                return "L1 肩键";
            case "rtrigger":
                return "R2 扳机";
            case "rtrigger2":
                return "R1 肩键";
            case "select":
                return "Select";
            case "start":
                return "Start";
            case "mode":
                return "Guide";
            case "leftthumb":
                return "L3 左摇杆按下";
            case "rightthumb":
                return "R3 右摇杆按下";
            case "dpadup":
                return "十字上";
            case "dpaddown":
                return "十字下";
            case "dpadleft":
                return "十字左";
            case "dpadright":
                return "十字右";
            default:
                return button;
        }
    }

    private String keyLabel(String key) {
        if (key == null || key.isEmpty()) {
            return "无";
        }
        if (key.length() == 1) {
            return key.toUpperCase(Locale.ROOT);
        }
        switch (key) {
            case "space":
                return "空格";
            case "enter":
                return "回车";
            case "tab":
                return "Tab";
            case "escape":
                return "Esc";
            case "backspace":
                return "退格";
            case "delete":
                return "Delete";
            case "insert":
                return "Insert";
            case "home":
                return "Home";
            case "end":
                return "End";
            case "pageup":
                return "PageUp";
            case "pagedown":
                return "PageDown";
            case "up":
                return "方向键上";
            case "down":
                return "方向键下";
            case "left":
                return "方向键左";
            case "right":
                return "方向键右";
            case "shift":
                return "Shift";
            case "ctrl":
                return "Ctrl";
            case "alt":
                return "Alt";
            case "minus":
                return "-";
            case "equal":
                return "=";
            case "bracketleft":
                return "[";
            case "bracketright":
                return "]";
            case "semicolon":
                return ";";
            case "quote":
                return "'";
            case "backslash":
                return "\\";
            case "comma":
                return ",";
            case "period":
                return ".";
            case "slash":
                return "/";
            case "backquote":
                return "`";
            case "capslock":
                return "CapsLock";
            case "numlock":
                return "NumLock";
            case "scrolllock":
                return "ScrollLock";
            case "printscreen":
                return "PrintScreen";
            case "pause":
                return "Pause";
            case "numdivide":
                return "小键盘/";
            case "nummultiply":
                return "小键盘*";
            case "numsubtract":
                return "小键盘-";
            case "numadd":
                return "小键盘+";
            case "numdecimal":
                return "小键盘.";
            case "numenter":
                return "小键盘回车";
            default:
                break;
        }
        if (key.length() <= 3 && key.charAt(0) == 'f') {
            return key.toUpperCase(Locale.ROOT);
        }
        if (key.startsWith("num")) {
            return "小键盘" + key.substring(3);
        }
        return key;
    }

    /** A chord as the page writes it out: `Ctrl + 3`. */
    private String chordLabel(String chord) {
        if (chord == null || chord.isEmpty()) {
            return "无";
        }
        StringBuilder out = new StringBuilder();
        for (String part : chord.split("-")) {
            if (out.length() > 0) {
                out.append(" + ");
            }
            out.append(keyLabel(part));
        }
        return out.toString();
    }

    private String mouseLabel(String button) {
        switch (button) {
            case "right":
                return "右键";
            case "middle":
                return "中键";
            default:
                return "左键";
        }
    }

    private String layerLabel(String layer) {
        if (layer == null) {
            return "无";
        }
        if (isBase(layer)) {
            return "基础层 base";
        }
        return layer;
    }

    private String describe(PadProfile.Target target) {
        switch (target.type) {
            case PadProfile.Target.COMMAND:
                return "命令 " + commandLabel(target.value);
            case PadProfile.Target.KEYS:
                return "按键 " + chordLabel(target.value);
            case PadProfile.Target.MOUSE:
                return "鼠标 " + mouseLabel(target.value);
            case PadProfile.Target.RADIAL:
                return "环形菜单（radial）";
            case PadProfile.Target.TURN180:
                return "180° 转身（turn180）";
            case PadProfile.Target.SMART:
                return "一键交互 / 攻击（smart）";
            default:
                return "按住切到「" + layerLabel(target.value) + "」"
                        + (target.chord.isEmpty() ? "" : "，并按住 " + chordLabel(target.chord));
        }
    }

    private static String buttonOrNone(String button) {
        return button == null ? "未设置" : button;
    }

    private String percent(float value) {
        return String.format(Locale.ROOT, "%.2f", value);
    }

    private static String seconds(float value) {
        return String.format(Locale.ROOT, "%.2f", value);
    }

    private static boolean isBase(String layer) {
        return layer != null && layer.equalsIgnoreCase(PadProfile.BASE_LAYER);
    }

    // ===== small view helpers =====

    private void setItems(Spinner spinner, List<String> items, int selected) {
        ArrayAdapter<String> adapter = new ArrayAdapter<>(context, R.layout.item_spinner, items);
        adapter.setDropDownViewResource(R.layout.item_spinner_dropdown);
        rebuilding = true;
        spinner.setAdapter(adapter);
        if (selected >= 0 && selected < items.size()) {
            spinner.setSelection(selected);
        }
        rebuilding = false;
    }

    private void setSelection(Spinner spinner, int position) {
        rebuilding = true;
        spinner.setSelection(position);
        rebuilding = false;
    }

    private String selected(Spinner spinner, List<String> values) {
        int position = spinner.getSelectedItemPosition();
        return position >= 0 && position < values.size() ? values.get(position) : "";
    }

    private static String modOf(Spinner spinner) {
        switch (spinner.getSelectedItemPosition()) {
            case 1:
                return "ctrl";
            case 2:
                return "shift";
            case 3:
                return "alt";
            default:
                return "";
        }
    }

    private static int modIndex(String mod) {
        if (mod == null || mod.isEmpty()) {
            return 0;
        }
        switch (mod) {
            case "ctrl":
                return 1;
            case "shift":
                return 2;
            case "alt":
                return 3;
            default:
                return 0;
        }
    }

    private static String chordOf(String mod, String key) {
        if (key == null || key.isEmpty()) {
            return "";
        }
        return mod == null || mod.isEmpty() ? key : mod + "-" + key;
    }

    /** A chord split into its modifier and its key, either of which may be empty. */
    private static String[] splitChord(String chord) {
        if (chord == null || chord.isEmpty()) {
            return new String[]{"", ""};
        }
        String[] parts = chord.split("-");
        if (parts.length >= 2 && PadProfile.MODIFIERS.contains(parts[0].toLowerCase(Locale.ROOT))) {
            return new String[]{parts[0].toLowerCase(Locale.ROOT), parts[1]};
        }
        return new String[]{"", parts[0]};
    }

    private int dp(int value) {
        return Math.round(value * context.getResources().getDisplayMetrics().density);
    }

    private TextView note(String text) {
        TextView view = new TextView(context);
        view.setText(text);
        view.setTextSize(12);
        view.setTextColor(0xFF999999);
        view.setPadding(dp(4), dp(6), dp(4), dp(6));
        return view;
    }

    private void toast(String message) {
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
    }

    private static int indexOfIgnoreCase(List<String> values, String wanted) {
        if (wanted == null) {
            return -1;
        }
        for (int i = 0; i < values.size(); i++) {
            if (wanted.equalsIgnoreCase(values.get(i))) {
                return i;
            }
        }
        return -1;
    }

    /** An `OnItemSelectedListener` where nothing-selected is always nothing to do. */
    private abstract static class SelectionListener implements AdapterView.OnItemSelectedListener {
        @Override
        public void onNothingSelected(AdapterView<?> parent) {
        }
    }

    /** A `TextWatcher` whose only interest is the text as it stands after an edit. */
    private abstract static class Watcher implements TextWatcher {
        @Override
        public void beforeTextChanged(CharSequence text, int start, int count, int after) {
        }

        @Override
        public void onTextChanged(CharSequence text, int start, int before, int count) {
        }
    }

    private interface TextAction {
        void run(String text);
    }

    private interface FloatAction {
        void run(float value);
    }
}
