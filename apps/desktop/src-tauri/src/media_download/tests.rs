use super::*;

fn request(path: &str) -> Request<Vec<u8>> {
    Request::builder()
        .uri(format!("koushi-media://localhost{path}"))
        .body(Vec::new())
        .expect("request")
}

fn cache_with_file(file_name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("media-downloads");
    std::fs::create_dir_all(root.join("1234567890123456")).expect("room dir");
    std::fs::write(root.join("1234567890123456").join(file_name), bytes).expect("cache file");
    (temp, root)
}

#[test]
fn serves_an_image_from_the_managed_cache() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"\x89PNG\r\n\x1a\nrest");
    let response = protocol_response(
        &request("/download/png/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(tauri::http::header::CONTENT_TYPE),
        Some(&"image/png".parse().expect("header value"))
    );
    assert_eq!(
        response.headers().get("X-Content-Type-Options"),
        Some(&"nosniff".parse().expect("header value"))
    );
    assert!(response.body().starts_with(b"\x89PNG"));
    drop(temp);
}

#[test]
fn rejects_unknown_tokens_and_traversal_refs() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"x");
    for path in [
        "/download/tiff/1234567890123456/6543210987654321",
        "/download/png/1234567890123456/6543210987654321/extra",
        "/download/png/../../etc/passwd",
        "/download/png/1234567890123456/..",
        "/asset/png/1234567890123456/6543210987654321",
    ] {
        let response = protocol_response(&request(path), std::slice::from_ref(&root));
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert!(response.body().is_empty());
    }
    drop(temp);
}

fn ranged_request(range: &str) -> Request<Vec<u8>> {
    Request::builder()
        .uri("koushi-media://localhost/download/mp4/1234567890123456/6543210987654321")
        .header(tauri::http::header::RANGE, range)
        .body(Vec::new())
        .expect("request")
}

/// #2096: a media element seeks, so one byte range must answer with 206 and
/// the rest with the whole body; AVFoundation refuses a range-less handler.
#[test]
fn answers_byte_ranges_for_media_elements() {
    let (_temp, root) = cache_with_file("6543210987654321.bin", b"0123456789");
    let full = protocol_response(
        &request("/download/mp4/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root),
    );
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(
        full.headers()
            .get(tauri::http::header::ACCEPT_RANGES)
            .unwrap(),
        "bytes"
    );
    assert!(
        full.headers()
            .get(tauri::http::header::CONTENT_RANGE)
            .is_none()
    );
    assert_eq!(full.body().as_slice(), b"0123456789");

    let bounded = protocol_response(&ranged_request("bytes=2-4"), std::slice::from_ref(&root));
    assert_eq!(bounded.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(bounded.body().as_slice(), b"234");
    assert_eq!(
        bounded
            .headers()
            .get(tauri::http::header::CONTENT_RANGE)
            .unwrap(),
        "bytes 2-4/10"
    );

    assert_eq!(
        protocol_response(&ranged_request("bytes=7-"), std::slice::from_ref(&root))
            .body()
            .as_slice(),
        b"789"
    );
    assert_eq!(
        protocol_response(&ranged_request("bytes=-3"), std::slice::from_ref(&root))
            .body()
            .as_slice(),
        b"789"
    );
    // An end past the file is clamped, not refused.
    assert_eq!(
        protocol_response(&ranged_request("bytes=8-99"), std::slice::from_ref(&root))
            .body()
            .as_slice(),
        b"89"
    );

    let unsatisfiable =
        protocol_response(&ranged_request("bytes=10-"), std::slice::from_ref(&root));
    assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert!(unsatisfiable.body().is_empty());
    assert_eq!(
        unsatisfiable
            .headers()
            .get(tauri::http::header::CONTENT_RANGE)
            .unwrap(),
        "bytes */10"
    );

    // Anything the parser does not understand still gets the whole file.
    for ignored in ["bytes=0-1,3-4", "items=0-1", "bytes=nonsense"] {
        let response = protocol_response(&ranged_request(ignored), std::slice::from_ref(&root));
        assert_eq!(response.status(), StatusCode::OK, "{ignored}");
        assert_eq!(response.body().as_slice(), b"0123456789", "{ignored}");
    }
}

/// #2096: an inline text preview reads a bounded string, never a path, and
/// refuses anything it cannot show whole.
#[test]
fn reads_managed_text_within_the_preview_limit() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"fn main() {}\nsecond\n");
    let text = read_managed_text(
        std::slice::from_ref(&root),
        "download/1234567890123456/6543210987654321",
        MAX_TEXT_PREVIEW_BYTES,
    )
    .expect("text");
    assert_eq!(text, "fn main() {}\nsecond\n");
    // At the limit is still previewable; one byte under is not.
    let size = text.len() as u64;
    assert!(
        read_managed_text(
            std::slice::from_ref(&root),
            "download/1234567890123456/6543210987654321",
            size,
        )
        .is_ok()
    );
    assert_eq!(
        read_managed_text(
            std::slice::from_ref(&root),
            "download/1234567890123456/6543210987654321",
            size - 1,
        ),
        Err(TextPreviewError::TooLarge)
    );
    drop(temp);
}

