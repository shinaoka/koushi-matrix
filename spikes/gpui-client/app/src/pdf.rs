//! Draws the pages of a PDF without an outside program.
//!
//! The file comes from somebody else. It is drawn by safe Rust on a thread of
//! its own with a time limit, and its size, page count and picture size are
//! bounded; whatever goes wrong there is only "cannot be shown". Nothing in the
//! file is run or fetched.

use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use gpui_kit::RenderImage;
use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{
        InterpreterSettings,
        font::{FallbackFontQuery, FontData, FontQuery},
        hayro_cmap::CidFamily,
    },
    hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};

/// The limits of the shipped client (`filePreview.ts`, `pdfRenderer.ts`).
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// A larger file is not fetched for its thumbnail alone.
pub const AUTO_MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PAGES: usize = 200;
const MAX_PIXELS: f32 = 16. * 1024. * 1024.;
const MAX_SIDE: f32 = 8192.;
const TIME_LIMIT: Duration = Duration::from_secs(15);
/// Threads past their time limit cannot be stopped; no more than this many may
/// be left behind.
const MAX_STUCK: usize = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PdfFailure {
    TooLarge,
    Unreadable,
}

#[derive(Clone)]
pub struct Document {
    pdf: Arc<Pdf>,
    /// Width and height of each page, in points.
    pub pages: Arc<[(f32, f32)]>,
}

#[derive(Clone)]
pub struct Page {
    pub image: Arc<RenderImage>,
    /// Some of the page, such as a font the file lacks, could not be drawn.
    pub partial: bool,
}

/// Runs `job` on a thread with room for deeply nested files. Blocks: call it
/// from a background task.
fn bounded<T: Send + 'static>(
    limit: Duration,
    job: impl FnOnce() -> Result<T, PdfFailure> + Send + 'static,
) -> Result<T, PdfFailure> {
    static RUNNING_LATE: AtomicUsize = AtomicUsize::new(0);
    if RUNNING_LATE.load(Ordering::SeqCst) >= MAX_STUCK {
        return Err(PdfFailure::Unreadable);
    }
    let (done, result) = mpsc::sync_channel(1);
    let late = Arc::new(AtomicBool::new(false));
    let is_late = late.clone();
    std::thread::Builder::new()
        .name("koushi-pdf".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            let _ = done.send(outcome.unwrap_or(Err(PdfFailure::Unreadable)));
            if is_late.swap(true, Ordering::SeqCst) {
                RUNNING_LATE.fetch_sub(1, Ordering::SeqCst);
            }
        })
        .map_err(|_| PdfFailure::Unreadable)?;
    result.recv_timeout(limit).unwrap_or_else(|_| {
        RUNNING_LATE.fetch_add(1, Ordering::SeqCst);
        if late.swap(true, Ordering::SeqCst) {
            // It ended just now.
            RUNNING_LATE.fetch_sub(1, Ordering::SeqCst);
        }
        Err(PdfFailure::Unreadable)
    })
}

impl Document {
    /// Reads a file. Blocks: call it from a background task.
    pub fn open(path: &Path) -> Result<Self, PdfFailure> {
        let size = std::fs::metadata(path).map_err(|_| PdfFailure::Unreadable)?;
        if size.len() > MAX_BYTES {
            return Err(PdfFailure::TooLarge);
        }
        let bytes = std::fs::read(path).map_err(|_| PdfFailure::Unreadable)?;
        Self::parse(bytes)
    }

    pub fn parse(bytes: Vec<u8>) -> Result<Self, PdfFailure> {
        bounded(TIME_LIMIT, move || {
            let pdf = Pdf::new(bytes).map_err(|_| PdfFailure::Unreadable)?;
            let pages: Arc<[_]> = match pdf.pages().len() {
                0 => return Err(PdfFailure::Unreadable),
                1..=MAX_PAGES => pdf.pages().iter().map(|p| p.render_dimensions()).collect(),
                _ => return Err(PdfFailure::TooLarge),
            };
            Ok(Self {
                pdf: Arc::new(pdf),
                pages,
            })
        })
    }

