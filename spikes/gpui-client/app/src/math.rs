//! TeX in messages, drawn without a browser. A formula becomes a picture that
//! stands in the text like a word, on the text's baseline.

use std::{
    cell::RefCell,
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use gpui_kit::{App, Image, ImageCacheError, ImageFormat, ImageSource, RenderImage, SharedUri};
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, display_item::DisplayList, math_style::MathStyle};

/// The shipped client's limit for the source of one formula, in UTF-16 units.
const MAX_SOURCE: usize = 1024;
/// Larger than anything readable, small enough to draw; in em.
const MAX_WIDTH: f64 = 200.;
const MAX_HEIGHT: f64 = 60.;
/// Formulas remembered; about what fits on a few screens.
const CACHED: usize = 128;
/// Text's middle above its baseline, in em. Pictures are centred on the line.
const MIDDLE: f64 = 0.378;
/// KaTeX sets formulas larger than the text around them.
const SCALE: f64 = 1.21;
const PIXELS: f64 = 2.;
const SCHEME: &str = "koushi-tex:";

struct Formula {
    uri: String,
    svg: Arc<Image>,
    drawn: Option<Arc<RenderImage>>,
    width: f64,
    height: f64,
}

#[derive(Default)]
struct Cache {
    formulas: VecDeque<Formula>,
    /// Pictures to give back to the window's texture store.
    dropped: Vec<Arc<RenderImage>>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

impl Cache {
    fn get(&mut self, uri: &str) -> Option<&mut Formula> {
        match self.formulas.iter().position(|f| f.uri == uri) {
            Some(0) => {}
            Some(at) => {
                let formula = self.formulas.remove(at)?;
                self.formulas.push_front(formula);
            }
            None => {
                let formula = typeset(uri)?;
                self.formulas.push_front(formula);
                if self.formulas.len() > CACHED {
                    let last = self.formulas.pop_back();
                    self.dropped.extend(last.and_then(|f| f.drawn));
                }
            }
        }
        self.formulas.front_mut()
    }
}

/// `koushi-tex:<d|i>:<text size>:<colour>:<source>`: all that is needed to draw
/// a formula again after it was forgotten.
fn uri(tex: &str, display: bool, size: f32, colour: u32) -> String {
    let style = if display { 'd' } else { 'i' };
    format!("{SCHEME}{style}:{size}:{colour:06x}:{tex}")
}

fn typeset(uri: &str) -> Option<Formula> {
    let mut parts = uri.strip_prefix(SCHEME)?.splitn(4, ':');
    let display = parts.next()? == "d";
    let size: f64 = parts.next()?.parse().ok()?;
    let colour = Color::from_hex(&format!("#{}", parts.next()?))?;
    let tex = parts.next()?;
    // The text comes from other people: a fault in the typesetter must not
    // take the window down.
    let list = catch_unwind(AssertUnwindSafe(|| boxes(tex, display, colour)))
        .ok()
        .flatten()?;
    if list.width > MAX_WIDTH || list.height + list.depth > MAX_HEIGHT {
        return None;
    }
    let em = size * SCALE;
    // Room above or below puts the text's middle in the picture's middle.
    let middle = MIDDLE / SCALE;
    let half = (list.height - middle).max(list.depth + middle);
    let options = SvgOptions {
        font_size: em * PIXELS,
        padding: 0.,
        embed_glyphs: true,
        ..SvgOptions::default()
    };
    let drawn = catch_unwind(AssertUnwindSafe(|| render_to_svg(&list, &options))).ok()?;
    // Its own frame counts in points, which are larger than pixels.
    let inner = drawn.split_once('>')?.1.strip_suffix("</svg>")?;
    let (width, height) = (list.width * em, 2. * half * em);
    let (w, h) = (width * PIXELS, height * PIXELS);
    let top = (list.height - middle - half) * em * PIXELS;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 {top} {w} {h}">{inner}</svg>"#,
    );
    Some(Formula {
        uri: uri.to_owned(),
        svg: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
        drawn: None,
        width,
        height,
    })
}

fn boxes(tex: &str, display: bool, colour: Color) -> Option<DisplayList> {
    let nodes = ratex_parser::parser::parse(tex).ok()?;
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let options = LayoutOptions {
        style,
        color: colour,
        ..LayoutOptions::default()
    };
    let boxed = layout(&nodes, &options);
    validate_layout(&boxed).ok()?;
    Some(to_display_list(&boxed))
}

