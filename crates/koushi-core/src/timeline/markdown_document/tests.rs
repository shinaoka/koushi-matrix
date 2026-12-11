use super::{
    MARKDOWN_QUOTE_MAX_CHARS, MAX_MYERS_EDIT_DISTANCE, MarkdownDiffLineKind,
    diff_markdown_documents, format_markdown_block_quote, render_markdown_document,
    render_markdown_document_model,
};

#[test]
fn headings_get_stable_ids_and_no_raw_markers_remain() {
    let doc = render_markdown_document("# Title\n\nintro *emph*\n\n## Part `x`\n\n#### Deep\n");
    assert!(
        doc.html.contains("<h1 id=\"md-h0\">Title</h1>"),
        "{}",
        doc.html
    );
    assert!(
        doc.html
            .contains("<h2 id=\"md-h1\">Part <code>x</code></h2>"),
        "{}",
        doc.html
    );
    assert!(doc.html.contains("<em>emph</em>"), "{}", doc.html);
    assert!(
        !doc.plain_text.contains('#') && !doc.plain_text.contains('*'),
        "{}",
        doc.plain_text
    );
}

#[test]
fn tables_survive_the_document_sanitizer() {
    let doc = render_markdown_document("| a | b |\n|---|---|\n| 1 | 2 |\n");
    for tag in ["<table>", "<thead>", "<tbody>", "<th>a</th>", "<td>2</td>"] {
        assert!(doc.html.contains(tag), "{tag} missing in {}", doc.html);
    }
}

#[test]
fn fenced_code_keeps_language_class_and_code_block_dto() {
    let doc = render_markdown_document("```rust\nfn main() {}\n```\n");
    assert!(
        doc.html.contains("<code class=\"language-rust\">"),
        "{}",
        doc.html
    );
    assert_eq!(doc.code_blocks.len(), 1);
    assert_eq!(doc.code_blocks[0].language.as_deref(), Some("rust"));
    assert_eq!(doc.code_blocks[0].body, "fn main() {}\n");
}

#[test]
fn math_uses_the_message_math_markup() {
    let doc = render_markdown_document("Energy $E=mc^2$ and\n\n$$\\int_0^1 x\\,dx$$\n");
    assert!(
        doc.html.contains("<span data-mx-maths=\"E=mc^2\">"),
        "{}",
        doc.html
    );
    assert!(
        doc.html
            .contains("<div data-mx-maths=\"\\int_0^1 x\\,dx\">"),
        "{}",
        doc.html
    );
}

#[test]
fn raw_html_is_text_never_markup() {
    let doc = render_markdown_document(
        "<script>alert(1)</script>\n\ninline <b onclick=\"x()\">bold</b> <img src=\"mxc://a/b\">\n",
    );
    assert!(!doc.html.contains("<script"), "{}", doc.html);
    assert!(!doc.html.contains("<b "), "{}", doc.html);
    assert!(!doc.html.contains("<img"), "{}", doc.html);
    assert!(
        doc.plain_text.contains("<script>alert(1)</script>"),
        "{}",
        doc.plain_text
    );
}

#[test]
fn javascript_and_other_unsafe_link_schemes_are_dropped_and_https_kept() {
    let doc = render_markdown_document(
        "[x](javascript:alert(1)) [d](data:text/html,<script>alert(1)</script>) [v](vbscript:alert(1)) [y](https://example.org)\n",
    );
    for scheme in ["javascript:", "data:", "vbscript:"] {
        assert!(!doc.html.contains(scheme), "{scheme} in {}", doc.html);
    }
    assert!(!doc.html.contains("<script"), "{}", doc.html);
    assert!(
        doc.html.contains("href=\"https://example.org\""),
        "{}",
        doc.html
    );
}

#[test]
fn markdown_images_never_produce_an_img() {
    let doc = render_markdown_document("![x](mxc://a/b) ![y](https://example.org/i.png)\n");
    assert!(!doc.html.contains("<img"), "{}", doc.html);
}

#[test]
fn ids_exist_only_on_headings() {
    let doc = render_markdown_document(
        "# H\n\n| a |\n|---|\n| 1 |\n\n- item\n\n> quote\n\n`c`\n\n```\nfence\n```\n",
    );
    assert_eq!(doc.html.matches(" id=").count(), 1, "{}", doc.html);
    assert!(doc.html.contains("<h1 id=\"md-h0\">"), "{}", doc.html);
}

