//! Insert anchors into formatted body text without changing its link policy.

use std::iter::Peekable;

use html5ever::{
    Attribute, QualName, local_name, namespace_url, ns, parse_fragment, serialize,
    tendril::TendrilSink,
};
use koushi_gpui_bridge::{extract_formatted_link_ranges, protocol::TimelineLinkRange};
use markup5ever_rcdom::{Handle, Node, NodeData, RcDom, SerializableHandle};

pub(in crate::row) fn formatted(html: &str) -> String {
    let mut ranges = extract_formatted_link_ranges(html).into_iter().peekable();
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

fn element(local: html5ever::LocalName, attrs: Vec<Attribute>, children: Vec<Handle>) -> Handle {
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

fn insert_links(
    parent: &Handle,
    ranges: &mut Peekable<impl Iterator<Item = TimelineLinkRange>>,
    offset: &mut usize,
    blocked: bool,
    changed: &mut bool,
) {
    let tag = match &parent.data {
        NodeData::Element { name, .. } => name.local.as_ref(),
        _ => "",
    };
    let blocked = blocked || matches!(tag, "a" | "code" | "pre" | "script" | "style" | "textarea");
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
                // TextView lays out each direct quote child separately.
                if tag == "blockquote" {
                    replacement = vec![element(local_name!("p"), vec![], replacement)];
                }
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
