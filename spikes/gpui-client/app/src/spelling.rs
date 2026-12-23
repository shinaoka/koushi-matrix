//! Spell checking of messages while they are written, by the system's own
//! checker. What is written stays on this computer. Only macOS has one here.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::{ops::Range, rc::Rc};

use gpui_kit::{App, SharedString, component::input::SpellChecker};

/// A message longer than this is not checked: every change checks all of it.
const MAX_CHECKED: usize = 20_000;
/// More marks than this help nobody, such as in text of an unknown language.
const MAX_FOUND: usize = 200;

/// The checker for a new message field, if this system has one.
pub fn checker() -> Option<Rc<dyn SpellChecker>> {
    #[cfg(target_os = "macos")]
    return macos::System::new().map(|system| Rc::new(Prose(system)) as Rc<dyn SpellChecker>);
    #[cfg(not(target_os = "macos"))]
    None
}

/// What finds misspelled words in plain text.
trait Dictionary {
    fn misspelled(&self, text: &str) -> Vec<Range<usize>>;
    fn guesses(&self, word: &str) -> Vec<String>;
    fn learn(&self, word: &str);
}

/// Checks the words of a message, not its code, formulas, links and names.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
struct Prose<D>(D);

impl<D: Dictionary> SpellChecker for Prose<D> {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        if text.len() > MAX_CHECKED {
            return Vec::new();
        }
        self.0.misspelled(&prose(text))
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        self.0.guesses(word).into_iter().map(Into::into).collect()
    }

    fn learn(&self, word: &str, _: &mut App) {
        self.0.learn(word);
    }
}

/// `text` with spaces, byte for byte, in place of what is not prose.
fn prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    if rest.starts_with('/') {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        blank(&mut out, end);
        rest = &rest[end..];
    }
    let mut at_word_start = true;
    while let Some(c) = rest.chars().next() {
        let end = skipped(rest, c, at_word_start);
        if end > 0 {
            blank(&mut out, end);
            rest = &rest[end..];
            at_word_start = false;
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            at_word_start = !c.is_alphanumeric();
        }
    }
    out
}

fn blank(out: &mut String, len: usize) {
    out.extend(std::iter::repeat_n(' ', len));
}

/// The length of what begins here and is not prose, or zero.
fn skipped(rest: &str, c: char, at_word_start: bool) -> usize {
    let word = || rest.find(char::is_whitespace).unwrap_or(rest.len());
    match c {
        // Code, up to as many backticks as it began with.
        '`' | '$' => {
            let fence = &rest[..rest.len() - rest.trim_start_matches(c).len()];
            let body = &rest[fence.len()..];
            match body.find(fence) {
                Some(at) => fence.len() + at + fence.len(),
                // An unfinished block; a single mark may just be a character.
                None if fence.len() > 1 => rest.len(),
                None => 0,
            }
        }
        '@' | '#' if at_word_start => word(),
        ':' => {
            let name = rest[1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+')))
                .unwrap_or(rest.len() - 1);
            if name > 0 && rest[1 + name..].starts_with(':') {
                name + 2
            } else {
                0
            }
        }
        _ if at_word_start && c.is_ascii_alphabetic() => {
            let end = word();
            let link = rest[..end].contains("://") || rest[..end].starts_with("www.");
            if link { end } else { 0 }
        }
        _ => 0,
    }
}

/// The byte range of `len` UTF-16 units from `start` in `text`.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn byte_range(text: &str, start: usize, len: usize) -> Option<Range<usize>> {
    let (mut units, mut from) = (0, None);
    for (at, c) in text
        .char_indices()
        .map(|(at, c)| (at, Some(c)))
        .chain([(text.len(), None)])
    {
        if units == start {
            from = Some(at);
        }
        if units == start + len {
            return from.map(|from| from..at);
        }
        units += c.map_or(0, char::len_utf16);
    }
    None
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ops::Range;

    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSRange, NSString};

    use super::{Dictionary, MAX_FOUND, byte_range};

    pub struct System(Retained<NSSpellChecker>);

    impl System {
        /// None off the main thread, where AppKit is not to be used.
        pub fn new() -> Option<Self> {
            MainThreadMarker::new()?;
            Some(Self(NSSpellChecker::sharedSpellChecker()))
        }
    }

    impl Dictionary for System {
        fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
            let string = NSString::from_str(text);
            let (mut found, mut start) = (Vec::new(), 0usize);
            while found.len() < MAX_FOUND {
                let range = self
                    .0
                    .checkSpellingOfString_startingAt(&string, start as isize);
                // It begins again from the top once it has reached the end.
                if range.length == 0 || range.location < start {
                    break;
                }
                start = range.location + range.length;
                found.extend(byte_range(text, range.location, range.length));
            }
            found
        }

        fn guesses(&self, word: &str) -> Vec<String> {
            let string = NSString::from_str(word);
            let all = NSRange::new(0, string.length());
            self.0
                .guessesForWordRange_inString_language_inSpellDocumentWithTag(all, &string, None, 0)
                .map(|guesses| guesses.iter().take(5).map(|g| g.to_string()).collect())
                .unwrap_or_default()
        }

        fn learn(&self, word: &str) {
            self.0.learnWord(&NSString::from_str(word));
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn only_prose_is_checked_and_places_stay() {
        for (text, left) in [
            ("a `cod` b", "a       b"),
            ("a $\\frak x$ b", "a           b"),
            ("costs $5 now", "costs $5 now"),
            ("```\nfn mian\n", "            "),
            (
                "see https://exmaple.invalid/x ok",
                "see                           ok",
            ),
            ("@membr hello", "       hello"),
            ("a :tada: b", "a        b"),
            ("at 10:30: go", "at 10     go"),
            ("/me wavse", "    wavse"),
            ("and/or this", "and/or this"),
        ] {
            let checked = prose(text);
            assert_eq!(checked.len(), text.len(), "{text}");
            assert_eq!(checked, left, "{text}");
        }
        let checked = prose("日本語 `コード` helo");
        assert_eq!(checked.find("helo"), "日本語 `コード` helo".find("helo"));
    }

    #[test]
    fn places_are_turned_from_utf_16_to_bytes() {
        let text = "日🎉 helo";
        assert_eq!(byte_range(text, 4, 4), Some(8..12));
        assert_eq!(&text[8..12], "helo");
        assert_eq!(byte_range(text, 0, 1), Some(0..3));
        // Inside a pair, and past the end.
        assert_eq!(byte_range(text, 2, 1), None);
        assert_eq!(byte_range(text, 4, 40), None);
    }
}
