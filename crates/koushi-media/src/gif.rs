//! Bounded GIF87a/GIF89a header inspection, animation detection, and
//! first-frame extraction without full LZW pixel decoding (#2202).
//!
//! Walking only the GIF block framing guarantees `O(frame_0)` memory and avoids
//! allocating full RGBA frame buffers or running LZW decompression on untrusted
//! input.

use crate::{MAX_DECODED_ALLOCATION, MAX_DECODED_DIMENSION};

const GIF87A_HEADER: &[u8; 6] = b"GIF87a";
const GIF89A_HEADER: &[u8; 6] = b"GIF89a";
const LOGICAL_SCREEN_DESCRIPTOR_LEN: usize = 7;
const IMAGE_DESCRIPTOR_INTRODUCER: u8 = 0x2C;
const IMAGE_DESCRIPTOR_BODY_LEN: usize = 9;
const EXTENSION_INTRODUCER: u8 = 0x21;
const GRAPHIC_CONTROL_LABEL: u8 = 0xF9;
const TRAILER_BYTE: u8 = 0x3B;
const MAX_GIF_BLOCKS: usize = 65_536;

struct GifHeader<'a> {
    prefix_end: usize,
    width: u32,
    height: u32,
    bytes: &'a [u8],
}

fn color_table_len(packed: u8) -> usize {
    if packed & 0x80 == 0 {
        return 0;
    }
    let exponent = usize::from(packed & 0x07) + 1;
    3usize << exponent
}

fn parse_gif_header(source: &[u8]) -> Option<GifHeader<'_>> {
    if source.len() < 6 + LOGICAL_SCREEN_DESCRIPTOR_LEN {
        return None;
    }
    if !source.starts_with(GIF87A_HEADER) && !source.starts_with(GIF89A_HEADER) {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([source[6], source[7]]));
    let height = u32::from(u16::from_le_bytes([source[8], source[9]]));
    if width == 0 || height == 0 || width > MAX_DECODED_DIMENSION || height > MAX_DECODED_DIMENSION
    {
        return None;
    }
    let decoded_bytes = u64::from(width)
        .checked_mul(u64::from(height))?
        .checked_mul(4)?;
    if decoded_bytes > MAX_DECODED_ALLOCATION {
        return None;
    }
    let gct_len = color_table_len(source[10]);
    let prefix_end = (6 + LOGICAL_SCREEN_DESCRIPTOR_LEN).checked_add(gct_len)?;
    if prefix_end > source.len() {
        return None;
    }
    Some(GifHeader {
        prefix_end,
        width,
        height,
        bytes: source,
    })
}

/// Skip a GIF sub-block sequence (`len`, `len` bytes, ..., `0x00`), returning
/// the offset immediately after the terminating `0x00` byte.
fn skip_sub_blocks(bytes: &[u8], mut offset: usize) -> Option<usize> {
    let mut blocks = 0usize;
    loop {
        if blocks >= MAX_GIF_BLOCKS {
            return None;
        }
        blocks += 1;
        let len = usize::from(*bytes.get(offset)?);
        offset = offset.checked_add(1)?;
        if len == 0 {
            return Some(offset);
        }
        offset = offset.checked_add(len)?;
        if offset > bytes.len() {
            return None;
        }
    }
}

/// Skip one Image Descriptor starting at its `0x2C` introducer, returning the
/// offset immediately after its LZW sub-block terminator `0x00`.
fn skip_image_frame(bytes: &[u8], offset: usize) -> Option<usize> {
    if *bytes.get(offset)? != IMAGE_DESCRIPTOR_INTRODUCER {
        return None;
    }
    let descriptor_end = offset.checked_add(1 + IMAGE_DESCRIPTOR_BODY_LEN)?;
    if descriptor_end > bytes.len() {
        return None;
    }
    let packed = bytes[offset + 1 + 8];
    let lct_len = color_table_len(packed);
    // 1 byte for LZW minimum code size right after the optional LCT.
    let lzw_start = descriptor_end.checked_add(lct_len)?.checked_add(1)?;
    if lzw_start > bytes.len() {
        return None;
    }
    skip_sub_blocks(bytes, lzw_start)
}

