package com.benilla.wotlk;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.TreeSet;

/**
 * `pad.txt` — the pad's mapping — as the page that edits it keeps it.
 *
 * <p>The file is held as the lines it was read from, not as a parsed tree. Every line the page
 * does not understand (a comment, the conversion notes a hand-written file carries, a directive a
 * later client grows) must survive a save untouched, so an edit rewrites or removes only the lines
 * a slot occupies. That is also what keeps the file readable by hand afterwards: the same file, one
 * row changed.
 *
 * <p>The grammar is `crates/benilla-app/src/pad.rs`': a slot row leads with its directive, then the
 * layer (left out for {@code base}), the button, then the target. Later lines for the same slot win,
 * exactly as they do there — the page keeps that rule rather than inventing a second one, so a file
 * written here and a file written by the client mean the same thing line for line.
 */
final class PadProfile {

    /** The layer every button falls back to; the file spells it the same way. */
    static final String BASE_LAYER = "base";

    /** Buttons, spelled as `pad.rs`' `BUTTON_NAMES` spells them; the parser knows no others. */
    static final List<String> BUTTONS = Collections.unmodifiableList(Arrays.asList(
            "south", "east", "west", "north", "c", "z",
            "ltrigger", "ltrigger2", "rtrigger", "rtrigger2",
            "select", "start", "mode", "leftthumb", "rightthumb",
            "dpadup", "dpaddown", "dpadleft", "dpadright"));

    /** Keys, spelled as `pad.rs`' `KEY_NAMES` spells them; a chord is these joined with `-`. */
    static final List<String> KEYS = Collections.unmodifiableList(Arrays.asList(
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
            "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
            "space", "enter", "tab", "escape", "backspace", "delete", "insert",
            "home", "end", "pageup", "pagedown",
            "up", "down", "left", "right",
            "shift", "ctrl", "alt",
            "minus", "equal", "bracketleft", "bracketright",
            "semicolon", "quote", "backslash", "comma", "period", "slash", "backquote",
            "capslock", "numlock", "scrolllock", "printscreen", "pause",
            "num0", "num1", "num2", "num3", "num4", "num5", "num6", "num7", "num8", "num9",
            "numdivide", "nummultiply", "numsubtract", "numadd", "numdecimal", "numenter"));

    /** The mouse buttons a `mouse` row may name. */
    static final List<String> MOUSE_BUTTONS = Collections.unmodifiableList(Arrays.asList(
            "left", "right", "middle"));

    /** The keys that stand in front of another in a chord. */
    static final List<String> MODIFIERS = Collections.unmodifiableList(Arrays.asList(
            "ctrl", "shift", "alt"));

    /** What a button does in its layer. */
    static final class Target {
        static final int COMMAND = 0;
        static final int KEYS = 1;
        static final int MOUSE = 2;
        static final int HELD = 3;
        /**
         * The ring and the half-turn: a button's press opens the ring or spins the character, which
         * `pad.rs` keeps as whole-file directives (`radial <button>`, `turn180 <button>`) rather
         * than as rows in a layer. Both look like a button's action here — that is where a player
         * looks for them — and are written back as the directive they are.
         */
        static final int RADIAL = 4;
        static final int TURN180 = 5;
        /** The one button that acts on whatever the scene offers; `smart <button>` in the file. */
        static final int SMART = 6;

        /** One of the constants above. */
        final int type;

        /**
         * The command, the chord, the mouse button or the layer held, by {@link #type} — the text
         * `pad.txt` spells after the slot, except for {@link #HELD}, whose chord rides in
         * {@link #chord}.
         */
        final String value;

        /** A held layer's chord, `""` for none; unused by the other types. */
        final String chord;

        private Target(int type, String value, String chord) {
            this.type = type;
            this.value = value;
            this.chord = chord;
        }

        static Target command(String command) {
            return new Target(COMMAND, command.trim().toUpperCase(Locale.ROOT), "");
        }

        static Target keys(String chord) {
            return new Target(KEYS, chord, "");
        }

        static Target mouse(String button) {
            return new Target(MOUSE, button, "");
        }

        static Target held(String layer, String chord) {
            return new Target(HELD, layer, chord == null ? "" : chord);
        }

        /** The ring's button. */
        static Target radial() {
            return new Target(RADIAL, "radial", "");
        }

