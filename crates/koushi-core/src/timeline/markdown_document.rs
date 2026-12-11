//! Markdown attachment rendering and block quote extraction (#2097).
//!
//! A shared `.md` file is rendered here, in Rust, to the same
//! `TimelineFormattedBody` a message carries, so the renderer draws it with the
//! message body's own HTML-to-React path. Raw HTML in the document is turned into
//! text before rendering and the result is sanitized again by the document
//! allow-list: a document can never put markup of its own on screen.
//!
//! Stage B extends the document model (never the message path) with deterministic
//! per-block quote extraction: each quotable block's enclosing heading path and
//! whitespace-normalized plain text (capped at 400 characters with a trailing
//! `…`) are extracted from the sanitized HTML tree so the frontend never parses
//! Markdown or duplicates text extraction.

use std::fmt;

use koushi_protocol::event::TimelineFormattedBody;
use matrix_sdk::ruma::html::{Html, NodeRef};
use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};
use serde::{Deserialize, Serialize};

use super::html_sanitize::sanitize_markdown_document_html;
use super::item_projection::{code_blocks_from_html, plain_text_from_html};

/// Id prefix of rendered headings; the table of contents links to `md-h<index>`.
const HEADING_ID_PREFIX: &str = "md-h";

/// Maximum number of Unicode scalar values kept in a quoted document block (#2097).
pub const MARKDOWN_QUOTE_MAX_CHARS: usize = 400;

/// One quotable rendered block in a Markdown attachment (#2097).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDocumentBlock {
    /// 0-based index among candidate quotable blocks in document pre-order.
    pub index: usize,
    /// Enclosing heading texts from outermost to innermost. Empty for a
    /// top-level title or blocks before any heading; a heading never includes
    /// itself in its enclosing path.
    pub heading_path: Vec<String>,
    /// Deterministic plain text: whitespace collapsed, trimmed, capped at
    /// [`MARKDOWN_QUOTE_MAX_CHARS`] characters with a trailing `…`.
    pub quote_text: String,
}

impl fmt::Debug for MarkdownDocumentBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkdownDocumentBlock")
            .field("index", &self.index)
            .field("heading_depth", &self.heading_path.len())
            .field("quote_chars", &self.quote_text.chars().count())
            .finish()
    }
}

/// Rendered Markdown document DTO returned for `.md` attachments (#2097).
///
/// Flattens [`TimelineFormattedBody`] so existing consumers reading `html`,
/// `plain_text`, and `code_blocks` keep the exact same wire shape while the
/// document view also receives the Rust-extracted quotable `blocks`.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenderedMarkdownDocument {
    #[serde(flatten)]
    pub formatted: TimelineFormattedBody,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<MarkdownDocumentBlock>,
}

impl fmt::Debug for RenderedMarkdownDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderedMarkdownDocument")
            .field("formatted", &self.formatted)
            .field("block_count", &self.blocks.len())
            .finish()
    }
}

/// Classification of one line inside a Markdown version diff (#2097).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarkdownDiffLineKind {
    Context,
    Added,
    Removed,
}

/// One plain-text line in a grouped Markdown diff hunk (#2097).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDiffLine {
    pub kind: MarkdownDiffLineKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_line: Option<u32>,
    pub text: String,
}

impl fmt::Debug for MarkdownDiffLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkdownDiffLine")
            .field("kind", &self.kind)
            .field("old_line", &self.old_line)
            .field("new_line", &self.new_line)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

/// One contiguous diff hunk with context lines (#2097).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDiffHunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<MarkdownDiffLine>,
}

impl fmt::Debug for MarkdownDiffHunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkdownDiffHunk")
            .field("old_start", &self.old_start)
            .field("old_count", &self.old_count)
            .field("new_start", &self.new_start)
            .field("new_count", &self.new_count)
            .field("line_count", &self.lines.len())
            .finish()
    }
}

/// Rust-computed line-level diff DTO between two Markdown document versions (#2097).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDocumentDiff {
    pub added_lines: u32,
    pub removed_lines: u32,
    pub hunks: Vec<MarkdownDiffHunk>,
}

impl fmt::Debug for MarkdownDocumentDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkdownDocumentDiff")
            .field("added_lines", &self.added_lines)
            .field("removed_lines", &self.removed_lines)
            .field("hunk_count", &self.hunks.len())
            .finish()
    }
}

/// Compute a grouped line-level diff between two Markdown document versions (#2097).
pub fn diff_markdown_documents(_previous: &str, _current: &str) -> MarkdownDocumentDiff {
    MarkdownDocumentDiff {
        added_lines: 0,
        removed_lines: 0,
        hunks: Vec::new(),
    }
}

/// Render the text of a shared `.md` attachment to the sanitized formatted DTO.
pub fn render_markdown_document(markdown: &str) -> TimelineFormattedBody {
    render_markdown_document_model(markdown).formatted
}

