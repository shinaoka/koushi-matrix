//! A formatted message can mix Matrix math and dollar-delimited TeX.
//! Only infer missing marks in visible prose alongside explicit math.

use html5ever::{Attribute, QualName, local_name, namespace_url, ns};
use markup5ever_rcdom::{Handle, NodeData};

use super::autolink::{
    blocks_inline_formatting, element, fragment, preserve_leading_lf, serialize_fragment, text_node,
};

pub(in crate::row) fn mark_unformatted_tex(html: String, body: Option<&str>) -> String {
    if !html.contains('$')
        || !html.contains('\\')
        || !html.contains("data-mx-maths=\"")
        // The composer removes the escape from the HTML but keeps it in the body.
        || body.is_some_and(|text| text.contains(r"\$"))
    {
        return html;
    }
    let root = fragment(&html);
    // A literal example in prose or code can pass the substring check above.
    if has_marked_math(&root) && mark_formulas(&root) {
        serialize_fragment(root)
    } else {
        html
    }
}

fn has_marked_math(node: &Handle) -> bool {
    if let NodeData::Element { attrs, .. } = &node.data
        && attrs
            .borrow()
            .iter()
            .any(|attr| attr.name.local.as_ref() == "data-mx-maths")
    {
        return true;
    }
    node.children.borrow().iter().any(has_marked_math)
}

fn mark_formulas(parent: &Handle) -> bool {
    if let NodeData::Element { name, attrs, .. } = &parent.data
        && (blocks_inline_formatting(&name.local)
            || attrs.borrow().iter().any(|attr| {
                matches!(
                    attr.name.local.as_ref(),
                    "data-mx-maths" | "data-mx-spoiler"
                )
            }))
    {
        preserve_leading_lf(parent, &parent.children.borrow());
        return false;
    }
    let mut changed = false;
    let mut children = parent.children.borrow_mut();
    for index in (0..children.len()).rev() {
        let child = &children[index];
        let NodeData::Text { contents } = &child.data else {
            changed |= mark_formulas(child);
            continue;
        };
        let replacement = mark_text(&contents.borrow());
        if !replacement.is_empty() {
            children.splice(index..=index, replacement);
            changed = true;
        }
    }
    changed
}

fn mark_text(text: &str) -> Vec<Handle> {
    let mut nodes = Vec::new();
    let mut cursor = 0;
    let mut dollars = text.match_indices('$').peekable();
    while let Some((start, _)) = dollars.next() {
        let Some(&(end, _)) = dollars.peek() else {
            break;
        };
        let inside = &text[start + 1..end];
        // A braced TeX command is strong evidence. Prices and plain $words$
        // must stay literal. Leave display delimiters and broken pairs alone.
        if text[..start].ends_with(['$', '\\'])
            || text[end + 1..].starts_with('$')
            || inside.ends_with('\\')
            || inside.contains(['\n', '\r'])
        {
            continue;
        }
        let tex = inside.trim();
        let Some((command, _)) = tex.strip_prefix('\\').and_then(|s| s.split_once('{')) else {
            continue;
        };
        if command.is_empty() || !command.bytes().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        dollars.next();
        if cursor < start {
            nodes.push(text_node(&text[cursor..start]));
        }
        let attr = Attribute {
            name: QualName::new(None, ns!(), "data-mx-maths".into()),
            value: tex.into(),
        };
        // Keep the exact source as the fallback for invalid or oversized TeX.
        nodes.push(element(
            local_name!("span"),
            vec![attr],
            vec![text_node(&text[start..=end])],
        ));
        cursor = end + 1;
    }
    if cursor > 0 && cursor < text.len() {
        nodes.push(text_node(&text[cursor..]));
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKED: &str = r#"<span data-mx-maths="x">x</span>"#;

    #[test]
    fn only_prose_in_mixed_math_messages_is_eligible() {
        let literal = r"$ \ket{a} $";
        assert_eq!(mark_unformatted_tex(literal.into(), None), literal);
        let escaped = format!("{literal} {MARKED}");
        assert_eq!(
            mark_unformatted_tex(escaped.clone(), Some(r"\$ \ket{a} \$ $x$")),
            escaped
        );
        for other in [
            r"Cost $5 or $10, literal $x$",
            r"$$\ket{c}$$",
            r"$ \ket{c} <br>$",
            r"<code>$ \ket{c} $</code>",
            r"<pre>$ \ket{c} $</pre>",
            r"<textarea>$ \ket{c} $</textarea>",
            r#"<a href="https://example.invalid/">$ \ket{c} $</a>"#,
            r#"<span data-mx-maths="c">$ \ket{c} $</span>"#,
        ] {
            let html = format!("{other} {MARKED}");
            assert_eq!(mark_unformatted_tex(html.clone(), None), html);
        }
    }

    #[test]
    fn spoiler_text_stays_literal_when_revealed() {
        let html =
            format!(r#"<span data-mx-spoiler="">$ \ket{{u}} $</span> and $ \ket{{v}} $ {MARKED}"#);
        for revealed in [false, true] {
            let opened = revealed.then_some(0).into_iter().collect();
            let masked = super::super::formatted_html(&html, &opened, &mut Vec::new());
            let out = mark_unformatted_tex(masked, None);
            assert!(out.contains(r#"data-mx-maths="\ket{v}""#));
            assert_eq!(out.contains(super::super::SPOILER_MASK), !revealed);
            assert_eq!(out.contains(r"\ket{u}"), revealed);
            assert!(!out.contains(r#"data-mx-maths="\ket{u}""#));
        }
    }

    #[test]
    fn mentioning_the_math_attribute_does_not_enable_inference() {
        for example in [
            r#"data-mx-maths="x""#,
            r#"<code>data-mx-maths="x"</code>"#,
            r#"<code class="language-html">data-mx-maths="x"</code>"#,
        ] {
            let html = format!(r#"{example} followed by $ \ket{{u}} $"#);
            let out = mark_unformatted_tex(html.clone(), None);
            assert_eq!(out, html);
            assert_eq!(crate::math::formulas(&out, 14., 0), html);
        }
    }

    #[test]
    fn invalid_inferred_tex_keeps_its_readable_source() {
        let raw = r"$ \nosuch{x} $";
        let html = mark_unformatted_tex(format!("{raw} and {MARKED}"), None);
        let out = crate::math::formulas(&html, 14., 0);
        assert!(out.contains(raw));
        assert_eq!(out.matches("<img ").count(), 1);
    }

    #[test]
    fn missing_marks_keep_the_original_text_as_fallback() {
        let raw = r"$HOME, price $5 and $ \ket{u} $ or $\frac{1}{2}$.";
        let html = mark_unformatted_tex(format!("{raw} {MARKED}"), None);
        assert_eq!(
            html,
            format!(
                r#"$HOME, price $5 and <span data-mx-maths="\ket{{u}}">$ \ket{{u}} $</span> or <span data-mx-maths="\frac{{1}}{{2}}">$\frac{{1}}{{2}}$</span>. {MARKED}"#
            )
        );
    }
}
