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
mod tests {
    use super::*;

    fn found(preview: &str, html: &str) -> Vec<(String, String)> {
        preview_formulas(preview, Some(html))
            .into_iter()
            .map(|f| (preview[f.range].to_owned(), f.tex))
            .collect()
    }

    fn pair(text: &str, tex: &str) -> (String, String) {
        (text.to_owned(), tex.to_owned())
    }

    #[test]
    fn marked_formulas_are_found_in_the_plain_fallback() {
        assert_eq!(
            found(
                "数式 $A$ と $$\nx < y\n$$ and \\(b\\)",
                r#"数式 <span data-mx-maths="A">A</span> と <div data-mx-maths="x &lt; y">x &lt; y</div> and <span data-mx-maths="b"><code>b</code></span>"#,
            ),
            [
                pair("$A$", "A"),
                pair("$$\nx < y\n$$", "x < y"),
                pair("\\(b\\)", "b")
            ]
        );
    }

    #[test]
    fn finds_tex_with_different_or_empty_html_fallback_and_line_breaks() {
        for (preview, html, text, tex) in [
            (
                r"see $\alpha$",
                r#"see <span data-mx-maths="\alpha">α</span>"#,
                r"$\alpha$",
                r"\alpha",
            ),
            (
                "see $x^2$",
                r#"see <span data-mx-maths="x^2"></span>"#,
                "$x^2$",
                "x^2",
            ),
            (
                "$$\na +\nb\n$$",
                r#"<div data-mx-maths="a + b">a +<br>b</div>"#,
                "$$\na +\nb\n$$",
                "a + b",
            ),
            (
                "a +\nb end",
                r#"<div data-mx-maths="a+b">a +<br>b</div> end"#,
                "a +\nb",
                "a+b",
            ),
        ] {
            assert_eq!(found(preview, html), [pair(text, tex)], "{preview:?}");
        }
    }

    #[test]
    fn a_different_html_fallback_is_not_replaced_by_an_unrelated_literal() {
        assert_eq!(
            found(
                r"literal $\alpha$; formula α",
                r#"literal $\alpha$; formula <span data-mx-maths="\alpha">α</span>"#,
            ),
            [pair("α", r"\alpha")],
        );
    }

    #[test]
    fn a_prose_repetition_of_the_html_fallback_does_not_steal_the_formula() {
        assert_eq!(
            found(
                r"see $\alpha$, the α case",
                r#"see <span data-mx-maths="\alpha">α</span>, the α case"#,
            ),
            [pair(r"$\alpha$", r"\alpha")],
        );
    }

    #[test]
    fn a_later_literal_does_not_steal_a_formula_shown_as_its_html_fallback() {
        assert_eq!(
            found(
                r"**formula** α; literal $\alpha$",
                r#"<b>formula</b> <span data-mx-maths="\alpha">α</span>; literal $\alpha$"#,
            ),
            [pair("α", r"\alpha")],
        );
    }

    #[test]
    fn masked_projection_omits_line_breaks() {
        assert_eq!(
            found(
                &format!("{SPOILER_PREVIEW_MASK} a +b"),
                r#"<span data-mx-spoiler>hidden</span> <div data-mx-maths="a+b">a +<br>b</div>"#,
            ),
            [pair("a +b", "a+b")],
        );
    }

    #[test]
    fn a_formula_without_marks_is_the_same_occurrence_as_in_the_formatted_text() {
        let html = r#"A plan for <span data-mx-maths="A">A</span> and A"#;
        let formulas = preview_formulas("A plan for A and A", Some(html));
        assert_eq!(formulas.len(), 1);
        assert_eq!(formulas[0].range, 11..12);
    }

    #[test]
    fn visible_formula_is_matched_after_a_spoiler_or_a_literal_repetition() {
        let html = r#"<span data-mx-spoiler>hidden</span> <span data-mx-maths="x">x</span>"#;
        assert_eq!(
            found(&format!("{SPOILER_PREVIEW_MASK} x"), html),
            [pair("x", "x")]
        );
        let html = r#"literal $x$; formula <span data-mx-maths="x">x</span>"#;
        let formulas = preview_formulas("literal $x$; formula $x$", Some(html));
        assert_eq!(formulas[0].range, 21..24);
        assert!(preview_formulas("literal $x$; formula …", Some(html)).is_empty());
    }

