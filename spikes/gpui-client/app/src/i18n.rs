//! Product text, from the shipping client's catalogue (see `build.rs`).
//!
//! `t("composer.send")`, `tf("action.close", &[("title", name)])`, and
//! `tn("some.count", n)`, which picks the `…One` sibling for exactly one.
//! The language is Core's setting; views read it when they render.

use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use gpui_kit::SharedString;
use koushi_state::{
    CatalogLocale, LocaleSettings, resolve_catalog_locale, timeline_notice_template_by_id,
};

type Catalog = HashMap<String, SharedString>;

/// A language the interface can be shown in. The table is made by `build.rs`.
pub struct Language {
    /// Its BCP 47 tag.
    pub tag: &'static str,
    /// Its name in itself: who looks for it can read this one.
    pub name: &'static str,
    pub english: &'static str,
    json: &'static str,
    /// Parsed when first shown, so languages nobody uses cost no memory.
    texts: OnceLock<Catalog>,
}

impl Language {
    const fn new(
        tag: &'static str,
        name: &'static str,
        english: &'static str,
        json: &'static str,
    ) -> Self {
        let texts = OnceLock::new();
        Self {
            tag,
            name,
            english,
            json,
            texts,
        }
    }

    fn texts(&self) -> &Catalog {
        self.texts.get_or_init(|| {
            serde_json::from_str::<HashMap<String, String>>(self.json)
                .expect("build.rs wrote the catalogue")
                .into_iter()
                .map(|(id, text)| (id, text.into()))
                .collect()
        })
    }
}

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static PSEUDO: AtomicBool = AtomicBool::new(false);

/// Follows Core's language setting. True when the language changed.
pub fn set_locale(settings: &LocaleSettings) -> bool {
    let locale = resolve_catalog_locale(settings);
    // `KOUSHI_GPUI_STRETCH=1` stretches the texts of a driven window.
    #[cfg(feature = "driver")]
    let locale = match std::env::var_os("KOUSHI_GPUI_STRETCH") {
        Some(_) => CatalogLocale::Pseudo,
        None => locale,
    };
    // Core names a catalogue by its tag, so a new language needs no line here.
    let index = serde_json::to_value(locale)
        .ok()
        .and_then(|tag| LANGUAGES.iter().position(|own| tag == own.tag))
        .unwrap_or(0);
    let pseudo = locale == CatalogLocale::Pseudo;
    // The kit's own few words, such as the months of a calendar.
    gpui_kit::component::set_locale(match LANGUAGES[index].tag {
        "zh-Hans" => "zh-CN",
        "zh-Hant" => "zh-HK",
        tag => tag,
    });
    let changed = PSEUDO.swap(pseudo, Ordering::Relaxed) != pseudo;
    ACTIVE.swap(index, Ordering::Relaxed) != index || changed
}

/// The BCP 47 tag of the language in use.
pub fn language_tag() -> &'static str {
    LANGUAGES[ACTIVE.load(Ordering::Relaxed)].tag
}

fn catalog_locale_for_tag(tag: &str) -> Option<CatalogLocale> {
    match tag {
        "en" => Some(CatalogLocale::En),
        "ja" => Some(CatalogLocale::Ja),
        "ko" => Some(CatalogLocale::Ko),
        "zh-Hans" => Some(CatalogLocale::ZhHans),
        "zh-Hant" => Some(CatalogLocale::ZhHant),
        _ => None,
    }
}

fn active_catalog_locale() -> CatalogLocale {
    if PSEUDO.load(Ordering::Relaxed) {
        return CatalogLocale::En;
    }
    catalog_locale_for_tag(LANGUAGES[ACTIVE.load(Ordering::Relaxed)].tag)
        .unwrap_or(CatalogLocale::En)
}

/// Whether `id`'s sentence starts with `{sender}`, so the row's bold name is
/// the sentence's subject rather than a prefix before a separate sentence.
pub fn starts_with_sender(id: &str) -> bool {
    if let Some(template) = timeline_notice_template_by_id(CatalogLocale::En, id) {
        return template.starts_with("{sender}");
    }
    let own = &LANGUAGES[ACTIVE.load(Ordering::Relaxed)];
    own.texts()
        .get(id)
        .or_else(|| LANGUAGES[0].texts().get(id))
        .is_some_and(|text| text.starts_with("{sender}"))
}

