use std::collections::BTreeMap;

use koushi_state::{
    AppAction, AppEffect, AppState, AvatarThumbnailState, ComposerFormattingOptions, ImagePack,
    ImagePackExportPayload, ImagePackImage, ImagePackImageInfo, ImagePackInfo, ImagePackScope,
    ImagePackUsage, ImagePacksFailureKind, ImagePacksLoadState, ImagePacksOperation,
    ImagePacksOperationState, ImagePacksState, SessionAuthenticationMethod, SessionInfo,
    SessionState, UiEvent, apply_add_image_to_pack, apply_remove_image_from_pack,
    apply_set_shortcode_in_pack, effective_image_usage, image_pack_to_export_payload,
    normalize_image_pack_export_payload, normalize_shortcode, reduce,
    resolve_composer_document_custom_emojis, resolve_composer_text_custom_emojis,
    resolve_custom_emoji_by_mxc, resolve_custom_emoji_shortcode, resolve_image_packs_view,
    resolve_reaction_key_for_send, validate_mxc_uri,
};

const USER_ID: &str = "@alice:example.invalid";
const ROOM_A: &str = "!room-a:example.invalid";
const ROOM_B: &str = "!room-b:example.invalid";
const MXC_ACCOUNT: &str = "mxc://example.invalid/account_party";
const MXC_ROOM_A: &str = "mxc://example.invalid/room_a_party";
const MXC_ROOM_B: &str = "mxc://example.invalid/room_b_wave";
const MXC_STICKER_ONLY: &str = "mxc://example.invalid/sticker_only";

fn ready_state() -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: USER_ID.to_owned(),
            device_id: "DEVICE1".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        }),
        ..AppState::default()
    }
}

fn sample_image(url: &str, body: &str, usage: Vec<ImagePackUsage>) -> ImagePackImage {
    ImagePackImage {
        url: url.to_owned(),
        body: Some(body.to_owned()),
        info: Some(ImagePackImageInfo {
            mimetype: Some("image/png".to_owned()),
            w: Some(128),
            h: Some(128),
            size: Some(2048),
        }),
        usage,
    }
}

fn sample_pack(
    scope: ImagePackScope,
    display_name: &str,
    usage: Vec<ImagePackUsage>,
    images: Vec<(&str, ImagePackImage)>,
) -> ImagePack {
    let mut map = BTreeMap::new();
    for (k, v) in images {
        map.insert(k.to_owned(), v);
    }
    ImagePack {
        scope,
        pack: ImagePackInfo {
            display_name: Some(display_name.to_owned()),
            avatar_url: None,
            attribution: None,
            usage,
        },
        images: map,
    }
}

#[test]
fn shortcode_and_mxc_validation_enforce_canonical_contracts() {
    assert_eq!(
        normalize_shortcode("party_blob"),
        Ok("party_blob".to_owned())
    );
    assert_eq!(
        normalize_shortcode("  :party-blob+1:  "),
        Ok("party-blob+1".to_owned())
    );
    assert_eq!(
        normalize_shortcode(""),
        Err(ImagePacksFailureKind::InvalidShortcode)
    );
    assert_eq!(
        normalize_shortcode("::"),
        Err(ImagePacksFailureKind::InvalidShortcode)
    );
    assert_eq!(
        normalize_shortcode("bad space"),
        Err(ImagePacksFailureKind::InvalidShortcode)
    );
    assert_eq!(
        normalize_shortcode("bad:colon"),
        Err(ImagePacksFailureKind::InvalidShortcode)
    );
    assert_eq!(
        normalize_shortcode(&"a".repeat(65)),
        Err(ImagePacksFailureKind::InvalidShortcode)
    );

    assert_eq!(validate_mxc_uri(MXC_ACCOUNT), Ok(MXC_ACCOUNT.to_owned()));
    assert_eq!(
        validate_mxc_uri("https://example.invalid/not-mxc"),
        Err(ImagePacksFailureKind::InvalidMxcUri)
    );
    assert_eq!(
        validate_mxc_uri("mxc://example.invalid/"),
        Err(ImagePacksFailureKind::InvalidMxcUri)
    );
    assert_eq!(
        validate_mxc_uri("mxc:///media"),
        Err(ImagePacksFailureKind::InvalidMxcUri)
    );
}

