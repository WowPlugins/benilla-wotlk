#!/usr/bin/env python3
"""Convert a `steamlike` controller profile into benilla's `pad.txt`.

`steamlike` (a Windows-side pad-to-keyboard injector) stores its mapping as v3 JSON: an action
set per game, a common layer plus up to 50 named operation layers, and per button a mapping that
is a keyboard key, a mouse click, a layer switch, or a stick action. benilla's pad speaks the same
shapes ([`crates/benilla-app/src/pad.rs`]'s `key`, `mouse`, `switch` and `pointer` rows), so the
translation is nearly one to one:

    KeyboardKey(keyCode)            -> key   [<layer>] <button> <key>
    KeyboardKey + subCommands       -> key   [<layer>] <button> <key>-<sub>...   (a chord)
    NumpadKey(keyCode)              -> key   [<layer>] <button> num<n>
    MouseClick(LEFT|RIGHT|MIDDLE)   -> mouse [<layer>] <button> <button name>
    SwitchLayer(layer)              -> switch <button> <layer>
    SwitchLayerAndKey(layer, key)   -> switch <button> <layer> <key>
    LookAround / MouseMove          -> (the stick's own role; `pointer <button>` for a cursor)
    LongPressAction(key|mouse)      -> long [<layer>] 0.45 <button> <key ...|mouse ...>
    TurnAround                      -> turn180 <button>

What has no benilla form is written out as a `#`-commented line naming what was dropped, so the
conversion is a starting profile to finish by hand, never a silent loss: mouse toggles and locks,
scroll, the overlay/keyboard toggles, sub-command blocks that switch layers, and the two-key combo
switches.

    scripts/steamlike-import.py steamlike_config.json            # to the terminal
    scripts/steamlike-import.py steamlike_config.json -o pad.txt # to a file

The result belongs in `$BENILLA_HOME/pad.txt` (the config root benilla writes its prefs in).
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

# `ControllerButton` -> the pad's own button name (`crate::pad`'s `BUTTON_NAMES`).
BUTTONS = {
    "A": "south",
    "B": "east",
    "X": "west",
    "Y": "north",
    "LEFT_SHOULDER": "ltrigger2",
    "RIGHT_SHOULDER": "rtrigger2",
    "LEFT_TRIGGER_CLICK": "ltrigger",
    "RIGHT_TRIGGER_CLICK": "rtrigger",
    "LEFT_STICK_CLICK": "leftthumb",
    "RIGHT_STICK_CLICK": "rightthumb",
    "MENU": "start",
    "OPTIONS": "select",
    "GUIDE": "mode",
    "DPAD_UP": "dpadup",
    "DPAD_DOWN": "dpaddown",
    "DPAD_LEFT": "dpadleft",
    "DPAD_RIGHT": "dpadright",
    # TOUCHPAD_CLICK: no pad button here reports it (`bevy`'s GamepadButton has none).
}

# `injection.MouseButton` -> the pad's spelling.
MOUSE = {"LEFT": "left", "RIGHT": "right", "MIDDLE": "middle"}

# Android `KeyEvent.KEYCODE_*` -> the pad's key names. Letters, digits and F-keys are computed;
# the rest are the client's own spellings where it has one.
KEYS = {
    4: None,  # BACK: no keyboard equivalent.
    19: "up",
    20: "down",
    21: "left",
    22: "right",
    55: "comma",
    56: "period",
    57: "alt",
    58: "alt",
    59: "shift",
    60: "shift",
    61: "tab",
    62: "space",
    66: "enter",
    67: "backspace",
    68: "backquote",
    69: "minus",
    70: "equal",
    71: "bracketleft",
    72: "bracketright",
    73: "backslash",
    74: "semicolon",
    75: "quote",
    76: "slash",
    92: "pageup",
    93: "pagedown",
    111: "escape",
    113: "ctrl",
    114: "ctrl",
    115: "capslock",
    116: "scrolllock",
    122: "end",
    123: "home",
    124: "insert",
    143: "numlock",
}

# `MappingTypes.KeyMapping.SHIFT_SYMBOL_OFFSET`: a shifted digit or symbol is encoded as
# 1000 + the plain key's code.
SHIFT_SYMBOL_OFFSET = 1000

NUMPAD = {
    144: "num0",
    145: "num1",
    146: "num2",
    147: "num3",
    148: "num4",
    149: "num5",
    150: "num6",
    151: "num7",
    152: "num8",
    153: "num9",
    154: "numdivide",
    155: "nummultiply",
    156: "numsubtract",
    157: "numadd",
    158: "numdecimal",
    160: "numenter",
}


def key_name(code: int) -> str | None:
    """An Android key code as the pad's key name, or `None` when it has no keyboard form."""
    # A shifted symbol is the shift key held under the plain one: `shift-1` for `!`.
    if code >= SHIFT_SYMBOL_OFFSET:
        base = key_name(code - SHIFT_SYMBOL_OFFSET)
        return f"shift-{base}" if base else None
    if 29 <= code <= 54:  # KEYCODE_A..KEYCODE_Z
        return chr(ord("a") + code - 29)
    if 7 <= code <= 16:  # KEYCODE_0..KEYCODE_9
        return str(code - 7)
    if 131 <= code <= 142:  # KEYCODE_F1..KEYCODE_F12
        return f"f{code - 131 + 1}"
    if code in NUMPAD:
        return NUMPAD[code]
    return KEYS.get(code)