#[test]
fn refuses_text_previews_it_cannot_show_whole() {
    let (temp, root) = cache_with_file("6543210987654321.bin", &[0xff, 0xfe, 0x00]);
    assert_eq!(
        read_managed_text(
            std::slice::from_ref(&root),
            "download/1234567890123456/6543210987654321",
            MAX_TEXT_PREVIEW_BYTES,
        ),
        Err(TextPreviewError::NotText)
    );
    for refused in [
        "download/1234567890123456/9999999999999999",
        "download/../../etc/passwd",
        "/etc/passwd",
    ] {
        assert_eq!(
            read_managed_text(std::slice::from_ref(&root), refused, MAX_TEXT_PREVIEW_BYTES,),
            Err(TextPreviewError::Unavailable),
            "{refused}",
        );
    }
    assert_eq!(
        TextPreviewError::TooLarge.message(),
        "media file is too large to preview"
    );
    drop(temp);
}

/// #2096 stage 2: a PDF preview reads bytes, never a path, and refuses a file
/// above the cap instead of truncating it (a truncated PDF must never be drawn).
#[test]
fn reads_managed_pdf_bytes_up_to_the_cap_and_refuses_one_byte_over() {
    let body = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\ntrailer\n%%EOF\n";
    let (temp, root) = cache_with_file("6543210987654321.bin", body);
    let source = "download/1234567890123456/6543210987654321";
    let size = body.len() as u64;
    assert_eq!(
        read_managed_pdf(std::slice::from_ref(&root), source, size).expect("at the cap"),
        body
    );
    assert_eq!(
        read_managed_pdf(std::slice::from_ref(&root), source, size - 1),
        Err(PdfPreviewError::TooLarge)
    );
    assert_eq!(MAX_PDF_PREVIEW_BYTES, 32 * 1024 * 1024);
    drop(temp);
}

#[test]
fn malformed_pdf_bodies_are_refused_without_panicking() {
    for body in [
        &b""[..],
        &b"%PD"[..],
        &[0xff, 0x00, 0xfe, 0x25, 0x50][..],
        &b"not a pdf at all"[..],
    ] {
        let (temp, root) = cache_with_file("6543210987654321.bin", body);
        assert_eq!(
            read_managed_pdf(
                std::slice::from_ref(&root),
                "download/1234567890123456/6543210987654321",
                MAX_PDF_PREVIEW_BYTES,
            ),
            Err(PdfPreviewError::NotPdf),
            "{body:?}"
        );
        drop(temp);
    }
    let (temp, root) = cache_with_file("6543210987654321.bin", b"%PDF-1.7");
    for refused in [
        "download/1234567890123456/9999999999999999",
        "download/../../etc/passwd",
        "/etc/passwd",
    ] {
        assert_eq!(
            read_managed_pdf(std::slice::from_ref(&root), refused, MAX_PDF_PREVIEW_BYTES),
            Err(PdfPreviewError::Unavailable),
            "{refused}"
        );
    }
    drop(temp);
}

