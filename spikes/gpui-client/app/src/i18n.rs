//! Product text, from the shipping client's catalogue (see `build.rs`).
//!
//! `t("composer.send")`, `tf("action.close", &[("title", name)])`, and
//! `tn("some.count", n)`, which picks the `…One` sibling for exactly one.
//! The language is Core's setting; views read it when they render.

use std::{
    collections::HashMap,
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui_kit::SharedString;
use koushi_state::{CatalogLocale, LocaleSettings, resolve_catalog_locale};

type Catalog = HashMap<String, SharedString>;

static CATALOGS: LazyLock<HashMap<String, Catalog>> = LazyLock::new(|| {
    serde_json::from_str::<HashMap<String, HashMap<String, String>>>(include_str!(concat!(
        env!("OUT_DIR"),
        "/messages.json"
    )))
    .expect("build.rs wrote the catalogue")
    .into_iter()
    .map(|(locale, texts)| {
        let texts = texts.into_iter().map(|(id, text)| (id, text.into()));
        (locale, texts.collect())
    })
    .collect()
});

const TAGS: [&str; 5] = ["en", "ja", "zh-Hans", "zh-Hant", "ko"];
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// Follows Core's language setting. True when the language changed.
pub fn set_locale(settings: &LocaleSettings) -> bool {
    let index = match resolve_catalog_locale(settings) {
        CatalogLocale::En | CatalogLocale::Pseudo => 0,
        CatalogLocale::Ja => 1,
        CatalogLocale::ZhHans => 2,
        CatalogLocale::ZhHant => 3,
        CatalogLocale::Ko => 4,
    };
    ACTIVE.swap(index, Ordering::Relaxed) != index
}

/// The BCP 47 tag of the language in use.
pub fn language_tag() -> &'static str {
    TAGS[ACTIVE.load(Ordering::Relaxed)]
}

fn lookup(id: &str) -> Option<SharedString> {
    let find = |tag: &str| CATALOGS.get(tag)?.get(id).cloned();
    find(language_tag()).or_else(|| find("en"))
}

/// The text of `id`. An unknown id shows itself; a test keeps that from
/// happening for the ids written in this crate.
pub fn t(id: &str) -> SharedString {
    lookup(id).unwrap_or_else(|| {
        debug_assert!(false, "unknown message id {id}");
        id.to_owned().into()
    })
}

/// The text of `id` with its `{name}` placeholders filled. Values are
/// inserted as they are, never searched for placeholders themselves.
pub fn tf(id: &str, values: &[(&str, &str)]) -> SharedString {
    let template = t(id);
    let mut out = String::with_capacity(template.len());
    let mut rest: &str = &template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let hit = after.find('}').and_then(|close| {
            let (_, value) = values.iter().find(|(name, _)| *name == &after[..close])?;
            Some((close, value))
        });
        match hit {
            Some((close, value)) => {
                out.push_str(&rest[..open]);
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

/// A count message; `{count}` is filled in.
pub fn tn(id: &str, count: u64) -> SharedString {
    let one = format!("{id}One");
    let id = if count == 1 && lookup(&one).is_some() {
        &one
    } else {
        id
    };
    tf(id, &[("count", &count.to_string())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn every_language_is_read_whole() {
        let en = &CATALOGS["en"];
        assert!(en.len() > 2000);
        for tag in TAGS {
            let own = &CATALOGS[tag];
            assert!(own.len() > 2000, "{tag}: {}", own.len());
            assert!(own.keys().all(|id| en.contains_key(id)), "{tag}");
        }
    }

    #[core::prelude::v1::test]
    fn values_are_not_searched_for_placeholders() {
        assert_eq!(tf("action.close", &[("title", "{title}")]), "Close {title}");
    }

    /// Every literal id passed to `t`, `tf` or `tn` in this crate exists.
    #[core::prelude::v1::test]
    fn ids_in_the_source_exist() {
        let mut unknown = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.ends_with("i18n.rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                for call in ["t(", "tf(", "tn("] {
                    for (at, _) in source.match_indices(call) {
                        let before = source[..at].chars().next_back();
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                            continue;
                        }
                        let after = source[at + call.len()..].trim_start();
                        let Some(id) = after.strip_prefix('"').and_then(|s| s.split('"').next())
                        else {
                            continue;
                        };
                        if !CATALOGS["en"].contains_key(id) {
                            unknown.push(format!("{}: {id}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(unknown.is_empty(), "{unknown:#?}");
    }
}