def chord(action: dict, sub_commands: list[int]) -> list[str] | None:
    """A keyboard action and its sub-commands as one chord, or `None` if a key has no name."""
    codes = []
    if action.get("type") in ("keyboard", "numpadKey"):
        codes.append(action["keyCode"])
    codes.extend(sub_commands)
    names = [key_name(code) for code in codes]
    if not names or any(name is None for name in names):
        return None
    return names


def slot(layer: str, button: str) -> str:
    """A row's `<layer> <button>` head, or just the button in the common layer."""
    return button if layer == "base" else f"{layer} {button}"


def long_target(action: dict, sub: list[int]) -> str | None:
    """A long-press action as the tail of a `long` row: a key chord, a mouse click, or a command.

    What has no row form (a layer switch, a stick action) answers `None`, and the caller writes
    the line as dropped.
    """
    kind = action.get("type")
    if kind in ("keyboard", "numpadKey"):
        names = chord(action, sub)
        return None if names is None else "key " + "-".join(names)
    if kind == "mouse":
        button = MOUSE.get(action.get("button", ""))
        return None if button is None else f"mouse {button}"
    return None


def layer_name(name: str, is_common: bool) -> str:
    """A steamlike layer's name as a pad.txt one: `Common` is the base layer, and spaces (a name
    the file could not read back) become underscores."""
    if is_common:
        return "base"
    return "_".join(name.split()) or "Layer"


