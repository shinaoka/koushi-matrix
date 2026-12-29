//! A visible call must take its text from the catalogue: a new English
//! literal in one of these calls fails this test.

use std::{fs, path::Path};

const CALLS: &[&str] = &[
    ".label(",
    ".tooltip(",
    ".child(",
    ".placeholder(",
    "accessibility_label(",
    "push_notification(",
    "PopupMenuItem::new(",
    "SharedString::from(",
];

/// (file, literal) pairs that are not words for a user.
const ALLOWED: &[(&str, &str)] = &[
    // Format hints and the product's name, the same in every language.
    ("settings/history_export.rs", "YYYY-MM-DD"),
    ("composer/schedule.rs", "YYYY-MM-DD HH:MM"),
    ("settings/assistants.rs", "@name:example.org"),
    ("session.rs", "KOUSHI"),
];

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn looks_like_words(literal: &str) -> bool {
    let mut run = 0;
    for c in literal.chars() {
        run = if c.is_ascii_alphabetic() { run + 1 } else { 0 };
        if run >= 2 {
            return true;
        }
    }
    false
}

#[test]
fn visible_calls_take_no_english_literal() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut found = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        let text = text.split("#[cfg(test)]").next().unwrap();
        let name = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for call in CALLS {
            for (at, _) in text.match_indices(call) {
                let rest = text[at + call.len()..].trim_start();
                let Some(rest) = rest.strip_prefix('"') else {
                    continue;
                };
                let Some(end) = rest.find('"') else { continue };
                let literal = &rest[..end];
                if looks_like_words(literal) && !ALLOWED.contains(&(name.as_str(), literal)) {
                    let line = text[..at].matches('\n').count() + 1;
                    found.push(format!("{name}:{line}: {call}\"{literal}\""));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "English text in a visible call; use i18n::t with a catalogue id:\n{}",
        found.join("\n")
    );
}