#[test]
fn pack_crud_and_import_export_round_trip() {
    let mut pack = sample_pack(
        ImagePackScope::Account,
        "Personal Pack",
        vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
        Vec::new(),
    );

    apply_add_image_to_pack(
        &mut pack,
        ":party_blob:",
        sample_image(
            MXC_ACCOUNT,
            "Party blob",
            vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
        ),
    )
    .expect("add image should succeed");
    assert!(pack.images.contains_key("party_blob"));

    // Rename shortcode preserves image payload and rejects collisions.
    apply_set_shortcode_in_pack(&mut pack, "party_blob", ":party_cat:")
        .expect("rename shortcode should succeed");
    assert!(!pack.images.contains_key("party_blob"));
    assert_eq!(pack.images["party_cat"].url, MXC_ACCOUNT);
    assert_eq!(
        apply_set_shortcode_in_pack(&mut pack, "missing", "new_name"),
        Err(ImagePacksFailureKind::ImageNotFound)
    );

    let export_payload = image_pack_to_export_payload(&pack);
    let json = serde_json::to_string_pretty(&export_payload).expect("export json");
    let imported: ImagePackExportPayload = normalize_image_pack_export_payload(
        serde_json::from_str(&json).expect("import json round-trip"),
    );
    assert_eq!(imported.pack.display_name.as_deref(), Some("Personal Pack"));
    assert_eq!(imported.images.len(), 1);
    assert_eq!(imported.images["party_cat"].url, MXC_ACCOUNT);

    apply_remove_image_from_pack(&mut pack, "party_cat").expect("remove image");
    assert!(pack.images.is_empty());
    assert_eq!(
        apply_remove_image_from_pack(&mut pack, "party_cat"),
        Err(ImagePacksFailureKind::ImageNotFound)
    );
}

#[test]
fn effective_usage_and_shortcode_resolution_follow_msc2545_precedence() {
    let mut state = ImagePacksState {
        account_pack: Some(sample_pack(
            ImagePackScope::Account,
            "User Emotes",
            vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
            vec![
                (
                    "party",
                    sample_image(MXC_ACCOUNT, "Account party", Vec::new()),
                ),
                (
                    "big_sticker",
                    sample_image(
                        MXC_STICKER_ONLY,
                        "Big sticker",
                        vec![ImagePackUsage::Sticker],
                    ),
                ),
            ],
        )),
        ..ImagePacksState::default()
    };
    state.room_packs.insert(
        ROOM_A.to_owned(),
        vec![sample_pack(
            ImagePackScope::Room {
                room_id: ROOM_A.to_owned(),
                state_key: String::new(),
            },
            "Room A Pack",
            vec![ImagePackUsage::Emoticon],
            vec![(
                "party",
                sample_image(MXC_ROOM_A, "Room A party", Vec::new()),
            )],
        )],
    );
    state.room_packs.insert(
        ROOM_B.to_owned(),
        vec![sample_pack(
            ImagePackScope::Room {
                room_id: ROOM_B.to_owned(),
                state_key: "waves".to_owned(),
            },
            "Room B Pack",
            vec![ImagePackUsage::Emoticon],
            vec![("wave", sample_image(MXC_ROOM_B, "Wave", Vec::new()))],
        )],
    );

    // Inheritance check: empty image usage inherits pack usage.
    let acct_pack = state.account_pack.as_ref().unwrap();
    assert_eq!(
        effective_image_usage(acct_pack, &acct_pack.images["party"]),
        vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker]
    );
    assert_eq!(
        effective_image_usage(acct_pack, &acct_pack.images["big_sticker"]),
        vec![ImagePackUsage::Sticker]
    );

    // Active room overrides account pack for `:party:`.
    let resolved_in_room_a =
        resolve_custom_emoji_shortcode(&state, Some(ROOM_A), ":party:").expect("resolve in room A");
    assert_eq!(resolved_in_room_a.url, MXC_ROOM_A);

    // In Room B, `:party:` falls back to account pack; `:wave:` resolves from Room B.
    let resolved_in_room_b =
        resolve_custom_emoji_shortcode(&state, Some(ROOM_B), "party").expect("resolve in room B");
    assert_eq!(resolved_in_room_b.url, MXC_ACCOUNT);
    let resolved_wave =
        resolve_custom_emoji_shortcode(&state, Some(ROOM_B), ":wave:").expect("resolve wave");
    assert_eq!(resolved_wave.url, MXC_ROOM_B);

    // Sticker-only image does not resolve as custom emoji.
    assert!(resolve_custom_emoji_shortcode(&state, Some(ROOM_A), "big_sticker").is_none());

    // Reverse lookup by MXC works for reactions/display.
    let by_mxc = resolve_custom_emoji_by_mxc(&state, Some(ROOM_A), MXC_ROOM_A).expect("by mxc");
    assert_eq!(by_mxc.shortcode, "party");

    // Reaction key resolution: `:party:` -> MXC, Unicode & unknown unchanged.
    assert_eq!(
        resolve_reaction_key_for_send(&state, Some(ROOM_A), ":party:"),
        MXC_ROOM_A
    );
    assert_eq!(
        resolve_reaction_key_for_send(&state, Some(ROOM_A), "👍"),
        "👍"
    );
    assert_eq!(
        resolve_reaction_key_for_send(&state, Some(ROOM_A), ":unknown:"),
        ":unknown:"
    );
}

