//! Shared PDF engine for both adapters: pure-Rust `hayro` rasteriser over a
//! deterministic synthetic PDF, so Rune and GPUI Kit show identical pixels.

use std::sync::Arc;

/// Builds an N-page A4-ratio PDF with Helvetica labels and a figure box per page.
pub fn synthetic_pdf(pages: u32) -> Vec<u8> {
    let (w, h) = (595, 842);
    let mut objs: Vec<String> = vec![];
    // 1 catalog, 2 pages, 3 font, then (page, content) pairs.
    objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"));
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for i in 0..pages {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> >>",
            5 + 2 * i
        ));
        let c = format!(
            "0.9 0.93 1 rg 60 500 475 250 re f 0.2 0.2 0.6 RG 2 w 60 500 475 250 re S \
             BT /F1 28 Tf 60 780 Td (Synthetic review page {}) Tj ET \
             BT /F1 12 Tf 60 470 Td (Figure {}: deterministic content for #2566) Tj ET",
            i + 1,
            i + 1
        );
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for o in offs {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .bytes(),
    );
    out
}

pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

pub struct PdfEngine {
    pdf: hayro::hayro_syntax::Pdf,
}

impl PdfEngine {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        let pdf = hayro::hayro_syntax::Pdf::new(Arc::new(bytes)).map_err(|e| format!("{e:?}"))?;
        Ok(Self { pdf })
    }
    pub fn page_count(&self) -> usize {
        self.pdf.pages().len()
    }
    /// Rasterises `page` so its width is `width_px` pixels.
    pub fn render(&self, page: usize, width_px: f32) -> Option<Rgba> {
        let p = self.pdf.pages().get(page)?;
        let (pw, _) = p.render_dimensions();
        let s = width_px / pw;
        let cache = hayro::RenderCache::new();
        let pix = hayro::render(
            p,
            &cache,
            &hayro::hayro_interpret::InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: s,
                y_scale: s,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        Some(Rgba {
            w: pix.width() as u32,
            h: pix.height() as u32,
            data: pix.data_as_u8_slice().to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_synthetic_pdf() {
        let e = PdfEngine::new(synthetic_pdf(12)).unwrap();
        assert_eq!(e.page_count(), 12);
        let r = e.render(0, 400.0).unwrap();
        assert_eq!(r.w, 400);
        assert!(r.data.iter().any(|&b| b != 255), "page is blank");
    }
}