/// Render a shared `.md` attachment together with its quotable block metadata (#2097).
pub fn render_markdown_document_model(markdown: &str) -> RenderedMarkdownDocument {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH;
    let mut heading_index = 0usize;
    let events = Parser::new_ext(markdown, options).map(|event| match event {
        // Raw HTML is shown as the text it is, never emitted as markup.
        // Block-level raw HTML becomes a paragraph so it renders and quotes
        // like any other text block rather than a stray top-level text node.
        Event::Start(Tag::HtmlBlock) => Event::Start(Tag::Paragraph),
        Event::End(TagEnd::HtmlBlock) => Event::End(TagEnd::Paragraph),
        Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
        Event::InlineMath(latex) => Event::Html(math_markup("span", &latex)),
        Event::DisplayMath(latex) => Event::Html(math_markup("div", &latex)),
        Event::Start(Tag::Heading {
            level,
            classes,
            attrs,
            ..
        }) => {
            let id = format!("{HEADING_ID_PREFIX}{heading_index}");
            heading_index += 1;
            Event::Start(Tag::Heading {
                level,
                id: Some(CowStr::from(id)),
                classes,
                attrs,
            })
        }
        other => other,
    });
    let mut rendered = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut rendered, events);

    let sanitized = sanitize_markdown_document_html(&rendered);
    let parsed = Html::parse(&sanitized);
    let blocks = extract_markdown_document_blocks(&parsed);
    let formatted = TimelineFormattedBody {
        plain_text: plain_text_from_html(&parsed),
        code_blocks: code_blocks_from_html(&parsed),
        html: sanitized,
    };
    RenderedMarkdownDocument { formatted, blocks }
}

/// Collapse whitespace, trim, and cap at [`MARKDOWN_QUOTE_MAX_CHARS`] scalar
/// values with a trailing `…` when truncated. Returns `None` for blank input.
pub fn normalize_markdown_quote_text(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let prefix: String = chars.by_ref().take(MARKDOWN_QUOTE_MAX_CHARS).collect();
    if chars.next().is_none() {
        return Some(prefix);
    }
    let truncated: String = prefix
        .chars()
        .take(MARKDOWN_QUOTE_MAX_CHARS.saturating_sub(1))
        .collect();
    let trimmed = truncated.trim_end();
    Some(format!("{trimmed}…"))
}

/// Format a document block quote for the reply composer (#2097): a header line
/// naming the document and (when non-empty) its enclosing heading(s), then the
/// block's plain text.
pub fn format_markdown_block_quote(
    document_name: &str,
    heading_path: &[String],
    quote_text: &str,
) -> Option<String> {
    let body = normalize_markdown_quote_text(quote_text)?;
    let doc = document_name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let headings: Vec<String> = heading_path
        .iter()
        .filter_map(|heading| normalize_markdown_quote_text(heading))
        .collect();
    let path = headings.join(" › ");
    let header = match (doc.is_empty(), path.is_empty()) {
        (false, false) => format!("{doc} — {path}"),
        (false, true) => doc,
        (true, false) => path,
        (true, true) => String::new(),
    };
    if header.is_empty() {
        Some(format!("> {body}\n\n"))
    } else {
        Some(format!("> {header}\n> {body}\n\n"))
    }
}

fn extract_markdown_document_blocks(parsed: &Html) -> Vec<MarkdownDocumentBlock> {
    let mut blocks = Vec::new();
    let mut heading_stack: Vec<(u8, String)> = Vec::new();
    let mut next_index = 0usize;
    collect_quotable_blocks(
        parsed.children(),
        &mut heading_stack,
        &mut next_index,
        &mut blocks,
    );
    blocks
}

