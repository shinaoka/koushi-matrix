//! The owner surface's audit: append-only JSON lines in `<owner_dir>`.
//!
//! Two files, because one can be flushed. `audit-mutations.jsonl` holds the
//! `intent` and granted lines of mutations and is rotated by size alone, so
//! reads and refusals (which a holder of the credential can produce at will)
//! can never push a granted mutation out. `audit.jsonl` holds everything else:
//! reads, refusals and handshake outcomes. Neither is the request log, and the
//! dispatcher has no request that reads, truncates or rotates either.
//!
//! A line that cannot be written is an error the caller turns into a refusal.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;

pub(super) const READS_FILE: &str = "audit.jsonl";
pub(super) const MUTATIONS_FILE: &str = "audit-mutations.jsonl";
const READS_LIMIT: u64 = 1024 * 1024;
const READS_KEEP: usize = 4;
const MUTATIONS_LIMIT: u64 = 1024 * 1024;
const MUTATIONS_KEEP: usize = 8;
const METHOD_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Granted,
    Refused,
    /// A mutation's line before its effect.
    Intent,
    /// A mutation whose intent was written and whose effect then failed.
    Failed,
    /// Written by the recovery sweep for an intent that has no outcome: the
    /// process ended between the effect and its line.
    Unfinished,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Refused => "refused",
            Self::Intent => "intent",
            Self::Failed => "failed",
            Self::Unfinished => "unfinished",
        }
    }
}

/// Who made the request. The peer is what the kernel says; the credential id is
/// absent for anything refused before authentication.
#[derive(Clone, Debug, Default)]
pub(crate) struct Caller {
    pub(crate) uid: Option<u32>,
    pub(crate) gid: Option<u32>,
    pub(crate) pid: Option<i32>,
    pub(crate) credential_id: Option<String>,
}

impl Caller {
    /// The app's own owner path (enable, disable).
    pub(crate) fn owner() -> Self {
        Self::default()
    }
}

pub(crate) struct Line {
    pub(crate) caller: Caller,
    pub(crate) method: String,
    pub(crate) outcome: Outcome,
    pub(crate) reason: &'static str,
    /// A request that changes state. Its intent and granted lines go to the
    /// mutation file and are never coalesced.
    pub(crate) mutation: bool,
    /// Ties a mutation's intent line to its outcome line.
    pub(crate) op: Option<String>,
    /// Profile label and id, and the parameters (ids and counts: this file
    /// never leaves the machine). Never a secret.
    pub(crate) detail: Option<serde_json::Value>,
}

impl Line {
    pub(crate) fn new(
        caller: Caller,
        method: &str,
        outcome: Outcome,
        reason: &'static str,
        mutation: bool,
    ) -> Self {
        Self {
            caller,
            method: method.to_owned(),
            outcome,
            reason,
            mutation,
            op: None,
            detail: None,
        }
    }
}

pub(crate) struct Audit {
    dir: PathBuf,
    lock: Mutex<()>,
    reads_limit: u64,
    mutations_limit: u64,
}

impl Audit {
    pub(crate) fn new(dir: &Path) -> Self {
        Self::with_limits(dir, READS_LIMIT, MUTATIONS_LIMIT)
    }

    pub(crate) fn with_limits(dir: &Path, reads_limit: u64, mutations_limit: u64) -> Self {
        Self {
            dir: dir.to_owned(),
            lock: Mutex::new(()),
            reads_limit,
            mutations_limit,
        }
    }

    pub(crate) fn record(&self, line: &Line) -> std::io::Result<()> {
        let to_mutations = line.mutation && line.outcome != Outcome::Refused;
        let (name, limit, keep) = if to_mutations {
            (MUTATIONS_FILE, self.mutations_limit, MUTATIONS_KEEP)
        } else {
            (READS_FILE, self.reads_limit, READS_KEEP)
        };
        let method: String = line
            .method
            .chars()
            .take(METHOD_CHARS)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.') {
                    c
                } else {
                    '?'
                }
            })
            .collect();
        let mut entry = json!({
            "time_ms": crate::profiles::now_ms(),
            "credential_id": line.caller.credential_id,
            "peer": {"uid": line.caller.uid, "gid": line.caller.gid, "pid": line.caller.pid},
            "method": method,
            "outcome": line.outcome.as_str(),
            "reason": line.reason,
        });
        if let Some(object) = entry.as_object_mut() {
            if let Some(op) = &line.op {
                object.insert("op".to_owned(), json!(op));
            }
            if let Some(detail) = &line.detail {
                object.insert("detail".to_owned(), detail.clone());
            }
        }
        let mut bytes = serde_json::to_vec(&entry).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.dir.join(name);
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() + bytes.len() as u64 > limit) {
            rotate(&path, keep);
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&bytes)?;
        file.sync_data()
    }
}

impl Audit {
    /// Intent lines (in the live mutation file and the one before it) whose
    /// `op` has no outcome line: what a crash between an effect and its line
    /// leaves. Each is answered with an `unfinished` line so the gap is
    /// described once, never hidden and never reported twice. Returns the
    /// methods concerned.
    pub(crate) fn describe_unfinished(&self) -> Vec<String> {
        use std::collections::BTreeMap;
        let mut open: BTreeMap<String, (String, serde_json::Value)> = BTreeMap::new();
        for name in [format!("{MUTATIONS_FILE}.1"), MUTATIONS_FILE.to_owned()] {
            let Ok(text) = std::fs::read_to_string(self.dir.join(name)) else {
                continue;
            };
            for value in text
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            {
                let Some(op) = value.get("op").and_then(|v| v.as_str()) else {
                    continue;
                };
                if value.get("outcome").and_then(|v| v.as_str()) == Some("intent") {
                    let method = value
                        .get("method")
                        .and_then(|v| v.as_str())
                        .unwrap_or("?")
                        .to_owned();
                    open.insert(
                        op.to_owned(),
                        (method, value.get("detail").cloned().unwrap_or_default()),
                    );
                } else {
                    open.remove(op);
                }
            }
        }
        let mut methods = Vec::new();
        for (op, (method, detail)) in open {
            let mut line = Line::new(
                Caller::owner(),
                &method,
                Outcome::Unfinished,
                "intent_without_outcome",
                true,
            );
            line.op = Some(op);
            line.detail = Some(detail);
            if self.record(&line).is_ok() {
                methods.push(method);
            }
        }
        methods
    }
}

/// `name` becomes `name.1`, `name.1` becomes `name.2`, and so on; the file past
/// `keep - 1` is overwritten.
fn rotate(path: &Path, keep: usize) {
    let numbered = |index: usize| PathBuf::from(format!("{}.{index}", path.display()));
    for index in (1..keep).rev() {
        let from = if index == 1 {
            path.to_owned()
        } else {
            numbered(index - 1)
        };
        let _ = std::fs::rename(from, numbered(index));
    }
}
