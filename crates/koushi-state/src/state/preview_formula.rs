use std::fmt;
use std::ops::Range;

/// A formula inside a one-line preview: the bytes of the preview that stand
/// for it, and its TeX source. The preview text stays readable without it.
#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PreviewFormula {
    pub range: Range<usize>,
    pub tex: String,
}

impl fmt::Debug for PreviewFormula {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PreviewFormula(..)")
    }
}
