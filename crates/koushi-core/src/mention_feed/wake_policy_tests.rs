//! The owner's per-room wake policy at intake (#2133).

use super::intake::{MessageFacts, classify_message};
use super::*;
use koushi_state::{
    AgentAccountPatch, AgentAccountRole, AgentRoomWakePatch, RoomWakePolicy, SettingsPatch,
    SettingsPatchScope,
};
use std::sync::Arc;

const AGENT: &str = "@agent:x";
const ROOM: &str = "!r:example.invalid";
const OTHER_ROOM: &str = "!other:example.invalid";

fn candidate(event: &str, sender: &str, room: &str, kind: MentionKind) -> MentionCandidate {
    MentionCandidate {
        room_id: room.to_owned(),
        event_id: Some(event.to_owned()),
        sender: sender.to_owned(),
        timestamp_ms: now_ms(),
        thread_root: None,
        kind,
        message_kind: None,
        mime_type: None,
        size_bytes: None,
        sender_device_id: None,
        sender_trust: None,
    }
}

fn setup(
    dir: &tempfile::TempDir,
) -> (
    Arc<MentionFeedRegistry>,
    MentionIntake,
    crate::settings::SettingsStore,
) {
    let settings = crate::settings::SettingsStore::new(dir.path());
    let registry = Arc::new(MentionFeedRegistry::new(settings.clone()));
    let feed = MentionFeed::open(None, 0, |_| true).expect("open");
    registry.account_started(AGENT, feed.clone());
    registry.set_persisted_accounts([AGENT, "@owner:x"]);
    settings
        .save_patch(&SettingsPatch {
            scope: Some(SettingsPatchScope::App),
            agent_account: Some(AgentAccountPatch {
                user_id: AGENT.to_owned(),
                role: Some(AgentAccountRole::default()),
            }),
            ..Default::default()
        })
        .expect("mark agent");
    let intake = MentionIntake::new(feed, registry.clone(), AGENT.parse().expect("user id"));
    (registry, intake, settings)
}

fn set_policy(settings: &crate::settings::SettingsStore, room: &str, policy: RoomWakePolicy) {
    settings
        .save_patch(&SettingsPatch {
            scope: Some(SettingsPatchScope::App),
            agent_room_wake: Some(AgentRoomWakePatch {
                user_id: AGENT.to_owned(),
                room_id: room.to_owned(),
                policy,
            }),
            ..Default::default()
        })
        .expect("set policy");
}

async fn rows(registry: &MentionFeedRegistry) -> Vec<MentionEntry> {
    let feed = registry.feed_for_user(AGENT).expect("feed");
    feed.wait(None, Duration::ZERO, 100)
        .await
        .expect("page")
        .entries
}

#[tokio::test]
async fn a_room_set_to_none_records_no_wake_row_and_mentions_and_all_do() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (registry, intake, settings) = setup(&dir);
    set_policy(&settings, ROOM, RoomWakePolicy::None);
    for (event, kind) in [
        ("$m", MentionKind::Mention),
        ("$d", MentionKind::Dm),
        ("$a", MentionKind::RoomAll),
    ] {
        intake.offer(candidate(event, "@owner:x", ROOM, kind)).await;
    }
    assert!(rows(&registry).await.is_empty());

    set_policy(&settings, ROOM, RoomWakePolicy::Mentions);
    intake
        .offer(candidate("$m2", "@owner:x", ROOM, MentionKind::Mention))
        .await;
    assert_eq!(rows(&registry).await.len(), 1);

    set_policy(&settings, ROOM, RoomWakePolicy::All);
    intake
        .offer(candidate("$a2", "@owner:x", ROOM, MentionKind::RoomAll))
        .await;
    let kinds: Vec<_> = rows(&registry).await.iter().map(|row| row.kind).collect();
    assert_eq!(kinds, [MentionKind::Mention, MentionKind::RoomAll]);
}

#[tokio::test]
async fn a_dm_still_wakes_under_mentions_and_an_unset_room_is_mentions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (registry, intake, _settings) = setup(&dir);
    intake
        .offer(candidate("$d", "@owner:x", ROOM, MentionKind::Dm))
        .await;
    assert_eq!(rows(&registry).await.len(), 1);
    // A plain message in a room is not a wake under `mentions`: only a
    // room set to `all` produces `room_all`.
    intake
        .offer(candidate("$a", "@owner:x", ROOM, MentionKind::RoomAll))
        .await;
    assert_eq!(rows(&registry).await.len(), 1);
}

#[tokio::test]
async fn the_policy_is_per_room_and_an_invite_is_not_a_room_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (registry, intake, settings) = setup(&dir);
    set_policy(&settings, ROOM, RoomWakePolicy::None);
    intake
        .offer(candidate(
            "$o",
            "@owner:x",
            OTHER_ROOM,
            MentionKind::Mention,
        ))
        .await;
    let mut invite = candidate("$i", "@owner:x", ROOM, MentionKind::Invite);
    invite.event_id = None;
    intake.offer(invite).await;
    assert_eq!(rows(&registry).await.len(), 2);
}

/// Both gates apply; the allow-list is checked first and the policy never
/// admits a sender the list refuses.
#[tokio::test]
async fn the_allow_list_wins_over_all() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (registry, intake, settings) = setup(&dir);
    set_policy(&settings, ROOM, RoomWakePolicy::All);
    intake
        .offer(candidate("$s", "@stranger:x", ROOM, MentionKind::RoomAll))
        .await;
    assert!(rows(&registry).await.is_empty());
    intake
        .offer(candidate("$o", "@owner:x", ROOM, MentionKind::RoomAll))
        .await;
    assert_eq!(rows(&registry).await.len(), 1);
}

fn facts(policy: RoomWakePolicy) -> MessageFacts<'static> {
    MessageFacts {
        own_user_id: AGENT,
        sender: "@owner:x",
        is_replacement: false,
        push_highlight: false,
        names_account: false,
        is_direct_room: false,
        policy,
    }
}

#[test]
fn classification_follows_the_policy() {
    use RoomWakePolicy::{All, Mentions, None as Silent};
    let plain = |policy| classify_message(&facts(policy));
    assert_eq!(plain(Mentions), None);
    assert_eq!(plain(All), Some(MentionKind::RoomAll));
    assert_eq!(plain(Silent), None);

    let mention = |policy| {
        classify_message(&MessageFacts {
            names_account: true,
            ..facts(policy)
        })
    };
    assert_eq!(mention(Mentions), Some(MentionKind::Mention));
    assert_eq!(mention(All), Some(MentionKind::Mention));
    assert_eq!(mention(Silent), None);

    let dm = |policy| {
        classify_message(&MessageFacts {
            is_direct_room: true,
            ..facts(policy)
        })
    };
    assert_eq!(dm(Mentions), Some(MentionKind::Dm));
    assert_eq!(dm(All), Some(MentionKind::Dm));
    assert_eq!(dm(Silent), None);

    // Its own events and edits never wake it, whatever the policy.
    let own = MessageFacts {
        sender: AGENT,
        ..facts(All)
    };
    assert_eq!(classify_message(&own), None);
    let edit = MessageFacts {
        is_replacement: true,
        ..facts(All)
    };
    assert_eq!(classify_message(&edit), None);
}
