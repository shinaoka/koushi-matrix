use super::{
    MAX_LATEST_EVENT_TEXT_CHARS, normalize_invites, normalize_rooms, normalize_rooms_with_previous,
    normalize_spaces, normalize_user_profiles, present_latest_event_text,
};

use koushi_sdk::{
    MatrixConversationActivity, MatrixConversationActivitySource, MatrixInvitePreview,
    MatrixRoomLatestEventSummary, MatrixRoomTagInfo,
};
use koushi_sdk::{MatrixRoomListRoom, MatrixRoomListSnapshot, MatrixRoomListSpace, MatrixRoomTags};

use koushi_state::{AvatarImage, AvatarThumbnailState, RoomTagInfo, UserProfile};
use std::collections::BTreeSet;

#[test]
fn normalize_rooms_preserves_typed_conversation_activity_and_opaque_recency() {
    let snapshot = MatrixRoomListSnapshot {
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!dm:example.test".to_owned(),
            display_name: "Synthetic DM".to_owned(),
            avatar_mxc_uri: None,
            is_dm: true,
            dm_user_ids: vec!["@member:example.test".to_owned()],
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: Some(9),
            conversation_activity: Some(MatrixConversationActivity {
                timestamp_ms: 42,
                source: MatrixConversationActivitySource::EncryptedMessage,
            }),
            latest_event: None,
            parent_space_ids: Vec::new(),
            is_encrypted: true,
            joined_members: 2,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let rooms = normalize_rooms(&snapshot);
    let room = rooms.first().expect("normalized room");

    assert_eq!(room.recency_stamp, Some(9));
    assert_eq!(
        room.conversation_activity,
        Some(koushi_state::ConversationActivity {
            timestamp_ms: 42,
            source: koushi_state::ConversationActivitySource::EncryptedMessage,
        })
    );
}

#[test]
fn normalize_rooms_preserves_latest_redaction_fact() {
    let snapshot = MatrixRoomListSnapshot {
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room:example.test".to_owned(),
            display_name: "Room".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: Some(MatrixRoomLatestEventSummary {
                event_id: "$redacted:example.test".to_owned(),
                sender_id: None,
                sender_label: None,
                sender_avatar_mxc_uri: None,
                preview_formulas: Vec::new(),
                preview: Some("deleted".to_owned()),
                message_text: None,
                timestamp_ms: 42,
                event_type: Some("m.room.message".to_owned()),
                relation_type: None,
                relation_event_id: None,
                thread_root_event_id: None,
                content_converted: true,
                is_threaded: false,
                is_reply: false,
                has_thread_summary: false,
                has_reactions: false,
                is_redacted: true,
            }),
            parent_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 1,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let rooms = normalize_rooms(&snapshot);

    assert!(
        rooms[0]
            .latest_event
            .as_ref()
            .is_some_and(|event| event.is_redacted)
    );
}

/// Issue #960: the canonical `m.room.name` travels beside the display name so
/// the UI can tell a Space's Matrix name from its local label. A Space without
/// a name event carries `None`, never its computed display name.
#[test]
fn normalize_spaces_keeps_the_canonical_name_separate_from_the_display_name() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![
            MatrixRoomListSpace {
                space_id: "!named:example.test".to_owned(),
                order: None,
                raw_name: Some("Research Group".to_owned()),
                display_name: "Research Group".to_owned(),
                avatar_mxc_uri: None,
                join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
                topic: None,
                child_room_ids: Vec::new(),
                member_user_ids: Vec::new(),
            },
            MatrixRoomListSpace {
                space_id: "!unnamed:example.test".to_owned(),
                order: None,
                raw_name: None,
                display_name: "Alice and Bob".to_owned(),
                avatar_mxc_uri: None,
                join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
                topic: None,
                child_room_ids: Vec::new(),
                member_user_ids: Vec::new(),
            },
        ],
        ..Default::default()
    };

    let spaces = normalize_spaces(&snapshot);

    assert_eq!(spaces[0].raw_name.as_deref(), Some("Research Group"));
    assert_eq!(spaces[1].raw_name, None);
    assert_eq!(spaces[1].display_name, "Alice and Bob");
}

