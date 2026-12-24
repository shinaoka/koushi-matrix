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
fn identical_bare_and_delimited_formulas_keep_their_order() {
    let html = r#"<span data-mx-maths="x">x</span> <span data-mx-maths="x">x</span>"#;
    for (preview, ranges) in [("x $x$", [0..1, 2..5]), ("$x$ x", [0..3, 4..5])] {
        let formulas = preview_formulas(preview, Some(html));
        assert_eq!(
            formulas.into_iter().map(|f| f.range).collect::<Vec<_>>(),
            ranges
        );
    }
}

#[test]
fn masked_identical_bare_and_delimited_formulas_keep_their_order() {
    let html = r#"<span data-mx-spoiler>hidden</span> <span data-mx-maths="x">x</span> <span data-mx-maths="x">x</span>"#;
    let first_bare = format!("{SPOILER_PREVIEW_MASK} x $x$");
    let first_delimited = format!("{SPOILER_PREVIEW_MASK} $x$ x");
    for (preview, ranges, texts) in [
        (&first_bare, [16..17, 18..21], ["x", "$x$"]),
        (&first_delimited, [16..19, 20..21], ["$x$", "x"]),
    ] {
        let formulas = preview_formulas(preview, Some(html));
        assert_eq!(
            formulas.iter().map(|f| f.range.clone()).collect::<Vec<_>>(),
            ranges,
            "{preview:?}"
        );
        assert_eq!(
            formulas
                .iter()
                .map(|f| &preview[f.range.clone()])
                .collect::<Vec<_>>(),
            texts,
            "{preview:?}"
        );
    }

    let alpha_html = r#"<span data-mx-spoiler>hidden</span> <span data-mx-maths="\alpha">α</span> <span data-mx-maths="\alpha">α</span>"#;
    let alpha_first_bare = format!(r"{SPOILER_PREVIEW_MASK} α $\alpha$");
    let alpha_first_delimited = format!(r"{SPOILER_PREVIEW_MASK} $\alpha$ α");
    for (preview, ranges, texts) in [
        (&alpha_first_bare, [16..18, 19..27], ["α", r"$\alpha$"]),
        (&alpha_first_delimited, [16..24, 25..27], [r"$\alpha$", "α"]),
    ] {
        let formulas = preview_formulas(preview, Some(alpha_html));
        assert_eq!(
            formulas.iter().map(|f| f.range.clone()).collect::<Vec<_>>(),
            ranges,
            "{preview:?}"
        );
        assert_eq!(
            formulas
                .iter()
                .map(|f| &preview[f.range.clone()])
                .collect::<Vec<_>>(),
            texts,
            "{preview:?}"
        );
    }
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
        Some(r#"<a href="https://a.example/n">notes</a> give <span data-mx-maths="n">n</span>"#),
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

    let spoiler_html = r#"<span data-mx-spoiler>hidden</span> <span data-mx-maths="x">x</span>"#;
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

#[test]
fn literal_block_characters_in_a_formula_fallback_do_not_hide_it() {
    assert_eq!(
        found("$x$", r#"<span data-mx-maths="x">█████</span>"#),
        [pair("$x$", "x")]
    );
}

/// The preview the projection really makes, with its formulas.
fn projected(body: &str, html: &str) -> (String, Vec<(String, String)>) {
    let preview = crate::timeline::spoiler_masked_preview(body, Some(html))
        .unwrap_or_else(|| body.to_owned());
    let formulas = found(&preview, html);
    (preview, formulas)
}

#[test]
fn formulas_follow_the_spoiler_ranges_of_the_projection() {
    let mask = SPOILER_PREVIEW_MASK;
    // A literal mask before a spoiler is not merged with the spoiler's mask.
    let html =
        format!(r#"{mask}<span data-mx-spoiler>hidden</span> <span data-mx-maths="x">x</span>"#);
    assert_eq!(
        projected("fallback", &html),
        (format!("{mask}{mask} x"), vec![pair("x", "x")])
    );
    // Adjacent spoilers share one mask, also across a formula's boundary, and
    // no formula that a spoiler covers is shown.
    let html = r#"<span data-mx-spoiler>a</span><span data-mx-maths="s"><span data-mx-spoiler>s</span></span> <span data-mx-spoiler><span data-mx-maths="h">h</span></span> <span data-mx-maths="x">x</span>"#;
    assert_eq!(
        projected("fallback", html),
        (format!("{mask} {mask} x"), vec![pair("x", "x")])
    );
    // A spoiler without text masks nothing.
    let html = r#"<span data-mx-spoiler></span><span data-mx-maths="x">x</span>"#;
    assert_eq!(
        projected("$x$", html),
        ("$x$".to_owned(), vec![pair("$x$", "x")])
    );
}