#[test]
fn composer_shortcode_resolution_rewrites_text_and_skips_code_blocks() {
    let state = ImagePacksState {
        account_pack: Some(sample_pack(
            ImagePackScope::Account,
            "User Emotes",
            vec![ImagePackUsage::Emoticon],
            vec![("party", sample_image(MXC_ACCOUNT, "Party", Vec::new()))],
        )),
        ..ImagePacksState::default()
    };

    let (html, resolved) =
        resolve_composer_document_custom_emojis("Hello :party: and :unknown:", None, &state, None);
    let html = html.expect("should produce formatted HTML when shortcode resolves");
    assert!(html.contains("data-mx-emoticon"), "html={html}");
    assert!(html.contains(MXC_ACCOUNT), "html={html}");
    assert!(html.contains("alt=\":party:\""), "html={html}");
    assert!(html.contains(":unknown:"), "html={html}");
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].shortcode, "party");

    // Inline code and preformatted blocks must not be rewritten.
    let (code_html, code_resolved) = resolve_composer_document_custom_emojis(
        "`:party:` and :party:",
        Some("<code>:party:</code> and :party:".to_owned()),
        &state,
        None,
    );
    let code_html = code_html.expect("formatted html");
    assert!(
        code_html.starts_with("<code>:party:</code> and <img "),
        "code_html={code_html}"
    );
    assert_eq!(code_resolved.len(), 1);

    // Raw composer text resolution (used for live chips) runs the same Markdown
    // pipeline as the send path so `:party:` inside inline code is not advertised.
    let opts = ComposerFormattingOptions::default();
    assert!(
        resolve_composer_text_custom_emojis("`:party:`", opts, &state, None).is_empty(),
        "inline code shortcode must not produce a chip"
    );
    assert!(
        resolve_composer_text_custom_emojis("```\n:party:\n```", opts, &state, None).is_empty(),
        "fenced code block shortcode must not produce a chip"
    );
    let mixed = resolve_composer_text_custom_emojis("`:party:` and :party:", opts, &state, None);
    assert_eq!(mixed.len(), 1);
    assert_eq!(mixed[0].shortcode, "party");
    let bold = resolve_composer_text_custom_emojis("**:party:**", opts, &state, None);
    assert_eq!(bold.len(), 1);
    assert_eq!(bold[0].shortcode, "party");
    assert!(
        resolve_composer_text_custom_emojis("/me `:party:`", opts, &state, None).is_empty(),
        "/me inline code shortcode must not produce a chip"
    );
    assert_eq!(
        resolve_composer_text_custom_emojis("/me waves :party:", opts, &state, None).len(),
        1
    );
}

