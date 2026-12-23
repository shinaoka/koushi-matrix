//! The full list of who has read up to a message, and the advisory draft: both
//! are steps Core offers to a connection that the UI cannot take itself.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

use futures_channel::mpsc;
use koushi_core::{
    ReaderSubscriptionCloser, ReaderSubscriptionControl, store::session_key_id_from_info,
};
use koushi_protocol::{
    AppCommand, CoreCommand, RequestId,
    view::{
        ReaderRow, ReaderWindowLimit, ReaderWindowRequest, ReaderWindowTarget, ReceiptSourceRef,
        ViewDelivery, ViewModel, ViewRevision,
    },
};
use koushi_state::{ComposerDocument, SessionState};

use crate::Bridge;

/// Rows Core prepares at a time.
const WINDOW: u16 = 256;

/// What a reader list tells the UI.
#[derive(Clone, Debug)]
pub enum ReaderUpdate {
    Loading,
    /// `rows` start at row `start` of `total`.
    Ready {
        start: u64,
        total: u64,
        rows: Vec<ReaderRow>,
    },
    /// The source is gone: the message left the timeline or the account did.
    Failed,
}

/// An open reader list; closing it is dropping it.
pub struct ReaderHandle {
    control: ReaderSubscriptionControl,
    closer: ReaderSubscriptionCloser,
    /// The newest model the UI has installed and Core has been told about.
    installed: Arc<Mutex<Option<ViewRevision>>>,
    sequence: AtomicU64,
}

impl ReaderHandle {
    /// Asks Core for the window of rows that starts at `start`.
    pub fn load_from(&self, start: u64) {
        let Some(installed_revision) = *self.installed.lock().expect("reader lock") else {
            return;
        };
        let _ = self.control.update_window(ReaderWindowRequest {
            installed_revision,
            sequence: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
            target: ReaderWindowTarget::Index { start },
            limit: ReaderWindowLimit::try_from(WINDOW).expect("a valid window"),
        });
    }
}

impl Drop for ReaderHandle {
    fn drop(&mut self) {
        self.closer.close();
    }
}

impl Bridge {
    /// Opens the reader list of `source`. `None` when Core refuses it, for
    /// instance because the account is signing out.
    pub fn open_receipt_reader(
        &self,
        source: ReceiptSourceRef,
    ) -> Option<(ReaderHandle, mpsc::UnboundedReceiver<ReaderUpdate>)> {
        let limit = ReaderWindowLimit::try_from(WINDOW).expect("a valid window");
        let mut subscription = self.conn.subscribe_reader(source, 0, limit).ok()?;
        let handle = ReaderHandle {
            control: subscription.control(),
            closer: subscription.close_handle(),
            installed: Arc::default(),
            sequence: AtomicU64::new(0),
        };
        let (control, installed) = (subscription.control(), Arc::clone(&handle.installed));
        let (tx, rx) = mpsc::unbounded();
        self.runtime.spawn(async move {
            while let Some(delivery) = subscription.next_delivery().await {
                let update = match delivery {
                    ViewDelivery::Model {
                        revision, model, ..
                    } => match model {
                        ViewModel::ReaderLoading { .. } => ReaderUpdate::Loading,
                        ViewModel::ReaderReady(window) => {
                            let ready = ReaderUpdate::Ready {
                                start: window.start,
                                total: window.total_count,
                                rows: window.rows,
                            };
                            // Only an acknowledged model may be asked about, and
                            // the UI may ask as soon as it has the rows.
                            if control.ack_model(revision).is_ok() {
                                *installed.lock().expect("reader lock") = Some(revision);
                            }
                            if tx.unbounded_send(ready).is_err() {
                                return;
                            }
                            continue;
                        }
                        _ => continue,
                    },
                    ViewDelivery::Retired { .. } => {
                        let _ = tx.unbounded_send(ReaderUpdate::Failed);
                        return;
                    }
                };
                if tx.unbounded_send(update).is_err() {
                    return;
                }
            }
        });
        Some((handle, rx))
    }

    /// Writes `document` as the draft of `room_id`'s composer when none is
    /// stored there; Core never replaces a draft that exists. `None` without a
    /// signed-in account.
    pub fn seed_composer_draft(
        &self,
        room_id: String,
        document: ComposerDocument,
    ) -> Option<RequestId> {
        let SessionState::Ready(info) = &self.conn.snapshot().session else {
            return None;
        };
        let expected_account = session_key_id_from_info(info);
        Some(self.send(|request_id| {
            CoreCommand::App(AppCommand::SeedComposerDraft {
                request_id,
                expected_account,
                room_id,
                document,
            })
        }))
    }
}