    #[test]
    fn a_link_destination_does_not_steal_the_x_formula() {
        let formulas = preview_formulas(
            "see [docs](https://example.com) $x$",
            Some(r#"see <a href="https://example.com">docs</a> <span data-mx-maths="x">x</span>"#),
        );
        assert_eq!(formulas.len(), 1);
        assert_eq!(formulas[0].range, 32..35);
    }

    #[test]
    fn a_link_path_does_not_steal_the_n_formula() {
        let formulas = preview_formulas(
            "[notes](https://a.example/n) give $n$",
            Some(
                r#"<a href="https://a.example/n">notes</a> give <span data-mx-maths="n">n</span>"#,
            ),
        );
        assert_eq!(formulas.len(), 1);
        assert_eq!(formulas[0].range, 34..37);
    }

    #[test]
    fn a_later_literal_does_not_steal_a_bare_formula() {
        let formulas = preview_formulas(
            "[docs](https://example.com/](a)) x; $x$",
            Some(
                r#"<a href="https://example.com/](a)">docs</a> <span data-mx-maths="x">x</span>; $x$"#,
            ),
        );
        assert_eq!(formulas.len(), 1);
        assert_eq!(formulas[0].range, 33..34);
    }

    #[test]
    fn an_image_destination_does_not_steal_the_x_formula() {
        let preview = "see ![docs](https://example.org/image.png) then $x$";
        let html = r#"see <img src="https://example.org/image.png" alt="docs"> then <span data-mx-maths="x">x</span>"#;
        let formulas = preview_formulas(preview, Some(html));
        assert_eq!(formulas.len(), 1);
        assert_eq!(&preview[formulas[0].range.clone()], "$x$");
        assert_eq!(formulas[0].range, 48..51);

        let bare_preview = "see ![box](https://example.org/image.png) then x";
        let bare_html = r#"see <img src="https://example.org/image.png" alt="box"> then <span data-mx-maths="x">x</span>"#;
        let bare = preview_formulas(bare_preview, Some(bare_html));
        assert_eq!(bare.len(), 1);
        assert_eq!(bare[0].range, 47..48);

        let linked_img = "[![docs](https://example.org/x.png)](https://example.com/$x$) $x$";
        let linked_html = r#"<a href="https://example.com/$x$"><img src="https://example.org/x.png" alt="docs"></a> <span data-mx-maths="x">x</span>"#;
        let linked = preview_formulas(linked_img, Some(linked_html));
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].range, 62..65);
    }

    #[test]
    fn literal_block_characters_do_not_drop_a_delimited_formula() {
        let preview = format!("{SPOILER_PREVIEW_MASK} $x$");
        let html = format!(r#"{SPOILER_PREVIEW_MASK} <span data-mx-maths="x">x</span>"#);
        assert_eq!(found(&preview, &html), [pair("$x$", "x")]);

        let spoiler_html =
            r#"<span data-mx-spoiler>hidden</span> <span data-mx-maths="x">x</span>"#;
        assert_eq!(found(&preview, spoiler_html), [pair("$x$", "x")]);

        let truncated_preview = "formula $x$ …";
        let later_literal_html = r#"formula <span data-mx-maths="x">x</span> literal $x$"#;
        assert_eq!(
            found(truncated_preview, later_literal_html),
            [pair("$x$", "x")]
        );
    }

    #[test]
    fn plain_dollars_hidden_and_cut_formulas_stay_text() {
        assert!(preview_formulas("$5 and $6", None).is_empty());
        assert!(found("$5 and $6", "$5 and $6").is_empty());
        let html = r#"<span data-mx-spoiler><span data-mx-maths="A">A</span></span> A"#;
        assert!(found(&format!("{SPOILER_PREVIEW_MASK} A"), html).is_empty());
        assert!(found(&format!("{SPOILER_PREVIEW_MASK} $A$"), html).is_empty());
        assert!(
            found(
                "see $x^2 +...",
                r#"see <span data-mx-maths="x^2 + y">f</span>"#
            )
            .is_empty()
        );
    }
}