#[test]
fn renders_a_managed_markdown_file_and_enforces_the_same_cap() {
    // #2097: the document path reads through the stage-1 text reader, so the cap,
    // the UTF-8 check and the managed-cache confinement are shared.
    let (temp, root) = cache_with_file(
        "6543210987654321.bin",
        b"# Plan\n\n<script>alert(1)</script>\n\n```rust\nlet x = 1;\n```\n",
    );
    let source = "download/1234567890123456/6543210987654321";
    let rendered =
        read_managed_markdown(std::slice::from_ref(&root), source, MAX_TEXT_PREVIEW_BYTES)
            .expect("rendered");
    assert!(
        rendered
            .formatted
            .html
            .contains("<h1 id=\"md-h0\">Plan</h1>"),
        "{}",
        rendered.formatted.html
    );
    assert!(
        !rendered.formatted.html.contains("<script"),
        "{}",
        rendered.formatted.html
    );
    assert!(
        rendered
            .formatted
            .plain_text
            .contains("<script>alert(1)</script>")
    );
    assert_eq!(
        rendered.formatted.code_blocks[0].language.as_deref(),
        Some("rust")
    );
    assert_eq!(rendered.blocks.len(), 3);
    assert_eq!(rendered.blocks[0].heading_path, Vec::<String>::new());
    assert_eq!(rendered.blocks[0].quote_text, "Plan");
    assert_eq!(rendered.blocks[1].heading_path, vec!["Plan".to_owned()]);
    assert_eq!(rendered.blocks[1].quote_text, "<script>alert(1)</script>");
    assert_eq!(rendered.blocks[2].heading_path, vec!["Plan".to_owned()]);
    assert_eq!(rendered.blocks[2].quote_text, "let x = 1;");
    assert_eq!(
        read_managed_markdown(std::slice::from_ref(&root), source, 8).map(|_| ()),
        Err(TextPreviewError::TooLarge)
    );
    assert_eq!(
        read_managed_markdown(
            std::slice::from_ref(&root),
            "download/../../etc/passwd",
            MAX_TEXT_PREVIEW_BYTES
        )
        .map(|_| ()),
        Err(TextPreviewError::Unavailable)
    );
    drop(temp);
}

#[test]
fn diffs_two_managed_markdown_files_and_enforces_cap_and_confinement() {
    let (temp, root) = cache_with_file("1111111111111111.bin", b"# Plan\n\nOld line\n");
    std::fs::write(
        root.join("1234567890123456").join("2222222222222222.bin"),
        b"# Plan\n\nNew line\nAdded line\n",
    )
    .expect("write v2");

    let prev = "download/1234567890123456/1111111111111111";
    let curr = "download/1234567890123456/2222222222222222";
    let diff = read_managed_markdown_diff(
        std::slice::from_ref(&root),
        prev,
        curr,
        MAX_TEXT_PREVIEW_BYTES,
    )
    .expect("diff");
    assert_eq!(diff.added_lines, 2);
    assert_eq!(diff.removed_lines, 1);
    assert_eq!(diff.hunks.len(), 1);

    assert_eq!(
        read_managed_markdown_diff(std::slice::from_ref(&root), prev, curr, 8).map(|_| ()),
        Err(TextPreviewError::TooLarge)
    );
    assert_eq!(
        read_managed_markdown_diff(
            std::slice::from_ref(&root),
            "download/../../etc/passwd",
            curr,
            MAX_TEXT_PREVIEW_BYTES,
        )
        .map(|_| ()),
        Err(TextPreviewError::Unavailable)
    );
    drop(temp);
}

