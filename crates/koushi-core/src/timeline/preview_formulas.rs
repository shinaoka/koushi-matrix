//! Where a one-line preview shows a formula the sender marked as one
//! (`data-mx-maths`). A `$` in plain text alone never makes a formula: prices
//! would become one.

use std::ops::Range;

use koushi_state::PreviewFormula;
use matrix_sdk::ruma::html::{Html, NodeRef};

use super::item_projection::SPOILER_PREVIEW_MASK;

const MARK: &str = "data-mx-maths";
/// How plain fallbacks write a formula, the longer marks first.
const DELIMITERS: [(&str, &str); 4] = [("$$", "$$"), ("$", "$"), ("\\[", "\\]"), ("\\(", "\\)")];

/// `html` is the message's formatted body, `preview` the text made from it or
/// from its plain fallback. A formula that is cut off or hidden is left out.
pub fn preview_formulas(preview: &str, html: Option<&str>) -> Vec<PreviewFormula> {
    let Some(html) = html.filter(|html| html.contains(MARK)) else {
        return Vec::new();
    };
    let html = super::html_sanitize::sanitize_matrix_html(html, &[]);
    let dom = Html::parse(&html);
    let masked = preview.contains(SPOILER_PREVIEW_MASK) && has_spoiler_element(dom.children());
    let mut walk = Walk::default();
    walk.nodes(dom.children(), masked);
    let mut found: Vec<PreviewFormula> = Vec::new();
    let mut from = 0;
    // Where the HTML text after the last found formula starts.
    let mut walk_from = 0;
    let markdown_skipped = std::cell::OnceCell::new();
    for formula in &walk.formulas {
        let range = if masked {
            // A different projection can shift offsets around the mask, so bare
            // matches require the exact masked walk text; delimited TeX can
            // still be matched after skipping literal repetitions.
            (preview == walk.text && !formula.range.is_empty())
                .then(|| formula.range.clone())
                .or_else(|| {
                    let skipped =
                        markdown_skipped.get_or_init(|| markdown_non_text_ranges(preview));
                    walk.written(preview, from, walk_from, formula, None, skipped)
                })
        } else {
            let skipped = markdown_skipped.get_or_init(|| markdown_non_text_ranges(preview));
            let expected = occurrences(preview, &formula.text)
                .filter(|range| !within_any(range, skipped))
                .nth(formula.nth);
            walk.written(
                preview,
                from,
                walk_from,
                formula,
                expected.as_ref(),
                skipped,
            )
            .or_else(|| expected.filter(|range| range.start >= from))
        };
        if let Some(range) = range {
            from = range.end;
            walk_from = formula.range.end;
            found.push(PreviewFormula {
                range,
                tex: formula.tex.clone(),
            });
        }
    }
    found
}

fn has_spoiler_element(nodes: impl Iterator<Item = NodeRef>) -> bool {
    for node in nodes {
        let Some(element) = node.as_element() else {
            continue;
        };
        if element
            .attrs
            .borrow()
            .iter()
            .any(|attr| attr.name.local.as_ref() == "data-mx-spoiler")
            || has_spoiler_element(node.children())
        {
            return true;
        }
    }
    false
}

struct Formula {
    tex: String,
    text: String,
    /// How often `text` occurs before this formula.
    nth: usize,
    range: Range<usize>,
}

#[derive(Default)]
struct Walk {
    text: String,
    formulas: Vec<Formula>,
}

impl Walk {
    /// Where `preview` writes `formula` with delimiters, after skipping the
    /// repetitions that are literal text in the HTML.
    fn written(
        &self,
        preview: &str,
        from: usize,
        walk_from: usize,
        formula: &Formula,
        expected: Option<&Range<usize>>,
        skipped: &[Range<usize>],
    ) -> Option<Range<usize>> {
        let literals: Vec<usize> = all_delimited(&self.text, walk_from, &formula.tex, &[])
            .filter(|literal| {
                !self.formulas.iter().any(|marked| {
                    literal.start < marked.range.end && marked.range.start < literal.end
                })
            })
            .map(|literal| literal.start)
            .collect();
        let before = literals
            .iter()
            .filter(|start| **start < formula.range.start)
            .count();
        let candidate = all_delimited(preview, from, &formula.tex, skipped).nth(before)?;
        // With only the literals in sight, an earlier visible fallback is the formula.
        if let Some(expected) = expected
            && expected.start >= from
            && expected.end <= candidate.start
            && all_delimited(preview, from, &formula.tex, skipped).count() <= literals.len()
        {
            return None;
        }
        Some(candidate)
    }

