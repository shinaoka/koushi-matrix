use koushi_media::{
    ImageOutputFormat, ImageOutputRequest, ImagePreparationPolicy, ImageResizeScale,
    PreparedImageFormat, prepare_image_output, probe_image_dimensions,
};

/// Minimal valid 2-frame 2x2 animated GIF89a with NETSCAPE2.0 loop extension.
/// Frame 0: solid color index 0 (red); Frame 1: solid color index 1 (blue).
fn two_frame_animated_gif() -> Vec<u8> {
    vec![
        // Header: GIF89a
        b'G', b'I', b'F', b'8', b'9', b'a',
        // Logical Screen Descriptor: 2x2, GCT flag=1 (size=0 -> 2 colors), bg=0, aspect=0
        0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00,
        // Global Color Table: color 0 = red, color 1 = blue
        0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF,
        // Application Extension: NETSCAPE2.0 (infinite loop)
        0x21, 0xFF, 0x0B,
        b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0',
        0x03, 0x01, 0x00, 0x00, 0x00,
        // Graphic Control Extension for Frame 0 (delay = 10 centiseconds)
        0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00,
        // Image Descriptor Frame 0: left=0, top=0, w=2, h=2, packed=0
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block (4 pixels of index 0)
        0x02, 0x02, 0x44, 0x01, 0x00,
        // Graphic Control Extension for Frame 1 (delay = 10 centiseconds)
        0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00,
        // Image Descriptor Frame 1: left=0, top=0, w=2, h=2, packed=0
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block (4 pixels of index 1)
        0x02, 0x02, 0x4C, 0x01, 0x00,
        // Trailer
        0x3B,
    ]
}

#[test]
fn probe_image_dimensions_reads_animated_gif_dimensions() {
    let gif = two_frame_animated_gif();
    assert_eq!(probe_image_dimensions(&gif), Some((2, 2)));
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