    /// Draws a page, counted from 0, `width` pixels wide or as wide as the
    /// limits allow. Blocks: call it from a background task.
    pub fn draw(&self, page: usize, width: f32) -> Result<Page, PdfFailure> {
        let (w, h) = *self.pages.get(page).ok_or(PdfFailure::Unreadable)?;
        let scale = scale_for(w, h, width).ok_or(PdfFailure::Unreadable)?;
        let pdf = self.pdf.clone();
        bounded(TIME_LIMIT, move || {
            let page = pdf.pages().get(page).ok_or(PdfFailure::Unreadable)?;
            let partial = Arc::new(AtomicBool::new(false));
            let (missing_font, warned) = (partial.clone(), partial.clone());
            let settings = InterpreterSettings {
                font_resolver: Arc::new(move |query| match query {
                    FontQuery::Standard(font) => Some(font.get_font_data()),
                    FontQuery::Fallback(query) => {
                        if let Some(families) = east_asian(query) {
                            if let Some(font) = system_font(families, query.is_bold) {
                                return Some(font);
                            }
                            missing_font.store(true, Ordering::Relaxed);
                        }
                        Some(query.pick_standard_font().get_font_data())
                    }
                }),
                warning_sink: Arc::new(move |_| warned.store(true, Ordering::Relaxed)),
                ..Default::default()
            };
            let pixmap = hayro::render(
                page,
                &RenderCache::new(),
                &settings,
                &RenderSettings::default(),
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            let (width, height) = (pixmap.width() as u32, pixmap.height() as u32);
            let mut pixels = pixmap.data_as_u8_slice().to_vec();
            // GPUI wants blue first. The white ground leaves nothing transparent.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let buffer =
                image::RgbaImage::from_raw(width, height, pixels).ok_or(PdfFailure::Unreadable)?;
            Ok(Page {
                image: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
                    buffer
                )])),
                partial: partial.load(Ordering::Relaxed),
            })
        })
    }
}

/// Pixels per point for a page of `w` by `h` points drawn `width` pixels wide,
/// within the limits. The page's size is as untrusted as the rest of the file.
fn scale_for(w: f32, h: f32, width: f32) -> Option<f32> {
    if !(w.is_finite() && h.is_finite() && w > 0. && h > 0. && width >= 1.) {
        return None;
    }
    let scale = (width / w)
        .min((MAX_PIXELS / w / h).sqrt())
        .min(MAX_SIDE / w.max(h));
    // Every side needs a pixel; a page too thin for that is not shown.
    (w * scale >= 1. && h * scale >= 1.).then_some(scale)
}

/// Fonts that can stand in for Chinese, Japanese or Korean text whose font the
/// file does not contain. `None` for other text.
fn east_asian(query: &FallbackFontQuery) -> Option<&'static [&'static str]> {
    let family = &query.character_collection.as_ref()?.family;
    Some(match (family, query.is_serif) {
        (CidFamily::AdobeJapan1, true) => &[
            "Hiragino Mincho ProN",
            "Yu Mincho",
            "Noto Serif CJK JP",
            "Hiragino Sans",
            "Yu Gothic",
            "Noto Sans CJK JP",
        ],
        (CidFamily::AdobeJapan1, false) => &[
            "Hiragino Sans",
            "Hiragino Kaku Gothic ProN",
            "Yu Gothic",
            "MS Gothic",
            "Noto Sans CJK JP",
        ],
        (CidFamily::AdobeGB1, _) => &[
            "PingFang SC",
            "Hiragino Sans GB",
            "Microsoft YaHei",
            "Noto Sans CJK SC",
        ],
        (CidFamily::AdobeCNS1, _) => &[
            "PingFang TC",
            "Heiti TC",
            "Microsoft JhengHei",
            "Noto Sans CJK TC",
        ],
        (CidFamily::AdobeKorea1, _) => {
            &["Apple SD Gothic Neo", "Malgun Gothic", "Noto Sans CJK KR"]
        }
        _ => return None,
    })
}