        /** The half-turn's button. */
        static Target turnAround() {
            return new Target(TURN180, "turn180", "");
        }

        /** The smart action's button. */
        static Target smart() {
            return new Target(SMART, "smart", "");
        }
    }

    /**
     * `radial`, `turn180` and `smart` in a row's tail: the client's own three actions, which a
     * `bind` row spells instead of a `Bindings.xml` command, so they answer in any layer and on a
     * hold like a command does.
     */
    private static Target actionTarget(String word) {
        switch (lower(word)) {
            case "radial":
                return Target.radial();
            case "turn180":
                return Target.turnAround();
            case "smart":
                return Target.smart();
            default:
                return null;
        }
    }

    /** One `bind`/`key`/`mouse`/`switch` row: in `layer`, `button` does `target`. */
    static final class Row {
        /** The file line it stands on. */
        final int line;
        final String layer;
        final String button;
        final Target target;

        Row(int line, String layer, String button, Target target) {
            this.line = line;
            this.layer = layer;
            this.button = button;
            this.target = target;
        }
    }

    /** One `long` row: holding `button` past `secs` in `layer` does `target` instead. */
    static final class LongRow {
        final int line;
        final String layer;
        final String button;
        final float secs;
        final Target target;

        LongRow(int line, String layer, String button, float secs, Target target) {
            this.line = line;
            this.layer = layer;
            this.button = button;
            this.secs = secs;
            this.target = target;
        }
    }

    /** The file's lines, edits included; {@link #toText()} writes them back. */
    private final List<String> lines = new ArrayList<>();
    /** Every slot row, in the file's order: a later row for a slot is the one that stands. */
    private final List<Row> rows = new ArrayList<>();
    /** Every `long` row. */
    private final List<LongRow> longs = new ArrayList<>();

    private float stick = 0.18f;
    private float turn = 0.18f;
    private float trigger = 0.35f;
    /** The ring's button, `null` when the player gave none. */
    String radial;
    /** The pad's pointer button, `null` when none. */
    String pointer;
    /** The half-turn button, `null` when none. */
    String turn180;
    /** The smart action's button, `null` when none. */
    String smart;

    /** The directives a button's action can be instead of a row, in the file's order. */
    private static final String[] GLOBAL_HEADS = {"radial", "smart", "turn180"};

    /** Reads a file's text. A blank one is a profile with no rows — the client's defaults stand. */
    static PadProfile parse(String text) {
        PadProfile profile = new PadProfile();
        String body = text == null ? "" : text;
        if (!body.isEmpty() && body.charAt(0) == '\uFEFF') {
            body = body.substring(1);
        }
        for (String line : body.split("\r?\n", -1)) {
            profile.lines.add(line);
        }
        // A file ends with a newline; the split leaves an empty tail behind it, and keeping it
        // would add one blank line on every save.
        while (!profile.lines.isEmpty() && profile.lines.get(profile.lines.size() - 1).trim().isEmpty()) {
            profile.lines.remove(profile.lines.size() - 1);
        }
        profile.rebuild();
        return profile;
    }

    /** The file as it should be written: one line per row, a newline after each. */
    String toText() {
        StringBuilder out = new StringBuilder();
        for (String line : lines) {
            out.append(line).append('\n');
        }
        return out.toString();
    }

    // ===== reading =====

    float stick() {
        return stick;
    }

    float turn() {
        return turn;
    }

    float trigger() {
        return trigger;
    }

    /**
     * Every layer the page offers: {@code base}, then whatever the rows name in the order they
     * first appear — the order the file is written in. A layer is the player's own: nothing here
     * is a layer the client makes up, so a name it holds up nowhere is a name with no rows.
     */
    List<String> layerNames() {
        List<String> out = new ArrayList<>();
        out.add(BASE_LAYER);
        for (Row row : rows) {
            addUnique(out, row.layer);
            // A switch names the layer it brings up, which may have no row of its own yet.
            if (row.target.type == Target.HELD) {
                addUnique(out, row.target.value);
            }
        }
        for (LongRow row : longs) {
            addUnique(out, row.layer);
        }
        return out;
    }

    /** The layer's rows, by button, the file's last word for a button winning as it does there. */
    Map<String, Row> rowsIn(String layer) {
        Map<String, Row> out = new LinkedHashMap<>();
        for (Row row : rows) {
            if (same(row.layer, layer)) {
                out.put(row.button, row);
            }
        }
        return out;
    }

