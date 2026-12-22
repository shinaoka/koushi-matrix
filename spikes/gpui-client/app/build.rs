//! Turns the shipping client's message catalogue into one JSON file for each
//! language and the table of languages, so that product text keeps a single
//! owner. The TypeScript objects are flat lists of `"id": "text",`, whose
//! strings are valid JSON strings.

use std::{collections::BTreeMap, env, fmt::Write as _, fs, path::Path};

/// Every language, in one place: a new one is one line here (and one variant
/// of Core's `CatalogLocale`). Its BCP 47 tag, its own name, its English name,
/// and where its texts are.
const LANGUAGES: [(&str, &str, &str, &str, &str); 5] = [
    (
        "en",
        "English",
        "English",
        "messages.ts",
        "const en: Catalog = {",
    ),
    (
        "ja",
        "日本語",
        "Japanese",
        "messages.ts",
        "const ja: Catalog = {",
    ),
    (
        "ko",
        "한국어",
        "Korean",
        "messages.ko.ts",
        "const ko: Catalog = {",
    ),
    (
        "zh-Hans",
        "简体中文",
        "Simplified Chinese",
        "messages.zhHans.ts",
        "const zhHans: Catalog = {",
    ),
    (
        "zh-Hant",
        "繁體中文",
        "Traditional Chinese",
        "messages.zhHant.ts",
        "const zhHant: Catalog = {",
    ),
];

fn main() {
    let dir =
        Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../apps/desktop/src/i18n");
    let out = env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    let mut table = format!(
        "/// English is the first; texts another language lacks come from it.\n\
         pub static LANGUAGES: [Language; {}] = [",
        LANGUAGES.len()
    );
    for (tag, name, english, file, start) in LANGUAGES {
        let path = dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path).expect("message catalogue");
        let body = source.split_once(start).expect("catalogue start").1;
        let texts = Path::new(&out).join(format!("messages.{tag}.json"));
        fs::write(&texts, serde_json::to_vec(&entries(body, file)).unwrap()).unwrap();
        writeln!(
            table,
            "Language::new({tag:?}, {name:?}, {english:?}, include_str!({texts:?})),"
        )
        .unwrap();
    }
    table.push_str("];");
    fs::write(Path::new(&out).join("languages.rs"), table).unwrap();
}

fn entries(body: &str, file: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut id: Option<String> = None;
    let mut rest = body;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',' || c == ':');
        if rest.starts_with('}') {
            return map;
        }
        // Texts a language lacks fall back to English at run time.
        if let Some(after) = rest.strip_prefix("...en") {
            rest = after;
            continue;
        }
        if rest.starts_with("//") {
            rest = rest.split_once('\n').expect("comment end").1;
            continue;
        }
        let mut strings = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let text = strings
            .next()
            .and_then(Result::ok)
            .unwrap_or_else(|| panic!("{file}: not a string: {:.60}", rest));
        rest = &rest[strings.byte_offset()..];
        match id.take() {
            Some(id) => drop(map.insert(id, text)),
            None => id = Some(text),
        }
    }
}
