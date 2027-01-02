//! `chat_message_at`, the band hit-test behind the touch layer's chat long-press: the message
//! under a point, laid exactly as the extract paints it.

use super::common::script;
use crate::script::UiScript;

fn chat() -> UiScript {
    let mut s = script();
    s.run(
        r#"
        Chat = CreateFrame("ScrollingMessageFrame", "Chat")
        Chat:SetPoint("BOTTOMLEFT", 0, 0) Chat:SetWidth(300) Chat:SetHeight(100)
        Chat:AddMessage("first")
        Chat:AddMessage("second")
        "#,
    )
    .unwrap();
    s.resolve();
    s
}

/// The bottom band is the newest message; a point off every band answers nothing. The default
/// font's pitch is 14 at scale 1, so the bottom band spans y 0..14 of the pane at the bottom edge.
#[test]
fn the_point_hits_the_band_the_extract_would_paint() {
    let s = chat();
    assert_eq!(
        s.chat_message_at(150.0, 7.0).as_deref(),
        Some("second"),
        "the bottom band is the newest message"
    );
    assert!(
        s.chat_message_at(150.0, 7000.0).is_none(),
        "a point above the pane hits nothing"
    );
    assert!(
        s.chat_message_at(5000.0, 7.0).is_none(),
        "a point right of the pane hits nothing"
    );
}

/// A hidden frame's lines draw nothing and hit nothing, exactly as the extract paints none.
#[test]
fn a_hidden_frame_hides_its_bands() {
    let mut s = chat();
    s.run("Chat:Hide()").unwrap();
    s.resolve();
    assert!(s.chat_message_at(150.0, 7.0).is_none());
}

/// A faded line holds its band's space but paints nothing; the hit answers nothing, so a
/// long-press on an empty pane cannot copy a ghost.
#[test]
fn a_faded_line_hits_nothing() {
    let mut s = script();
    s.run(
        r#"
        Chat = CreateFrame("ScrollingMessageFrame", "Chat")
        Chat:SetPoint("BOTTOMLEFT", 0, 0) Chat:SetWidth(300) Chat:SetHeight(100)
        Chat:SetTimeVisible(0.01) Chat:SetFadeDuration(0)
        Chat:AddMessage("gone")
        "#,
    )
    .unwrap();
    s.resolve();
    for _ in 0..5 {
        s.tick(1.0);
    }
    assert!(s.chat_message_at(150.0, 7.0).is_none());
}
