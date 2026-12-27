//! The dialogue-text size step: the host's multiplier on the *reading* text — the gossip dialog,
//! the quest frames and the chat frame — where a phone's stock faces need a bigger run of words.
//! The scope is the topmost named ancestor of the text's owner: the stock files name every frame
//! inside those windows with the window's prefix, so one prefix test covers the window's whole
//! subtree, and nothing else in the UI moves. Not a reference feature — the reference's text
//! sizes are the FrameXML's own — so the host's `1.0` default is the client's exact behaviour.

use crate::widget::FrameHandle;

use super::model::Model;

/// Whether this global frame name is one the dialogue-text step scales: the gossip dialog, the
/// quest frames (their descriptions, and the log's) and the chat frame's lines.
pub(crate) fn is_dialogue_frame(name: &str) -> bool {
    name.starts_with("GossipFrame")
        || name.starts_with("QuestFrame")
        || name.starts_with("QuestLogFrame")
        || name.starts_with("ChatFrame")
}

/// The multiplier the text owned by `start` (a frame, or a region's owner) draws at: the nearest
/// named ancestor's [`is_dialogue_frame`], else `1.0`. `1.0` in the model itself short-circuits —
/// the walk is only paid when the player moved the dial off the client's own size.
pub(crate) fn dialogue_scale(model: &Model, start: Option<FrameHandle>) -> f32 {
    if model.dialog_font == 1.0 {
        return 1.0;
    }
    let Some(mut frame) = start else {
        return 1.0;
    };
    while let Some(f) = model.arena.frame(frame) {
        if let Some(name) = &f.name {
            return if is_dialogue_frame(name) {
                model.dialog_font
            } else {
                1.0
            };
        }
        match f.parent {
            Some(p) => frame = p,
            None => return 1.0,
        }
    }
    1.0
}
