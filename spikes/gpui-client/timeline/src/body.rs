//! Message text as HTML: plain bodies and untrusted formatted bodies, both made
//! safe to draw. The app draws the result.

use std::collections::HashSet;

use koushi_protocol::{TimelineLinkRange, TimelineSpoilerSpan};
use markup5ever_rcdom::{Handle, NodeData};

mod autolink;
mod inline_math;
pub use autolink::link_formatted_html;
pub use inline_math::mark_unformatted_tex;

/// Stands in for a spoiler until the reader opens it.
pub const SPOILER_MASK: &str = "\u{2588}\u{2588}\u{2588}\u{2588}";

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Whether a link may be opened from a message. Everything else is inert.
pub fn is_openable(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:", "matrix:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// A plain body as HTML: escaped, with Core's link ranges as anchors and its
/// spoiler ranges masked until revealed.
pub fn plain_html(
    body: &str,
    links: &[TimelineLinkRange],
    spoilers: &[TimelineSpoilerSpan],
    revealed: &HashSet<usize>,
    controls: &mut Vec<(usize, bool)>,
) -> String {
    enum Span<'a> {
        Link(&'a str),
        Spoiler(usize),
    }
    let mut spans: Vec<(usize, usize, Span)> = spoilers
        .iter()
        .enumerate()
        .map(|(index, s)| (s.start_utf16, s.end_utf16, Span::Spoiler(index)))
        .chain(
            links
                .iter()
                .map(|l| (l.start_utf16, l.end_utf16, Span::Link(&l.url))),
        )
        .filter(|(start, end, _)| start < end)
        .collect();
    spans.sort_by_key(|(start, ..)| *start);

    let mut out = String::with_capacity(body.len() + 32);
    let mut chars = body.chars().peekable();
    let (mut pos, mut next) = (0usize, 0usize);
    while let Some(&c) = chars.peek() {
        // Spans nested in an earlier one are skipped.
        while next < spans.len() && spans[next].0 < pos {
            next += 1;
        }
        if next < spans.len() && spans[next].0 == pos {
            let (_, end, kind) = &spans[next];
            next += 1;
            let mut text = String::new();
            while let Some(&c) = chars.peek() {
                if pos >= *end {
                    break;
                }
                text.push(c);
                pos += c.len_utf16();
                chars.next();
            }
            match kind {
                Span::Link(url) => out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape(url),
                    escape(&text)
                )),
                Span::Spoiler(index) => {
                    let open = revealed.contains(index);
                    controls.push((*index, open));
                    if open {
                        out.push_str(&escape(&text));
                    } else {
                        out.push_str(SPOILER_MASK);
                    }
                }
            }
            continue;
        }
        match c {
            '\n' => out.push_str("<br>"),
            c => out.push_str(&escape(&c.to_string())),
        }
        pos += c.len_utf16();
        chars.next();
    }
    out
}

fn remove_between(html: &str, open: &str, close: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(start) = lower[at..].find(open).map(|i| i + at) {
        out.push_str(&html[at..start]);
        match lower[start..].find(close) {
            Some(end) => at = start + end + close.len(),
            None => {
                at = html.len();
                break;
            }
        }
    }
    out.push_str(&html[at..]);
    out
}

/// Untrusted formatted HTML made safe to draw: no remote or embedded images
/// (they would fetch on view), no reply fallback, spoilers masked.
pub fn sanitize_html(html: &str, reveal_spoilers: bool) -> String {
    if reveal_spoilers {
        prepared_html(html)
    } else {
        formatted_html(html, &HashSet::new(), &mut Vec::new())
    }
}

fn prepared_html(html: &str) -> String {
    // Images never load; a custom emoji keeps its shortcode as text.
    images_as_text(&remove_between(html, "<mx-reply>", "</mx-reply>"))
}

/// [`sanitize_html`] with each spoiler masked unless its index is in `revealed`.
/// `controls` receives every reachable spoiler's index and whether it is open.
pub fn formatted_html(
    html: &str,
    revealed: &HashSet<usize>,
    controls: &mut Vec<(usize, bool)>,
) -> String {
    fn mask(
        node: &Handle,
        revealed: &HashSet<usize>,
        controls: &mut Vec<(usize, bool)>,
        next: &mut usize,
    ) {
        let mut hidden = false;
        if let NodeData::Element { attrs, .. } = &node.data {
            let mut attrs = attrs.borrow_mut();
            if attrs
                .iter()
                .any(|a| a.name.local.as_ref() == "data-mx-spoiler")
            {
                let index = *next;
                *next += 1;
                hidden = !revealed.contains(&index);
                controls.push((index, !hidden));
                if hidden {
                    // Do not leave sender-controlled attributes on the mask.
                    attrs.clear();
                }
            }
        }
        let visible = controls.len();
        let mut children = node.children.borrow_mut();
        for child in children.iter() {
            mask(child, revealed, controls, next);
        }
        if hidden {
            controls.truncate(visible);
            *children = vec![autolink::text_node(SPOILER_MASK)];
        } else {
            autolink::preserve_leading_lf(node, &children);
        }
    }

    let html = prepared_html(html);
    if !html.to_ascii_lowercase().contains("data-mx-spoiler") {
        return html;
    }
    let root = autolink::fragment(&html);
    mask(&root, revealed, controls, &mut 0);
    autolink::serialize_fragment(root)
}

