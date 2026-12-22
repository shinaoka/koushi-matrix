//! Turns the shipping client's message catalogue into one JSON file, so that
//! product text keeps a single owner. The TypeScript objects are flat lists of
//! `"id": "text",`, whose strings are valid JSON strings.

use std::{collections::BTreeMap, env, fs, path::Path};

const SOURCES: [(&str, &str, &str); 5] = [
    ("en", "messages.ts", "const en: Catalog = {"),
    ("ja", "messages.ts", "const ja: Catalog = {"),
    ("ko", "messages.ko.ts", "const ko: Catalog = {"),
    ("zh-Hans", "messages.zhHans.ts", "const zhHans: Catalog = {"),
    ("zh-Hant", "messages.zhHant.ts", "const zhHant: Catalog = {"),
];

fn main() {
    let dir =
        Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../apps/desktop/src/i18n");
    println!("cargo:rerun-if-changed=build.rs");
    let mut catalogs = BTreeMap::new();
    for (locale, file, start) in SOURCES {
        let path = dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path).expect("message catalogue");
        let body = source.split_once(start).expect("catalogue start").1;
        catalogs.insert(locale, entries(body, file));
    }
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("messages.json");
    fs::write(out, serde_json::to_vec(&catalogs).unwrap()).unwrap();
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
