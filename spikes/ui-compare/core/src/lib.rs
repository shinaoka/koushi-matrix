//! Shared product state for the Rune vs GPUI Kit comparison (issue #2566).
//!
//! Everything here is framework-free Rust: synthetic data, DTOs, typed
//! commands, event replay and the headless conformance suite. Each UI adapter
//! only renders [`Snapshot`]s and forwards input as [`Command`]s.

pub mod bench;
pub mod composer;
pub mod conformance;
pub mod dataset;
pub mod engine;
pub mod images;
pub mod pdf;
pub mod pdf_review;
pub mod timeline;

pub use engine::{Command, Engine, Snapshot};

/// Reference driver: the shared engine alone (no UI framework).
pub struct HeadlessDriver(pub Engine);
impl conformance::Driver for HeadlessDriver {
    fn engine(&mut self) -> &mut Engine {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn conformance_suite_passes_on_reference_engine() {
        let mut d = super::HeadlessDriver(super::Engine::new(900.0, 700.0));
        let fails: Vec<_> = super::conformance::run_all(&mut d)
            .into_iter()
            .filter_map(|r| r.result.err().map(|e| format!("{}: {e}", r.name)))
            .collect();
        assert!(fails.is_empty(), "{fails:#?}");
    }
}
