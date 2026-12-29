//! The one shared entity: the bridge, the latest Core snapshot, and the
//! fan-out of Core events to views.

use std::{collections::HashMap, sync::Arc};

use futures::StreamExt as _;
use gpui_kit::*;
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{CoreEvent, CoreFailure, RequestId, TimelineEvent},
    state::AppState,
};

#[cfg(feature = "local-qa")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchedCommand {
    OpenInviteWorkflow {
        room_id: String,
    },
    CloseInviteWorkflow,
    LoadRoomSettings {
        room_id: String,
    },
    SetLocalUserAlias {
        user_id: String,
        alias: Option<String>,
    },
    Other(String),
}

#[cfg(feature = "local-qa")]
impl DispatchedCommand {
    pub(crate) fn from_core(command: &koushi_gpui_bridge::protocol::CoreCommand) -> Self {
        use koushi_gpui_bridge::protocol::{AccountCommand, AppCommand, CoreCommand, RoomCommand};
        match command {
            CoreCommand::App(AppCommand::OpenInviteWorkflow { room_id, .. }) => {
                Self::OpenInviteWorkflow {
                    room_id: room_id.clone(),
                }
            }
            CoreCommand::App(AppCommand::CloseInviteWorkflow { .. }) => Self::CloseInviteWorkflow,
            CoreCommand::Room(RoomCommand::LoadRoomSettings { room_id, .. }) => {
                Self::LoadRoomSettings {
                    room_id: room_id.clone(),
                }
            }
            CoreCommand::Account(AccountCommand::SetLocalUserAlias { user_id, alias, .. }) => {
                Self::SetLocalUserAlias {
                    user_id: user_id.clone(),
                    alias: alias.clone(),
                }
            }
            other => Self::Other(format!("{other:?}")),
        }
    }
}

pub enum StoreEvent {
    Timeline(TimelineEvent),
    Core(CoreEvent),
    Failed {
        request_id: RequestId,
        failure: CoreFailure,
    },
    /// Core events were dropped: open timelines must ask for a replay.
    Lagged,
}

pub struct Store {
    bridge: Bridge,
    state: Arc<AppState>,
    /// What the user was doing, for requests whose failure should be shown.
    watched: HashMap<RequestId, SharedString>,
    #[cfg(feature = "local-qa")]
    dispatched: Vec<DispatchedCommand>,
    _pump: Task<()>,
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    pub fn new(
        bridge: Bridge,
        mut rx: impl futures::Stream<Item = BridgeMsg> + Unpin + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = Arc::new(bridge.snapshot());
        let pump = cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                // Applying everything already queued in one update keeps a
                // burst of events to one frame.
                let mut batch = vec![msg];
                while let Some(Some(msg)) = futures::FutureExt::now_or_never(rx.next()) {
                    batch.push(msg);
                }
                if this.update(cx, |this, cx| this.apply(batch, cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            bridge,
            state,
            watched: HashMap::new(),
            #[cfg(feature = "local-qa")]
            dispatched: Vec::new(),
            _pump: pump,
        }
    }

    pub fn bridge(&self) -> &Bridge {
        &self.bridge
    }

    pub fn state(&self) -> &Arc<AppState> {
        &self.state
    }

    /// Reports a failure of `request` to the user as "Could not {action}".
    pub fn watch(&mut self, request: RequestId, action: impl Into<SharedString>) {
        self.watched.insert(request, action.into());
    }

    pub fn take_watched(&mut self, request: &RequestId) -> Option<SharedString> {
        self.watched.remove(request)
    }

    pub fn has_watched_action(&self, action: &str) -> bool {
        self.watched
            .values()
            .any(|watched| watched.as_ref() == action)
    }

    pub fn watched_action_count(&self, action: &str) -> usize {
        self.watched
            .values()
            .filter(|watched| watched.as_ref() == action)
            .count()
    }

    #[cfg(feature = "local-qa")]
    pub fn record_command(&mut self, command: DispatchedCommand) {
        self.dispatched.push(command);
    }

    #[cfg(feature = "local-qa")]
    pub fn dispatched_commands(&self) -> &[DispatchedCommand] {
        &self.dispatched
    }

    #[cfg(feature = "local-qa")]
    pub fn clear_dispatched_commands(&mut self) {
        self.dispatched.clear();
    }

    pub fn shutdown(&mut self) {
        self.bridge.shutdown();
    }

    fn apply(&mut self, batch: Vec<BridgeMsg>, cx: &mut Context<Self>) {
        for msg in batch {
            match msg {
                BridgeMsg::State(state) => {
                    self.state = state;
                    cx.notify();
                }
                BridgeMsg::Timeline(event) => cx.emit(StoreEvent::Timeline(event)),
                BridgeMsg::Event(event) => cx.emit(StoreEvent::Core(event)),
                BridgeMsg::Failed {
                    request_id,
                    failure,
                } => {
                    cx.emit(StoreEvent::Failed {
                        request_id,
                        failure,
                    });
                }
                BridgeMsg::Lagged => cx.emit(StoreEvent::Lagged),
            }
        }
    }
}