    /** The hold the layer itself names for a button, or `null`. */
    LongRow longFor(String layer, String button) {
        for (LongRow row : longs) {
            if (same(row.layer, layer) && row.button.equalsIgnoreCase(button)) {
                return row;
            }
        }
        return null;
    }

    /**
     * The layer's holds, in the file's order. A button may own one of these with no short-press row
     * at all — the file says `long 0.45 west radial` and nothing else — so the page's list cannot be
     * built from the rows alone or that button has no way back into its dialog.
     */
    List<LongRow> longsIn(String layer) {
        List<LongRow> out = new ArrayList<>();
        for (LongRow row : longs) {
            if (same(row.layer, layer)) {
                out.add(row);
            }
        }
        return out;
    }

    /** The buttons whose hold brings `layer` up. */
    List<String> buttonsHolding(String layer) {
        List<String> out = new ArrayList<>();
        for (Row row : rows) {
            if (row.target.type == Target.HELD && same(row.target.value, layer)) {
                addUnique(out, row.button);
            }
        }
        return out;
    }

    // ===== writing =====

    /** Writes `target` into `(layer, button)`, replacing every line the slot already had. */
    void setSlot(String layer, String button, Target target) {
        // A `switch` is always a base row (`pad.rs` seats it there), so the layer it is picked in
        // cannot be the one it is written in.
        String seat = target.type == Target.HELD ? BASE_LAYER : layer;
        rebuild();
        // A button given a row keeps no whole-file directive: `radial start` outranks the row in the
        // client's own read, so the directive goes when a row takes the button. The same three
        // actions are rows now (`bind <slot> radial`), which a layer and a hold can each have.
        for (String head : GLOBAL_HEADS) {
            if (button != null && button.equalsIgnoreCase(globalButton(head))) {
                setGlobalButton(head, null);
            }
        }
        List<Integer> at = slotLines(seat, button);
        String text = slotText(seat, button, target);
        if (at.isEmpty()) {
            lines.add(insertPoint(seat), text);
        } else {
            int last = at.get(at.size() - 1);
            for (int k = at.size() - 2; k >= 0; k--) {
                lines.remove(at.get(k).intValue());
            }
            lines.set(last - (at.size() - 1), text);
        }
        rebuild();
    }

    /** Removes the button's row in `layer`: the press does nothing there, falling back to base. */
    void removeSlot(String layer, String button) {
        rebuild();
        delete(slotLines(layer, button));
        rebuild();
        // Clearing a button the ring or the half-turn owns clears the directive too: "no action"
        // has to mean that on every layer, and the directive is what the press runs.
        for (String head : GLOBAL_HEADS) {
            if (button != null && button.equalsIgnoreCase(globalButton(head))) {
                setGlobalButton(head, null);
            }
        }
        rebuild();
    }

    /** Writes the hold that turns `button`'s press into `target` after `secs`. */
    void setLong(String layer, String button, float secs, Target target) {
        rebuild();
        List<Integer> at = longLines(layer, button);
        String text = longText(layer, button, secs, target);
        if (at.isEmpty()) {
            lines.add(insertPoint(layer), text);
        } else {
            int last = at.get(at.size() - 1);
            for (int k = at.size() - 2; k >= 0; k--) {
                lines.remove(at.get(k).intValue());
            }
            lines.set(last - (at.size() - 1), text);
        }
        rebuild();
    }

    /** Removes the layer's hold for a button, if it has one. */
    void removeLong(String layer, String button) {
        rebuild();
        delete(longLines(layer, button));
        rebuild();
    }

    /** Rewrites `stick`/`turn`/`trigger`. */
    void setNumber(String head, float value) {
        rebuild();
        String text = head + " " + seconds(value);
        int at = directiveLine(head);
        if (at >= 0) {
            lines.set(at, text);
            rebuild();
            return;
        }
        int seat = 0;
        for (int i = 0; i < lines.size(); i++) {
            String head0 = head0(lines.get(i));
            if ("stick".equals(head0) || "turn".equals(head0) || "trigger".equals(head0)) {
                seat = i + 1;
            }
        }
        lines.add(seat, text);
        rebuild();
    }