#[test]
fn normalize_spaces_with_child_rooms() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "!space1:example.test".to_owned(),
            order: None,
            raw_name: None,
            display_name: "My Space".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: Vec::new(),
            member_user_ids: Vec::new(),
        }],
        rooms: vec![
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: "!room1:example.test".to_owned(),
                display_name: "Room 1".to_owned(),
                avatar_mxc_uri: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec!["!space1:example.test".to_owned()],
                is_encrypted: false,
                joined_members: 0,
            },
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: "!room2:example.test".to_owned(),
                display_name: "Room 2".to_owned(),
                avatar_mxc_uri: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec![],
                is_encrypted: false,
                joined_members: 0,
            },
        ],
        ..MatrixRoomListSnapshot::default()
    };
    let spaces = normalize_spaces(&snapshot);
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].space_id, "!space1:example.test");
    // The room only claims the Space through `m.space.parent`: it belongs to the
    // display union but not to the Space's own parent-side child list (#1098).
    assert_eq!(spaces[0].child_room_ids, vec!["!room1:example.test"]);
    assert_eq!(spaces[0].parent_side_child_room_ids, Vec::<String>::new());
}

/// #1098: the display union lists a parent-only room under the Space, so
/// add-existing eligibility must come from the Space's own `m.space.child`
/// list (#1007); otherwise the room is reported as already added and can never
/// be linked on the parent side.
#[test]
fn parent_only_rooms_stay_addable_while_the_display_union_lists_them() {
    let space_id = "!space1:example.test";
    let parent_only = "!room1:example.test";
    let parent_side_child = "!room2:example.test";
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: space_id.to_owned(),
            order: None,
            raw_name: None,
            display_name: "My Space".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: vec![parent_side_child.to_owned()],
            member_user_ids: Vec::new(),
        }],
        rooms: vec![
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: parent_only.to_owned(),
                display_name: "Parent only".to_owned(),
                avatar_mxc_uri: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec![space_id.to_owned()],
                is_encrypted: false,
                joined_members: 0,
            },
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: parent_side_child.to_owned(),
                display_name: "Listed".to_owned(),
                avatar_mxc_uri: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            },
        ],
        ..MatrixRoomListSnapshot::default()
    };

    let spaces = normalize_spaces(&snapshot);
    assert_eq!(
        spaces[0].child_room_ids,
        vec![parent_only.to_owned(), parent_side_child.to_owned()]
    );
    assert_eq!(
        spaces[0].parent_side_child_room_ids,
        vec![parent_side_child.to_owned()]
    );

    let mut state = koushi_state::AppState {
        spaces,
        rooms: normalize_rooms(&snapshot).into(),
        ..koushi_state::AppState::default()
    };
    state.navigation.active_space_id = Some(space_id.to_owned());
    let model = koushi_state::space_add_rooms_for_state(&state).expect("active Space");
    let status = |room_id: &str| {
        model
            .candidates
            .iter()
            .find(|candidate| candidate.room_id == room_id)
            .map(|candidate| candidate.status)
    };
    assert_eq!(
        status(parent_only),
        Some(koushi_state::SpaceAddRoomStatus::Available)
    );
    assert_eq!(
        status(parent_side_child),
        Some(koushi_state::SpaceAddRoomStatus::Added)
    );
}

#[test]
fn normalize_spaces_uses_direct_space_child_state() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "!space1:example.test".to_owned(),
            order: None,
            raw_name: None,
            display_name: "My Space".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: vec!["!room1:example.test".to_owned()],
            member_user_ids: Vec::new(),
        }],
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room1:example.test".to_owned(),
            display_name: "Room 1".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let spaces = normalize_spaces(&snapshot);

    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].child_room_ids, vec!["!room1:example.test"]);
    assert_eq!(
        spaces[0].parent_side_child_room_ids,
        vec!["!room1:example.test"]
    );
}

#[test]
fn normalize_spaces_no_children() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "!space:example.test".to_owned(),
            order: None,
            raw_name: None,
            display_name: "Empty Space".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: Vec::new(),
            member_user_ids: Vec::new(),
        }],
        rooms: vec![],
        ..MatrixRoomListSnapshot::default()
    };
    let spaces = normalize_spaces(&snapshot);
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].child_room_ids, Vec::<String>::new());
}

#[test]
fn normalize_spaces_preserves_avatar_mxc_as_unrequested_thumbnail() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "!space:example.test".to_owned(),
            order: None,
            raw_name: None,
            display_name: "Space".to_owned(),
            avatar_mxc_uri: Some("mxc://example.test/space-avatar".to_owned()),
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: Vec::new(),
            member_user_ids: Vec::new(),
        }],
        ..MatrixRoomListSnapshot::default()
    };
    let spaces = normalize_spaces(&snapshot);

    let avatar = spaces[0].avatar.as_ref().expect("space avatar");
    assert_eq!(avatar.mxc_uri, "mxc://example.test/space-avatar");
    assert_eq!(avatar.thumbnail, AvatarThumbnailState::NotRequested);
}

