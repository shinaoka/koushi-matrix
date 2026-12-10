#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageKind {
    pub extension: &'static str,
    pub mime_type: &'static str,
}

pub fn image_kind(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageKind {
            extension: "png",
            mime_type: "image/png",
        });
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xff, 0xd8, 0xff] {
        return Some(ImageKind {
            extension: "jpg",
            mime_type: "image/jpeg",
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageKind {
            extension: "gif",
            mime_type: "image/gif",
        });
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(ImageKind {
            extension: "webp",
            mime_type: "image/webp",
        });
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let major = &bytes[8..12];
        if major == b"avif" || major == b"avis" {
            return Some(ImageKind {
                extension: "avif",
                mime_type: "image/avif",
            });
        }
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        if box_size >= 16 {
            let end = box_size.min(bytes.len());
            if bytes.get(16..end).is_some_and(|compatible| {
                compatible
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|brand| brand == b"avif" || brand == b"avis")
            }) {
                return Some(ImageKind {
                    extension: "avif",
                    mime_type: "image/avif",
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_kind_detects_png_for_webview_content_type() {
        let kind = image_kind(b"\x89PNG\r\n\x1a\nrest").expect("png image kind");
        assert_eq!(kind.extension, "png");
        assert_eq!(kind.mime_type, "image/png");
    }

    #[test]
    fn image_kind_detects_jpeg_for_webview_content_type() {
        let kind = image_kind(b"\xff\xd8\xff\xe0rest").expect("jpeg image kind");
        assert_eq!(kind.extension, "jpg");
        assert_eq!(kind.mime_type, "image/jpeg");
    }

    #[test]
    fn image_kind_rejects_unknown_bytes() {
        assert_eq!(image_kind(b"not an image"), None);
    }

    #[test]
    fn image_kind_detects_gif_webp_and_avif() {
        for (bytes, extension, mime_type) in [
            (&b"GIF87arest"[..], "gif", "image/gif"),
            (&b"GIF89arest"[..], "gif", "image/gif"),
            (&b"RIFFxxxxWEBPrest"[..], "webp", "image/webp"),
            (&b"\0\0\0\0ftypavifrest"[..], "avif", "image/avif"),
            (&b"\0\0\0\0ftypavisrest"[..], "avif", "image/avif"),
        ] {
            let kind = image_kind(bytes).expect("image kind");
            assert_eq!((kind.extension, kind.mime_type), (extension, mime_type));
        }
    }

    #[test]
    fn image_kind_rejects_truncated_signatures() {
        assert_eq!(image_kind(b"\xff\xd8"), None);
        assert_eq!(image_kind(b"RIFFWEBP"), None);
        assert_eq!(image_kind(b"ftypavif"), None);
    }

    #[test]
    fn image_kind_detects_avif_from_compatible_brands_without_claiming_heif() {
        let mif1_with_avif = b"\x00\x00\x00\x1cftypmif1\x00\x00\x00\x00mif1miafavif";
        let mif1_with_avis = b"\x00\x00\x00\x1cftypmif1\x00\x00\x00\x00mif1miafavis";
        let mif1_only = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00mif1miaf";
        assert_eq!(
            image_kind(mif1_with_avif),
            Some(ImageKind {
                extension: "avif",
                mime_type: "image/avif",
            })
        );
        assert_eq!(
            image_kind(mif1_with_avis),
            Some(ImageKind {
                extension: "avif",
                mime_type: "image/avif",
            })
        );
        assert_eq!(image_kind(mif1_only), None);
    }

    const AVIF_KIND: ImageKind = ImageKind {
        extension: "avif",
        mime_type: "image/avif",
    };

    fn malformed_ftyp(box_size: u32, major: &[u8; 4], tail: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(12 + tail.len());
        bytes.extend_from_slice(&box_size.to_be_bytes());
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(major);
        bytes.extend_from_slice(tail);
        bytes
    }

    #[test]
    fn image_kind_handles_truncated_ftyp_lengths_12_to_15() {
        for len in 12..=15 {
            let tail = vec![0u8; len - 12];
            for box_size in [0, 12, 16, 32, u32::MAX] {
                for (brand, expected) in [
                    (b"avif", Some(AVIF_KIND)),
                    (b"avis", Some(AVIF_KIND)),
                    (b"mif1", None),
                    (b"heic", None),
                ] {
                    let bytes = malformed_ftyp(box_size, brand, &tail);
                    assert_eq!(bytes.len(), len);
                    assert_eq!(image_kind(&bytes), expected);
                }
            }
        }
    }

    #[test]
    fn image_kind_handles_ftyp_box_size_larger_than_buffer_and_non_multiple_of_4_tails() {
        // Declared box_size exceeds buffer length (including u32::MAX):
        // major avif/avis and compatible avif/avis within available bytes match;
        // mif1/heic without avif/avis return None and never panic.
        for declared_size in [64, u32::MAX] {
            for (major, tail, expected) in [
                (b"avif", &b"\0\0\0\0"[..], Some(AVIF_KIND)),
                (b"avis", &b"\0\0\0\0"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0"[..], None),
                (b"heic", &b"\0\0\0\0"[..], None),
                (b"mif1", &b"\0\0\0\0avif"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0avis"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0heic"[..], None),
                (b"heic", &b"\0\0\0\0mif1"[..], None),
                (b"heic", &b"\0\0\0\0avif"[..], Some(AVIF_KIND)),
                // Oversized box_size combined with a non-multiple-of-4 tail.
                (b"mif1", &b"\0\0\0\0avi"[..], None),
                (b"mif1", &b"\0\0\0\0avif\x00"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0avis\x00\x00"[..], Some(AVIF_KIND)),
                (b"heic", &b"\0\0\0\0mif1\x00\x00\x00"[..], None),
            ] {
                let bytes = malformed_ftyp(declared_size, major, tail);
                assert_eq!(image_kind(&bytes), expected);
            }
        }

        // Declared box_size smaller than the 16-byte ftyp header ignores compatible brands.
        for small_size in [0, 8, 12, 15] {
            let mif1_with_avif = malformed_ftyp(small_size, b"mif1", b"\0\0\0\0avif");
            assert_eq!(image_kind(&mif1_with_avif), None);
        }

        // Exact-length boxes with non-multiple-of-4 tails drop trailing 1..=3 bytes cleanly.
        for extra in [&b"a"[..], &b"av"[..], &b"avi"[..]] {
            for (major, prefix, expected) in [
                (b"avif", &b"\0\0\0\0"[..], Some(AVIF_KIND)),
                (b"avis", &b"\0\0\0\0"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0"[..], None),
                (b"heic", &b"\0\0\0\0"[..], None),
                (b"mif1", &b"\0\0\0\0avif"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0avis"[..], Some(AVIF_KIND)),
                (b"mif1", &b"\0\0\0\0heic"[..], None),
            ] {
                let mut tail = prefix.to_vec();
                tail.extend_from_slice(extra);
                let size = (12 + tail.len()) as u32;
                let bytes = malformed_ftyp(size, major, &tail);
                assert_eq!(image_kind(&bytes), expected);
            }
        }

        // box_size cutting mid-brand inside a longer buffer does not read past box_size.
        let cut_mid_brand = malformed_ftyp(19, b"mif1", b"\0\0\0\0avif");
        assert_eq!(image_kind(&cut_mid_brand), None);
    }
}