/// Probe GIF logical screen dimensions under the crate's decode limits while
/// confirming at least one structurally valid frame exists.
pub fn probe_gif_dimensions(source: &[u8]) -> Option<(u32, u32)> {
    let header = parse_gif_header(source)?;
    let mut offset = header.prefix_end;
    let mut blocks = 0usize;
    while offset < header.bytes.len() {
        if blocks >= MAX_GIF_BLOCKS {
            return None;
        }
        blocks += 1;
        match header.bytes[offset] {
            IMAGE_DESCRIPTOR_INTRODUCER => {
                skip_image_frame(header.bytes, offset)?;
                return Some((header.width, header.height));
            }
            EXTENSION_INTRODUCER => {
                let sub_blocks_start = offset.checked_add(2)?;
                if sub_blocks_start > header.bytes.len() {
                    return None;
                }
                offset = skip_sub_blocks(header.bytes, sub_blocks_start)?;
            }
            TRAILER_BYTE => return None,
            _ => return None,
        }
    }
    None
}

/// Returns `true` when `source` is a valid GIF stream containing at least two
/// image frames.
pub fn is_animated_gif(source: &[u8]) -> bool {
    count_gif_frames(source, 2) == Some(2)
}

/// Counts the image frames of `source` without decoding them, stopping at
/// `at_most`. A caller multiplies it with the screen size to know what decoding
/// every frame would take. `None` when the framing is broken before that or
/// there is no frame.
pub fn count_gif_frames(source: &[u8], at_most: usize) -> Option<usize> {
    let header = parse_gif_header(source)?;
    let mut offset = header.prefix_end;
    let mut frames = 0usize;
    let mut blocks = 0usize;
    while offset < header.bytes.len() && frames < at_most {
        if blocks >= MAX_GIF_BLOCKS {
            return None;
        }
        blocks += 1;
        match header.bytes[offset] {
            IMAGE_DESCRIPTOR_INTRODUCER => {
                offset = skip_image_frame(header.bytes, offset)?;
                frames += 1;
            }
            EXTENSION_INTRODUCER => {
                let sub_blocks_start = offset.checked_add(2)?;
                if sub_blocks_start > header.bytes.len() {
                    return None;
                }
                offset = skip_sub_blocks(header.bytes, sub_blocks_start)?;
            }
            TRAILER_BYTE => break,
            _ => return None,
        }
    }
    (frames > 0).then_some(frames)
}

/// Extract a valid single-frame static GIF containing only frame 0 of `source`.
///
/// Strips animation loop extensions (`NETSCAPE2.0`), zeroes the first frame's
/// delay/disposal fields while preserving its transparency flag and index, and
/// stops immediately after frame 0 so subsequent frames are never read.
pub fn extract_gif_first_frame(source: &[u8]) -> Option<Vec<u8>> {
    let header = parse_gif_header(source)?;
    let mut offset = header.prefix_end;
    let mut pending_gce: Option<[u8; 4]> = None;
    let mut blocks = 0usize;
    while offset < header.bytes.len() {
        if blocks >= MAX_GIF_BLOCKS {
            return None;
        }
        blocks += 1;
        match header.bytes[offset] {
            IMAGE_DESCRIPTOR_INTRODUCER => {
                let frame_end = skip_image_frame(header.bytes, offset)?;
                let mut out = Vec::with_capacity(
                    header.prefix_end
                        + usize::from(pending_gce.is_some()) * 8
                        + (frame_end - offset)
                        + 1,
                );
                out.extend_from_slice(&header.bytes[..header.prefix_end]);
                if let Some([packed, _delay_lo, _delay_hi, transparent_index]) = pending_gce {
                    // Keep transparency bit (0x01) and clear disposal/user-input bits.
                    let static_packed = packed & 0x01;
                    out.extend_from_slice(&[
                        EXTENSION_INTRODUCER,
                        GRAPHIC_CONTROL_LABEL,
                        0x04,
                        static_packed,
                        0x00,
                        0x00,
                        transparent_index,
                        0x00,
                    ]);
                }
                out.extend_from_slice(&header.bytes[offset..frame_end]);
                out.push(TRAILER_BYTE);
                return Some(out);
            }
            EXTENSION_INTRODUCER => {
                let label = *header.bytes.get(offset.checked_add(1)?)?;
                let sub_blocks_start = offset.checked_add(2)?;
                let next = skip_sub_blocks(header.bytes, sub_blocks_start)?;
                if label == GRAPHIC_CONTROL_LABEL && next == sub_blocks_start + 6 {
                    // Standard 4-byte Graphic Control Extension payload:
                    // `[0x04, packed, delay_lo, delay_hi, transparent_idx, 0x00]`.
                    if header.bytes[sub_blocks_start] == 0x04 {
                        pending_gce = Some([
                            header.bytes[sub_blocks_start + 1],
                            header.bytes[sub_blocks_start + 2],
                            header.bytes[sub_blocks_start + 3],
                            header.bytes[sub_blocks_start + 4],
                        ]);
                    }
                }
                offset = next;
            }
            TRAILER_BYTE => return None,
            _ => return None,
        }
    }
    None
}