#[test]
fn normalize_rooms_preserves_dm_and_unread() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![],
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!dm:example.test".to_owned(),
            display_name: "Alice".to_owned(),
            avatar_mxc_uri: None,
            is_dm: true,
            dm_user_ids: vec!["@alice:example.test".to_owned()],
            tags: MatrixRoomTags::default(),
            unread_count: 3,
            notification_count: 3,
            highlight_count: 1,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: vec![],
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };
    let rooms = normalize_rooms(&snapshot);
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].room_id, "!dm:example.test");
    assert!(rooms[0].is_dm);
    assert_eq!(rooms[0].unread_count, 3);
    assert_eq!(rooms[0].notification_count, 3);
    assert_eq!(rooms[0].highlight_count, 1);
}

#[test]
fn normalize_rooms_non_dm() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![],
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room:example.test".to_owned(),
            display_name: "General".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: vec!["!space:example.test".to_owned()],
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };
    let rooms = normalize_rooms(&snapshot);
    assert_eq!(rooms.len(), 1);
    assert!(!rooms[0].is_dm);
    assert_eq!(rooms[0].parent_space_ids, vec!["!space:example.test"]);
    assert_eq!(rooms[0].notification_count, 0);
    assert_eq!(rooms[0].highlight_count, 0);
}

#[test]
fn normalize_rooms_uses_direct_space_child_state_as_parent() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "!space:example.test".to_owned(),
            order: None,
            raw_name: None,
            display_name: "Space".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: vec!["!room:example.test".to_owned()],
            member_user_ids: Vec::new(),
        }],
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room:example.test".to_owned(),
            display_name: "General".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let rooms = normalize_rooms(&snapshot);

    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].parent_space_ids, vec!["!space:example.test"]);
}

#[test]
fn partial_space_membership_preserves_known_dm_association_until_complete() {
    let snapshot = |members_complete: bool, member_user_ids: Vec<String>| MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "space-a".to_owned(),
            order: None,
            raw_name: None,
            display_name: "Space A".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: Vec::new(),
            member_user_ids,
        }],
        complete_space_member_ids: members_complete
            .then(|| "space-a".to_owned())
            .into_iter()
            .collect(),
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "dm-alice".to_owned(),
            display_name: "Alice".to_owned(),
            avatar_mxc_uri: None,
            is_dm: true,
            dm_user_ids: vec!["@alice".to_owned()],
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let known = normalize_rooms(&snapshot(true, vec!["@alice".to_owned()]));
    let partial = normalize_rooms_with_previous(&snapshot(false, Vec::new()), &known);
    assert_eq!(partial[0].dm_space_ids, vec!["space-a"]);

    let complete = normalize_rooms_with_previous(&snapshot(true, Vec::new()), &partial);
    assert!(complete[0].dm_space_ids.is_empty());
}

#[test]
fn normalize_rooms_assigns_dm_space_ids_by_counterpart_membership() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![MatrixRoomListSpace {
            space_id: "space-a".to_owned(),
            order: None,
            raw_name: None,
            display_name: "Space A".to_owned(),
            avatar_mxc_uri: None,
            join_rule: koushi_sdk::MatrixRoomJoinRule::Invite,
            topic: None,
            child_room_ids: Vec::new(),
            member_user_ids: vec!["@alice".to_owned()],
        }],
        rooms: vec![
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: "dm-alice".to_owned(),
                display_name: "Alice".to_owned(),
                avatar_mxc_uri: None,
                is_dm: true,
                dm_user_ids: vec!["@alice".to_owned()],
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            },
            MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: "dm-bob".to_owned(),
                display_name: "Bob".to_owned(),
                avatar_mxc_uri: None,
                is_dm: true,
                dm_user_ids: vec!["@bob".to_owned()],
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            },
        ],
        ..MatrixRoomListSnapshot::default()
    };
    let rooms = normalize_rooms(&snapshot);
    let alice_room = rooms.iter().find(|r| r.room_id == "dm-alice").unwrap();
    let bob_room = rooms.iter().find(|r| r.room_id == "dm-bob").unwrap();
    assert_eq!(alice_room.dm_space_ids, vec!["space-a"]);
    assert_eq!(bob_room.dm_space_ids, Vec::<String>::new());
}

