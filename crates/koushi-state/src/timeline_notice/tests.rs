use super::*;

const LOCALES: [CatalogLocale; 5] = [
    CatalogLocale::En,
    CatalogLocale::Ja,
    CatalogLocale::Ko,
    CatalogLocale::ZhHans,
    CatalogLocale::ZhHant,
];

const VALUES: TimelineNoticeValues<'static> = TimelineNoticeValues {
    sender: "Alice",
    value: "Bob",
    old_name: "Room A",
    new_name: "Room B",
};

/// Lines that name a second person or user-authored value in `{value}`.
const USES_VALUE: &[TimelineNoticeI18nKey] = &[
    TimelineNoticeI18nKey::RoomTopicSet,
    TimelineNoticeI18nKey::RoomTopicChanged,
    TimelineNoticeI18nKey::RoomThirdPartyInvite,
    TimelineNoticeI18nKey::MemberInvited,
    TimelineNoticeI18nKey::MemberInvitationRevoked,
    TimelineNoticeI18nKey::MemberKnockAccepted,
    TimelineNoticeI18nKey::MemberKnockDenied,
    TimelineNoticeI18nKey::MemberKicked,
    TimelineNoticeI18nKey::MemberKickedAndBanned,
    TimelineNoticeI18nKey::MemberBanned,
    TimelineNoticeI18nKey::MemberUnbanned,
];

fn uses_value(key: TimelineNoticeI18nKey) -> bool {
    USES_VALUE.contains(&key)
}

fn actor_key(key: TimelineNoticeI18nKey) -> bool {
    !matches!(
        key,
        TimelineNoticeI18nKey::MalformedEvent
            | TimelineNoticeI18nKey::UnsupportedMessage
            | TimelineNoticeI18nKey::UnableToDecrypt
            | TimelineNoticeI18nKey::Poll
            | TimelineNoticeI18nKey::LiveLocation
            | TimelineNoticeI18nKey::Call
    )
}

#[test]
fn every_notice_key_has_a_stable_id_and_every_language_text() {
    for &key in TimelineNoticeI18nKey::ALL {
        let id = key.catalog_id();
        assert_eq!(TimelineNoticeI18nKey::from_catalog_id(id), Some(key));
        assert_eq!(
            serde_json::to_value(key).unwrap(),
            serde_json::json!(id),
            "{id}"
        );
        assert!(timeline_notice_template_by_id(CatalogLocale::En, id).is_some());

        let en = timeline_notice_template(CatalogLocale::En, key);
        assert!(!en.trim().is_empty(), "{id}: English");
        for locale in LOCALES {
            let template = timeline_notice_template(locale, key);
            assert!(!template.trim().is_empty(), "{id}: {locale:?}");
            if locale != CatalogLocale::En {
                assert_ne!(template, en, "{id}: untranslated {locale:?}");
            }
        }
    }
    assert_eq!(
        timeline_notice_template_by_id(CatalogLocale::En, "timeline.notice.unknown"),
        None
    );
}

#[test]
fn every_actor_line_reads_as_a_sentence_in_every_language() {
    for &key in TimelineNoticeI18nKey::ALL {
        if !actor_key(key) {
            continue;
        }
        let id = key.catalog_id();
        for locale in LOCALES {
            let rendered = timeline_notice_text(locale, key, VALUES);
            let subject = if key.subject_is_value() {
                "Bob"
            } else {
                "Alice"
            };
            assert!(
                rendered.starts_with(subject),
                "{id} {locale:?}: the right name is the subject: {rendered:?}"
            );
            assert!(
                !rendered.contains("Alice Bob"),
                "{id} {locale:?}: names sit side by side without roles: {rendered:?}"
            );
            assert!(
                !rendered.contains("was invited")
                    && !rendered.contains("was kicked")
                    && !rendered.contains("was banned")
                    && !rendered.contains("was unbanned")
                    && !rendered.contains("had their"),
                "{id} {locale:?}: passive two-name form: {rendered:?}"
            );

            if key.subject_is_value() {
                assert!(
                    !rendered.contains("Alice"),
                    "{id} {locale:?}: the event sender is not the affected member: {rendered:?}"
                );
            } else if uses_value(key) {
                let actor = rendered.find("Alice").unwrap();
                let target = rendered
                    .find("Bob")
                    .unwrap_or_else(|| panic!("{id} {locale:?}: missing target: {rendered:?}"));
                assert!(
                    target > actor,
                    "{id} {locale:?}: target after actor: {rendered:?}"
                );
            } else if key != TimelineNoticeI18nKey::RoomNameSet
                && key != TimelineNoticeI18nKey::RoomNameChanged
            {
                assert!(
                    !rendered.contains("Bob"),
                    "{id} {locale:?}: unexpected target: {rendered:?}"
                );
            }

            match key {
                TimelineNoticeI18nKey::RoomNameSet => {
                    assert!(rendered.contains("Room B"), "{id} {locale:?}: {rendered:?}");
                    assert!(
                        !rendered.contains("Room A"),
                        "{id} {locale:?}: {rendered:?}"
                    );
                }
                TimelineNoticeI18nKey::RoomNameChanged => {
                    assert!(rendered.contains("Room A"), "{id} {locale:?}: {rendered:?}");
                    assert!(rendered.contains("Room B"), "{id} {locale:?}: {rendered:?}");
                }
                _ => {}
            }
        }
    }
}

