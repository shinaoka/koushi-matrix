//! Message text: plain bodies and untrusted HTML, both drawn by `TextView`.

use koushi_gpui_bridge::protocol::{TimelineLinkRange, TimelineSpoilerSpan};

const SPOILER_MASK: &str = "\u{2588}\u{2588}\u{2588}\u{2588}";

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
    reveal: bool,
) -> String {
    enum Span<'a> {
        Link(&'a str),
        Spoiler,
    }
    let mut spans: Vec<(usize, usize, Span)> = spoilers
        .iter()
        .map(|s| (s.start_utf16, s.end_utf16, Span::Spoiler))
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
                Span::Spoiler if reveal => out.push_str(&escape(&text)),
                Span::Spoiler => out.push_str(SPOILER_MASK),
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
    let mut out = remove_between(html, "<mx-reply>", "</mx-reply>");
    // Images never load; a custom emoji keeps its shortcode as text.
    out = images_as_text(&out);
    if reveal_spoilers {
        return out;
    }
    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(mark) = lower.find("data-mx-spoiler") else {
            result.push_str(rest);
            return result;
        };
        let Some(tag_start) = lower[..mark].rfind("<span") else {
            result.push_str(&rest[..mark + 15]);
            rest = &rest[mark + 15..];
            continue;
        };
        let Some(tag_end) = lower[mark..].find('>').map(|i| i + mark) else {
            result.push_str(rest);
            return result;
        };
        let content_end = lower[tag_end..]
            .find("</span>")
            .map_or(rest.len(), |i| i + tag_end + 7);
        result.push_str(&rest[..tag_start]);
        result.push_str(&format!("<span>{SPOILER_MASK}</span>"));
        rest = &rest[content_end..];
    }
}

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
            out.push_str(alt);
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
mod image_tests {
    use super::sanitize_html;

    #[core::prelude::v1::test]
    fn custom_emoji_keep_their_shortcode_and_other_images_vanish() {
        let html = r#"hi <img data-mx-emoticon src="mxc://x/y" alt=":party:" height="32"> and <img src="https://e.invalid/a.png" alt="tracker">!"#;
        assert_eq!(sanitize_html(html, true), "hi :party: and !");
    }
}