#[test]
fn normalize_rooms_preserves_avatar_mxc_as_unrequested_thumbnail() {
    let snapshot = MatrixRoomListSnapshot {
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room:example.test".to_owned(),
            display_name: "General".to_owned(),
            avatar_mxc_uri: Some("mxc://example.test/room-avatar".to_owned()),
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: vec![],
            is_encrypted: false,
            joined_members: 0,
        }],
        ..MatrixRoomListSnapshot::default()
    };
    let rooms = normalize_rooms(&snapshot);

    let avatar = rooms[0].avatar.as_ref().expect("room avatar");
    assert_eq!(avatar.mxc_uri, "mxc://example.test/room-avatar");
    assert_eq!(avatar.thumbnail, AvatarThumbnailState::NotRequested);
}

#[test]
fn normalize_invites_preserves_avatar_mxc_as_unrequested_thumbnail() {
    let snapshot = MatrixRoomListSnapshot {
        invites: vec![MatrixInvitePreview {
            room_id: "!invite:example.test".to_owned(),
            display_name: "Invite".to_owned(),
            display_name_placeholder: None,
            avatar_mxc_uri: Some("mxc://example.test/invite-avatar".to_owned()),
            topic: None,
            inviter_display_name: None,
            inviter_user_id: None,
            is_dm: false,
            is_space: false,
        }],
        ..MatrixRoomListSnapshot::default()
    };
    let invites = normalize_invites(&snapshot);

    let avatar = invites[0].avatar.as_ref().expect("invite avatar");
    assert_eq!(avatar.mxc_uri, "mxc://example.test/invite-avatar");
    assert_eq!(avatar.thumbnail, AvatarThumbnailState::NotRequested);
}

