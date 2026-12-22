//! `:shortcode` completion: the query under the caret and the matching emoji,
//! from the Unicode set and from the custom emoji of the room's image packs.

use std::ops::Range;

/// The `:query` that ends at `cursor`: its byte range (colon included) and the
/// text after the colon. The colon must start a word, and at least two
/// characters of the name must be typed, so `12:30`, `http://` and a lone
/// colon open nothing.
pub fn shortcode_query(text: &str, cursor: usize) -> Option<(Range<usize>, String)> {
    let before = text.get(..cursor)?;
    let colon = before.rfind(':')?;
    let query = &before[colon + 1..];
    if query.chars().count() < 2
        || query.chars().count() > 32
        || !query
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '+' | '-'))
    {
        return None;
    }
    if before[..colon]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    Some((colon..cursor, query.to_owned()))
}

/// One completion: what replaces `:query`, and how it is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiSuggestion {
    /// The emoji itself, or `:name:` for a custom emoji.
    pub insert: String,
    /// The list's left column: the emoji, or the start of a custom name.
    pub glyph: String,
    pub name: String,
}

/// How well `name` matches `query` (lower case): 0 exact, 1 prefix, 2 inside.
fn rank(name: &str, query: &str) -> Option<u8> {
    if name == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// Up to `limit` completions for `query`: custom emoji (name, pack order)
/// first when they match at least as well, then Unicode shortcodes.
pub fn suggestions(query: &str, custom: &[(String, String)], limit: usize) -> Vec<EmojiSuggestion> {
    let query = query.to_lowercase();
    let mut ranked: Vec<(u8, usize, EmojiSuggestion)> = Vec::new();
    let mut order = 0;
    for (shortcode, _body) in custom {
        if let Some(rank) = rank(&shortcode.to_lowercase(), &query) {
            ranked.push((
                rank,
                order,
                EmojiSuggestion {
                    insert: format!(":{shortcode}:"),
                    glyph: shortcode.chars().take(2).collect(),
                    name: shortcode.clone(),
                },
            ));
            order += 1;
        }
    }
    for emoji in emojis::iter() {
        if emoji
            .skin_tone()
            .is_some_and(|t| t != emojis::SkinTone::Default)
        {
            continue;
        }
        let best = emoji
            .shortcodes()
            .filter_map(|name| rank(name, &query).map(|r| (r, name)))
            .min_by_key(|(r, _)| *r);
        if let Some((rank, name)) = best {
            ranked.push((
                rank,
                order,
                EmojiSuggestion {
                    insert: emoji.as_str().to_owned(),
                    glyph: emoji.as_str().to_owned(),
                    name: name.to_owned(),
                },
            ));
            order += 1;
        }
    }
    ranked.sort_by_key(|(rank, order, s)| (*rank, s.name.len(), *order));
    ranked.into_iter().map(|(_, _, s)| s).take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn query_needs_a_word_start_and_two_letters() {
        assert_eq!(shortcode_query("hi :sm", 6), Some((3..6, "sm".into())));
        assert_eq!(shortcode_query(":tada", 5), Some((0..5, "tada".into())));
        assert_eq!(shortcode_query("12:30", 5), None);
        assert_eq!(shortcode_query("http://x", 8), None);
        assert_eq!(shortcode_query("hi :s", 5), None);
        assert_eq!(shortcode_query("hi :sm ile", 10), None);
        assert_eq!(shortcode_query("a:smile", 7), None);
    }

    #[core::prelude::v1::test]
    fn exact_then_prefix_then_inside_and_custom_first_on_ties() {
        let custom = vec![("tada_cat".to_owned(), String::new())];
        let found = suggestions("tada", &custom, 8);
        assert_eq!(found[0].glyph, "🎉");
        assert!(found.iter().any(|s| s.insert == ":tada_cat:"));
        let ties = suggestions("smile", &[("smile".into(), String::new())], 3);
        assert_eq!(ties[0].insert, ":smile:");
    }

    #[core::prelude::v1::test]
    fn the_limit_is_respected_and_nonsense_finds_nothing() {
        assert_eq!(suggestions("sm", &[], 4).len(), 4);
        assert!(suggestions("qqqqqzzz", &[], 4).is_empty());
    }
}