def convert(config: dict) -> tuple[list[str], str]:
    """The profile's lines and a note about what the active action set is, from a parsed config."""
    action_sets = config.get("actionSets") or []
    if not action_sets:
        raise SystemExit("steamlike-import: the config has no action sets")
    active_name = config.get("activeActionSet")
    active = next((s for s in action_sets if s.get("name") == active_name), action_sets[0])

    globals_ = config.get("globalSettings") or {}
    deadzone = float(globals_.get("deadzone", 0.15))
    dropped: list[str] = []
    body: list[str] = []
    # Every button a base row already speaks for: the pointer needs one that is free.
    used: set[str] = set()

    layers = [(active.get("commonLayer") or {}, True)]
    layers += [(layer, False) for layer in active.get("layers") or []]
    for layer, is_common in layers:
        name = layer_name(layer.get("name", ""), is_common)
        rows: list[str] = []
        for button_name, mapping in (layer.get("buttonMappings") or {}).items():
            button = BUTTONS.get(button_name)
            if button is None:
                dropped.append(f"# {name}:{button_name}: no such pad button")
                continue
            action = mapping.get("action") or {}
            sub = mapping.get("subCommands") or []
            kind = action.get("type")
            where = f"{name}:{button_name}"
            if mapping.get("longPressAction"):
                long_text = long_target(action=mapping["longPressAction"], sub=sub)
                if long_text is None:
                    dropped.append(f"# {where}: long-press action has no pad form")
                else:
                    # `long [<layer>] <secs> <button> <target>`: the layer leads, as `bind` does,
                    # so a hold inside a layer is that layer's and base keeps its own.
                    head = "long" if is_common else f"long {name}"
                    rows.append(f"{head} 0.45 {button} {long_text}")
            if kind in ("keyboard", "numpadKey"):
                names = chord(action, sub)
                if names is None:
                    dropped.append(f"# {where}: key code(s) with no keyboard name")
                else:
                    rows.append(f"key {slot(name, button)} {'-'.join(names)}")
                    if is_common:
                        used.add(button)
            elif kind == "mouse":
                mouse = MOUSE.get(action.get("button", ""))
                if mouse is None:
                    dropped.append(f"# {where}: mouse button {action.get('button')}")
                else:
                    rows.append(f"mouse {slot(name, button)} {mouse}")
                    if is_common:
                        used.add(button)
            elif kind == "switchLayer":
                rows.append(f"switch {button} {layer_name(action['layerName'], False)}")
                used.add(button)
            elif kind == "switchLayerAndKey":
                key = key_name(action.get("keyCode", -1))
                target = layer_name(action["layerName"], False)
                if key is None:
                    rows.append(f"switch {button} {target}")
                else:
                    rows.append(f"switch {button} {target} {key}")
                used.add(button)
            elif kind in ("none", None):
                pass
            elif kind in ("mouseMove", "lookAround"):
                # The sticks' own roles: the left one walks, the right one is the camera, and the
                # pointer is the `pointer` row above.
                dropped.append(f"# {where}: {kind} — the sticks' own role here")
            elif kind in ("turn180", "turnAround"):
                rows.append(f"turn180 {button}")
                used.add(button)
            else:
                dropped.append(f"# {where}: {kind} has no pad form")
        if rows:
            body.append(f"# steamlike layer {layer.get('name')!r}")
            body.extend(rows)
            body.append("")

    for combo in active.get("comboSwitches") or []:
        dropped.append(
            f"# combo {combo.get('first')}+{combo.get('second')} -> "
            f"{combo.get('layer')}: two-key switches have no pad form"
        )

    # The cursor: steamlike moves it with a stick action, and this pad's pointer is toggled by a
    # button — the first one the profile leaves free, so the conversion comes with a working cursor.
    pointer = next(
        (
            button
            for button in (
                "rightthumb",
                "leftthumb",
                "mode",
                "select",
                "start",
                "ltrigger2",
                "rtrigger2",
            )
            if button not in used
        ),
        None,
    )
    lines = [
        "# benilla pad profile, converted from a steamlike v3 profile.",
        f"# action set: {active.get('name')}",
        "# re-read a second after an edit; `stick`/`turn`/`trigger` are fractions of full travel.",
        f"stick {deadzone:.2}",
        f"turn {deadzone:.2}",
        "trigger 0.35",
    ]
    if pointer:
        lines.append(f"pointer {pointer}")
    else:
        lines.append("# pointer rightthumb")
        dropped.append("# pointer: every candidate button is taken; give it one by hand")
    lines.append("")
    lines.extend(body)
    # A slot the profile never fills keeps what the defaults bind, which is worth saying out loud.
    kept = [b for b in ("south", "east", "west", "north", "start", "select") if b not in used]
    if kept:
        dropped.append(
            "# unbound here, so benilla's own default stands: " + ", ".join(kept)
        )
    if dropped:
        lines.append("# dropped in conversion:")
        lines.extend(dropped)
    return lines, active.get("name", "")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Convert a steamlike v3 controller profile to benilla's pad.txt."
    )
    parser.add_argument("config", type=Path, help="steamlike_config.json")
    parser.add_argument(
        "-o",
        "--out",
        type=Path,
        help="where to write the profile (default: the terminal)",
    )
    args = parser.parse_args(argv)
    try:
        config = json.loads(args.config.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as e:
        print(f"steamlike-import: {args.config}: {e}", file=sys.stderr)
        return 1
    lines, name = convert(config)
    text = "\n".join(lines) + "\n"
    if args.out:
        args.out.write_text(text, encoding="utf-8")
        print(f"steamlike-import: {name!r} -> {args.out}", file=sys.stderr)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
