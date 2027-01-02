//! Insert anchors into formatted body text without changing its link policy.

use std::iter::Peekable;

use html5ever::{
    Attribute, QualName, local_name, namespace_url, ns, parse_fragment, serialize,
    tendril::TendrilSink,
};
use koushi_protocol::TimelineLinkRange;
use markup5ever_rcdom::{Handle, Node, NodeData, RcDom, SerializableHandle};

/// Makes the bare links of `html` clickable. `ranges` are Core's link ranges for
/// exactly this `html`, in order: UTF-16 offsets into its text without the tags.
/// A range that does not fit, lies in code or an anchor, or has a scheme that may
/// not be opened leaves its text as it is.
pub fn link_formatted_html(html: &str, ranges: &[TimelineLinkRange]) -> String {
    let mut ranges = ranges.iter().peekable();
    if ranges.peek().is_none() {
        return html.to_owned();
    }
    let root = fragment(html);
    let mut changed = false;
    insert_links(&root, &mut ranges, &mut 0, false, &mut changed);
    if !changed {
        return html.to_owned();
    }
    serialize_fragment(root)
}

pub(super) fn fragment(html: &str) -> Handle {
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        name(local_name!("div")),
        vec![],
    )
    .one(html);
    dom.document.children.borrow_mut().remove(0)
}

pub(super) fn serialize_fragment(root: Handle) -> String {
    let mut output = Vec::new();
    serialize(
        &mut output,
        &SerializableHandle::from(root),
        Default::default(),
    )
    .expect("serializing HTML to a Vec cannot fail");
    String::from_utf8(output).expect("HTML serialization emits UTF-8")
}

fn name(local: html5ever::LocalName) -> QualName {
    QualName::new(None, ns!(html), local)
}

pub(super) fn element(
    local: html5ever::LocalName,
    attrs: Vec<Attribute>,
    children: Vec<Handle>,
) -> Handle {
    let node = Node::new(NodeData::Element {
        name: name(local),
        attrs: attrs.into(),
        template_contents: Default::default(),
        mathml_annotation_xml_integration_point: false,
    });
    *node.children.borrow_mut() = children;
    node
}

pub(super) fn text_node(text: &str) -> Handle {
    Node::new(NodeData::Text {
        contents: html5ever::tendril::StrTendril::from(text).into(),
    })
}

pub(super) fn blocks_inline_formatting(tag: &str) -> bool {
    matches!(tag, "a" | "code" | "pre" | "script" | "style" | "textarea")
}

fn insert_links<'a>(
    parent: &Handle,
    ranges: &mut Peekable<impl Iterator<Item = &'a TimelineLinkRange>>,
    offset: &mut usize,
    blocked: bool,
    changed: &mut bool,
) {
    let tag = match &parent.data {
        NodeData::Element { name, .. } => name.local.as_ref(),
        _ => "",
    };
    let blocked = blocked || blocks_inline_formatting(tag);
    let mut children = parent.children.borrow_mut();
    let mut index = 0;
    while index < children.len() {
        let child = &children[index];
        if let NodeData::Text { contents } = &child.data {
            let text = contents.borrow();
            let start = *offset;
            *offset += text.encode_utf16().count();
            let links = std::iter::from_fn(|| ranges.next_if(|range| range.start_utf16 < *offset));
            let mut replacement = Vec::new();
            let mut cursor = 0;
            let mut utf16 = 0;
            let mut boundaries = text.char_indices().map(|(byte, ch)| {
                let boundary = (utf16, byte);
                utf16 += ch.len_utf16();
                boundary
            });
            for link in links {
                if blocked
                    || link.start_utf16 < start
                    || link.end_utf16 > *offset
                    || !super::is_openable(&link.url)
                {
                    continue;
                }
                let Some((_, begin)) = boundaries.find(|&(pos, _)| pos == link.start_utf16 - start)
                else {
                    break;
                };
                let end = begin + link.url.len();
                if text.get(begin..end) != Some(link.url.as_str()) {
                    continue;
                }
                if begin > cursor {
                    replacement.push(text_node(&text[cursor..begin]));
                }
                let href = Attribute {
                    name: QualName::new(None, ns!(), local_name!("href")),
                    value: link.url.as_str().into(),
                };
                replacement.push(element(
                    local_name!("a"),
                    vec![href],
                    vec![text_node(&link.url)],
                ));
                cursor = end;
            }
            if cursor > 0 {
                if cursor < text.len() {
                    replacement.push(text_node(&text[cursor..]));
                }
                drop(boundaries);
                drop(text);
                let count = replacement.len();
                children.splice(index..=index, replacement);
                index += count;
                *changed = true;
                continue;
            }
        } else {
            insert_links(child, ranges, offset, blocked, changed);
        }
        index += 1;
    }
    preserve_leading_lf(parent, &children);
}

pub(super) fn preserve_leading_lf(node: &Handle, children: &[Handle]) {
    if matches!(&node.data, NodeData::Element { name, .. } if matches!(name.local.as_ref(), "pre" | "textarea"))
        && let Some(first) = children.first()
        && let NodeData::Text { contents } = &first.data
        && contents.borrow().starts_with('\n')
    {
        // TextView parses this string again, and HTML drops the first LF here.
        let text = format!("\n{}", contents.borrow());
        *contents.borrow_mut() = text.as_str().into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The range of `url` in `text`, the formatted body without its tags.
    fn range(text: &str, url: &str) -> TimelineLinkRange {
        let start = text[..text.find(url).unwrap()].encode_utf16().count();
        TimelineLinkRange {
            start_utf16: start,
            end_utf16: start + url.encode_utf16().count(),
            url: url.to_owned(),
        }
    }

    #[test]
    fn utf16_ranges_find_links_after_wide_characters_and_across_elements() {
        let (one, two) = ("https://example.invalid/1", "https://example.invalid/2");
        let html = format!("<p>😀 {one} é<em>漢字 {two}</em></p>");
        let text = format!("😀 {one} é漢字 {two}");
        let ranges = [range(&text, one), range(&text, two)];
        assert_eq!(ranges[0].start_utf16, 3);
        assert_eq!(
            link_formatted_html(&html, &ranges),
            format!(
                r#"<p>😀 <a href="{one}">{one}</a> é<em>漢字 <a href="{two}">{two}</a></em></p>"#
            )
        );
        // Offsets that belong to another string link nothing.
        let mut shifted = range(&text, one);
        shifted.start_utf16 += 1;
        shifted.end_utf16 += 1;
        assert_eq!(link_formatted_html(&html, &[shifted]), html);
    }

    #[test]
    fn code_spans_and_blocked_schemes_stay_text() {
        let (code, script, open) = (
            "https://example.invalid/code",
            "javascript:alert(1)",
            "https://example.invalid/open",
        );
        let text = format!("{code} {script} {open}");
        let ranges = [code, script, open].map(|url| range(&text, url));
        let blocked = format!("<code>{code}</code> {script}");
        assert_eq!(
            link_formatted_html(&format!("{blocked} {open}"), &ranges),
            format!(r#"{blocked} <a href="{open}">{open}</a>"#)
        );
    }
}