#[test]
fn reducer_enforces_session_guards_superseded_mutations_logout_and_redacted_debug() {
    let mut signed_out = AppState::default();
    let effects = reduce(
        &mut signed_out,
        AppAction::ImagePacksLoadRequested { request_id: 1 },
    );
    assert!(effects.is_empty());
    assert_eq!(signed_out.image_packs.load, ImagePacksLoadState::Idle);

    let mut state = ready_state();
    let effects = reduce(
        &mut state,
        AppAction::ImagePacksLoadRequested { request_id: 10 },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ImagePacksChanged)]
    );
    assert_eq!(
        state.image_packs.load,
        ImagePacksLoadState::Loading { request_id: 10 }
    );

    // Hydration ignored while explicit Load is in flight.
    let pack1 = sample_pack(
        ImagePackScope::Account,
        "Hydrated",
        vec![ImagePackUsage::Emoticon],
        Vec::new(),
    );
    assert!(
        reduce(
            &mut state,
            AppAction::ImagePacksHydrated {
                account_pack: Some(pack1.clone()),
                room_packs: BTreeMap::new(),
            }
        )
        .is_empty()
    );

    // Stale load ignored, matching load settles.
    assert!(
        reduce(
            &mut state,
            AppAction::ImagePacksLoaded {
                request_id: 9,
                account_pack: None,
                room_packs: BTreeMap::new(),
            }
        )
        .is_empty()
    );
    let effects = reduce(
        &mut state,
        AppAction::ImagePacksLoaded {
            request_id: 10,
            account_pack: Some(pack1.clone()),
            room_packs: BTreeMap::new(),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ImagePacksChanged)]
    );
    assert_eq!(state.image_packs.load, ImagePacksLoadState::Loaded);
    assert_eq!(state.image_packs.account_pack, Some(pack1));

    // Superseded mutation reconciles scope without clobbering newer Working op.
    reduce(
        &mut state,
        AppAction::ImagePackMutationRequested {
            request_id: 20,
            operation: ImagePacksOperation::AddImage,
        },
    );
    reduce(
        &mut state,
        AppAction::ImagePackMutationRequested {
            request_id: 21,
            operation: ImagePacksOperation::SetShortcode,
        },
    );
    let updated_pack = sample_pack(
        ImagePackScope::Account,
        "Updated",
        vec![ImagePackUsage::Emoticon],
        vec![("party", sample_image(MXC_ACCOUNT, "Party", Vec::new()))],
    );
    reduce(
        &mut state,
        AppAction::ImagePackMutationSucceeded {
            request_id: 20,
            operation: ImagePacksOperation::AddImage,
            scope: ImagePackScope::Account,
            pack: Some(updated_pack.clone()),
        },
    );
    assert_eq!(state.image_packs.account_pack, Some(updated_pack));
    assert_eq!(
        state.image_packs.operation,
        ImagePacksOperationState::Working {
            request_id: 21,
            operation: ImagePacksOperation::SetShortcode,
        }
    );

    // Thumbnail update tracks per-MXC state.
    reduce(
        &mut state,
        AppAction::ImagePackThumbnailUpdated {
            mxc_uri: MXC_ACCOUNT.to_owned(),
            thumbnail: AvatarThumbnailState::Ready {
                source_ref: "image-pack/0123456789abcdef".to_owned(),
                mime_type: Some("image/png".to_owned()),
                width: Some(128),
                height: Some(128),
            },
        },
    );
    assert!(state.image_packs.thumbnails.contains_key(MXC_ACCOUNT));

    // Debug output must be completely private-data-free.
    let debug = format!("{:?}", state.image_packs);
    assert!(!debug.contains(MXC_ACCOUNT), "debug leaked mxc: {debug}");
    assert!(
        !debug.contains("Updated"),
        "debug leaked display_name: {debug}"
    );
    assert!(!debug.contains("party"), "debug leaked shortcode: {debug}");

    // Logout resets image packs state.
    let effects = reduce(&mut state, AppAction::LogoutRequested);
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::ImagePacksChanged)));
    assert_eq!(state.image_packs, ImagePacksState::default());
}