    /**
     * Rewrites `radial`/`pointer`/`turn180`; `button` of `null` leaves the directive commented out
     * as the hint the client's own writer leaves in its place.
     */
    void setGlobalButton(String head, String button) {
        rebuild();
        String text = button == null ? hint(head) : head + " " + button;
        int at = directiveLine(head);
        if (at < 0) {
            at = hintLine(head);
        }
        if (at >= 0) {
            lines.set(at, text);
        } else {
            lines.add(insertPoint(BASE_LAYER), text);
        }
        rebuild();
    }

    /**
     * The button that holds `layer`, or none at all: a layer is brought up by one `switch` row, so
     * the buttons that held it before stop, and picking a new one does not leave two ways in.
     */
    void setLayerSwitch(String layer, String button) {
        rebuild();
        List<Integer> drop = new ArrayList<>();
        for (Row row : rows) {
            if (row.target.type == Target.HELD && same(row.target.value, layer)) {
                drop.add(row.line);
            }
        }
        delete(drop);
        rebuild();
        if (button != null) {
            setSlot(BASE_LAYER, button, Target.held(layer, ""));
        }
    }

    /** Removes a layer: its rows, its holds, and every switch that brought it up. */
    void removeLayer(String layer) {
        rebuild();
        List<Integer> drop = new ArrayList<>();
        for (Row row : rows) {
            if (same(row.layer, layer)
                    || (row.target.type == Target.HELD && same(row.target.value, layer))) {
                drop.add(row.line);
            }
        }
        for (LongRow row : longs) {
            if (same(row.layer, layer)) {
                drop.add(row.line);
            }
        }
        delete(drop);
        rebuild();
    }

    // ===== parsing =====

    /** A parsed slot head: the layer it seats in, its button, and where its target starts. */
    private static final class Slot {
        final String layer;
        final String button;
        final int tail;

        Slot(String layer, String button, int tail) {
            this.layer = layer;
            this.button = button;
            this.tail = tail;
        }
    }

    /** Re-reads {@link #rows} and {@link #longs} from {@link #lines}: every edit ends here. */
    private void rebuild() {
        rows.clear();
        longs.clear();
        radial = null;
        pointer = null;
        turn180 = null;
        smart = null;
        for (int i = 0; i < lines.size(); i++) {
            String line = lines.get(i).trim();
            if (line.isEmpty() || line.charAt(0) == '#') {
                continue;
            }
            String[] parts = line.split("\\s+");
            String head = parts[0];
            if ("stick".equals(head)) {
                stick = number(parts, 1, stick, 0f, 0.9f);
            } else if ("turn".equals(head)) {
                turn = number(parts, 1, turn, 0f, 0.9f);
            } else if ("trigger".equals(head)) {
                trigger = number(parts, 1, trigger, 0.05f, 0.95f);
            } else if ("radial".equals(head)) {
                radial = button(parts, 1);
                // The directive *is* the button's action, so it reads as a row of the base layer:
                // the ring works in every layer, and so does its row here.
                if (radial != null) {
                    rows.add(new Row(i, BASE_LAYER, radial, Target.radial()));
                }
            } else if ("pointer".equals(head)) {
                pointer = button(parts, 1);
            } else if ("turn180".equals(head)) {
                turn180 = button(parts, 1);
                if (turn180 != null) {
                    rows.add(new Row(i, BASE_LAYER, turn180, Target.turnAround()));
                }
            } else if ("smart".equals(head)) {
                smart = button(parts, 1);
                if (smart != null) {
                    rows.add(new Row(i, BASE_LAYER, smart, Target.smart()));
                }
            } else if ("bind".equals(head)) {
                Slot slot = slot(parts, 1);
                if (slot != null && slot.tail < parts.length) {
                    Target action = actionTarget(parts[slot.tail]);
                    rows.add(new Row(i, slot.layer, slot.button,
                            action != null ? action : Target.command(parts[slot.tail])));
                }
            } else if ("key".equals(head)) {
                Slot slot = slot(parts, 1);
                if (slot != null) {
                    String chord = join(parts, slot.tail, "-");
                    if (!chord.isEmpty()) {
                        rows.add(new Row(i, slot.layer, slot.button, Target.keys(chord)));
                    }
                }
            } else if ("mouse".equals(head)) {
                Slot slot = slot(parts, 1);
                if (slot != null && slot.tail < parts.length) {
                    String name = lower(parts[slot.tail]);
                    if (MOUSE_BUTTONS.contains(name)) {
                        rows.add(new Row(i, slot.layer, slot.button, Target.mouse(name)));
                    }
                }
            } else if ("switch".equals(head)) {
                // `switch <button> <layer> [<chord>]`: a base row, whatever layer it was typed in.
                if (parts.length < 3) {
                    continue;
                }
                String name = lower(parts[1]);
                if (BUTTONS.contains(name)) {
                    rows.add(new Row(i, BASE_LAYER, name, Target.held(parts[2], join(parts, 3, "-"))));
                }
            } else if ("long".equals(head)) {
                longRow(i, parts);
            }
        }
    }

