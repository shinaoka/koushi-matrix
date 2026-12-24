//! Previews of a message in lists and quotes. Their formulas are set by the
//! same typesetter as the timeline's; where they are is Core's answer.

use gpui_kit::{component::h_flex, *};
use koushi_gpui_bridge::state::PreviewFormula;

use crate::{
    math,
    row::{body::escape, text},
    store::Store,
};

pub(crate) enum Piece<'a> {
    Text(&'a str),
    Formula(&'a str, &'a str),
}

pub(crate) fn pieces<'a>(preview: &'a str, formulas: &'a [PreviewFormula]) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut at = 0;
    for formula in formulas {
        let Some(source) = preview
            .get(formula.range.clone())
            .filter(|_| formula.range.start >= at)
        else {
            continue;
        };
        if formula.range.start > at {
            out.push(Piece::Text(&preview[at..formula.range.start]));
        }
        out.push(Piece::Formula(source, &formula.tex));
        at = formula.range.end;
    }
    if at < preview.len() {
        out.push(Piece::Text(&preview[at..]));
    }
    out
}

/// The formulas of a preview that starts at byte `at` of a longer text.
pub fn shifted(formulas: &[PreviewFormula], at: usize) -> Vec<PreviewFormula> {
    formulas
        .iter()
        .map(|formula| PreviewFormula {
            range: formula.range.start + at..formula.range.end + at,
            tex: formula.tex.clone(),
        })
        .collect()
}

/// White space as one line shows it: a break is a space.
pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

/// A preview on one line, cut at the end of the row.
pub fn line(preview: &str, formulas: &[PreviewFormula], size: f32, colour: Hsla) -> Div {
    let base = div().text_size(px(size)).text_color(colour);
    if formulas.is_empty() {
        return base.truncate().child(one_line(preview));
    }
    let hex = text::hex(colour);
    let all = pieces(preview, formulas);
    let last = all.len() - 1;
    // A flex row, so that only the text after the last formula is shortened.
    let mut row = h_flex().w_full().min_w_0().overflow_hidden();
    for (index, piece) in all.into_iter().enumerate() {
        let words = match piece {
            Piece::Formula(source, tex) => match math::inline(tex, size, hex) {
                Some((picture, width, height)) => {
                    row = row.child(img(picture).flex_none().w(px(width)).h(px(height)));
                    continue;
                }
                None => source,
            },
            Piece::Text(words) => words,
        };
        // A space at the edge of a piece would be lost in the layout.
        let words = one_line(words).replace(' ', "\u{a0}");
        row = row.child(if index == last {
            div().flex_1().min_w_0().truncate().child(words)
        } else {
            div().flex_none().whitespace_nowrap().child(words)
        });
    }
    base.child(row)
}

/// A preview that wraps.
pub fn block(
    id: &str,
    preview: &str,
    formulas: &[PreviewFormula],
    size: f32,
    store: &Entity<Store>,
    cx: &App,
) -> AnyElement {
    if formulas.is_empty() {
        return div().child(preview.to_owned()).into_any_element();
    }
    let html: String = pieces(preview, formulas)
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(words) => escape(words).replace('\n', "<br>"),
            Piece::Formula(source, tex) => format!(
                r#"<span data-mx-maths="{}">{}</span>"#,
                escape(tex),
                escape(source)
            ),
        })
        .collect();
    text::typeset(id, html, false, size, store, cx)
        .selectable(false)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_preview_is_split_at_its_formulas() {
        let formula = |range, tex: &str| PreviewFormula {
            range,
            tex: tex.into(),
        };
        let formulas = [formula(3..6, "A"), formula(4..5, "x"), formula(90..95, "y")];
        let shown: Vec<_> = pieces("あ$A$ い", &formulas)
            .into_iter()
            .map(|piece| match piece {
                Piece::Text(text) => format!("text {text}"),
                Piece::Formula(source, tex) => format!("{source} {tex}"),
            })
            .collect();
        assert_eq!(shown, ["text あ", "$A$ A", "text  い"]);
        assert_eq!(one_line("Dear all,\n\nHello"), "Dear all, Hello");
    }
}
