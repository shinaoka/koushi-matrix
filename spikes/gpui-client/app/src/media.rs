//! Attachments shown in timelines: fetched through Core, bounded in number.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::*;
use koushi_gpui_bridge::FetchedAttachment;

use crate::store::Store;

/// Attachments kept ready beyond the ones on screen.
const CAPACITY: usize = 64;

#[derive(Clone)]
pub enum MediaState {
    Loading,
    Ready(PathBuf),
    Failed,
}

struct Entry {
    event_id: String,
    state: MediaState,
    /// Pins the cache file on disk while it can be drawn.
    _file: Option<Arc<FetchedAttachment>>,
}

/// Least recently drawn entries come first.
pub struct MediaCache {
    store: Entity<Store>,
    entries: Vec<Entry>,
}

impl MediaCache {
    pub fn new(store: Entity<Store>) -> Self {
        Self {
            store,
            entries: Vec::new(),
        }
    }

    /// The current state of an attachment, starting its download on first use.
    pub fn get(&mut self, room_id: &str, event_id: &str, cx: &mut Context<Self>) -> MediaState {
        if let Some(ix) = self.entries.iter().position(|e| e.event_id == event_id) {
            let entry = self.entries.remove(ix);
            let state = entry.state.clone();
            self.entries.push(entry);
            return state;
        }
        if self.entries.len() >= CAPACITY {
            let evicted = self.entries.remove(0);
            if let MediaState::Ready(path) = evicted.state {
                ImageSource::from(path).remove_asset(cx);
            }
        }
        self.entries.push(Entry {
            event_id: event_id.to_owned(),
            state: MediaState::Loading,
            _file: None,
        });
        let (tx, rx) = futures::channel::oneshot::channel();
        self.store.read(cx).bridge().fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            false,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let id = event_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |this, cx| {
                let Some(entry) = this.entries.iter_mut().find(|e| e.event_id == id) else {
                    return;
                };
                match result {
                    Ok(Ok(file)) => {
                        entry.state = MediaState::Ready(file.path.clone());
                        entry._file = Some(Arc::new(file));
                    }
                    _ => entry.state = MediaState::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        MediaState::Loading
    }
}
