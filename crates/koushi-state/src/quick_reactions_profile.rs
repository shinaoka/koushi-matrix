use serde::{Deserialize, Serialize};

use crate::state::SettingsValues;

/// Built-in fallback quick reactions used when the user has not customized the
/// bar and has fewer than [`DEFAULT_QUICK_REACTION_COUNT`] recent emojis (#2013).
///
/// The strings match `@matrix-org/emojibase-bindings` verbatim so selections
/// from the full picker and the default quick bar share one Matrix reaction key.
pub const DEFAULT_QUICK_REACTIONS: [&str; 6] = [
    "\u{1f44d}\u{fe0f}",
    "\u{2705}\u{fe0f}",
    "\u{1f602}",
    "\u{2764}\u{fe0f}",
    "\u{1f389}",
    "\u{1f440}",
];

/// Number of reactions shown in the default (uncustomized) quick-reaction bar.
pub const DEFAULT_QUICK_REACTION_COUNT: usize = DEFAULT_QUICK_REACTIONS.len();

/// Rust-resolved quick-reaction bar contents for the current settings (#2013).
///
/// React renders this projection directly and never computes fallback defaults
/// or merges `recent_emojis` locally.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct QuickReactionsProfile {
    pub reactions: Vec<String>,
    pub is_customized: bool,
}

impl std::fmt::Debug for QuickReactionsProfile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QuickReactionsProfile")
            .field("reaction_count", &self.reactions.len())
            .field("is_customized", &self.is_customized)
            .finish()
    }
}

fn reaction_dedup_base(value: &str) -> String {
    value
        .chars()
        .filter(|&ch| ch != '\u{fe0f}' && ch != '\u{fe0e}')
        .collect()
}

/// Resolve the ordered reactions for the quick-reaction bar from Rust settings.
///
/// When the user has customized `quick_reactions`, their canonicalized list is
/// returned verbatim. Otherwise the bar defaults to the account's frequently
/// used emojis (`composer.recent_emojis`) padded with [`DEFAULT_QUICK_REACTIONS`]
/// up to [`DEFAULT_QUICK_REACTION_COUNT`] items.
pub fn resolve_quick_reactions_profile(values: &SettingsValues) -> QuickReactionsProfile {
    if let Some(custom) = &values.quick_reactions.reactions {
        return QuickReactionsProfile {
            reactions: custom.clone(),
            is_customized: true,
        };
    }

    let mut reactions = Vec::with_capacity(DEFAULT_QUICK_REACTION_COUNT);
    for emoji in &values.composer.recent_emojis {
        if reactions.len() == DEFAULT_QUICK_REACTION_COUNT {
            break;
        }
        if !reactions.iter().any(|existing| existing == emoji) {
            reactions.push(emoji.clone());
        }
    }
    for fallback in DEFAULT_QUICK_REACTIONS {
        if reactions.len() == DEFAULT_QUICK_REACTION_COUNT {
            break;
        }
        let fallback_base = reaction_dedup_base(fallback);
        if !reactions
            .iter()
            .any(|existing| reaction_dedup_base(existing) == fallback_base)
        {
            reactions.push(fallback.to_owned());
        }
    }

    QuickReactionsProfile {
        reactions,
        is_customized: false,
    }
}