    private void longRow(int line, String[] parts) {
        int at = 1;
        String layer = BASE_LAYER;
        // A leading token that is not a number names the layer; the hold is always one.
        if (at < parts.length && !isNumber(parts[at])) {
            layer = parts[at];
            at++;
        }
        if (at + 1 >= parts.length || !isNumber(parts[at])) {
            return;
        }
        String name = lower(parts[at + 1]);
        if (!BUTTONS.contains(name)) {
            return;
        }
        Target target = longTarget(parts, at + 2);
        if (target == null) {
            return;
        }
        longs.add(new LongRow(line, layer, name, Float.parseFloat(parts[at]), target));
    }

    /** The target a `long` row's tail names, in the spellings `key` and `mouse` take. */
    private static Target longTarget(String[] parts, int at) {
        if (at >= parts.length) {
            return null;
        }
        if ("key".equals(parts[at])) {
            String chord = join(parts, at + 1, "-");
            return chord.isEmpty() ? null : Target.keys(chord);
        }
        if ("mouse".equals(parts[at])) {
            if (at + 1 >= parts.length) {
                return null;
            }
            String name = lower(parts[at + 1]);
            return MOUSE_BUTTONS.contains(name) ? Target.mouse(name) : null;
        }
        Target action = actionTarget(parts[at]);
        return action != null ? action : Target.command(parts[at]);
    }

    /**
     * A slot head, `[<layer>] <button>`: the form is told apart by the button's name, so a layer
     * may be called anything at all.
     */
    private static Slot slot(String[] parts, int from) {
        if (from < parts.length && BUTTONS.contains(lower(parts[from]))) {
            return new Slot(BASE_LAYER, lower(parts[from]), from + 1);
        }
        if (from + 1 < parts.length && BUTTONS.contains(lower(parts[from + 1]))) {
            return new Slot(parts[from], lower(parts[from + 1]), from + 2);
        }
        return null;
    }

    // ===== formatting =====

    /** The line that writes `target` into `(layer, button)`. */
    private static String slotText(String layer, String button, Target target) {
        String slot = same(layer, BASE_LAYER) ? button : layer + " " + button;
        switch (target.type) {
            case Target.COMMAND:
                return "bind " + slot + " " + target.value;
            // The three actions are the same row as a command, spelled by word (`pad.rs`'s
            // `action_target`): `bind <slot> radial`, `… turn180`, `… smart`.
            case Target.RADIAL:
            case Target.TURN180:
            case Target.SMART:
                return "bind " + slot + " " + target.value;
            case Target.KEYS:
                return "key " + slot + " " + target.value;
            case Target.MOUSE:
                return "mouse " + slot + " " + target.value;
            default:
                // A `switch` takes the button first and the layer second, and no layer of its own.
                return target.chord.isEmpty()
                        ? "switch " + button + " " + target.value
                        : "switch " + button + " " + target.value + " " + target.chord;
        }
    }

    /** The line that makes a hold of `button` do `target` after `secs`. */
    private static String longText(String layer, String button, float secs, Target target) {
        String head = "long " + (same(layer, BASE_LAYER) ? "" : layer + " ") + seconds(secs) + " " + button + " ";
        switch (target.type) {
            case Target.KEYS:
                return head + "key " + target.value;
            case Target.MOUSE:
                return head + "mouse " + target.value;
            default:
                return head + target.value;
        }
    }

    /** The commented-out form the client's own writer leaves for a button nobody claimed. */
    private static String hint(String head) {
        if ("radial".equals(head)) {
            return "# radial start";
        }
        if ("pointer".equals(head)) {
            return "# pointer rightthumb";
        }
        if ("smart".equals(head)) {
            return "# smart select";
        }
        return "# " + head;
    }