/// Replaces the formulas of an already sanitized HTML text with pictures that
/// [`source`] draws. What cannot be typeset keeps the sender's plain text.
pub fn formulas(html: &str, size: f32, colour: u32) -> String {
    const MARK: &str = "data-mx-maths=\"";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(mark) = rest.find(MARK) {
        let value = mark + MARK.len();
        let element = rest[..mark].rfind('<').and_then(|start| {
            // The attribute name can also occur literally in text after a tag.
            if rest[start..mark].contains('>') {
                return None;
            }
            let name = rest[start + 1..].split([' ', '\t', '\n']).next()?;
            let quote = value + rest[value..].find('"')?;
            let open = quote + rest[quote..].find('>')? + 1;
            let end = open + closing(&rest[open..], name)?;
            Some((start, name == "div", &rest[value..quote], end))
        });
        let Some((start, display, tex, end)) = element else {
            out.push_str(&rest[..value]);
            rest = &rest[value..];
            continue;
        };
        out.push_str(&rest[..start]);
        match picture(&unescape(tex), display, size, colour) {
            Some(picture) => out.push_str(&picture),
            None => out.push_str(&rest[start..end]),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn measure(uri: &str) -> Option<(f64, f64)> {
    CACHE.with_borrow_mut(|cache| {
        let formula = cache.get(uri)?;
        Some((formula.width, formula.height))
    })
}

/// One formula for a line of text that is laid out piece by piece, centred on
/// the line: the picture, its width and its height.
pub fn inline(tex: &str, size: f32, colour: u32) -> Option<(ImageSource, f32, f32)> {
    let tex = tex.trim();
    if tex.is_empty() || tex.encode_utf16().count() > MAX_SOURCE {
        return None;
    }
    let uri = uri(tex, false, size, colour);
    let (width, height) = measure(&uri)?;
    Some((source(&uri.into())?, width as f32, height as f32))
}

fn picture(tex: &str, display: bool, size: f32, colour: u32) -> Option<String> {
    let tex = tex.trim();
    if tex.is_empty() || tex.encode_utf16().count() > MAX_SOURCE {
        return None;
    }
    let uri = uri(tex, display, size, colour);
    let (width, height) = measure(&uri)?;
    let escape = crate::row::body::escape;
    let image = format!(
        r#"<img src="{}" alt="{}" width="{width:.1}" height="{height:.1}" align="middle">"#,
        escape(&uri),
        escape(tex),
    );
    Some(if display {
        format!("<p>{image}</p>")
    } else {
        // The text view gives a bare picture, or one that starts a paragraph,
        // a line of its own; the joiner is invisible.
        format!("<span>\u{2060}{image}</span>")
    })
}

/// Where the element `name`, whose content starts `html`, ends.
fn closing(html: &str, name: &str) -> Option<usize> {
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let (mut at, mut depth) = (0, 1);
    loop {
        let end = at + html[at..].find(&close)?;
        depth += html[at..end].matches(&open).count();
        depth -= 1;
        at = end + close.len();
        if depth == 0 {
            return Some(at);
        }
    }
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        // RaTeX expects ASCII whitespace even between a command and its argument.
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&#xa0;", " ")
        .replace("&#xA0;", " ")
        .replace('\u{a0}', " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

/// The picture behind an address made by [`formulas`]; none for any other.
pub fn source(uri: &SharedUri) -> Option<ImageSource> {
    if !uri.starts_with(SCHEME) {
        return None;
    }
    let uri = uri.clone();
    Some(ImageSource::Custom(Arc::new(move |_, cx| {
        let image = draw(&uri, cx);
        Some(image.ok_or_else(|| ImageCacheError::Asset("not a formula".into())))
    })))
}

fn draw(uri: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
    let (image, dropped) = CACHE.with_borrow_mut(|cache| {
        let renderer = cx.svg_renderer();
        let image = cache.get(uri).and_then(|formula| {
            if formula.drawn.is_none() {
                formula.drawn = formula.svg.to_image_data(renderer).ok();
            }
            formula.drawn.clone()
        });
        (image, std::mem::take(&mut cache.dropped))
    });
    for image in dropped {
        cx.drop_image(image, None);
    }
    image
}

#[cfg(test)]
pub(crate) fn has_rendered_formula(tex: &str) -> bool {
    CACHE.with_borrow(|cache| {
        cache.formulas.iter().any(|formula| {
            formula.drawn.is_some() && formula.uri.splitn(5, ':').nth(4) == Some(tex)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn formulas_become_pictures_and_faults_stay_text() {
        let html = r#"a <span data-mx-maths="x^2 &lt; 3"><code>x^2 &lt; 3</code></span> b"#;
        let out = formulas(html, 14., 0x112233);
        assert!(out.contains(r#"<img src="koushi-tex:i:14:112233:x^2 &lt; 3""#));
        assert!(
            out.starts_with("a <span>") && out.ends_with("</span> b"),
            "{out}"
        );
        assert!(formulas(r#"<div data-mx-maths="x">x</div>"#, 14., 0).starts_with("<p><img"));

        for tex in [
            r"\frac{1}{",
            r"\nosuch{x}",
            r"\rule{1000000em}{1em}",
            "",
            r"\def\a{\a\a}\a",
        ] {
            let html = format!(r#"<span data-mx-maths="{tex}">plain</span>"#);
            assert_eq!(formulas(&html, 14., 0), html);
        }
        let long = format!(r#"<span data-mx-maths="{}">x</span>"#, "x".repeat(1025));
        assert_eq!(formulas(&long, 14., 0), long);
        let deep = format!(r#"<span data-mx-maths="{}">x</span>"#, "{".repeat(1000));
        assert_eq!(formulas(&deep, 14., 0), deep);
    }

    #[core::prelude::v1::test]
    fn a_math_attribute_quoted_in_code_stays_text() {
        let html = r#"<code class="language-html"> data-mx-maths="x" <b>example</b></code>"#;
        assert_eq!(formulas(html, 14., 0), html);
    }

    #[core::prelude::v1::test]
    fn interior_non_breaking_spaces_are_tex_whitespace_only_in_formulas() {
        for tex in [r"\frac {1}{2}", r"\ket {u}", "x^ 2"] {
            let html = |space| {
                format!(
                    r#"A&nbsp;B <span data-mx-maths="{}">fallback</span>"#,
                    tex.replace(' ', space)
                )
            };
            let expected = formulas(&html(" "), 14., 0);
            assert!(expected.starts_with("A&nbsp;B "));
            assert!(expected.contains("<img "));
            for space in ["&nbsp;", "\u{a0}", "&#160;", "&#xa0;"] {
                assert_eq!(formulas(&html(space), 14., 0), expected, "{tex} {space:?}");
            }
        }
    }

    #[core::prelude::v1::test]
    fn spaced_kets_render_alongside_other_inline_formulas() {
        for space in [" ", "&nbsp;"] {
            let html = format!(
                r#"<span data-mx-maths="{space}\ket{{\alpha}}{space}">first</span> and <span data-mx-maths="x_1">second</span>"#
            );
            let out = formulas(&html, 14., 0);
            assert_eq!(out.matches("<img ").count(), 2, "space {space:?}");
            assert!(out.contains(r#"alt="\ket{\alpha}""#));
        }
    }

    /// The picture is as large as the text it stands in expects.
    #[core::prelude::v1::test]
    fn the_whole_formula_is_inside_its_picture() {
        let formula = typeset(&uri(r"E=mc^2", false, 16., 0)).unwrap();
        let svg = std::str::from_utf8(&formula.svg.bytes).unwrap();
        assert_eq!(svg.matches("<svg").count(), 1);
        assert!(!svg.contains("pt\""), "sizes are in pixels");
        let frame = format!(r#"width="{}""#, formula.width * PIXELS);
        assert!(svg.contains(&frame), "{}", &svg[..200]);
    }

    #[core::prelude::v1::test]
    fn nested_elements_end_with_their_own_tag() {
        let html = r#"<span data-mx-maths="x"><span>x</span></span>y"#;
        assert!(formulas(html, 14., 0).ends_with(">y"));
        let open = r#"<span data-mx-maths="x">x"#;
        assert_eq!(formulas(open, 14., 0), open);
    }

    #[core::prelude::v1::test]
    fn the_cache_is_bounded_and_forgets_the_oldest() {
        for n in 0..CACHED + 10 {
            picture(&format!("x_{{{n}}}"), false, 14., 0).unwrap();
        }
        CACHE.with_borrow(|cache| {
            assert_eq!(cache.formulas.len(), CACHED);
            assert!(cache.formulas.iter().all(|f| !f.uri.ends_with("x_{0}")));
        });
        assert!(source(&SharedUri::from("https://example.invalid/a.png")).is_none());
    }
}
