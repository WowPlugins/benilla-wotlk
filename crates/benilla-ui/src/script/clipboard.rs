//! `CopyToClipboard(text)`, the one verb that reaches the OS pasteboard from Lua: an addon or a
//! script hands it a message, the engine strips the markup the clipboard must not carry, and the
//! host — whose [`super::HostAsk`] loop owns the pasteboard — writes what is left. 1.12 has no
//! such call; it is benilla's own, named after the later clients' (`SetClipboardText`) job.
//!
//! The stripped markup is what a chat line is printed with: `|cffRRGGBB..|r` colours, `|T..|t`
//! icons and the bare `|Xx` escape codes go, a `|H..|h[label]|h` hyperlink keeps its `[label]` —
//! the clipboard text of an item link is its label, as every forum paste shows it. A copy always
//! says so in the chat frame: a touch device shows no other sign, and an addon caller copying a
//! line the user asked for deserves the same visible receipt.

use mlua::{Lua, Value};

/// The markup-free copy of `text`. Byte-scanned, not regexed: the codes are two bytes plus a
/// fixed payload, and the scan leaves every other byte — UTF-8 continuation ones included —
/// alone.
pub fn clean_markup(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'|' {
            let Some(tag) = b.get(i + 1).copied() else {
                break; // a trailing lone `|`: nothing after it, so nothing to keep
            };
            match tag {
                // `|c` + 8 hex digits; `|cffRRGGBB` is the addon form, `|cFFRRGGBB` the engine's.
                b'c' if hex8(b, i + 2) => i += 10,
                // A malformed `|c`: drop the two bytes, keep what follows.
                b'c' | b'r' | b'h' => i += 2,
                // `|Hdata|h[label]|h`: the clipboard keeps the label. A link the caller never
                // closed runs to the end, its label all of it.
                b'H' => match find(b, i + 2, b"|h") {
                    Some(h1) => {
                        let payload = h1 + 2;
                        let end = find(b, payload, b"|h").unwrap_or(b.len());
                        out.push_str(&clean_markup(&text[payload..end]));
                        i = (end + 2).min(b.len());
                    }
                    None => i += 2,
                },
                // `|Ticon..|t`: an icon has no text to keep.
                b'T' => i = find(b, i + 2, b"|t").map_or(b.len(), |t| t + 2),
                // Every other two-byte escape (`|n`, `|C` …): dropped, as 1.12's chat would
                // print nothing for it either.
                _ => i += 2,
            }
        } else {
            // One UTF-8 character whole, so a continuation byte never splits. A truncated tail
            // (a byte promising more than the string holds) takes what is left.
            let len = utf8_len(b[i]).min(b.len() - i);
            out.push_str(&text[i..i + len]);
            i += len;
        }
    }
    out
}

/// Whether `b[at..at+8]` is eight hex digits (or the slice runs out, which is not).
fn hex8(b: &[u8], at: usize) -> bool {
    b.get(at..at + 8)
        .is_some_and(|d| d.iter().all(|c| c.is_ascii_hexdigit()))
}

/// The first offset at or past `from` where `needle` starts.
fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    (from..=b.len().saturating_sub(needle.len())).find(|&i| &b[i..i + needle.len()] == needle)
}

/// The UTF-8 continuation length of a lead byte: 1..4, and 1 for anything malformed.
fn utf8_len(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    lua.globals().set(
        "CopyToClipboard",
        lua.create_function(|lua, text: Value| {
            // `tostring`'s discipline, as `AddMessage` applies it: any value's copyable text,
            // and a nil an empty copy.
            let text = match &text {
                Value::Nil => String::new(),
                Value::String(s) => s.to_string_lossy(),
                other => other.to_string()?,
            };
            let clean = clean_markup(&text);
            let copied = matches!(
                super::calls::ask_host(lua, &super::HostAsk::CopyToClipboard(clean)),
                Some(super::HostAnswer::Done)
            );
            if copied {
                // The receipt, in the chat frame: the copy's only visible sign on a device
                // without a pasteboard UI of its own.
                let _ = lua
                    .load(r#"if DEFAULT_CHAT_FRAME then DEFAULT_CHAT_FRAME:AddMessage("Copied to clipboard.", 1.0, 1.0, 0.0) end"#)
                    .exec();
            }
            Ok(copied)
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::clean_markup;

    #[test]
    fn plain_text_passes_whole() {
        assert_eq!(clean_markup("hello world"), "hello world");
        assert_eq!(clean_markup("你好，世界"), "你好，世界");
        assert_eq!(clean_markup(""), "");
    }

    #[test]
    fn a_colour_code_and_its_close_go() {
        assert_eq!(clean_markup("|cffFF7F0ASamson|r says hi"), "Samson says hi");
        assert_eq!(clean_markup("|cFFFF0000red|r"), "red");
        // An unclosed colour still leaves its text.
        assert_eq!(clean_markup("|cff00FF00green"), "green");
        // A malformed colour (short hex) drops only the `|c`, keeping its tail.
        assert_eq!(clean_markup("|cFFREDx rest"), "FFREDx rest");
    }

    #[test]
    fn a_hyperlink_keeps_its_label() {
        assert_eq!(
            clean_markup("|Hitem:19019:0:0:0|h[Warglaive of Azzinoth]|h"),
            "[Warglaive of Azzinoth]"
        );
        assert_eq!(
            clean_markup("look |Hplayer:Milhouse|h[Milhouse]|h!"),
            "look [Milhouse]!"
        );
        // An unclosed link keeps everything past its `|h`.
        assert_eq!(clean_markup("|Hitem:1|h[left"), "[left");
    }

    #[test]
    fn an_icon_and_other_escapes_go() {
        assert_eq!(clean_markup("|TInterface\\\\Icons\\\\INV_Misc_Note_01:0|t note"), " note");
        assert_eq!(clean_markup("line1|nline2"), "line1line2");
        // A lone `|` at the very end goes.
        assert_eq!(clean_markup("stray|"), "stray");
        // And an unknown two-byte code goes, keeping its tail.
        assert_eq!(clean_markup("a|Xb"), "ab");
    }

    #[test]
    fn the_whole_soup_reduces_to_what_a_paste_shows() {
        let chat = "|cffFF7F0A[Hlaughter]: |Hitem:22727:0:0:0|h[Sunfire Elixir]|h for 12g|r";
        assert_eq!(clean_markup(chat), "[Hlaughter]: [Sunfire Elixir] for 12g");
    }
}