#[test]
fn handle_loaded_merges_room_packs_without_wiping_other_rooms() {
    let mut state = ready_state();
    let room_a_pack = sample_pack(
        ImagePackScope::Room {
            room_id: ROOM_A.to_owned(),
            state_key: "a".to_owned(),
        },
        "Room A",
        vec![ImagePackUsage::Emoticon],
        vec![("party", sample_image(MXC_ROOM_A, "Room A", Vec::new()))],
    );
    let room_b_pack = sample_pack(
        ImagePackScope::Room {
            room_id: ROOM_B.to_owned(),
            state_key: "b".to_owned(),
        },
        "Room B",
        vec![ImagePackUsage::Emoticon],
        vec![("wave", sample_image(MXC_ROOM_B, "Room B", Vec::new()))],
    );

    reduce(
        &mut state,
        AppAction::ImagePackRoomUpdated {
            room_id: ROOM_A.to_owned(),
            packs: vec![room_a_pack.clone()],
        },
    );
    reduce(
        &mut state,
        AppAction::ImagePackRoomUpdated {
            room_id: ROOM_B.to_owned(),
            packs: vec![room_b_pack.clone()],
        },
    );

    // Room-scoped List refresh for Room B must not wipe Room A's loaded packs.
    reduce(
        &mut state,
        AppAction::ImagePacksLoadRequested { request_id: 30 },
    );
    let room_b_updated = sample_pack(
        ImagePackScope::Room {
            room_id: ROOM_B.to_owned(),
            state_key: "b".to_owned(),
        },
        "Room B Updated",
        vec![ImagePackUsage::Emoticon],
        vec![("wave", sample_image(MXC_ROOM_B, "Wave", Vec::new()))],
    );
    reduce(
        &mut state,
        AppAction::ImagePacksLoaded {
            request_id: 30,
            account_pack: None,
            room_packs: BTreeMap::from([(ROOM_B.to_owned(), vec![room_b_updated.clone()])]),
        },
    );
    assert_eq!(state.image_packs.load, ImagePacksLoadState::Loaded);
    assert_eq!(
        state.image_packs.room_packs.get(ROOM_A),
        Some(&vec![room_a_pack.clone()])
    );
    assert_eq!(
        state.image_packs.room_packs.get(ROOM_B),
        Some(&vec![room_b_updated])
    );

    // Explicitly refreshed room with empty packs removes only that room.
    reduce(
        &mut state,
        AppAction::ImagePacksLoadRequested { request_id: 31 },
    );
    reduce(
        &mut state,
        AppAction::ImagePacksLoaded {
            request_id: 31,
            account_pack: None,
            room_packs: BTreeMap::from([(ROOM_B.to_owned(), Vec::new())]),
        },
    );
    assert_eq!(
        state.image_packs.room_packs.get(ROOM_A),
        Some(&vec![room_a_pack])
    );
    assert!(!state.image_packs.room_packs.contains_key(ROOM_B));
}

#[test]
fn resolved_view_pins_empty_usage_as_emoticon_only_and_owns_precedence() {
    let shared_mxc = "mxc://example.invalid/shared-emoji";
    let other_room_mxc = "mxc://example.invalid/other-room-only";
    let state = ImagePacksState {
        account_pack: Some(sample_pack(
            ImagePackScope::Account,
            "Imported No-Usage Pack",
            // Empty pack usage + empty image usage: MSC2545 defaults to [Emoticon] only.
            Vec::new(),
            vec![
                ("bare_emoji", sample_image(shared_mxc, "", Vec::new())),
                (
                    "explicit_sticker",
                    sample_image(
                        MXC_STICKER_ONLY,
                        "Explicit sticker",
                        vec![ImagePackUsage::Sticker],
                    ),
                ),
            ],
        )),
        room_packs: BTreeMap::from([
            (
                ROOM_A.to_owned(),
                vec![sample_pack(
                    ImagePackScope::Room {
                        room_id: ROOM_A.to_owned(),
                        state_key: "room-a".to_owned(),
                    },
                    "Room A Pack",
                    Vec::new(),
                    vec![(
                        "room_a_shared",
                        sample_image(shared_mxc, "Room A", Vec::new()),
                    )],
                )],
            ),
            (
                ROOM_B.to_owned(),
                vec![sample_pack(
                    ImagePackScope::Room {
                        room_id: ROOM_B.to_owned(),
                        state_key: "room-b".to_owned(),
                    },
                    "Room B Pack",
                    Vec::new(),
                    vec![(
                        "room_b_only",
                        sample_image(other_room_mxc, "Room B", Vec::new()),
                    )],
                )],
            ),
        ]),
        ..ImagePacksState::default()
    };

    let view = resolve_image_packs_view(&state);

    // Empty-usage imported pack image appears in emoticon_sections with
    // effective_usage = [Emoticon], and MUST NOT appear in sticker_sections.
    assert_eq!(view.default.emoticon_sections.len(), 1);
    assert_eq!(view.default.emoticon_sections[0].items.len(), 1);
    assert_eq!(
        view.default.emoticon_sections[0].items[0].shortcode,
        "bare_emoji"
    );
    assert_eq!(
        view.default.emoticon_sections[0].items[0].body,
        "bare_emoji"
    );
    assert_eq!(
        view.default.emoticon_sections[0].items[0].effective_usage,
        vec![ImagePackUsage::Emoticon]
    );

    assert_eq!(view.default.sticker_sections.len(), 1);
    assert_eq!(view.default.sticker_sections[0].items.len(), 1);
    assert_eq!(
        view.default.sticker_sections[0].items[0].shortcode,
        "explicit_sticker"
    );

    // Room A picker sections put Room A pack before account pack, and Room A's
    // empty-usage pack is also emoticon-only (not in sticker_sections).
    let room_a = &view.by_room[ROOM_A];
    assert_eq!(room_a.emoticon_sections.len(), 2);
    assert_eq!(
        room_a.emoticon_sections[0].id,
        format!("room:{ROOM_A}:room-a")
    );
    assert_eq!(room_a.emoticon_sections[1].id, "account");
    assert_eq!(room_a.sticker_sections.len(), 1);
    assert_eq!(room_a.sticker_sections[0].id, "account");

    // MXC reverse-lookup follows Rust's room -> account -> other-room precedence.
    assert_eq!(room_a.mxc_lookup[shared_mxc].shortcode, "room_a_shared");
    assert_eq!(room_a.mxc_lookup[other_room_mxc].shortcode, "room_b_only");
    assert_eq!(view.default.mxc_lookup[shared_mxc].shortcode, "bare_emoji");
    assert_eq!(
        view.default.mxc_lookup[other_room_mxc].shortcode,
        "room_b_only"
    );

    // Resolved view Debug output must remain private-data-free.
    let debug = format!("{view:?}");
    assert!(!debug.contains(shared_mxc), "debug leaked mxc: {debug}");
    assert!(!debug.contains(ROOM_A), "debug leaked room_id: {debug}");
    assert!(
        !debug.contains("bare_emoji"),
        "debug leaked shortcode: {debug}"
    );
}

