//! End-to-end check of the bridge against the disposable local homeserver:
//!
//!   node scripts/sandbox.mjs serve
//!   node scripts/sandbox.mjs viewer e2e
//!   KOUSHI_GPUI_LOGIN=<sandbox root>/e2e.json cargo test -p koushi-gpui-bridge -- --ignored

use std::time::{Duration, Instant};

use futures_channel::mpsc::UnboundedReceiver;
use koushi_gpui_bridge::{
    Bridge, BridgeMsg, account_key,
    protocol::{PaginationDirection, PaginationState, TimelineItemId, TimelineKey},
    state::{
        AppState, ComposerDocument, SecureBackupSetupState, SessionState, VerificationAccountKind,
    },
    timeline::TimelineModel,
};

struct Client {
    bridge: Bridge,
    rx: UnboundedReceiver<BridgeMsg>,
    timeline: Option<TimelineModel>,
    /// A shadow of the renderer's list length, driven only by the list ops.
    rows: usize,
}

impl Client {
    fn start(dir: &std::path::Path) -> Self {
        let (bridge, rx) = Bridge::start(dir.to_owned()).unwrap();
        Self {
            bridge,
            rx,
            timeline: None,
            rows: 0,
        }
    }

    fn pump(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BridgeMsg::Timeline(event) => {
                    if std::env::var_os("TRACE").is_some() {
                        eprintln!("  {event:?}");
                    }
                    let Some(timeline) = &mut self.timeline else {
                        continue;
                    };
                    for op in timeline.apply(&event) {
                        use koushi_gpui_bridge::timeline::ListOp::*;
                        match op {
                            Reset(n) => self.rows = n,
                            Splice { old, new } => self.rows = self.rows - old.len() + new,
                            Remeasure(range) => assert!(range.end <= self.rows),
                        }
                    }
                    assert_eq!(
                        self.rows,
                        timeline.items.len(),
                        "list ops drifted from the items"
                    );
                    assert!(!timeline.needs_replay);
                }
                BridgeMsg::Failed { failure, .. } => panic!("operation failed: {failure:?}"),
                _ => {}
            }
        }
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Self, &AppState) -> bool) -> AppState {
        let start = Instant::now();
        loop {
            self.pump();
            let state = self.bridge.snapshot();
            if done(self, &state) {
                eprintln!("{what}: {} ms", start.elapsed().as_millis());
                return state;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open(&mut self, state: &AppState, room_name: &str) -> TimelineKey {
        let room = state
            .rooms
            .iter()
            .find(|room| room.display_label == room_name)
            .unwrap();
        let key = TimelineKey::room(account_key(state).unwrap(), room.room_id.clone());
        self.timeline = Some(TimelineModel::new(key.clone()));
        self.rows = 0;
        self.bridge.select_room(room.room_id.clone());
        self.bridge.subscribe(key.clone());
        key
    }

    fn first_event(&self) -> Option<TimelineItemId> {
        let items = &self.timeline.as_ref()?.items;
        items
            .iter()
            .map(|item| &item.id)
            .find(|id| matches!(id, TimelineItemId::Event { .. }))
            .cloned()
    }

    fn has(&self, text: &str) -> bool {
        self.timeline.as_ref().is_some_and(|timeline| {
            timeline
                .items
                .iter()
                .any(|item| item.body.as_deref() == Some(text))
        })
    }
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn sign_in_read_send_and_restore() {
    let login = std::env::var("KOUSHI_GPUI_LOGIN").expect("KOUSHI_GPUI_LOGIN");
    let login: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(login).unwrap()).unwrap();
    let field = |name: &str| login[name].as_str().unwrap().to_owned();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-e2e-{}", std::process::id()));

    let mut client = Client::start(&dir);
    client
        .bridge
        .login(field("homeserver"), field("username"), field("password"))
        .unwrap();
    client.until("identity gate", |_, state| {
        matches!(&state.session, SessionState::AwaitingVerification { gate, .. }
            if gate.account_kind == VerificationAccountKind::NewIdentity)
    });
    client.bridge.bootstrap_identity(field("password"));
    let state = client.until("recovery key", |_, state| {
        matches!(
            state.session,
            SessionState::AwaitingBootstrapConfirmation { .. }
        ) && matches!(
            state.e2ee_trust.key_management.secure_backup_setup,
            SecureBackupSetupState::RecoveryKeyReady { .. }
        )
    });
    let SessionState::AwaitingBootstrapConfirmation { flow_id, .. } = state.session else {
        unreachable!()
    };
    client.bridge.confirm_recovery_key_saved(flow_id);
    let state = client.until("rooms and sending", |_, state| {
        matches!(state.session, SessionState::Ready(_))
            && state.rooms.len() >= 4
            && state.conversation_access().send_admitted
    });
    assert!(
        state
            .invites
            .iter()
            .any(|invite| invite.display_name == "Pending invitation")
    );

    let key = client.open(&state, "Long history");
    client.until("newest history message", |client, _| {
        client.has("History message #400")
    });
    while !client.has("History message #1") {
        // The window is bounded, so an older page can push out newer rows: only
        // the first event tells that it arrived.
        let first = client.first_event();
        assert_ne!(
            client.timeline.as_ref().unwrap().back,
            PaginationState::EndReached
        );
        let mut asked = None::<Instant>;
        client.until("one older page", |client, _| {
            let timeline = client.timeline.as_ref().unwrap();
            // Core can settle a page without new rows while it repairs a gap;
            // like the timeline view, ask again after a short pause.
            if timeline.back == PaginationState::Idle
                && asked.is_none_or(|at| at.elapsed() > Duration::from_millis(150))
            {
                asked = Some(Instant::now());
                client
                    .bridge
                    .paginate(key.clone(), PaginationDirection::Backward);
            }
            client.first_event() != first || timeline.back == PaginationState::EndReached
        });
    }

    eprintln!(
        "rows in the window at the start of the room: {}",
        client.rows
    );
    assert!(!client.timeline.as_ref().unwrap().at_live_end());
    client.bridge.return_to_live(key.clone());
    client.until("return to live", |client, _| {
        client.has("History message #400")
    });

    let body = "Sent by the bridge test 送信テスト";
    client
        .bridge
        .send_message(key, ComposerDocument::from_plain_text(body), None);
    client.until("sent message", |client, _| {
        client.timeline.as_ref().unwrap().items.iter().any(|item| {
            item.body.as_deref() == Some(body) && matches!(item.id, TimelineItemId::Event { .. })
        })
    });

    client.bridge.shutdown();
    drop(client);
    let mut client = Client::start(&dir);
    client.bridge.restore_last_session();
    let state = client.until("restored rooms", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && state.rooms.len() >= 4
    });
    client.open(&state, "Long history");
    client.until("restored message", |client, _| client.has(body));
    client.bridge.shutdown();
    std::fs::remove_dir_all(dir).unwrap();
}