#[test]
fn serves_the_audio_tokens_the_inline_player_needs() {
    for (token, mime) in [
        ("mp3", "audio/mpeg"),
        ("m4a", "audio/mp4"),
        ("aac", "audio/aac"),
        ("wav", "audio/wav"),
        ("flac", "audio/flac"),
        ("ogg", "audio/ogg"),
        ("opus", "audio/ogg"),
        ("m4v", "video/mp4"),
        ("mov", "video/quicktime"),
    ] {
        assert_eq!(mime_for_token(token), Some(mime), "{token}");
    }
    assert_eq!(mime_for_token("txt"), None);

    // #2387: every WAV MIME alias in the renderer maps to the single `wav`
    // token, which the protocol serves with the canonical `audio/wav` header.
    let (temp, root) = cache_with_file("6543210987654321.bin", b"RIFF....WAVE");
    let response = protocol_response(
        &request("/download/wav/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(tauri::http::header::CONTENT_TYPE),
        Some(&"audio/wav".parse().expect("header value"))
    );
    drop(temp);
}

/// #1770: a thumbnail ref is its own managed entry, and the save flow
/// resolves it through the same rule the writer used.
#[test]
fn resolves_a_thumbnail_ref_to_its_own_cache_file() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"original");
    let thumbnail = root
        .join("1234567890123456")
        .join("6543210987654321-800x800.bin");
    std::fs::write(&thumbnail, b"thumbnail").expect("thumbnail file");

    assert_eq!(
        cache_path_for_tab(&root, "download/1234567890123456/6543210987654321/800x800"),
        Some(thumbnail)
    );
    assert_eq!(
        cache_path_for_tab(&root, "download/1234567890123456/6543210987654321"),
        Some(root.join("1234567890123456").join("6543210987654321.bin"))
    );
    let response = protocol_response(
        &request("/download/png/1234567890123456/6543210987654321/800x800"),
        std::slice::from_ref(&root),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.body(), b"thumbnail");
    drop(temp);
}

#[test]
fn rejects_a_symlink_that_escapes_the_cache_root() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"x");
    let outside = temp.path().join("outside.bin");
    std::fs::write(&outside, b"secret").expect("outside file");
    let link = root.join("1234567890123456").join("1111111111111111.bin");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");
        let response = protocol_response(
            &request("/download/png/1234567890123456/1111111111111111"),
            std::slice::from_ref(&root),
        );
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    #[cfg(not(unix))]
    {
        // Windows junctions and symlinks need privileges; the hosted
        // Windows gate covers those assumptions instead.
        assert!(!link.exists());
        drop(outside);
    }
    drop(temp);
}

/// #2315: the inline player reads bytes over IPC, with an explicit cap.
#[test]
fn reads_managed_media_bytes_up_to_the_cap() {
    let body = b"\x00\x00\x00\x18ftypmp42 fake mp4 body";
    let (temp, root) = cache_with_file("6543210987654321.bin", body);
    let source = "download/1234567890123456/6543210987654321";
    let size = body.len() as u64;
    assert_eq!(
        read_managed_media(std::slice::from_ref(&root), source, size).expect("at the cap"),
        body
    );
    assert_eq!(
        read_managed_media(std::slice::from_ref(&root), source, size - 1),
        Err(MediaPlayerReadError::TooLarge)
    );
    assert_eq!(MAX_INLINE_PLAYER_BYTES, 64 * 1024 * 1024);
    assert_eq!(
        MediaPlayerReadError::TooLarge.message(),
        "media-player:too-large"
    );
    assert_eq!(
        MediaPlayerReadError::NotFound.message(),
        "media-player:not-found"
    );
    drop(temp);
}