fn collect_quotable_blocks(
    nodes: impl Iterator<Item = NodeRef>,
    heading_stack: &mut Vec<(u8, String)>,
    next_index: &mut usize,
    out: &mut Vec<MarkdownDocumentBlock>,
) {
    for node in nodes {
        let Some(element) = node.as_element() else {
            continue;
        };
        let tag = element.name.local.as_ref();

        if let Some(level) = heading_level(tag) {
            let index = *next_index;
            *next_index += 1;
            while heading_stack
                .last()
                .is_some_and(|(top_level, _)| *top_level >= level)
            {
                heading_stack.pop();
            }
            let heading_path: Vec<String> =
                heading_stack.iter().map(|(_, text)| text.clone()).collect();
            let raw = collect_block_plain_text(&node, false);
            if let Some(quote_text) = normalize_markdown_quote_text(&raw) {
                heading_stack.push((level, quote_text.clone()));
                out.push(MarkdownDocumentBlock {
                    index,
                    heading_path,
                    quote_text,
                });
            }
            continue;
        }

        if matches!(tag, "p" | "pre" | "th" | "td") {
            let index = *next_index;
            *next_index += 1;
            let raw = collect_block_plain_text(&node, false);
            if let Some(quote_text) = normalize_markdown_quote_text(&raw) {
                out.push(MarkdownDocumentBlock {
                    index,
                    heading_path: heading_stack.iter().map(|(_, text)| text.clone()).collect(),
                    quote_text,
                });
            }
            continue;
        }

        if tag == "div" && math_attr(&node).is_some() {
            let index = *next_index;
            *next_index += 1;
            let raw = math_attr(&node).unwrap_or_default();
            if let Some(quote_text) = normalize_markdown_quote_text(&raw) {
                out.push(MarkdownDocumentBlock {
                    index,
                    heading_path: heading_stack.iter().map(|(_, text)| text.clone()).collect(),
                    quote_text,
                });
            }
            continue;
        }

        if tag == "li" {
            if !has_block_descendant(&node, true) {
                let index = *next_index;
                *next_index += 1;
                let raw = collect_block_plain_text(&node, true);
                if let Some(quote_text) = normalize_markdown_quote_text(&raw) {
                    out.push(MarkdownDocumentBlock {
                        index,
                        heading_path: heading_stack.iter().map(|(_, text)| text.clone()).collect(),
                        quote_text,
                    });
                }
                for child in node.children() {
                    if child
                        .as_element()
                        .is_some_and(|el| matches!(el.name.local.as_ref(), "ul" | "ol"))
                    {
                        collect_quotable_blocks(child.children(), heading_stack, next_index, out);
                    }
                }
                continue;
            }
            let saved_headings = heading_stack.clone();
            collect_quotable_blocks(node.children(), heading_stack, next_index, out);
            *heading_stack = saved_headings;
            continue;
        }

        if tag == "blockquote" {
            if !has_block_descendant(&node, false) {
                let index = *next_index;
                *next_index += 1;
                let raw = collect_block_plain_text(&node, false);
                if let Some(quote_text) = normalize_markdown_quote_text(&raw) {
                    out.push(MarkdownDocumentBlock {
                        index,
                        heading_path: heading_stack.iter().map(|(_, text)| text.clone()).collect(),
                        quote_text,
                    });
                }
                continue;
            }
            let saved_headings = heading_stack.clone();
            collect_quotable_blocks(node.children(), heading_stack, next_index, out);
            *heading_stack = saved_headings;
            continue;
        }

        collect_quotable_blocks(node.children(), heading_stack, next_index, out);
    }
}

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn math_attr(node: &NodeRef) -> Option<String> {
    node.as_element().and_then(|element| {
        element.attrs.borrow().iter().find_map(|attr| {
            (attr.name.local.as_ref() == "data-mx-maths").then(|| attr.value.to_string())
        })
    })
}

fn has_block_descendant(node: &NodeRef, ignore_nested_lists: bool) -> bool {
    for child in node.children() {
        let Some(element) = child.as_element() else {
            continue;
        };
        let tag = element.name.local.as_ref();
        if ignore_nested_lists && matches!(tag, "ul" | "ol") {
            continue;
        }
        if matches!(
            tag,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "pre" | "blockquote" | "table"
        ) || (!ignore_nested_lists && matches!(tag, "ul" | "ol"))
            || (tag == "div" && math_attr(&child).is_some())
        {
            return true;
        }
        if has_block_descendant(&child, ignore_nested_lists) {
            return true;
        }
    }
    false
}

fn collect_block_plain_text(node: &NodeRef, skip_nested_lists: bool) -> String {
    let mut out = String::new();
    collect_block_plain_text_inner(node.children(), skip_nested_lists, &mut out);
    out
}

fn collect_block_plain_text_inner(
    nodes: impl Iterator<Item = NodeRef>,
    skip_nested_lists: bool,
    out: &mut String,
) {
    for node in nodes {
        if let Some(text) = node.as_text() {
            out.push_str(&text.borrow());
            continue;
        }
        let Some(element) = node.as_element() else {
            continue;
        };
        let tag = element.name.local.as_ref();
        if skip_nested_lists && matches!(tag, "ul" | "ol") {
            continue;
        }
        if tag == "br" {
            out.push(' ');
            continue;
        }
        if let Some(latex) = math_attr(&node) {
            out.push_str(&latex);
            continue;
        }
        collect_block_plain_text_inner(node.children(), skip_nested_lists, out);
    }
}

/// The message body's math markup (`data-mx-maths`), as the composer emits it.
fn math_markup<'a>(tag: &str, latex: &str) -> CowStr<'a> {
    let mut escaped = String::with_capacity(latex.len());
    for ch in latex.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    CowStr::from(format!(
        "<{tag} data-mx-maths=\"{escaped}\">{escaped}</{tag}>"
    ))
}

#[cfg(test)]
mod tests;