    // ===== lines =====

    /** The file lines the slot occupies, in the order they stand. */
    private List<Integer> slotLines(String layer, String button) {
        List<Integer> out = new ArrayList<>();
        for (Row row : rows) {
            if (same(row.layer, layer) && row.button.equalsIgnoreCase(button)) {
                out.add(row.line);
            }
        }
        return out;
    }

    private List<Integer> longLines(String layer, String button) {
        List<Integer> out = new ArrayList<>();
        for (LongRow row : longs) {
            if (same(row.layer, layer) && row.button.equalsIgnoreCase(button)) {
                out.add(row.line);
            }
        }
        return out;
    }

    /** Where a new row for `layer` goes: after the layer's last line, so the file stays grouped. */
    private int insertPoint(String layer) {
        int at = -1;
        for (Row row : rows) {
            if (same(row.layer, layer)) {
                at = Math.max(at, row.line);
            }
        }
        for (LongRow row : longs) {
            if (same(row.layer, layer)) {
                at = Math.max(at, row.line);
            }
        }
        if (at < 0) {
            for (int i = lines.size() - 1; i >= 0; i--) {
                if (!lines.get(i).trim().isEmpty()) {
                    at = i;
                    break;
                }
            }
        }
        return at + 1;
    }

    private void delete(List<Integer> indices) {
        for (Integer index : new TreeSet<>(indices).descendingSet()) {
            lines.remove(index.intValue());
        }
    }

    /** The first line that is a live directive named `head`, or -1. */
    private int directiveLine(String head) {
        for (int i = 0; i < lines.size(); i++) {
            if (head.equals(head0(lines.get(i)))) {
                return i;
            }
        }
        return -1;
    }

    /** The first comment that was left as a hint for `head`, or -1. */
    private int hintLine(String head) {
        for (int i = 0; i < lines.size(); i++) {
            String line = lines.get(i).trim();
            if (!line.startsWith("#")) {
                continue;
            }
            String rest = line.substring(1).trim();
            if (rest.equalsIgnoreCase(head) || rest.toLowerCase(Locale.ROOT).startsWith(head + " ")) {
                return i;
            }
        }
        return -1;
    }

    /** A line's first token, or `""` for a blank line or a comment. */
    private static String head0(String line) {
        String trimmed = line.trim();
        if (trimmed.isEmpty() || trimmed.charAt(0) == '#') {
            return "";
        }
        int space = trimmed.indexOf(' ');
        return space < 0 ? trimmed : trimmed.substring(0, space);
    }

    // ===== small helpers =====

    private static boolean same(String a, String b) {
        return a != null && a.equalsIgnoreCase(b);
    }

    private static String lower(String text) {
        return text.toLowerCase(Locale.ROOT);
    }

    private static String seconds(float value) {
        return String.format(Locale.ROOT, "%.2f", value);
    }

    private static boolean isNumber(String text) {
        try {
            Float.parseFloat(text);
            return true;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    private static float number(String[] parts, int at, float fallback, float low, float high) {
        if (at >= parts.length) {
            return fallback;
        }
        try {
            return Math.max(low, Math.min(high, Float.parseFloat(parts[at])));
        } catch (NumberFormatException e) {
            return fallback;
        }
    }

    /** A button named at `at`, `null` when the token names none. */
    private static String button(String[] parts, int at) {
        if (at >= parts.length) {
            return null;
        }
        String name = lower(parts[at]);
        return BUTTONS.contains(name) ? name : null;
    }

    /** The button a whole-file directive names, by its head (`radial`, `smart`, `turn180`). */
    private String globalButton(String head) {
        if ("radial".equals(head)) {
            return radial;
        }
        return "smart".equals(head) ? smart : turn180;
    }

    private static String join(String[] parts, int from, String separator) {
        StringBuilder out = new StringBuilder();
        for (int i = from; i < parts.length; i++) {
            if (out.length() > 0) {
                out.append(separator);
            }
            out.append(parts[i]);
        }
        return out.toString();
    }

    private static void addUnique(List<String> out, String value) {
        for (String existing : out) {
            if (existing.equalsIgnoreCase(value)) {
                return;
            }
        }
        out.add(value);
    }
}
