//! Conversions between the input's text-with-tokens and Core's document, and
//! the `@` query under the caret.

use std::ops::Range;

use gpui_kit::{
    SharedString,
    component::input::{InlineToken, InputContent},
};
use koushi_gpui_bridge::state::{ComposerDocument, ComposerInline, MentionTarget};

/// The token id that carries a mention target through the input.
pub fn token_id(target: &MentionTarget) -> String {
    match target {
        MentionTarget::User { user_id, .. } => format!("u:{user_id}"),
        MentionTarget::Room { room_id, .. } => format!("r:{room_id}"),
        MentionTarget::RoomMention { .. } => "room".to_owned(),
    }
}

fn label_of(target: &MentionTarget) -> &str {
    match target {
        MentionTarget::User { display_label, .. }
        | MentionTarget::Room { display_label, .. }
        | MentionTarget::RoomMention { display_label } => display_label,
    }
}

fn clean_label(label: &str) -> String {
    let label: String = label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let label = label.trim();
    if label.is_empty() {
        "?".into()
    } else {
        label.into()
    }
}

pub fn mention_token(target: &MentionTarget) -> InlineToken {
    InlineToken::new(
        token_id(target),
        SharedString::from(format!("@{}", clean_label(label_of(target)))),
    )
}

fn target_of(id: &str, text: &str) -> MentionTarget {
    let display_label = text.strip_prefix('@').unwrap_or(text).to_owned();
    if let Some(user_id) = id.strip_prefix("u:") {
        MentionTarget::User {
            user_id: user_id.to_owned(),
            display_label,
        }
    } else if let Some(room_id) = id.strip_prefix("r:") {
        MentionTarget::Room {
            room_id: room_id.to_owned(),
            display_label,
        }
    } else {
        MentionTarget::RoomMention { display_label }
    }
}

/// The document the input shows, with surrounding blank space removed.
pub fn to_document(content: &InputContent) -> ComposerDocument {
    let text = content.text();
    let mut inlines = Vec::new();
    let mut at = 0;
    for span in content.tokens() {
        let range = span.range();
        if range.start > at {
            inlines.push(ComposerInline::Text {
                text: text[at..range.start].to_owned(),
            });
        }
        let token = span.token();
        inlines.push(ComposerInline::Mention {
            target: target_of(token.id(), token.text()),
            display_label: token
                .text()
                .strip_prefix('@')
                .unwrap_or(token.text())
                .to_owned(),
        });
        at = range.end;
    }
    if at < text.len() {
        inlines.push(ComposerInline::Text {
            text: text[at..].to_owned(),
        });
    }
    trim(inlines)
}

fn trim(mut inlines: Vec<ComposerInline>) -> ComposerDocument {
    if let Some(ComposerInline::Text { text }) = inlines.first_mut() {
        *text = text.trim_start().to_owned();
    }
    if let Some(ComposerInline::Text { text }) = inlines.last_mut() {
        *text = text.trim_end().to_owned();
    }
    inlines.retain(|i| !matches!(i, ComposerInline::Text { text } if text.is_empty()));
    ComposerDocument::new(inlines)
}

/// The text and tokens that show `document` in the input.
pub fn to_content(document: &ComposerDocument) -> InputContent {
    let mut text = String::new();
    let mut tokens = Vec::new();
    for inline in &document.inlines {
        match inline {
            ComposerInline::Text { text: part } => text.push_str(part),
            ComposerInline::Mention { target, .. } => {
                let token = mention_token(target);
                let start = text.len();
                text.push_str(token.text());
                tokens.push((start..text.len(), token));
            }
        }
    }
    let mut content = InputContent::new(text);
    for (range, token) in tokens {
        match content.clone().with_token(range, token) {
            Ok(next) => content = next,
            Err(_) => return InputContent::new(document.plain_body()),
        }
    }
    content
}

/// The `@query` that ends at `cursor`: its byte range and the text after `@`.
/// The `@` must start a word, so addresses like `a@b` do not open a list.
pub fn mention_query(text: &str, cursor: usize) -> Option<(Range<usize>, String)> {
    let before = text.get(..cursor)?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().any(char::is_whitespace) || query.chars().count() > 32 {
        return None;
    }
    if before[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    Some((at..cursor, query.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn mention_query_needs_a_word_start() {
        assert_eq!(mention_query("hi @ab", 6), Some((3..6, "ab".into())));
        assert_eq!(mention_query("@", 1), Some((0..1, String::new())));
        assert_eq!(mention_query("a@b", 3), None);
        assert_eq!(mention_query("@ab cd", 6), None);
    }

    #[core::prelude::v1::test]
    fn mentions_round_trip_through_the_input() {
        let target = MentionTarget::User {
            user_id: "@m:example.invalid".into(),
            display_label: "Member 1".into(),
        };
        let document = ComposerDocument::new(vec![
            ComposerInline::Text { text: "hi ".into() },
            ComposerInline::Mention {
                target: target.clone(),
                display_label: "Member 1".into(),
            },
            ComposerInline::Text { text: " ok".into() },
        ]);
        assert_eq!(to_document(&to_content(&document)), document);
        assert_eq!(document.mention_intent().targets, vec![target]);
    }
}
