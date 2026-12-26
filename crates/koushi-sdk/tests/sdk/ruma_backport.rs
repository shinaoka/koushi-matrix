//! Covers the backport of two upstream fixes (ruma/ruma#2701 and part of
//! ruma/ruma#2702). Remove together with `vendor/ruma-*`.

use std::time::Duration;

use matrix_sdk::ruma::{
    MilliSecondsSinceUnixEpoch,
    events::{
        AnySyncTimelineEvent,
        call::member::{LegacyMembershipData, MembershipData},
    },
    owned_room_id, owned_user_id,
    push::{PushConditionRoomCtx, Ruleset},
    serde::Raw,
    uint, user_id,
};
use serde_json::json;

#[test]
fn membership_expires_ts_contract() {
    let mut data: LegacyMembershipData = serde_json::from_value(json!({
        "application": "m.call",
        "call_id": "",
        "scope": "m.room",
        "device_id": "DEVICE",
        "expires": 3000,
        "created_ts": 1000,
        "foci_active": [],
        "membershipID": "membership",
    }))
    .unwrap();
    assert_eq!(
        MembershipData::Legacy(&data).expires_ts(None),
        Some(MilliSecondsSinceUnixEpoch(uint!(4000)))
    );

    data.expires = Duration::MAX;
    assert_eq!(MembershipData::Legacy(&data).expires_ts(None), None);
}

#[tokio::test]
async fn ruleset_get_match_contract() {
    let rules = Ruleset::server_default(user_id!("@me:example.org"));
    let context = PushConditionRoomCtx::new(
        owned_room_id!("!room:example.org"),
        uint!(3),
        owned_user_id!("@me:example.org"),
        "me".to_owned(),
    );
    let event = |body: &str| {
        Raw::<AnySyncTimelineEvent>::from_json_string(format!(
            r#"{{"type":"m.room.message","sender":"@other:example.org","content":{{"msgtype":"m.text","body":"{body}"}}}}"#
        ))
        .unwrap()
    };

    assert!(rules.get_match(&event("hello"), &context).await.is_some());
    assert!(rules.get_match(&event(r"\ud800"), &context).await.is_none());
}
