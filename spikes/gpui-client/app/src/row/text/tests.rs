//! Message text rules together with Core's link extraction and the formula
//! typesetter; `koushi-gpui-timeline` tests the rules alone.

use std::collections::HashSet;

use koushi_gpui_bridge::protocol::TimelineLinkRange;

use super::{
    body::{SPOILER_MASK, mark_unformatted_tex, plain_html, sanitize_html},
    with_bare_links,
};

const MARKED: &str = r#"<span data-mx-maths="x">x</span>"#;

#[test]
fn bare_https_links_in_plain_and_formatted_bodies() {
    let url = "https://example.invalid/docs/123";
    let text = format!("{url} See details");
    let expected = format!(r#"<a href="{url}">{url}</a> See details"#);
    let links = [TimelineLinkRange {
        start_utf16: 0,
        end_utf16: url.len(),
        url: url.to_owned(),
    }];
    assert_eq!(
        plain_html(&text, &links, &[], &HashSet::new(), &mut Vec::new()),
        expected
    );

    let quote = "<blockquote><p>Quoted text</p></blockquote>";
    let existing = r#"<a href="https://example.invalid/target">https://example.invalid/label</a>"#;
    assert_eq!(
        with_bare_links(&sanitize_html(
            &format!("{quote}<p>{text} {existing}</p>"),
            false,
        )),
        format!("{quote}<p>{expected} {existing}</p>"),
    );
}

#[test]
fn formatted_links_preserve_quote_code_and_spoilers() {
    let url = "https://example.invalid/?a=1&amp;b=2";
    let code = "<pre>\n\nhttps://example.invalid/code</pre>";
    let split = "<p>https://example.invalid/<em>docs</em></p>";
    let spoiler = "https://example.invalid/hidden";
    let html = format!(
        "{code}{split}<blockquote>😀 {url} see details</blockquote><p><span data-mx-spoiler>{spoiler}</span></p>"
    );
    let linked_quote =
        format!("{code}{split}<blockquote>😀 <a href=\"{url}\">{url}</a> see details</blockquote>");
    assert_eq!(
        with_bare_links(&sanitize_html(&html, false)),
        format!("{linked_quote}<p><span>{}</span></p>", SPOILER_MASK),
    );
    assert_eq!(
        with_bare_links(&sanitize_html(&html, true)),
        format!(
            "{linked_quote}<p><span data-mx-spoiler=\"\"><a href=\"{spoiler}\">{spoiler}</a></span></p>"
        ),
    );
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