#[test]
fn duplicate_headings_get_unique_sequential_ids() {
    let doc = render_markdown_document("# Same\n\n## Same\n\n# Same\n");
    for id in ["md-h0", "md-h1", "md-h2"] {
        assert_eq!(
            doc.html.matches(&format!("id=\"{id}\"")).count(),
            1,
            "{id} in {}",
            doc.html
        );
    }
}

#[test]
fn a_document_without_headings_has_no_ids() {
    let doc = render_markdown_document("just text\n\n- a\n- b\n");
    assert!(!doc.html.contains(" id="), "{}", doc.html);
}

#[test]
fn deeply_nested_block_quotes_do_not_crash() {
    let markdown = format!("{} deep\n", ">".repeat(5000));
    let doc = render_markdown_document(&markdown);
    // The sanitizer bounds the nesting, so the React side never sees 5000 levels.
    assert!(
        doc.html.matches("<blockquote>").count() <= 100,
        "{}",
        doc.html.len()
    );
}

#[test]
fn message_path_still_drops_heading_ids() {
    use crate::timeline::html_sanitize::sanitize_matrix_html;
    let out = sanitize_matrix_html("<h1 id=\"md-h0\">T</h1><p id=\"x\">p</p>", &[]);
    assert!(!out.contains("id="), "{out}");
}

#[test]
fn message_path_keeps_its_image_handling() {
    use crate::timeline::html_sanitize::sanitize_matrix_html;
    let body = "<img src=\"mxc://a/b\" alt=\"x\">";
    let out = sanitize_matrix_html(body, &[]);
    // Unlike the document sanitizer, the message sanitizer does not remove `img`.
    assert!(out.contains("<img"), "{out}");
    assert!(!super::super::html_sanitize::sanitize_markdown_document_html(body).contains("<img"));
}

#[test]
fn extracts_quotable_blocks_with_enclosing_heading_paths() {
    let markdown = concat!(
        "# Release plan\n\n",
        "Intro with *emphasis* and `code`.\n\n",
        "## Details\n\n",
        "Detail paragraph.\n\n",
        "### Deep\n\n",
        "Deep paragraph.\n\n",
        "# Appendix\n\n",
        "Appendix note.\n",
    );
    let doc = render_markdown_document_model(markdown);
    let summary: Vec<(&[String], &str)> = doc
        .blocks
        .iter()
        .map(|block| (block.heading_path.as_slice(), block.quote_text.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (&[][..], "Release plan"),
            (
                &["Release plan".to_owned()][..],
                "Intro with emphasis and code."
            ),
            (&["Release plan".to_owned()][..], "Details"),
            (
                &["Release plan".to_owned(), "Details".to_owned()][..],
                "Detail paragraph."
            ),
            (
                &["Release plan".to_owned(), "Details".to_owned()][..],
                "Deep"
            ),
            (
                &[
                    "Release plan".to_owned(),
                    "Details".to_owned(),
                    "Deep".to_owned()
                ][..],
                "Deep paragraph."
            ),
            (&[][..], "Appendix"),
            (&["Appendix".to_owned()][..], "Appendix note."),
        ]
    );
}

#[test]
fn collapses_whitespace_trims_and_caps_quotes_at_400_chars_with_ellipsis() {
    let exact_400 = "a".repeat(MARKDOWN_QUOTE_MAX_CHARS);
    let over_400 = "あ".repeat(MARKDOWN_QUOTE_MAX_CHARS + 25);
    let markdown = format!("   first   line\n\tsecond   line   \n\n{exact_400}\n\n{over_400}\n");
    let doc = render_markdown_document_model(&markdown);
    assert_eq!(doc.blocks.len(), 3);
    assert_eq!(doc.blocks[0].quote_text, "first line second line");
    assert_eq!(doc.blocks[1].quote_text, exact_400);
    assert_eq!(
        doc.blocks[1].quote_text.chars().count(),
        MARKDOWN_QUOTE_MAX_CHARS
    );
    assert!(doc.blocks[2].quote_text.ends_with('…'));
    assert_eq!(
        doc.blocks[2].quote_text.chars().count(),
        MARKDOWN_QUOTE_MAX_CHARS
    );
}