#[test]
fn membership_lines_name_actor_and_member_in_every_language() {
    let membership = [
        (TimelineNoticeI18nKey::MemberJoined, false),
        (TimelineNoticeI18nKey::MemberLeft, false),
        (TimelineNoticeI18nKey::MemberInvitationRejected, false),
        (TimelineNoticeI18nKey::MemberKnocked, false),
        (TimelineNoticeI18nKey::MemberKnockRetracted, false),
        (TimelineNoticeI18nKey::MemberUpdated, false),
        (TimelineNoticeI18nKey::MemberChanged, false),
        (TimelineNoticeI18nKey::MemberInvited, true),
        (TimelineNoticeI18nKey::MemberInvitationRevoked, true),
        (TimelineNoticeI18nKey::MemberKnockAccepted, true),
        (TimelineNoticeI18nKey::MemberKnockDenied, true),
        (TimelineNoticeI18nKey::MemberKicked, true),
        (TimelineNoticeI18nKey::MemberKickedAndBanned, true),
        (TimelineNoticeI18nKey::MemberBanned, true),
        (TimelineNoticeI18nKey::MemberUnbanned, true),
    ];
    for (key, names_target) in membership {
        assert!(key.is_membership());
        for locale in LOCALES {
            let rendered = timeline_notice_text(locale, key, VALUES);
            let subject = if key.subject_is_value() {
                "Bob"
            } else {
                "Alice"
            };
            assert!(
                rendered.starts_with(subject),
                "{key:?} {locale:?}: {rendered:?}"
            );
            if key.subject_is_value() {
                assert!(
                    !rendered.contains("Alice"),
                    "{key:?} {locale:?}: {rendered:?}"
                );
            } else {
                assert_eq!(
                    rendered.contains("Bob"),
                    names_target,
                    "{key:?} {locale:?}: {rendered:?}"
                );
            }
        }
    }
}

#[test]
fn japanese_and_korean_actor_particles_follow_profile_lines() {
    assert_eq!(
        timeline_notice_text(CatalogLocale::Ja, TimelineNoticeI18nKey::RoomCreate, VALUES),
        "Aliceがルームを作成しました"
    );
    assert_eq!(
        timeline_notice_text(
            CatalogLocale::Ja,
            TimelineNoticeI18nKey::RoomUpgraded,
            VALUES
        ),
        "Aliceがこのルームを新しいルームに置き換えました"
    );
    assert_eq!(
        timeline_notice_text(
            CatalogLocale::Ja,
            TimelineNoticeI18nKey::RoomNameChangedGeneric,
            VALUES
        ),
        "Aliceがルーム名を変更しました"
    );
    assert_eq!(
        timeline_notice_text(
            CatalogLocale::Ja,
            TimelineNoticeI18nKey::MemberInvited,
            VALUES
        ),
        "AliceがBobを招待しました"
    );
    assert_eq!(
        timeline_notice_text(CatalogLocale::Ko, TimelineNoticeI18nKey::RoomCreate, VALUES),
        "Alice 님이 방을 만들었습니다"
    );
    assert_eq!(
        timeline_notice_text(
            CatalogLocale::Ko,
            TimelineNoticeI18nKey::MemberInvited,
            VALUES
        ),
        "Alice 님이 Bob 님을 초대했습니다"
    );
}

#[test]
fn membership_english_matches_the_issue_table() {
    let expected = [
        (TimelineNoticeI18nKey::MemberJoined, "Alice joined the room"),
        (TimelineNoticeI18nKey::MemberLeft, "Alice left the room"),
        (
            TimelineNoticeI18nKey::MemberInvitationRejected,
            "Alice rejected the invite",
        ),
        (TimelineNoticeI18nKey::MemberKnocked, "Alice knocked"),
        (
            TimelineNoticeI18nKey::MemberKnockRetracted,
            "Alice retracted their knock",
        ),
        (
            TimelineNoticeI18nKey::MemberUpdated,
            "Bob had a membership update",
        ),
        (
            TimelineNoticeI18nKey::MemberChanged,
            "Bob had a membership change",
        ),
        (TimelineNoticeI18nKey::MemberInvited, "Alice invited Bob"),
        (
            TimelineNoticeI18nKey::MemberInvitationRevoked,
            "Alice revoked Bob's invite",
        ),
        (
            TimelineNoticeI18nKey::MemberKnockAccepted,
            "Alice accepted Bob's request to join",
        ),
        (
            TimelineNoticeI18nKey::MemberKnockDenied,
            "Alice denied Bob's request to join",
        ),
        (
            TimelineNoticeI18nKey::MemberKicked,
            "Alice removed Bob from the room",
        ),
        (
            TimelineNoticeI18nKey::MemberKickedAndBanned,
            "Alice kicked and banned Bob from the room",
        ),
        (
            TimelineNoticeI18nKey::MemberBanned,
            "Alice banned Bob from the room",
        ),
        (TimelineNoticeI18nKey::MemberUnbanned, "Alice unbanned Bob"),
    ];
    for (key, sentence) in expected {
        assert_eq!(
            timeline_notice_text(CatalogLocale::En, key, VALUES),
            sentence,
            "{key:?}"
        );
    }
}