#[test]
fn normalize_user_profiles_preserves_member_profile_fields() {
    let snapshot = MatrixRoomListSnapshot {
        user_profiles: vec![koushi_sdk::MatrixUserProfile {
            user_id: "@alice:example.test".to_owned(),
            display_name: Some("Alice".to_owned()),
            avatar_mxc_uri: Some("mxc://example.test/alice".to_owned()),
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let profiles = normalize_user_profiles(&snapshot);

    assert_eq!(
        profiles,
        vec![UserProfile {
            user_id: "@alice:example.test".to_owned(),
            display_name: Some("Alice".to_owned()),
            display_label: "Alice".to_owned(),
            original_display_label: "Alice".to_owned(),
            mention_search_terms: vec!["Alice".to_owned(), "@alice:example.test".to_owned(),],
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.test/alice".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
        }]
    );
}

#[test]
fn normalize_rooms_carries_sdk_room_tags() {
    let snapshot = MatrixRoomListSnapshot {
        spaces: vec![],
        complete_space_member_ids: BTreeSet::new(),
        room_notification_modes: Default::default(),
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: None,
            room_id: "!room1:example.test".to_owned(),
            display_name: "Room 1".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags {
                favourite: Some(MatrixRoomTagInfo {
                    order: Some("0.25".to_owned()),
                }),
                low_priority: None,
            },
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: vec![],
            is_encrypted: false,
            joined_members: 0,
        }],
        invites: vec![],
        user_profiles: vec![],
    };

    let rooms = normalize_rooms(&snapshot);

    assert_eq!(
        rooms[0].tags.favourite,
        Some(RoomTagInfo {
            order: Some("0.25".to_owned())
        })
    );
    assert_eq!(rooms[0].tags.low_priority, None);
}

#[test]
fn normalize_empty_snapshot() {
    let snapshot = MatrixRoomListSnapshot::default();
    assert!(normalize_spaces(&snapshot).is_empty());
    assert!(normalize_rooms(&snapshot).is_empty());
}

#[test]
fn normalize_rooms_carries_the_sdk_empty_room_placeholder() {
    // #1050: the SDK's English "Empty Room" stays caller data in the labels;
    // the structured placeholder lets the GUI render catalog text.
    let snapshot = MatrixRoomListSnapshot {
        rooms: vec![MatrixRoomListRoom {
            display_name_placeholder: Some(koushi_state::RoomNamePlaceholder::Empty),
            room_id: "!empty:example.test".to_owned(),
            display_name: "Empty Room".to_owned(),
            avatar_mxc_uri: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: MatrixRoomTags::default(),
            unread_count: 0,
            notification_count: 0,
            highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 1,
        }],
        ..MatrixRoomListSnapshot::default()
    };

    let rooms = normalize_rooms(&snapshot);
    let room = rooms.first().expect("normalized room");

    assert_eq!(room.display_label, "Empty Room");
    assert_eq!(
        room.display_name_placeholder,
        Some(koushi_state::RoomNamePlaceholder::Empty)
    );
    assert_eq!(
        room.display_label_placeholder,
        Some(koushi_state::RoomNamePlaceholder::Empty)
    );
}

fn presented(text: &str, html: Option<&str>) -> koushi_sdk::MatrixLatestEventText {
    present_latest_event_text(koushi_sdk::MatrixLatestEventSource {
        preview: Some(text),
        message_text: Some(text),
        formatted_body: html,
        formatted_mentions: None,
    })
}

/// #2515: the room's latest-event preview feeds the room list and the
/// Activity fallback row, and its message text the OS notification banner and
/// the delivery digest; a spoiler span stays hidden in all of them.
#[test]
fn latest_event_text_hides_spoilers() {
    for (text, html, shown) in [
        (
            "🦀 Winner: Team Blue.",
            Some("🦀 Winner: <span data-mx-spoiler>Team Blue</span>."),
            "🦀 Winner: █████.",
        ),
        (
            "🦀 Winner: Team Blue.",
            Some("<b>Winner</b>: Team Blue."),
            "🦀 Winner: Team Blue.",
        ),
        ("Winner: ||Team Blue||.", None, "Winner: █████."),
    ] {
        let kept = presented(text, html);
        assert_eq!(kept.preview.as_deref(), Some(shown));
        assert_eq!(kept.message_text.as_deref(), Some(shown));
    }
}

/// #2918: a cut before the mask would leave `||secret` without its end, which
/// is no spoiler any more.
#[test]
fn latest_event_text_hides_spoilers_before_it_is_cut() {
    let secret = "secret ".repeat(MAX_LATEST_EVENT_TEXT_CHARS);
    // Everywhere around the cut: the marks, the text and the mask.
    for lead in MAX_LATEST_EVENT_TEXT_CHARS - 12..=MAX_LATEST_EVENT_TEXT_CHARS + 2 {
        let lead = "é".repeat(lead);
        let html = format!("{lead}<span data-mx-spoiler>{secret}</span> end");
        for kept in [
            presented(&format!("{lead}||{secret}|| end"), None),
            presented(&format!("{lead}{secret} end"), Some(&html)),
        ] {
            for text in [kept.preview.unwrap(), kept.message_text.unwrap()] {
                assert!(!text.contains('s'), "a hidden text shows");
                assert!(text.chars().count() <= MAX_LATEST_EVENT_TEXT_CHARS);
            }
        }
    }
}

/// #2918: the cut is past everything that a notification shows, so banners and
/// digests are the same as from the whole message.
#[test]
fn notifications_do_not_notice_that_latest_event_text_is_cut() {
    use koushi_state::{
        MAX_NOTIFICATION_DELIVERY_MESSAGE_SOURCE_CHARS as DIGEST_CHARS,
        bounded_notification_delivery_message_source as digest_source,
    };
    for length in [
        1,
        DIGEST_CHARS - 1,
        DIGEST_CHARS,
        DIGEST_CHARS + 1,
        MAX_LATEST_EVENT_TEXT_CHARS,
        MAX_LATEST_EVENT_TEXT_CHARS + 1,
        20_000,
    ] {
        // One character, two that combine, and seven that join.
        for grapheme in ["日", "e\u{301}", "👩\u{200d}👩\u{200d}👧\u{200d}👦"] {
            let whole: String = grapheme.chars().cycle().take(length).collect();
            let kept = presented(&whole, None).message_text.unwrap();
            assert!(whole.starts_with(&kept));
            assert!(kept.chars().count() <= MAX_LATEST_EVENT_TEXT_CHARS);
            assert!(
                digest_source(&kept) == digest_source(&whole),
                "{length} characters"
            );
        }
    }
}

#[test]
fn latest_event_text_keeps_the_formulas_it_shows() {
    let formula = r#"<span data-mx-maths="A">A</span>"#;
    let kept = presented("see $A$", Some(&format!("see {formula}")));
    assert_eq!(kept.preview_formulas.len(), 1);

    let lead = "b".repeat(MAX_LATEST_EVENT_TEXT_CHARS);
    let kept = presented(
        &format!("$A$ {lead} $A$"),
        Some(&format!("{formula} {lead} {formula}")),
    );
    assert_eq!(kept.preview_formulas.len(), 1, "one formula is cut off");

    let long = "x".repeat(MAX_LATEST_EVENT_TEXT_CHARS + 1);
    let kept = presented(
        "see $A$",
        Some(&format!(r#"see <span data-mx-maths="{long}">A</span>"#)),
    );
    assert!(kept.preview_formulas.is_empty());
    assert_eq!(kept.preview.as_deref(), Some("see $A$"));
}