    fn nodes(&mut self, nodes: impl Iterator<Item = NodeRef>, masked: bool) {
        for node in nodes {
            if let Some(text) = node.as_text() {
                self.text.push_str(&text.borrow());
                continue;
            }
            let Some(element) = node.as_element() else {
                continue;
            };
            let attrs = element.attrs.borrow();
            if attrs
                .iter()
                .any(|attr| attr.name.local.as_ref() == "data-mx-spoiler")
            {
                if !self.text.ends_with(SPOILER_PREVIEW_MASK) {
                    self.text.push_str(SPOILER_PREVIEW_MASK);
                }
                continue;
            }
            if !masked && element.name.local.as_ref() == "br" {
                self.text.push('\n');
            }
            let tex = attrs.iter().find_map(|attr| {
                (attr.name.local.as_ref() == MARK).then(|| attr.value.trim().to_owned())
            });
            let Some(tex) = tex.filter(|tex| !tex.is_empty()) else {
                self.nodes(node.children(), masked);
                continue;
            };
            let mut inner = Walk::default();
            inner.nodes(node.children(), masked);
            let nth = occurrences(&self.text, &inner.text).count();
            let start = self.text.len();
            self.text.push_str(&inner.text);
            if !inner.text.contains(SPOILER_PREVIEW_MASK) {
                self.formulas.push(Formula {
                    tex,
                    text: inner.text,
                    nth,
                    range: start..self.text.len(),
                });
            }
        }
    }
}

/// The end of `words` at the start of `text`, with any white space between.
fn words_end(text: &str, words: &str) -> Option<usize> {
    let mut rest = text;
    for (index, word) in words.split_whitespace().enumerate() {
        if index > 0 {
            let next = rest.trim_start();
            if next.len() == rest.len() {
                return None;
            }
            rest = next;
        }
        rest = rest.strip_prefix(word)?;
    }
    (rest.len() < text.len()).then_some(text.len() - rest.len())
}

fn occurrences<'a>(text: &'a str, words: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let first = words.split_whitespace().next();
    first
        .into_iter()
        .flat_map(|first| text.match_indices(first))
        .filter_map(move |(start, _)| Some(start..start + words_end(&text[start..], words)?))
}

fn within_any(range: &Range<usize>, skipped: &[Range<usize>]) -> bool {
    skipped
        .iter()
        .any(|skip| skip.start <= range.start && range.end <= skip.end)
}

// The HTML walk counts link labels, but not Markdown link destinations or
// image syntax (`<img>` has no child text nodes).
fn markdown_non_text_ranges(text: &str) -> Vec<Range<usize>> {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

    if !text.contains('[') {
        return Vec::new();
    }
    let mut skipped = Vec::new();
    let mut link_label_ends: Vec<Option<usize>> = Vec::new();
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { link_type, .. }) => {
                link_label_ends.push((link_type == LinkType::Inline).then_some(range.start + 1));
            }
            Event::End(TagEnd::Link) => {
                if let Some(Some(end)) = link_label_ends.pop()
                    && let Some(offset) = text[end..range.end].find("](")
                {
                    skipped.push(end + offset + 2..range.end);
                }
                if let Some(Some(parent_end)) = link_label_ends.last_mut() {
                    *parent_end = (*parent_end).max(range.end);
                }
            }
            Event::End(TagEnd::Image) => {
                skipped.push(range.clone());
                if let Some(Some(parent_end)) = link_label_ends.last_mut() {
                    *parent_end = (*parent_end).max(range.end);
                }
            }
            _ => {
                if let Some(Some(end)) = link_label_ends.last_mut() {
                    *end = (*end).max(range.end);
                }
            }
        }
    }
    skipped
}

fn all_delimited<'a>(
    text: &'a str,
    from: usize,
    tex: &'a str,
    skipped: &'a [Range<usize>],
) -> impl Iterator<Item = Range<usize>> + 'a {
    std::iter::successors(delimited(text, from, tex), move |last| {
        delimited(text, last.end, tex)
    })
    .filter(move |range| !within_any(range, skipped))
}

fn delimited(text: &str, from: usize, tex: &str) -> Option<Range<usize>> {
    DELIMITERS
        .iter()
        .filter_map(|(open, close)| {
            text[from..].match_indices(open).find_map(|(at, _)| {
                let start = from + at;
                let inside = text[start + open.len()..].trim_start();
                let after = inside[words_end(inside, tex)?..].trim_start();
                let rest = after.strip_prefix(close)?;
                let end = text.len() - rest.len();
                Some(start..end)
            })
        })
        .min_by_key(|r| (r.start, usize::MAX - r.end))
}

#[cfg(test)]
mod tests;
