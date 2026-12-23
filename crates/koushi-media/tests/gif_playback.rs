use koushi_media::{
    ImageOutputFormat, ImageOutputRequest, ImagePreparationError, ImagePreparationPolicy,
    ImageResizeScale, PreparedImageFormat, count_gif_frames, extract_gif_first_frame,
    is_animated_gif, prepare_image_output, probe_gif_dimensions, probe_image_dimensions,
};

/// Minimal valid 2-frame 2x2 animated GIF89a with NETSCAPE2.0 loop extension.
/// Frame 0: solid color index 0 (red) with transparency flag; Frame 1: solid color index 1 (blue).
fn two_frame_animated_gif() -> Vec<u8> {
    vec![
        // Header: GIF89a
        b'G', b'I', b'F', b'8', b'9', b'a',
        // Logical Screen Descriptor: 2x2, GCT flag=1 (size=0 -> 2 colors), bg=0, aspect=0
        0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00,
        // Global Color Table: color 0 = red, color 1 = blue
        0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF,
        // Application Extension: NETSCAPE2.0 (infinite loop)
        0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03,
        0x01, 0x00, 0x00, 0x00,
        // Graphic Control Extension for Frame 0 (disposal=1, transparent=1, delay=10, idx=1)
        0x21, 0xF9, 0x04, 0x05, 0x0A, 0x00, 0x01, 0x00,
        // Image Descriptor Frame 0: left=0, top=0, w=2, h=2, packed=0
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block (4 pixels of index 0)
        0x02, 0x02, 0x44, 0x01, 0x00,
        // Graphic Control Extension for Frame 1 (delay = 10 centiseconds)
        0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00,
        // Image Descriptor Frame 1: left=0, top=0, w=2, h=2, packed=0
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block (4 pixels of index 1)
        0x02, 0x02, 0x4C, 0x01, 0x00, // Trailer
        0x3B,
    ]
}

#[test]
fn probe_image_dimensions_reads_animated_gif_dimensions() {
    let gif = two_frame_animated_gif();
    assert_eq!(probe_image_dimensions(&gif), Some((2, 2)));
    assert_eq!(probe_gif_dimensions(&gif), Some((2, 2)));
    assert!(is_animated_gif(&gif));
}

#[test]
fn prepare_image_output_keep_original_preserves_animated_gif_bytes_verbatim() {
    let gif = two_frame_animated_gif();
    let variant = prepare_image_output(
        &gif,
        "party.gif",
        ImageOutputRequest {
            resize: ImageResizeScale::Original,
            format: ImageOutputFormat::Keep,
        },
        &ImagePreparationPolicy::default(),
    )
    .expect("Original+Keep on valid animated GIF must preserve exact bytes");

    assert_eq!(variant.format, PreparedImageFormat::Gif);
    assert_eq!(variant.mime_type, "image/gif");
    assert_eq!(variant.filename, "party.gif");
    assert_eq!(variant.dimensions, (2, 2));
    assert_eq!(variant.bytes, gif);
}

#[test]
fn prepare_image_output_rejects_resizing_or_reencoding_gif() {
    let gif = two_frame_animated_gif();
    for request in [
        ImageOutputRequest {
            resize: ImageResizeScale::Half,
            format: ImageOutputFormat::Keep,
        },
        ImageOutputRequest {
            resize: ImageResizeScale::Original,
            format: ImageOutputFormat::Jpeg,
        },
        ImageOutputRequest {
            resize: ImageResizeScale::Original,
            format: ImageOutputFormat::WebP,
        },
    ] {
        assert_eq!(
            prepare_image_output(
                &gif,
                "party.gif",
                request,
                &ImagePreparationPolicy::default()
            ),
            Err(ImagePreparationError::UnsupportedFormat)
        );
    }
}

#[test]
fn extract_gif_first_frame_produces_static_single_frame_gif_preserving_transparency() {
    let animated = two_frame_animated_gif();
    assert!(is_animated_gif(&animated));

    let still = extract_gif_first_frame(&animated).expect("first frame extraction");
    assert!(still.starts_with(b"GIF89a"));
    assert_eq!(still.last(), Some(&0x3B));
    assert_eq!(probe_gif_dimensions(&still), Some((2, 2)));
    assert!(!is_animated_gif(&still));
    assert!(
        !still.windows(11).any(|window| window == b"NETSCAPE2.0"),
        "static first frame must strip NETSCAPE2.0 loop extension"
    );
    // Transparency bit preserved (0x01), disposal cleared, delay zeroed, transparent index 0x01 kept.
    assert!(
        still
            .windows(8)
            .any(|window| window == [0x21, 0xF9, 0x04, 0x01, 0x00, 0x00, 0x01, 0x00]),
        "static first frame must preserve transparency while zeroing delay and disposal"
    );
    // Frame 0 LZW bytes present; Frame 1 LZW bytes absent.
    assert!(
        still
            .windows(4)
            .any(|window| window == [0x02, 0x02, 0x44, 0x01])
    );
    assert!(
        !still
            .windows(4)
            .any(|window| window == [0x02, 0x02, 0x4C, 0x01])
    );
}

#[test]
fn gif_helpers_reject_truncated_and_corrupt_streams() {
    let animated = two_frame_animated_gif();
    for bad in [
        &b""[..],
        &b"GIF89a"[..],
        &b"GIF89a\x00\x00\x02\x00\x00\x00\x00"[..], // 0 width
        &b"GIF89a synthetic animated fixture"[..],
        &animated[..20], // truncated before frame 0
    ] {
        assert_eq!(probe_gif_dimensions(bad), None);
        assert!(!is_animated_gif(bad));
        assert_eq!(extract_gif_first_frame(bad), None);
    }
}

#[test]
fn frames_are_counted_up_to_a_bound_without_decoding() {
    let animated = two_frame_animated_gif();
    assert_eq!(count_gif_frames(&animated, 10), Some(2));
    assert_eq!(count_gif_frames(&animated, 1), Some(1));
    let still = extract_gif_first_frame(&animated).unwrap();
    assert_eq!(count_gif_frames(&still, 10), Some(1));
    // Broken after the first frame: no count, so nobody plays it.
    let mut broken = animated[..animated.len() - 1].to_vec();
    broken.push(0xAA);
    assert_eq!(count_gif_frames(&broken, 10), None);
    assert_eq!(count_gif_frames(b"GIF89a", 10), None);
}