/// Native-client texts introduced while `apps/desktop` is frozen (#2780).
/// Kept here in every language so the shared catalogue is not edited.
fn native_text(id: &str, tag: &str) -> Option<&'static str> {
    let texts: [(&str, [&str; 5]); 21] = [
        (
            "accountTabs.moreAccounts",
            [
                "More accounts ({count})",
                "他のアカウント（{count}）",
                "다른 계정 ({count})",
                "更多账号（{count}）",
                "更多帳號（{count}）",
            ],
        ),
        (
            "indexing.roomSection",
            [
                "Message search indexing",
                "メッセージ検索インデックス",
                "메시지 검색 인덱싱",
                "消息搜索索引",
                "訊息搜尋索引",
            ],
        ),
        (
            "indexing.effectiveState",
            [
                "Effective state",
                "有効な状態",
                "유효 상태",
                "有效状态",
                "有效狀態",
            ],
        ),
        (
            "indexing.effectiveEnabled",
            [
                "Indexed locally",
                "ローカルでインデックス済み",
                "로컬 인덱싱됨",
                "已在本地建立索引",
                "已在本機建立索引",
            ],
        ),
        (
            "indexing.effectiveDisabled",
            [
                "Not indexed locally",
                "ローカルでインデックスしない",
                "로컬 인덱싱 안 함",
                "不在本地建立索引",
                "不在本機建立索引",
            ],
        ),
        (
            "indexing.inherit",
            ["Inherit", "継承", "상속", "继承", "繼承"],
        ),
        (
            "indexing.allow",
            [
                "Index",
                "インデックスする",
                "인덱싱",
                "建立索引",
                "建立索引",
            ],
        ),
        (
            "indexing.disable",
            [
                "Don't index",
                "インデックスしない",
                "인덱싱 안 함",
                "不建立索引",
                "不建立索引",
            ],
        ),
        (
            "indexing.inheritedFromSpace",
            [
                "Inherited from Space: {space}",
                "Space から継承: {space}",
                "Space에서 상속됨: {space}",
                "继承自 Space：{space}",
                "繼承自 Space：{space}",
            ],
        ),
        (
            "indexing.explicitRoom",
            [
                "Set for this room",
                "このルームの設定",
                "이 방 설정",
                "此房间的设置",
                "此房間的設定",
            ],
        ),
        (
            "indexing.accountDefault",
            [
                "Using the account default",
                "アカウントの既定を使用",
                "계정 기본값 사용",
                "使用账户默认值",
                "使用帳戶預設值",
            ],
        ),
        (
            "indexing.roomHelp",
            [
                "Only local search indexing changes. Sync, timeline loading and message storage stay unchanged.",
                "変わるのはローカル検索のインデックスのみです。同期、タイムライン表示、メッセージ保存は変わりません。",
                "로컬 검색 인덱싱만 바뀝니다. 동기화, 타임라인 로딩, 메시지 저장은 그대로입니다.",
                "仅改变本地搜索索引；同步、时间线加载和消息存储保持不变。",
                "僅改變本機搜尋索引；同步、時間軸載入和訊息儲存保持不變。",
            ],
        ),
        (
            "indexing.spaceSection",
            [
                "Message search indexing",
                "メッセージ検索インデックス",
                "메시지 검색 인덱싱",
                "消息搜索索引",
                "訊息搜尋索引",
            ],
        ),
        (
            "indexing.spaceDisable",
            [
                "Don't index rooms in this Space",
                "この Space のルームをインデックスしない",
                "이 Space의 방을 인덱싱 안 함",
                "不索引此 Space 中的房间",
                "不索引此 Space 中的房間",
            ],
        ),
        (
            "indexing.spaceDisabledHint",
            [
                "Joined rooms in this Space, including nested Spaces, are not indexed locally unless a room explicitly allows it.",
                "この Space に参加しているルーム（入れ子の Space を含む）は、ルームが明示的に許可しない限りローカルでインデックスされません。",
                "이 Space에 참여한 방(중첩 Space 포함)은 방이 명시적으로 허용하지 않는 한 로컬 인덱싱되지 않습니다.",
                "此 Space 中已加入的房间（包括嵌套 Space）不会在本地建立索引，除非房间明确允许。",
                "此 Space 中已加入的房間（包括巢狀 Space）不會在本機建立索引，除非房間明確允許。",
            ],
        ),
        (
            "indexing.spaceDefaultHint",
            [
                "Rooms in this Space use their own setting or the account default.",
                "この Space のルームは各ルームの設定またはアカウントの既定を使用します。",
                "이 Space의 방은 각 방 설정 또는 계정 기본값을 사용합니다.",
                "此 Space 中的房间使用各自设置或账户默认值。",
                "此 Space 中的房間使用各自設定或帳戶預設值。",
            ],
        ),
        (
            "indexing.spaceInheritedFromSpace",
            [
                "Inherited from Space: {space}",
                "Space から継承: {space}",
                "Space에서 상속됨: {space}",
                "继承自 Space：{space}",
                "繼承自 Space：{space}",
            ],
        ),
        (
            "dialog.inviteAlreadyInRoom",
            [
                "Already in the room",
                "既にルームにいます",
                "이미 방에 있음",
                "已在房间中",
                "已在聊天室中",
            ],
        ),
        (
            "dialog.inviteInvitedToRoom",
            [
                "Already invited to the room",
                "既にルームに招待されています",
                "이미 방에 초대됨",
                "已受邀加入房间",
                "已受邀加入聊天室",
            ],
        ),
        (
            "dialog.inviteInvitedToSpace",
            [
                "Already invited to the Space",
                "既にスペースに招待されています",
                "이미 스페이스에 초대됨",
                "已受邀加入空间",
                "已受邀加入空間",
            ],
        ),
        (
            "timeline.copyImage",
            [
                "Copy image",
                "画像をコピー",
                "이미지 복사",
                "复制图片",
                "複製圖片",
            ],
        ),
    ];
    let index = match tag {
        "en" => 0,
        "ja" => 1,
        "ko" => 2,
        "zh-Hans" => 3,
        "zh-Hant" => 4,
        _ => 0,
    };
    texts
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, values)| values[index])
}