#[test]
fn quotes_code_blocks_table_cells_math_and_raw_html_as_plain_text() {
    let markdown = concat!(
        "# Spec\n\n",
        "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n",
        "| Step | Owner |\n|---|---|\n| Build | Ana |\n\n",
        "Formula $E=mc^2$ here.\n\n",
        "<script>alert(1)</script>\n",
    );
    let doc = render_markdown_document_model(markdown);
    let texts: Vec<&str> = doc
        .blocks
        .iter()
        .map(|block| block.quote_text.as_str())
        .collect();
    assert_eq!(
        texts,
        vec![
            "Spec",
            "fn main() { println!(\"hi\"); }",
            "Step",
            "Owner",
            "Build",
            "Ana",
            "Formula E=mc^2 here.",
            "<script>alert(1)</script>",
        ]
    );
    for block in &doc.blocks {
        assert!(!block.quote_text.contains("<pre"));
        assert!(!block.quote_text.contains("<code"));
        assert!(!block.quote_text.contains("<td"));
    }
}

#[test]
fn formats_block_quote_header_for_title_nested_sections_and_headingless_docs() {
    assert_eq!(
        format_markdown_block_quote("plan.md", &[], "Release plan").as_deref(),
        Some("> plan.md\n> Release plan\n\n")
    );
    assert_eq!(
        format_markdown_block_quote(
            "plan.md",
            &["Release plan".to_owned(), "Details".to_owned()],
            "Build"
        )
        .as_deref(),
        Some("> plan.md — Release plan › Details\n> Build\n\n")
    );
    assert_eq!(
        format_markdown_block_quote("plan.md", &[], "   \n\t  "),
        None
    );
}

#[test]
fn markdown_document_block_debug_redacts_document_content() {
    let doc = render_markdown_document_model("# Secret heading\n\nConfidential paragraph.\n");
    let debug = format!("{doc:?}");
    assert!(!debug.contains("Secret heading"), "{debug}");
    assert!(!debug.contains("Confidential paragraph"), "{debug}");
}

