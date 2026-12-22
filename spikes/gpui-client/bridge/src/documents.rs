//! Markdown attachments as documents: fetched through Core's media cache,
//! read with Core's limits (`koushi_core::text_preview`), and rendered by Core.
//! The text lives only in memory here; the file stays in Core's own cache.

use koushi_core::AttachmentFetchFailure;
pub use koushi_core::timeline::{
    MARKDOWN_QUOTE_MAX_CHARS, MarkdownDiffHunk, MarkdownDiffLine, MarkdownDiffLineKind,
    MarkdownDocumentBlock, MarkdownDocumentDiff, RenderedMarkdownDocument, diff_markdown_documents,
    format_markdown_block_quote, normalize_markdown_quote_text, render_markdown_document_model,
};

use koushi_core::text_preview::read_text_preview;
pub use koushi_core::text_preview::{MAX_TEXT_PREVIEW_BYTES, TextPreviewError};

use crate::Bridge;

/// A document: the file's text, and Core's rendering of it (headings with
/// ids `md-h<n>` in the html, and the blocks that can be quoted).
#[derive(Clone, Debug)]
pub struct Document {
    pub source: String,
    pub rendered: RenderedMarkdownDocument,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocumentFailure {
    /// Core could not provide the file.
    Fetch(AttachmentFetchFailure),
    /// The file is there but is not shown.
    Preview(TextPreviewError),
}

/// The text of a fetched file, or why it cannot be shown.
fn read_text(path: &std::path::Path) -> Result<String, DocumentFailure> {
    read_text_preview(path, MAX_TEXT_PREVIEW_BYTES).map_err(DocumentFailure::Preview)
}

impl Bridge {
    /// Fetches the `.md` attachment of an event and renders it with Core.
    pub fn fetch_document(
        &self,
        room_id: String,
        event_id: String,
        done: impl FnOnce(Result<Document, DocumentFailure>) + Send + 'static,
    ) {
        self.fetch_attachment(room_id, event_id, false, move |result| {
            done(
                result
                    .map_err(DocumentFailure::Fetch)
                    .and_then(|file| read_text(&file.path))
                    .map(|source| Document {
                        rendered: render_markdown_document_model(&source),
                        source,
                    }),
            )
        });
    }

    /// Fetches two versions of a document and compares them with Core.
    pub fn fetch_document_diff(
        &self,
        room_id: String,
        previous_event_id: String,
        current_event_id: String,
        done: impl FnOnce(Result<MarkdownDocumentDiff, DocumentFailure>) + Send + 'static,
    ) {
        let conn = std::sync::Arc::clone(&self.conn);
        self.spawn(async move {
            let read = |fetched: Result<koushi_core::FetchedAttachment, AttachmentFetchFailure>| {
                fetched
                    .map_err(DocumentFailure::Fetch)
                    .and_then(|file| read_text(&file.path))
            };
            let previous = read(
                conn.fetch_attachment(room_id.clone(), previous_event_id, false)
                    .await,
            );
            let current = read(
                conn.fetch_attachment(room_id, current_event_id, false)
                    .await,
            );
            done(match (previous, current) {
                (Ok(previous), Ok(current)) => Ok(diff_markdown_documents(&previous, &current)),
                (Err(failure), _) | (_, Err(failure)) => Err(failure),
            });
        });
    }
}
