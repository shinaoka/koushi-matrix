//! Event handlers that feed one account's [`MentionFeed`].

use std::sync::Arc;

use matrix_sdk::event_handler::EventHandlerHandle;
use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk::ruma::events::room::member::{MembershipState, StrippedRoomMemberEvent};
use matrix_sdk::ruma::events::room::message::{
    MessageType, OriginalSyncRoomMessageEvent, Relation,
};
use matrix_sdk::ruma::push::Action;
use matrix_sdk::{Client, Room, RoomState};

use koushi_state::RoomWakePolicy;

use matrix_sdk::deserialized_responses::{EncryptionInfo, VerificationLevel, VerificationState};

use super::{
    MentionCandidate, MentionFeed, MentionFeedRegistry, MentionKind, MessageKind, SenderTrust,
};

const HISTORY_CLOCK_SLACK_MS: u64 = 5 * 60 * 1000;

/// The decision for one message, kept free of SDK types so it is testable.
pub(crate) struct MessageFacts<'a> {
    pub(crate) own_user_id: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) is_replacement: bool,
    /// The push rules highlighted the event (mention or keyword).
    pub(crate) push_highlight: bool,
    /// `m.mentions.user_ids` names the account.
    pub(crate) names_account: bool,
    pub(crate) is_direct_room: bool,
    /// The owner's policy for this room (#2133).
    pub(crate) policy: RoomWakePolicy,
}

/// `None` when the event is not for the account's feed. A mute, a dropped
/// notification or the owner's do-not-disturb never reaches this decision:
/// `names_account` reads the event itself, so a muted room still counts.
pub(crate) fn classify_message(facts: &MessageFacts<'_>) -> Option<MentionKind> {
    if facts.sender == facts.own_user_id
        || facts.is_replacement
        || facts.policy == RoomWakePolicy::None
    {
        return None;
    }
    if facts.push_highlight || facts.names_account {
        Some(MentionKind::Mention)
    } else if facts.is_direct_room {
        // A DM to an agent is addressed to it, so it wakes under `mentions`.
        Some(MentionKind::Dm)
    } else if facts.policy == RoomWakePolicy::All {
        Some(MentionKind::RoomAll)
    } else {
        None
    }
}

/// Whether `policy` lets a row of `kind` in. The single gate `offer` applies,
/// so a candidate built anywhere is held to the owner's choice. An invitation
/// is not a room message and is never governed by it.
pub(crate) fn policy_admits(policy: RoomWakePolicy, kind: MentionKind) -> bool {
    match kind {
        MentionKind::Invite => true,
        MentionKind::Mention | MentionKind::Dm => policy != RoomWakePolicy::None,
        MentionKind::RoomAll => policy == RoomWakePolicy::All,
    }
}

/// Kind, declared MIME type and declared size of a message, from the content
/// the handler already holds. Never a filename, body or caption.
pub(crate) fn message_facts_of(
    msgtype: &MessageType,
) -> (MessageKind, Option<String>, Option<u64>) {
    fn media(
        kind: MessageKind,
        mime: Option<&String>,
        size: Option<matrix_sdk::ruma::UInt>,
    ) -> (MessageKind, Option<String>, Option<u64>) {
        (kind, mime.cloned(), size.map(u64::from))
    }
    match msgtype {
        MessageType::Text(_) => (MessageKind::Text, None, None),
        MessageType::Notice(_) => (MessageKind::Notice, None, None),
        MessageType::Emote(_) => (MessageKind::Emote, None, None),
        MessageType::Location(_) => (MessageKind::Location, None, None),
        MessageType::Image(c) => media(
            MessageKind::Image,
            c.info.as_ref().and_then(|i| i.mimetype.as_ref()),
            c.info.as_ref().and_then(|i| i.size),
        ),
        MessageType::File(c) => media(
            MessageKind::File,
            c.info.as_ref().and_then(|i| i.mimetype.as_ref()),
            c.info.as_ref().and_then(|i| i.size),
        ),
        MessageType::Audio(c) => media(
            MessageKind::Audio,
            c.info.as_ref().and_then(|i| i.mimetype.as_ref()),
            c.info.as_ref().and_then(|i| i.size),
        ),
        MessageType::Video(c) => media(
            MessageKind::Video,
            c.info.as_ref().and_then(|i| i.mimetype.as_ref()),
            c.info.as_ref().and_then(|i| i.size),
        ),
        _ => (MessageKind::Other, None, None),
    }
}

/// The sending device and the trust the E2EE layer judged when it decrypted the
/// event (#2159). An unencrypted event has no encryption info and is `Unknown`,
/// as is an event the SDK could not link to any device. A hint: see
/// [`SenderTrust`].
pub(crate) fn sender_facts_of(info: Option<&EncryptionInfo>) -> (Option<String>, SenderTrust) {
    let Some(info) = info else {
        return (None, SenderTrust::Unknown);
    };
    let trust = match &info.verification_state {
        VerificationState::Verified => SenderTrust::Verified,
        VerificationState::Unverified(VerificationLevel::None(_)) => SenderTrust::Unknown,
        VerificationState::Unverified(_) => SenderTrust::Unverified,
    };
    // The SDK says the device id is untrusted data unless the state is verified;
    // it is carried as a label, never used to decide anything.
    let device = match trust {
        SenderTrust::Unknown => None,
        _ => info.sender_device.as_ref().map(ToString::to_string),
    };
    (device, trust)
}

