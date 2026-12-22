use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type RoomId = u32;

/// Platform-neutral input events. Adapters translate native key/IME events
/// into these; the product logic never sees framework types.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Input {
    Insert(String),
    /// IME composition in progress (marked text, not yet committed).
    Preedit(String),
    /// IME confirmation: committed text replaces the preedit.
    CommitPreedit(String),
    /// Return key. While a preedit is active this confirms the composition
    /// and must never send.
    Enter {
        shift: bool,
    },
    Backspace,
    InsertMention {
        user: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    pub preedit: Option<String>,
    pub mentions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub room: RoomId,
    pub text: String,
    pub mentions: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Composer {
    pub current: RoomId,
    drafts: HashMap<RoomId, Draft>,
    pub sent: Vec<Sent>,
}

impl Composer {
    pub fn new(room: RoomId) -> Self {
        Self {
            current: room,
            ..Default::default()
        }
    }
    pub fn draft(&self, room: RoomId) -> Draft {
        self.drafts.get(&room).cloned().unwrap_or_default()
    }
    pub fn current_draft(&self) -> Draft {
        self.draft(self.current)
    }
    /// Switching rooms keeps every room's draft, including an in-flight
    /// preedit (the platform IME session is cancelled by the adapter).
    pub fn switch_room(&mut self, room: RoomId) {
        if let Some(d) = self.drafts.get_mut(&self.current) {
            d.preedit = None;
        }
        self.current = room;
    }

    /// `room` addresses delayed updates (e.g. a late commit) to the room the
    /// input was started in, not to whichever room is current.
    pub fn input_for(&mut self, room: RoomId, input: Input) {
        let d = self.drafts.entry(room).or_default();
        match input {
            Input::Insert(s) => d.text.push_str(&s),
            Input::Preedit(s) => d.preedit = (!s.is_empty()).then_some(s),
            Input::CommitPreedit(s) => {
                d.preedit = None;
                d.text.push_str(&s);
            }
            Input::Enter { shift } => {
                if d.preedit.is_some() {
                    // Confirmation key of the IME: commit, do not send.
                    let p = d.preedit.take().unwrap();
                    d.text.push_str(&p);
                } else if shift {
                    d.text.push('\n');
                } else if !d.text.trim().is_empty() {
                    let d = self.drafts.remove(&room).unwrap();
                    self.sent.push(Sent {
                        room,
                        text: d.text,
                        mentions: d.mentions,
                    });
                }
            }
            Input::Backspace => {
                if d.preedit.is_none() {
                    d.text.pop();
                }
            }
            Input::InsertMention { user } => {
                d.text.push_str(&format!("@{user} "));
                d.mentions.push(user);
            }
        }
    }
    pub fn input(&mut self, input: Input) {
        self.input_for(self.current, input)
    }
}

impl Composer {
    /// For adapters whose text widget owns the buffer: mirrors the widget's
    /// committed text into the draft of record.
    pub fn set_text(&mut self, room: RoomId, text: &str) {
        self.drafts.entry(room).or_default().text = text.to_owned();
    }
}
