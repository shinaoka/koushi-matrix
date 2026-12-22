use serde::{Deserialize, Serialize};

/// Deterministic splitmix64 generator; no external RNG so runs are identical
/// across machines and toolchains.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Body {
    Text(String),
    Code {
        lang: String,
        source: String,
    },
    /// `size` is `None` until the delayed sizing event arrives; the view
    /// reserves `PLACEHOLDER_IMAGE_H` meanwhile.
    Image {
        size: Option<(u32, u32)>,
    },
    Attachment {
        name: String,
        bytes: u64,
        pdf_pages: Option<u32>,
    },
    /// Undecryptable placeholder, later replaced by `ReplaceDecrypted`.
    Encrypted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: u64,
    pub sender: String,
    pub body: Body,
    pub thread_root: Option<u64>,
}

pub const PLACEHOLDER_IMAGE_H: f32 = 120.0;
const LINE_H: f32 = 20.0;
const CHROME_H: f32 = 28.0;

impl Message {
    /// Height model shared by both adapters for headless checks. Windowed
    /// runs additionally report the framework's own measured heights.
    pub fn height(&self, width: f32) -> f32 {
        let cols = ((width - 80.0) / 8.0).max(8.0) as usize;
        let body = match &self.body {
            Body::Text(t) => wrap_lines(t, cols) as f32 * LINE_H,
            Body::Code { source, .. } => (source.lines().count() as f32 + 1.0) * 16.0 + 12.0,
            Body::Image { size: None } => PLACEHOLDER_IMAGE_H,
            Body::Image { size: Some((w, h)) } => {
                let avail = (width - 96.0).max(64.0);
                (*h as f32) * (avail / *w as f32).min(1.0)
            }
            Body::Attachment { .. } => 44.0,
            Body::Encrypted => LINE_H,
        };
        CHROME_H + body
    }
}

/// CJK glyphs occupy two columns.
fn wrap_lines(s: &str, cols: usize) -> usize {
    let mut lines = 0;
    for para in s.split('\n') {
        let w: usize = para.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        lines += w.div_ceil(cols).max(1);
    }
    lines
}

const JA: &[&str] = &[
    "確認しました。来週の会議までに資料を更新します。",
    "この計算結果は再現できません。シード値を共有してください。",
    "添付のPDFの第3図について、凡例の位置を直したほうがよさそうです。",
    "了解です。ビルドが通ったらレビューをお願いします。",
];
const EN: &[&str] = &[
    "Looks good to me, merging after CI.",
    "Can you attach the benchmark log?",
    "I could not reproduce this on the second machine.",
];
const CODE: &str =
    "fn main() {\n    let xs: Vec<u32> = (0..10).collect();\n    println!(\"{xs:?}\");\n}";

pub fn message(seed: u64, id: u64) -> Message {
    let mut r = Rng::new(seed ^ id.wrapping_mul(0x2545_F491_4F6C_DD1D));
    let body = match r.below(10) {
        0..=4 => {
            let n = 1 + r.below(6) as usize;
            let mut s = String::new();
            for i in 0..n {
                if i > 0 {
                    s.push(if r.below(4) == 0 { '\n' } else { ' ' });
                }
                s.push_str(if r.below(2) == 0 {
                    JA[r.below(JA.len() as u64) as usize]
                } else {
                    EN[r.below(EN.len() as u64) as usize]
                });
            }
            Body::Text(s)
        }
        5 | 6 => Body::Code {
            lang: "rust".into(),
            source: CODE.into(),
        },
        7 => Body::Image { size: None },
        8 => Body::Attachment {
            name: if id % 50 == 8 {
                "review.pdf".into()
            } else {
                format!("log-{id}.txt")
            },
            bytes: 1024 * (1 + r.below(900)),
            pdf_pages: (id % 50 == 8).then_some(12),
        },
        _ => Body::Encrypted,
    };
    Message {
        id,
        sender: ["alice", "bob", "山田", "carol"][r.below(4) as usize].into(),
        body,
        thread_root: (r.below(20) == 0 && id > 0).then(|| id.saturating_sub(1 + r.below(5))),
    }
}

/// Ids `start..start+n`, oldest first.
pub fn messages(seed: u64, start: u64, n: u64) -> Vec<Message> {
    (start..start + n).map(|i| message(seed, i)).collect()
}

pub fn image_size(seed: u64, id: u64) -> (u32, u32) {
    let mut r = Rng::new(seed ^ id ^ 0xABCD);
    (320 + r.below(800) as u32, 180 + r.below(500) as u32)
}

pub fn decrypted_text(id: u64) -> String {
    format!("復号されたメッセージ #{id}\nsecond line")
}
