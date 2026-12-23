//! The diagnostics report of the whole process (`koushi_core::diagnostic_report`).

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use koushi_core::diagnostic_report::{collect, report_text};
pub use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};

use crate::Bridge;

/// The file name a save dialog offers.
pub const REPORT_FILE_NAME: &str = "koushi-diagnostics.txt";

impl Bridge {
    /// Samples every account and hands over the report, which holds no
    /// private data. `client` is this client's name and version.
    pub fn diagnostics_report(&self, client: String, done: impl FnOnce(String) + Send + 'static) {
        let Some(accounts) = self.accounts.upgrade() else {
            return;
        };
        let state = self.snapshot();
        self.spawn(async move {
            let (snapshot, sync) = collect(&accounts.manager, Vec::new()).await;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as u64);
            done(report_text(&client, now, &state, &snapshot, &sync));
        });
    }
}

pub fn save_report(path: &Path, report: &str) -> std::io::Result<()> {
    std::fs::write(path, report)
}