fn system_font(families: &[&str], bold: bool) -> Option<(FontData, u32)> {
    static FONTS: OnceLock<fontdb::Database> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut fonts = fontdb::Database::new();
        fonts.load_system_fonts();
        fonts
    });
    let families: Vec<_> = families.iter().map(|f| fontdb::Family::Name(f)).collect();
    let id = fonts.query(&fontdb::Query {
        families: &families,
        weight: if bold {
            fontdb::Weight::BOLD
        } else {
            fontdb::Weight::NORMAL
        },
        ..Default::default()
    })?;
    fonts.with_face_data(id, |data, index| {
        (Arc::new(data.to_vec()) as FontData, index)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of `size` with `content`, and a Japanese font the file lacks.
    fn pdf(size: &str, content: &str) -> Vec<u8> {
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {size}]/Contents 4 0 R\
                 /Resources<</Font<</J 5 0 R>>>>>>"
            ),
            format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
            "<</Type/Font/Subtype/Type0/BaseFont/Ryumin-Light/Encoding/UniJIS-UTF16-H\
             /DescendantFonts[6 0 R]>>"
                .to_owned(),
            "<</Type/Font/Subtype/CIDFontType0/BaseFont/Ryumin-Light/DW 1000\
             /CIDSystemInfo<</Registry(Adobe)/Ordering(Japan1)/Supplement 6>>>>"
                .to_owned(),
        ];
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (ix, object) in objects.iter().enumerate() {
            offsets.push(file.len());
            file.extend(format!("{} 0 obj\n{object}\nendobj\n", ix + 1).bytes());
        }
        let xref = file.len();
        file.extend(b"xref\n0 7\n0000000000 65535 f \n");
        for offset in offsets {
            file.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        file.extend(format!("trailer<</Size 7/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF").bytes());
        file
    }

    /// Blue, green and red at a point given as fractions of the picture.
    fn colour(page: &Page, x: f32, y: f32) -> [u8; 3] {
        let size = page.image.size(0);
        let (w, h) = (i32::from(size.width) as f32, i32::from(size.height) as f32);
        let at = ((y * h) as usize * w as usize + (x * w) as usize) * 4;
        page.image.as_bytes(0).unwrap()[at..at + 3]
            .try_into()
            .unwrap()
    }

    #[test]
    fn a_page_is_drawn_the_right_way_up_in_its_colours() {
        // The upper left quarter is red.
        let file = pdf("200 100", "1 0 0 rg 0 50 100 50 re f");
        let document = Document::parse(file).unwrap();
        assert_eq!(&*document.pages, &[(200., 100.)]);
        let page = document.draw(0, 400.).unwrap();
        assert_eq!(i32::from(page.image.size(0).width), 400);
        assert_eq!(colour(&page, 0.25, 0.25), [0, 0, 255]);
        assert_eq!(colour(&page, 0.75, 0.25), [255; 3]);
        assert_eq!(colour(&page, 0.25, 0.75), [255; 3]);
        assert!(!page.partial);
        assert!(document.draw(1, 400.).is_err());
    }

    #[test]
    fn japanese_text_without_its_font_is_drawn_or_reported() {
        // Loading the system font database can be slow on a busy Windows runner;
        // warm it before the render's own time limit.
        let _ = system_font(&["Yu Gothic"], false);
        let file = pdf("100 100", "BT /J 80 Tf 10 20 Td <6F22> Tj ET");
        let page = Document::parse(file).unwrap().draw(0, 100.).unwrap();
        let dark = page
            .image
            .as_bytes(0)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] < 128)
            .count();
        assert!(dark > 300 || page.partial, "{dark} dark pixels");
        // This computer has a Japanese font.
        #[cfg(target_os = "macos")]
        assert!(dark > 300 && !page.partial, "{dark} dark pixels");
    }

    #[test]
    fn a_file_that_is_no_pdf_or_too_much_is_refused() {
        for bytes in [&b""[..], b"hello", b"%PDF-1.7\n%%EOF"] {
            assert!(Document::parse(bytes.to_vec()).is_err());
        }
        // A page the size of a city is drawn within the limit, a thread is not.
        let document = Document::parse(pdf("900000 900000", "")).unwrap();
        let size = document.draw(0, 1e9).unwrap().image.size(0);
        assert!(i32::from(size.width) as f32 * i32::from(size.height) as f32 <= MAX_PIXELS);
        assert_eq!(scale_for(1e6, 1., 800.), None);
        assert_eq!(scale_for(f32::NAN, 1., 800.), None);
    }

    #[test]
    fn a_job_that_fails_or_never_ends_is_a_failure() {
        let failed = bounded::<()>(TIME_LIMIT, || panic!("synthetic"));
        assert_eq!(failed, Err(PdfFailure::Unreadable));
        let late = bounded(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        });
        assert_eq!(late, Err(PdfFailure::Unreadable));
        assert_eq!(bounded(TIME_LIMIT, || Ok(7)), Ok(7));
    }
}