#[test]
fn extracts_nested_and_loose_lists_and_scopes_blockquote_headings() {
    let markdown = concat!(
        "# Plan\n\n",
        "- Parent\n",
        "  - Child A\n",
        "  - Child B\n\n",
        "- Loose first\n\n",
        "  Loose second\n\n",
        "> ## Quoted heading\n",
        ">\n",
        "> Quoted body\n\n",
        "After quote.\n",
    );
    let doc = render_markdown_document_model(markdown);
    let summary: Vec<(usize, &[String], &str)> = doc
        .blocks
        .iter()
        .map(|block| {
            (
                block.index,
                block.heading_path.as_slice(),
                block.quote_text.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (0, &[][..], "Plan"),
            (1, &["Plan".to_owned()][..], "Parent"),
            (2, &["Plan".to_owned()][..], "Child A"),
            (3, &["Plan".to_owned()][..], "Child B"),
            (4, &["Plan".to_owned()][..], "Loose first"),
            (5, &["Plan".to_owned()][..], "Loose second"),
            (6, &["Plan".to_owned()][..], "Quoted heading"),
            (
                7,
                &["Plan".to_owned(), "Quoted heading".to_owned()][..],
                "Quoted body"
            ),
            (8, &["Plan".to_owned()][..], "After quote."),
        ]
    );
}

#[test]
fn diffs_markdown_versions_into_grouped_hunks_with_line_numbers_and_counts() {
    let previous = concat!(
        "# Release plan\n",
        "\n",
        "Alpha\n",
        "Beta\n",
        "Gamma\n",
        "Delta\n",
        "Epsilon\n",
        "Zeta\n",
        "Eta\n",
        "Theta\n",
        "Iota\n",
        "Old tail\n",
    );
    let current = concat!(
        "# Release plan\n",
        "\n",
        "Alpha\n",
        "Beta updated\n",
        "Beta extra\n",
        "Gamma\n",
        "Delta\n",
        "Epsilon\n",
        "Zeta\n",
        "Eta\n",
        "Theta\n",
        "Iota\n",
        "New tail\n",
    );
    let diff = diff_markdown_documents(previous, current);
    assert_eq!(diff.added_lines, 3);
    assert_eq!(diff.removed_lines, 2);
    assert_eq!(diff.hunks.len(), 2);

    let first = &diff.hunks[0];
    assert_eq!(first.old_start, 1);
    assert_eq!(first.new_start, 1);
    assert!(first.lines.iter().any(|line| {
        line.kind == MarkdownDiffLineKind::Removed
            && line.old_line == Some(4)
            && line.new_line.is_none()
            && line.text == "Beta"
    }));
    assert!(first.lines.iter().any(|line| {
        line.kind == MarkdownDiffLineKind::Added
            && line.old_line.is_none()
            && line.new_line == Some(4)
            && line.text == "Beta updated"
    }));
    assert!(first.lines.iter().any(|line| {
        line.kind == MarkdownDiffLineKind::Added
            && line.old_line.is_none()
            && line.new_line == Some(5)
            && line.text == "Beta extra"
    }));

    let second = &diff.hunks[1];
    assert!(
        second
            .lines
            .iter()
            .any(|line| { line.kind == MarkdownDiffLineKind::Removed && line.text == "Old tail" })
    );
    assert!(
        second
            .lines
            .iter()
            .any(|line| { line.kind == MarkdownDiffLineKind::Added && line.text == "New tail" })
    );
}

#[test]
fn diffs_identical_markdown_documents_as_empty() {
    let diff = diff_markdown_documents("# Same\r\n\r\nLine\r\n", "# Same\n\nLine\n");
    assert_eq!(diff.added_lines, 0);
    assert_eq!(diff.removed_lines, 0);
    assert!(diff.hunks.is_empty());
}

#[test]
fn markdown_document_diff_and_version_debug_redact_sensitive_fields() {
    let diff = diff_markdown_documents("Secret old line\n", "Secret new line\n");
    let diff_debug = format!("{diff:?}");
    assert!(!diff_debug.contains("Secret old line"), "{diff_debug}");
    assert!(!diff_debug.contains("Secret new line"), "{diff_debug}");

    let version = koushi_protocol::event::MarkdownDocumentVersion {
        version: 2,
        previous_event_id: Some("$secret-event:example.invalid".to_owned()),
    };
    let version_debug = format!("{version:?}");
    assert!(
        !version_debug.contains("$secret-event:example.invalid"),
        "{version_debug}"
    );
    assert!(version_debug.contains("EventId(..)"), "{version_debug}");
}

#[test]
fn markdown_diff_falls_back_to_linear_replacement_past_myers_limit() {
    // Two disjoint segments on each side of a shared middle anchor force a
    // minimal edit distance of 4 * segment > MAX_MYERS_EDIT_DISTANCE (1024),
    // with no common prefix or suffix. Myers would match the middle anchor as
    // context, so observing it emitted as both Removed and Added proves the
    // linear fallback path ran.
    let segment = MAX_MYERS_EDIT_DISTANCE / 4 + 1;
    let shared_anchor = "shared-middle-anchor";

    let mut previous_lines = Vec::with_capacity(segment * 2 + 1);
    let mut current_lines = Vec::with_capacity(segment * 2 + 1);
    for idx in 0..segment {
        previous_lines.push(format!("old-head-{idx}"));
        current_lines.push(format!("new-head-{idx}"));
    }
    previous_lines.push(shared_anchor.to_owned());
    current_lines.push(shared_anchor.to_owned());
    for idx in 0..segment {
        previous_lines.push(format!("old-tail-{idx}"));
        current_lines.push(format!("new-tail-{idx}"));
    }

    let previous = previous_lines.join("\n");
    let current = current_lines.join("\n");
    let expected_side_len = previous_lines.len() as u32;

    let diff = diff_markdown_documents(&previous, &current);
    assert_eq!(diff.removed_lines, expected_side_len);
    assert_eq!(diff.added_lines, expected_side_len);
    assert_eq!(diff.hunks.len(), 1);

    let hunk = &diff.hunks[0];
    assert_eq!(hunk.old_start, 1);
    assert_eq!(hunk.old_count, expected_side_len);
    assert_eq!(hunk.new_start, 1);
    assert_eq!(hunk.new_count, expected_side_len);
    assert_eq!(hunk.lines.len(), previous_lines.len() + current_lines.len());
    assert!(
        hunk.lines
            .iter()
            .all(|line| line.kind != MarkdownDiffLineKind::Context)
    );
    assert!(
        hunk.lines[..previous_lines.len()]
            .iter()
            .all(|line| line.kind == MarkdownDiffLineKind::Removed)
    );
    assert!(
        hunk.lines[previous_lines.len()..]
            .iter()
            .all(|line| line.kind == MarkdownDiffLineKind::Added)
    );
    assert_eq!(hunk.lines[segment].kind, MarkdownDiffLineKind::Removed);
    assert_eq!(hunk.lines[segment].text, shared_anchor);
    assert_eq!(
        hunk.lines[previous_lines.len() + segment].kind,
        MarkdownDiffLineKind::Added
    );
    assert_eq!(
        hunk.lines[previous_lines.len() + segment].text,
        shared_anchor
    );
}

#[test]
fn diffs_empty_to_non_empty_and_deletion_only_hunks() {
    let added_only = diff_markdown_documents("", "# Title\nBody line\n");
    assert_eq!(added_only.added_lines, 2);
    assert_eq!(added_only.removed_lines, 0);
    assert_eq!(added_only.hunks.len(), 1);
    let added_hunk = &added_only.hunks[0];
    assert_eq!(added_hunk.old_start, 0);
    assert_eq!(added_hunk.old_count, 0);
    assert_eq!(added_hunk.new_start, 1);
    assert_eq!(added_hunk.new_count, 2);
    assert_eq!(added_hunk.lines.len(), 2);
    assert!(added_hunk.lines.iter().all(|line| {
        line.kind == MarkdownDiffLineKind::Added
            && line.old_line.is_none()
            && line.new_line.is_some()
    }));
    assert_eq!(added_hunk.lines[0].new_line, Some(1));
    assert_eq!(added_hunk.lines[0].text, "# Title");
    assert_eq!(added_hunk.lines[1].new_line, Some(2));
    assert_eq!(added_hunk.lines[1].text, "Body line");

    let cleared = diff_markdown_documents("# Old\nGone\n", "");
    assert_eq!(cleared.added_lines, 0);
    assert_eq!(cleared.removed_lines, 2);
    assert_eq!(cleared.hunks.len(), 1);
    let cleared_hunk = &cleared.hunks[0];
    assert_eq!(cleared_hunk.old_start, 1);
    assert_eq!(cleared_hunk.old_count, 2);
    assert_eq!(cleared_hunk.new_start, 0);
    assert_eq!(cleared_hunk.new_count, 0);
    assert!(cleared_hunk.lines.iter().all(|line| {
        line.kind == MarkdownDiffLineKind::Removed
            && line.old_line.is_some()
            && line.new_line.is_none()
    }));

    let pure_deletion_in_context =
        diff_markdown_documents("Keep 1\nDrop 1\nDrop 2\nKeep 2\n", "Keep 1\nKeep 2\n");
    assert_eq!(pure_deletion_in_context.added_lines, 0);
    assert_eq!(pure_deletion_in_context.removed_lines, 2);
    assert_eq!(pure_deletion_in_context.hunks.len(), 1);
    let del_hunk = &pure_deletion_in_context.hunks[0];
    assert_eq!(del_hunk.old_start, 1);
    assert_eq!(del_hunk.old_count, 4);
    assert_eq!(del_hunk.new_start, 1);
    assert_eq!(del_hunk.new_count, 2);
    let summary: Vec<_> = del_hunk
        .lines
        .iter()
        .map(|line| (line.kind, line.old_line, line.new_line, line.text.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (MarkdownDiffLineKind::Context, Some(1), Some(1), "Keep 1"),
            (MarkdownDiffLineKind::Removed, Some(2), None, "Drop 1"),
            (MarkdownDiffLineKind::Removed, Some(3), None, "Drop 2"),
            (MarkdownDiffLineKind::Context, Some(4), Some(2), "Keep 2"),
        ]
    );
}

#[test]
fn markdown_diff_hunk_and_line_debug_redact_line_text() {
    let diff = diff_markdown_documents(
        "Secret context line\nSecret old line\n",
        "Secret context line\nSecret new line\n",
    );
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    let hunk_debug = format!("{hunk:?}");
    assert!(hunk_debug.contains("MarkdownDiffHunk"), "{hunk_debug}");
    assert!(hunk_debug.contains("line_count: 3"), "{hunk_debug}");
    for secret in ["Secret context line", "Secret old line", "Secret new line"] {
        assert!(!hunk_debug.contains(secret), "{hunk_debug}");
    }

    assert_eq!(hunk.lines.len(), 3);
    for line in &hunk.lines {
        let line_debug = format!("{line:?}");
        assert!(line_debug.contains("MarkdownDiffLine"), "{line_debug}");
        assert!(line_debug.contains("text_bytes:"), "{line_debug}");
        assert!(!line_debug.contains(&line.text), "{line_debug}");
    }
}
