//! Deterministic synthetic PNGs and the shared decoder, so both adapters
//! upload identical pixels for timeline images.

use crate::pdf::Rgba;

/// A gradient with a checker overlay; content depends only on `(id, w, h)`.
pub fn synthetic_png(id: u64, w: u32, h: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let c = ((x / 16 + y / 16) % 2) as u8 * 24;
        *p = image::Rgba([
            (x * 255 / w.max(1)) as u8 / 2 + c,
            (y * 255 / h.max(1)) as u8 / 2 + c,
            (id % 200) as u8 + 40,
            255,
        ]);
    }
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("encode");
    out.into_inner()
}

pub fn decode(png: &[u8]) -> Result<Rgba, String> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    Ok(Rgba {
        w: rgba.width(),
        h: rgba.height(),
        data: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trips() {
        let r = super::decode(&super::synthetic_png(7, 64, 48)).unwrap();
        assert_eq!((r.w, r.h, r.data.len()), (64, 48, 64 * 48 * 4));
    }
}