#[test]
fn unknown_or_escaping_media_refs_are_not_found() {
    let (temp, root) = cache_with_file("6543210987654321.bin", b"body");
    for refused in [
        "download/1234567890123456/9999999999999999",
        "download/../../etc/passwd",
        "/etc/passwd",
    ] {
        assert_eq!(
            read_managed_media(
                std::slice::from_ref(&root),
                refused,
                MAX_INLINE_PLAYER_BYTES
            ),
            Err(MediaPlayerReadError::NotFound),
            "{refused}"
        );
    }
    drop(temp);
}

/// #2315: an oversized file is refused from its metadata, before any read.
#[test]
fn refuses_an_oversized_media_file_by_size_before_reading_it() {
    // Larger than any read buffer, one byte over the cap.
    let cap: u64 = 256 * 1024;
    let body = vec![0u8; cap as usize + 1];
    let (temp, root) = cache_with_file("6543210987654321.bin", &body);
    let source = "download/1234567890123456/6543210987654321";
    assert_eq!(
        read_managed_media(std::slice::from_ref(&root), source, cap),
        Err(MediaPlayerReadError::TooLarge)
    );
    assert_eq!(
        read_managed_media(std::slice::from_ref(&root), source, cap + 1)
            .expect("exactly at the cap")
            .len(),
        body.len()
    );
    drop(temp);
}

