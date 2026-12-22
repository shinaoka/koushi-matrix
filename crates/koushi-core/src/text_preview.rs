//! Reads a downloaded text attachment for a preview or the document view
//! (#2096, #2097), with the same limits in every client.

use std::{io::Read as _, path::Path};

/// Largest text attachment that is previewed. Larger files are refused rather
/// than truncated, so a preview never shows a document that looks whole but is
/// not.
pub const MAX_TEXT_PREVIEW_BYTES: u64 = 256 * 1024;

/// Why a text attachment cannot be previewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPreviewError {
    Unavailable,
    TooLarge,
    NotText,
}

impl TextPreviewError {
    /// A fixed description without private data.
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "media download reference is unavailable",
            Self::TooLarge => "media file is too large to preview",
            Self::NotText => "media file is not text",
        }
    }
}

/// The text of a file in Core's media cache. The caller has already resolved
/// `file` inside that cache; errors carry neither the path nor the content.
pub fn read_text_preview(file: &Path, max_bytes: u64) -> Result<String, TextPreviewError> {
    let file = std::fs::File::open(file).map_err(|_| TextPreviewError::Unavailable)?;
    // One byte past the cap is enough to refuse, also when the file grows
    // while it is read.
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| TextPreviewError::Unavailable)?;
    if bytes.len() as u64 > max_bytes {
        return Err(TextPreviewError::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| TextPreviewError::NotText)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_whole_or_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.md");
        assert_eq!(
            read_text_preview(&file, 4),
            Err(TextPreviewError::Unavailable)
        );
        std::fs::write(&file, "text").unwrap();
        assert_eq!(read_text_preview(&file, 4).as_deref(), Ok("text"));
        assert_eq!(read_text_preview(&file, 3), Err(TextPreviewError::TooLarge));
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert_eq!(read_text_preview(&file, 4), Err(TextPreviewError::NotText));
    }
}