/// Links to people and rooms, the way Matrix writes a mention, get a pill
/// background behind their text.
pub fn mention_pills(html: &str, colour: u32) -> String {
    const OPEN: &str = "<a href=\"https://matrix.to/#/";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find(OPEN) {
        let Some(tag_end) = rest[start..].find('>').map(|i| i + start + 1) else {
            break;
        };
        let Some(close) = rest[tag_end..].find("</a>").map(|i| i + tag_end) else {
            break;
        };
        out.push_str(&rest[..tag_end]);
        out.push_str(&format!("<mark color=\"#{colour:06x}\">"));
        out.push_str(&rest[tag_end..close]);
        out.push_str("</mark>");
        rest = &rest[close..];
    }
    out.push_str(rest);
    out
}

/// The address a custom emoji's picture is asked for by in message HTML.
pub const EMOJI_SCHEME: &str = "koushi-emoji:";

/// Each `<img>` replaced by its `alt` text when it is a custom emoji, and by
/// nothing otherwise. The text stays escaped as the sender wrote it.
fn images_as_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(start) = lower[at..].find("<img").map(|i| i + at) {
        out.push_str(&html[at..start]);
        let Some(end) = lower[start..].find('>').map(|i| i + start + 1) else {
            at = html.len();
            break;
        };
        let tag = &html[start..end];
        if lower[start..end].contains("data-mx-emoticon")
            && let Some(alt) = attribute(tag, "alt")
        {
            match attribute(tag, "src").filter(|src| src.starts_with("mxc://")) {
                // U+2060 first, or the text view gives the picture its own line.
                Some(src) => out.push_str(&format!(
                    "<span>\u{2060}<img src=\"{EMOJI_SCHEME}{src}\" alt=\"{alt}\" width=\"20\" height=\"20\" align=\"middle\"></span>"
                )),
                None => out.push_str(alt),
            }
        }
        at = end;
    }
    out.push_str(&html[at..]);
    out
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let mark = lower.find(&format!(" {name}="))? + name.len() + 2;
    let quote = tag[mark..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))?;
    let value = &tag[mark + 1..];
    Some(&value[..value.find(quote)?])
}

/// A message made only of a few emoji is drawn large.
pub fn is_emoji_only(text: &str) -> bool {
    let text = text.trim();
    let count = text.chars().filter(|c| !c.is_whitespace()).count();
    count > 0
        && count <= 10
        && text.chars().all(|c| {
            c.is_whitespace()
                || (!c.is_ascii()
                    && !c.is_alphanumeric()
                    && !matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revealing_one_formatted_spoiler_keeps_nested_and_sibling_spoilers_closed() {
        let html = "<span data-mx-spoiler>first <span data-mx-spoiler>nested</span></span> \
                    <span data-mx-spoiler>last</span>";
        let mut controls = Vec::new();
        let closed = formatted_html(html, &HashSet::new(), &mut controls);
        assert_eq!(controls, [(0, false), (2, false)]);
        assert_eq!(
            closed,
            format!("<span>{SPOILER_MASK}</span> <span>{SPOILER_MASK}</span>")
        );
        controls.clear();
        let opened = formatted_html(html, &HashSet::from([0]), &mut controls);
        assert_eq!(controls, [(0, true), (1, false), (2, false)]);
        assert_eq!(
            opened,
            format!(
                "<span data-mx-spoiler=\"\">first <span>{SPOILER_MASK}</span></span> <span>{SPOILER_MASK}</span>"
            )
        );
    }

    #[test]
    fn custom_emoji_become_inline_pictures_and_other_images_vanish() {
        let html = r#"hi <img data-mx-emoticon src="mxc://x/y" alt=":party:" height="32"> and <img src="https://e.invalid/a.png" alt="tracker">!"#;
        let out = sanitize_html(html, true);
        // U+2060 first keeps the picture in the line; the address is private.
        assert!(
            out.contains("<span>\u{2060}<img src=\"koushi-emoji:mxc://x/y\""),
            "{out}"
        );
        assert!(!out.contains("e.invalid"), "{out}");
        let no_source = r#"<img data-mx-emoticon alt=":party:">"#;
        assert_eq!(sanitize_html(no_source, true), ":party:");
    }

    #[test]
    fn mentions_get_a_pill_and_other_links_do_not() {
        let html = r#"<a href="https://matrix.to/#/@a:x">Ann</a> and <a href="https://e.invalid/">site</a>"#;
        let out = mention_pills(html, 0x112233);
        assert!(
            out.contains(r##"<mark color="#112233">Ann</mark></a>"##),
            "{out}"
        );
        assert!(
            out.ends_with(r#"<a href="https://e.invalid/">site</a>"#),
            "{out}"
        );
    }
}