fn lookup(id: &str) -> Option<SharedString> {
    if let Some(template) = timeline_notice_template_by_id(active_catalog_locale(), id) {
        return Some(if PSEUDO.load(Ordering::Relaxed) {
            stretched(template).into()
        } else {
            template.into()
        });
    }
    let tag = LANGUAGES[ACTIVE.load(Ordering::Relaxed)].tag;
    if let Some(text) = native_text(id, tag) {
        return Some(if PSEUDO.load(Ordering::Relaxed) {
            stretched(text).into()
        } else {
            text.into()
        });
    }
    let own = &LANGUAGES[ACTIVE.load(Ordering::Relaxed)];
    let text = own
        .texts()
        .get(id)
        .or_else(|| LANGUAGES[0].texts().get(id))?;
    Some(if PSEUDO.load(Ordering::Relaxed) {
        stretched(text).into()
    } else {
        text.clone()
    })
}

/// English as long as the longest translations, for finding places where a
/// text does not fit before such a language exists. Core's `en-XA` setting.
fn stretched(text: &str) -> String {
    let mut out = String::from("[");
    let mut name = false;
    for c in text.chars() {
        name = c == '{' || (name && c != '}');
        out.push(match c {
            'a' if !name => 'á',
            'e' if !name => 'é',
            'i' if !name => 'í',
            'o' if !name => 'ö',
            'u' if !name => 'ü',
            c => c,
        });
    }
    // Short texts grow the most: "Edit" is "Bearbeiten".
    let length = text.chars().count();
    let more = if length <= 10 { length } else { length * 2 / 5 };
    out.extend(
        " one two three four five six seven"
            .chars()
            .cycle()
            .take(more),
    );
    out.push(']');
    out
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
    fill(&t(id), values)
}

/// `tf` in the language with `tag`, for a text written to someone who reads
/// another one than the user. An unknown tag or id falls back to English.
pub fn tf_in(tag: &str, id: &str, values: &[(&str, &str)]) -> SharedString {
    let language = LANGUAGES
        .iter()
        .find(|l| l.tag == tag)
        .unwrap_or(&LANGUAGES[0]);
    let template = catalog_locale_for_tag(tag)
        .and_then(|locale| timeline_notice_template_by_id(locale, id))
        .map(SharedString::from)
        .or_else(|| language.texts().get(id).cloned())
        .or_else(|| LANGUAGES[0].texts().get(id).cloned())
        .unwrap_or_else(|| id.to_owned().into());
    fill(&template, values)
}

fn fill(template: &str, values: &[(&str, &str)]) -> SharedString {
    let mut out = String::with_capacity(template.len());
    let mut rest: &str = template;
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

/// Fails when a catalogue lacks `id` itself; `t` would hide that with English.
#[cfg(test)]
pub(crate) fn assert_in_every_catalogue(id: &str) {
    for language in &LANGUAGES {
        assert!(
            language.texts().contains_key(id) || native_text(id, language.tag).is_some(),
            "{}: {id}",
            language.tag
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn every_language_is_read_whole() {
        let en = LANGUAGES[0].texts();
        assert_eq!(LANGUAGES[0].tag, "en");
        for language in &LANGUAGES {
            let own = language.texts();
            assert!(own.len() > 2000, "{}: {}", language.tag, own.len());
            assert!(own.keys().all(|id| en.contains_key(id)), "{}", language.tag);
        }
    }

    /// Choosing any language of the table really shows it: Core knows its tag.
    #[core::prelude::v1::test]
    fn core_knows_every_language() {
        for language in &LANGUAGES {
            let settings = LocaleSettings {
                language_tag: Some(language.tag.to_owned()),
                ..Default::default()
            };
            let resolved = serde_json::to_value(resolve_catalog_locale(&settings)).unwrap();
            assert_eq!(resolved, language.tag);
        }
    }

    #[core::prelude::v1::test]
    fn stretched_text_is_longer_and_keeps_its_placeholders() {
        assert_eq!(stretched("Edit"), "[Edít one]");
        let text = stretched("Close {title} for everybody in the room");
        assert!(text.contains("{title}"), "{text}");
        assert!(text.chars().count() > 50, "{text}");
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
                        if !LANGUAGES[0].texts().contains_key(id)
                            && timeline_notice_template_by_id(CatalogLocale::En, id).is_none()
                            && native_text(id, "en").is_none()
                        {
                            unknown.push(format!("{}: {id}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(unknown.is_empty(), "{unknown:#?}");
    }
}
