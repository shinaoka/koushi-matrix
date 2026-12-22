//! The first lines of a text attachment, as the shipped card shows them
//! (`filePreview.ts`, `fileTypeCategory.ts`): which files qualify, how many
//! lines, and the size limit that keeps a room of large files from being
//! fetched unprompted.

use koushi_gpui_bridge::protocol::TimelineMedia;

/// Largest file the card fetches by itself, the same cap Core reads with.
pub(crate) const MAX_BYTES: u64 = koushi_gpui_bridge::documents::MAX_TEXT_PREVIEW_BYTES;
/// Lines the card shows before the reader opens the whole text.
pub(crate) const LINES: usize = 6;

/// Extensions the shipped table calls text.
const TEXT: &[&str] = &[
    "txt", "md", "markdown", "log", "json", "yaml", "yml", "toml", "xml", "html", "css", "js",
    "ts", "tsx", "py", "rs", "go", "c", "h", "cpp", "java", "sh", "tex", "typ",
];
/// Extensions it knows as something else; a known one outranks the MIME type.
const OTHER: &[&str] = &[
    "xls", "xlsx", "xlsm", "csv", "tsv", "ods", "numbers", "doc", "docx", "odt", "rtf", "pages",
    "ppt", "pptx", "odp", "key", "pdf", "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst",
    "png", "jpg", "jpeg", "gif", "webp", "heic", "svg", "bmp", "mp3", "m4a", "aac", "wav", "flac",
    "ogg", "opus", "mp4", "m4v", "mov", "mkv", "webm", "avi",
];

pub(crate) fn extension(filename: &str) -> Option<String> {
    filename
        .rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

/// Whether the shipped card would call this file a PDF, by the same rule.
pub(crate) fn is_pdf(filename: &str, mimetype: Option<&str>) -> bool {
    match extension(filename).as_deref() {
        Some("pdf") => true,
        Some(known) if TEXT.contains(&known) || OTHER.contains(&known) => false,
        _ => mimetype.is_some_and(|mime| {
            let mime = mime.split(';').next().unwrap_or("").trim();
            mime.eq_ignore_ascii_case("application/pdf")
        }),
    }
}

/// Whether the shipped card would call this file text: its extension decides,
/// and the MIME type only when the extension is not one it knows.
fn is_text(filename: &str, mimetype: Option<&str>) -> bool {
    let extension = extension(filename);
    if let Some(extension) = extension.as_deref() {
        if TEXT.contains(&extension) {
            return true;
        }
        if OTHER.contains(&extension) {
            return false;
        }
    }
    let mime = mimetype
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    // csv is a spreadsheet by MIME type too.
    (mime.starts_with("text/") && mime != "text/csv") || mime == "application/json"
}

/// Whether the card shows (and so fetches) a preview of this attachment.
/// Markdown has its own document path.
pub(crate) fn previews(media: &TimelineMedia) -> bool {
    !super::media_view::is_markdown(media)
        && media.size.is_none_or(|size| size <= MAX_BYTES)
        && is_text(&media.filename, media.mimetype.as_deref())
}

/// The first `LINES` lines, kept as they are; a trailing newline never makes
/// an empty last line.
pub(crate) fn first_lines(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    lines.truncate(LINES);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_decides_and_the_mime_type_fills_the_gaps() {
        assert!(is_text("notes.TXT", None));
        assert!(is_text("main.rs", Some("application/octet-stream")));
        assert!(is_text("README", Some("text/plain; charset=utf-8")));
        assert!(is_text("data", Some("application/json")));
        assert!(!is_text("table.csv", Some("text/plain")));
        assert!(!is_text("photo.png", Some("text/plain")));
        assert!(!is_text("archive", Some("application/zip")));
        assert!(!is_text(".hidden", None));
    }

    #[test]
    fn a_pdf_is_told_by_the_same_rule() {
        assert!(is_pdf("Plan.PDF", None));
        assert!(is_pdf("plan", Some("application/pdf")));
        assert!(!is_pdf("plan.txt", Some("application/pdf")));
        assert!(!is_pdf("plan.docx", Some("application/pdf")));
        assert!(!is_pdf("plan", None));
    }

    #[test]
    fn only_the_first_lines_are_kept_without_an_empty_tail() {
        assert_eq!(first_lines("a\r\nb\r\n"), "a\nb");
        assert_eq!(first_lines("only"), "only");
        assert_eq!(first_lines(""), "");
        let long = (1..=10).map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(first_lines(&long.join("\n")), "1\n2\n3\n4\n5\n6");
    }
}