#[derive(Clone)]
pub struct MentionIntake {
    feed: MentionFeed,
    registry: Arc<MentionFeedRegistry>,
    own_user_id: OwnedUserId,
}

impl MentionIntake {
    pub fn new(
        feed: MentionFeed,
        registry: Arc<MentionFeedRegistry>,
        own_user_id: OwnedUserId,
    ) -> Self {
        Self {
            feed,
            registry,
            own_user_id,
        }
    }

    /// The allow-list and the room's wake policy are enforced here, before
    /// anything is stored. The allow-list is checked first: the policy never
    /// admits a sender the list refuses.
    pub(crate) async fn offer(&self, candidate: MentionCandidate) {
        if !self
            .registry
            .sender_allowed(self.own_user_id.as_str(), &candidate.sender)
        {
            return;
        }
        let policy = self
            .registry
            .wake_policy(self.own_user_id.as_str(), &candidate.room_id);
        if policy_admits(policy, candidate.kind) {
            self.feed.record(candidate).await;
        }
    }

    /// Registers the handlers on `client`. They run inside the SDK's sync
    /// processing and are awaited there, so a row is committed before the sync
    /// response is acknowledged.
    pub fn register(&self, client: &Client) -> Vec<EventHandlerHandle> {
        let message = self.clone();
        let messages = client.add_event_handler(
            move |event: OriginalSyncRoomMessageEvent,
                  room: Room,
                  actions: Vec<Action>,
                  encryption_info: Option<EncryptionInfo>| {
                let intake = message.clone();
                async move {
                    intake
                        .on_message(event, room, actions, encryption_info)
                        .await
                }
            },
        );
        let invite = self.clone();
        let invites =
            client.add_event_handler(move |event: StrippedRoomMemberEvent, room: Room| {
                let intake = invite.clone();
                async move { intake.on_invite(event, room).await }
            });
        vec![messages, invites]
    }

    async fn on_message(
        &self,
        event: OriginalSyncRoomMessageEvent,
        room: Room,
        actions: Vec<Action>,
        encryption_info: Option<EncryptionInfo>,
    ) {
        let timestamp_ms: u64 = event.origin_server_ts.0.into();
        // History replayed by a first sync is not news.
        // A few minutes of slack so a clock that runs ahead does not discard
        // real mentions; the event id de-duplicates what this lets through.
        if timestamp_ms.saturating_add(HISTORY_CLOCK_SLACK_MS) < self.feed.created_at_ms() {
            return;
        }
        // The owner's choice for this room decides before any further work:
        // a room set to `none` costs no direct-chat lookup.
        let policy = self
            .registry
            .wake_policy(self.own_user_id.as_str(), room.room_id().as_str());
        if policy == RoomWakePolicy::None {
            return;
        }
        let names_account = event
            .content
            .mentions
            .as_ref()
            .is_some_and(|mentions| mentions.user_ids.contains(&self.own_user_id));
        let push_highlight = actions.iter().any(Action::is_highlight);
        let is_direct_room = if push_highlight || names_account {
            false
        } else {
            room.is_direct().await.unwrap_or(false)
        };
        let Some(kind) = classify_message(&MessageFacts {
            own_user_id: self.own_user_id.as_str(),
            sender: event.sender.as_str(),
            is_replacement: matches!(event.content.relates_to, Some(Relation::Replacement(_))),
            push_highlight,
            names_account,
            is_direct_room,
            policy,
        }) else {
            return;
        };
        let thread_root = match &event.content.relates_to {
            Some(Relation::Thread(thread)) => Some(thread.event_id.to_string()),
            _ => None,
        };
        let (message_kind, mime_type, size_bytes) = message_facts_of(&event.content.msgtype);
        // Judged now, as the event was decrypted, and never again.
        let (sender_device_id, sender_trust) = sender_facts_of(encryption_info.as_ref());
        self.offer(MentionCandidate {
            room_id: room.room_id().to_string(),
            event_id: Some(event.event_id.to_string()),
            sender: event.sender.to_string(),
            timestamp_ms,
            thread_root,
            kind,
            message_kind: Some(message_kind),
            mime_type,
            size_bytes,
            sender_device_id,
            sender_trust: Some(sender_trust),
        })
        .await;
    }

    async fn on_invite(&self, event: StrippedRoomMemberEvent, room: Room) {
        if room.state() != RoomState::Invited
            || event.state_key != self.own_user_id
            || event.content.membership != MembershipState::Invite
            || event.sender == self.own_user_id
        {
            return;
        }
        let timestamp_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0);
        self.offer(MentionCandidate {
            room_id: room.room_id().to_string(),
            event_id: None,
            sender: event.sender.to_string(),
            timestamp_ms,
            thread_root: None,
            kind: MentionKind::Invite,
            message_kind: None,
            mime_type: None,
            size_bytes: None,
            sender_device_id: None,
            sender_trust: None,
        })
        .await;
    }
}