#[test]
fn failure_kind_and_resolved_custom_emoji_wire_contract_match_typescript() {
    use koushi_state::ResolvedCustomEmoji;

    let all_kinds = [
        (ImagePacksFailureKind::SessionRequired, "sessionRequired"),
        (ImagePacksFailureKind::InvalidRoomId, "invalidRoomId"),
        (ImagePacksFailureKind::InvalidShortcode, "invalidShortcode"),
        (ImagePacksFailureKind::InvalidMxcUri, "invalidMxcUri"),
        (
            ImagePacksFailureKind::InvalidImportJson,
            "invalidImportJson",
        ),
        (ImagePacksFailureKind::PackNotFound, "packNotFound"),
        (
            ImagePacksFailureKind::PackAlreadyExists,
            "packAlreadyExists",
        ),
        (ImagePacksFailureKind::ImageNotFound, "imageNotFound"),
        (
            ImagePacksFailureKind::ShortcodeAlreadyExists,
            "shortcodeAlreadyExists",
        ),
        (ImagePacksFailureKind::InvalidImage, "invalidImage"),
        (ImagePacksFailureKind::Forbidden, "forbidden"),
        (ImagePacksFailureKind::Network, "network"),
        (ImagePacksFailureKind::Server, "server"),
        (ImagePacksFailureKind::Sdk, "sdk"),
    ];
    for (kind, expected_wire) in all_kinds {
        let serialized = serde_json::to_value(kind).expect("serialize failure kind");
        assert_eq!(serialized, serde_json::json!(expected_wire));
    }

    let resolved = ResolvedCustomEmoji {
        shortcode: "wave".to_owned(),
        url: MXC_ACCOUNT.to_owned(),
        body: "Wave".to_owned(),
        info: None,
        pack_scope: ImagePackScope::Account,
    };
    let json = serde_json::to_value(&resolved).expect("serialize ResolvedCustomEmoji");
    assert_eq!(
        json,
        serde_json::json!({
            "shortcode": "wave",
            "url": MXC_ACCOUNT,
            "body": "Wave",
            "pack_scope": { "kind": "account" }
        })
    );
    assert!(
        json.get("scope").is_none(),
        "wire field must be pack_scope, not scope"
    );
}