#[test]
fn serves_static_first_frame_for_gif_still_token_and_rejects_non_gif() {
    #[rustfmt::skip]
    let animated_gif: &[u8] = &[
        b'G', b'I', b'F', b'8', b'9', b'a',
        2, 0, 2, 0, 0x80, 0x00, 0x00,
        0xff, 0x00, 0x00, 0x00, 0x00, 0xff,
        0x21, 0xff, 0x0b,
        b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0',
        0x03, 0x01, 0x00, 0x00, 0x00,
        0x21, 0xf9, 0x04, 0x04, 0x0a, 0x00, 0x00, 0x00,
        0x2c, 0x00, 0x00, 0x00, 0x00, 2, 0, 2, 0, 0x00,
        0x02, 0x02, 0x44, 0x01, 0x00,
        0x21, 0xf9, 0x04, 0x04, 0x0a, 0x00, 0x00, 0x00,
        0x2c, 0x00, 0x00, 0x00, 0x00, 2, 0, 2, 0, 0x00,
        0x02, 0x02, 0x4c, 0x01, 0x00,
        0x3b,
    ];
    let (temp, root) = cache_with_file("6543210987654321.bin", animated_gif);
    let response = protocol_response(
        &request("/download/gif-still/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(tauri::http::header::CONTENT_TYPE),
        Some(&"image/gif".parse().expect("header value"))
    );
    assert!(response.body().starts_with(b"GIF89a"));
    assert!(
        !koushi_core::gif_provider::is_animated_gif(response.body()),
        "gif-still response must be a single static frame"
    );
    drop(temp);

    let (temp_png, root_png) = cache_with_file("6543210987654321.bin", b"\x89PNG\r\n\x1a\nrest");
    let rejected = protocol_response(
        &request("/download/gif-still/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root_png),
    );
    assert_eq!(rejected.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(rejected.body().is_empty());
    drop(temp_png);
}

/// #2505: AVFoundation / WKWebView seek probes issue small byte ranges (such as
/// `Range: bytes=0-1`) against cached media files. `protocol_response` must seek
/// and read only the requested slice rather than buffering the entire file into
/// a `MALLOC_LARGE` allocation first, while still enforcing `MAX_PROTOCOL_BODY_BYTES`
/// on the response body length.
#[test]
fn ranged_protocol_request_reads_only_requested_slice_without_buffering_whole_file() {
    use std::io::{Seek as _, SeekFrom, Write as _};

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("media-downloads");
    let room_dir = root.join("1234567890123456");
    std::fs::create_dir_all(&room_dir).expect("room dir");
    let file_path = room_dir.join("6543210987654321.bin");

    // Sparse file larger than MAX_PROTOCOL_BODY_BYTES (128 MiB + 2 MiB): uses
    // minimal disk blocks, yet any implementation that calls `std::fs::read`
    // before parsing `Range` must reject it with 413 (or allocate >128 MiB).
    let total_len = MAX_PROTOCOL_BODY_BYTES + 2 * 1024 * 1024;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&file_path)
        .expect("open sparse file");
    file.set_len(total_len).expect("set sparse length");
    file.seek(SeekFrom::Start(0)).expect("seek start");
    file.write_all(b"ftyp").expect("write header");
    let mid_offset = 64 * 1024 * 1024;
    file.seek(SeekFrom::Start(mid_offset)).expect("seek mid");
    file.write_all(b"MOOV!").expect("write mid");
    file.seek(SeekFrom::Start(total_len - 4))
        .expect("seek tail");
    file.write_all(b"TAIL").expect("write tail");
    drop(file);

    // 2-byte seek probe must succeed with 206 and read only the 2-byte slice.
    let mut probe_reads = Vec::new();
    let probe = protocol_response_with_reader(
        &ranged_request("bytes=0-1"),
        std::slice::from_ref(&root),
        |path, range| {
            probe_reads.push(range);
            match range {
                None => std::fs::read(path),
                Some((start, len)) => read_file_range(path, start, len),
            }
        },
    );
    assert_eq!(probe.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(probe.body().as_slice(), b"ft");
    assert_eq!(probe_reads, vec![Some((0, 2))]);
    assert_eq!(
        probe
            .headers()
            .get(tauri::http::header::CONTENT_RANGE)
            .unwrap(),
        &format!("bytes 0-1/{total_len}")
    );

    // Mid-file seek range must return exact bytes without buffering whole file.
    let mid_end = mid_offset + 4;
    let mid = protocol_response(
        &ranged_request(&format!("bytes={mid_offset}-{mid_end}")),
        std::slice::from_ref(&root),
    );
    assert_eq!(mid.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(mid.body().as_slice(), b"MOOV!");

    // Suffix range must read only the tail bytes.
    let tail = protocol_response(&ranged_request("bytes=-4"), std::slice::from_ref(&root));
    assert_eq!(tail.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(tail.body().as_slice(), b"TAIL");

    // Unsatisfiable range must return 416 with an empty body and 0 file reads.
    let mut oob_reads = 0usize;
    let oob = protocol_response_with_reader(
        &ranged_request(&format!("bytes={total_len}-")),
        std::slice::from_ref(&root),
        |_, _| {
            oob_reads += 1;
            panic!("416 response must not read any file bytes");
        },
    );
    assert_eq!(oob.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert!(oob.body().is_empty());
    assert_eq!(oob_reads, 0);
    assert_eq!(
        oob.headers()
            .get(tauri::http::header::CONTENT_RANGE)
            .unwrap(),
        &format!("bytes */{total_len}")
    );

    // Whole-file request (no Range) exceeding MAX_PROTOCOL_BODY_BYTES must
    // still be refused with 413 Payload Too Large and 0 file reads.
    let mut whole_reads = 0usize;
    let whole = protocol_response_with_reader(
        &request("/download/mp4/1234567890123456/6543210987654321"),
        std::slice::from_ref(&root),
        |_, _| {
            whole_reads += 1;
            panic!("413 whole-file response must not read any file bytes");
        },
    );
    assert_eq!(whole.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(whole.body().is_empty());
    assert_eq!(whole_reads, 0);

    // A single range wider than MAX_PROTOCOL_BODY_BYTES must also be refused
    // without reading any file bytes.
    let mut huge_reads = 0usize;
    let huge_range = protocol_response_with_reader(
        &ranged_request(&format!("bytes=0-{MAX_PROTOCOL_BODY_BYTES}")),
        std::slice::from_ref(&root),
        |_, _| {
            huge_reads += 1;
            panic!("413 ranged response must not read any file bytes");
        },
    );
    assert_eq!(huge_range.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(huge_range.body().is_empty());
    assert_eq!(huge_reads, 0);

    drop(temp);
}
