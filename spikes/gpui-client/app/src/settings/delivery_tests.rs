use core::prelude::v1::test;

use super::*;

#[test]
fn watched_rooms_and_spaces_match_either_width() {
    let room = |id: &str, label: &str| -> RoomSummary {
        serde_json::from_value(serde_json::json!({
            "room_id": id,
            "display_name": label,
            "display_label": label,
            "is_dm": false,
            "unread_count": 0,
            "notification_count": 0,
            "highlight_count": 0,
            "parent_space_ids": [],
        }))
        .unwrap()
    };
    let space = |id: &str, name: &str| -> SpaceSummary {
        serde_json::from_value(serde_json::json!({
            "space_id": id,
            "display_name": name,
            "child_room_ids": [],
        }))
        .unwrap()
    };
    let rooms = [
        room("!full:example.invalid", "ＡＢＣ研究室"),
        room("!half:example.invalid", "ABC研究室"),
    ];
    let spaces = [
        space("!sfull:example.invalid", "ＡＢＣスペース"),
        space("!shalf:example.invalid", "ABCスペース"),
    ];
    let labels = |query: &str| -> Vec<String> {
        watch_candidates_for(&rooms, &spaces, &[], query)
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    };
    assert_eq!(
        labels("abc"),
        ["ＡＢＣスペース", "ABCスペース", "ＡＢＣ研究室", "ABC研究室"]
    );
    assert_eq!(
        labels("ａｂｃ"),
        ["ＡＢＣスペース", "ABCスペース", "ＡＢＣ研究室", "ABC研究室"]
    );
}
