//! Tests for the tool schemas and argument validation kept out of the
//! module body (the inline-module ceiling is 200 lines).

use super::*;

#[test]
fn definitions_are_unique_and_valid() {
    let tools = definitions();
    assert_eq!(tools.len(), 19);
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), tools.len());
    for tool in &tools {
        assert_eq!(tool.input_schema["type"], "object");
        assert!(tool.input_schema.get("properties").is_some());
    }
}

#[test]
fn account_scoped_tools_require_account_id() {
    for name in [
        "list_rooms",
        "list_spaces",
        "list_space_rooms",
        "search_messages",
        "wait_for_events",
        "read_room_messages",
        "read_recent_activity",
        "get_message",
        "react_to_message",
        "unreact_to_message",
        "edit_message",
        "delete_message",
        "send_thread_reply",
        "draft_message",
    ] {
        let tool = find(name).expect("tool");
        let required = tool.input_schema["required"].as_array().expect("required");
        assert!(required.iter().any(|value| value == "account_id"), "{name}");
    }
}

#[test]
fn space_tools_are_read_only_and_name_their_inputs() {
    let spaces = find("list_spaces").expect("list_spaces");
    assert!(spaces.read_only, "listing Spaces changes nothing");
    assert_eq!(spaces.input_schema["required"], json!(["account_id"]));
    assert_eq!(spaces.input_schema["additionalProperties"], false);
    assert!(
        spaces.description.contains("alias is always null"),
        "{}: an absent alias must be documented, not guessed",
        spaces.description
    );

    let space_rooms = find("list_space_rooms").expect("list_space_rooms");
    assert!(
        space_rooms.read_only,
        "listing a Space's children changes nothing"
    );
    assert_eq!(
        space_rooms.input_schema["required"],
        json!(["account_id", "space_id"])
    );
    assert_eq!(space_rooms.input_schema["additionalProperties"], false);
    assert_eq!(
        space_rooms.input_schema["properties"]["max_depth"]["maximum"],
        3
    );
    assert!(
        space_rooms.description.contains("not a Space"),
        "{}: an unknown space_id must be an error, not an empty list",
        space_rooms.description
    );
}

#[test]
fn list_rooms_names_the_spaces_a_room_belongs_to() {
    let rooms = find("list_rooms").expect("list_rooms");
    assert!(
        rooms.input_schema["properties"].get("space_id").is_some(),
        "list_rooms narrows to one Space"
    );
    assert!(
        rooms.description.contains("parent_space_ids"),
        "{}: the assistant must learn a room's Spaces from the call",
        rooms.description
    );
}

#[test]
fn validation_rejects_missing_and_unknown_arguments() {
    assert!(validate_arguments("list_accounts", &json!({})).is_ok());
    assert!(validate_arguments("search_messages", &json!({"account_id": "a"})).is_err());
    assert!(
        validate_arguments(
            "search_messages",
            &json!({"account_id": "a", "query": "x", "bogus": 1})
        )
        .is_err()
    );
    assert!(
        validate_arguments("search_messages", &json!({"account_id": "", "query": "x"})).is_err()
    );
    assert!(
        validate_arguments("search_messages", &json!({"account_id": "a", "query": "x"})).is_ok()
    );
}

/// #2485: an array declared as a string list must reject a non-string item,
/// even when other items are valid; silently dropping them would widen the
/// search to every room.
#[test]
fn array_arguments_reject_non_string_items() {
    for arguments in [
        json!({"account_id": "a", "query": "x", "room_ids": [123]}),
        json!({"account_id": "a", "query": "x", "room_ids": ["!room:example.invalid", 123]}),
        json!({"account_id": "a", "query": "x", "room_ids": "!room:example.invalid"}),
        json!({"account_id": "a", "query": "x", "room_ids": null}),
    ] {
        assert!(
            validate_arguments("search_messages", &arguments).is_err(),
            "{arguments}"
        );
    }
    assert!(
        validate_arguments(
            "search_messages",
            &json!({"account_id": "a", "query": "x", "room_ids": ["!room:example.invalid"]})
        )
        .is_ok()
    );
    assert!(
        validate_arguments(
            "read_recent_activity",
            &json!({"account_id": "a", "room_ids": ["!room:example.invalid", false]})
        )
        .is_err()
    );
    assert!(
        validate_arguments(
            "send_message",
            &json!({
                "account_id": "a", "room_id": "!room:example.invalid",
                "client_request_id": "synthetic-1",
                "attachments": ["/synthetic/file.txt"]
            })
        )
        .is_err()
    );
}

#[test]
fn wait_for_events_publishes_its_coverage_and_cursor_contract() {
    let tool = find("wait_for_events").expect("tool");
    for phrase in [
        "not a message log",
        "coalesce",
        "Invites are not reported",
        "only sets a baseline",
        "at most 500",
        "not removed when a room is read",
        "not that no message was posted",
        "resync_required",
        "read_room_messages",
    ] {
        assert!(tool.description.contains(phrase), "{phrase}");
    }
    let schema = tool.output_schema.expect("output schema");
    assert_eq!(
        schema["properties"]["coverage"]["enum"],
        json!(["sampled_room_changes"])
    );
    // Every tool is typed now (#2010): the read_recent_activity,
    // read_room_messages, wait_for_events, get_message, the five message
    // actions (#1628), draft_message (#1644), get_draft (#1809),
    // wait_for_mentions (#2110), and the seven that gained a schema here.
    let typed = definitions()
        .iter()
        .filter(|tool| tool.output_schema.is_some())
        .count();
    assert_eq!(typed, 19);
}

#[test]
fn send_message_describes_its_attachment_contract() {
    let tool = find("send_message").expect("tool");
    for phrase in [
        "absolute local file paths",
        "attachments permission",
        "caption",
        "homeserver_refused",
        "send_unanswered",
    ] {
        assert!(tool.description.contains(phrase), "{phrase}");
    }
    let path = &tool.input_schema["properties"]["attachments"]["items"]["properties"]["path"];
    assert!(
        path["description"]
            .as_str()
            .is_some_and(|text| text.starts_with("Absolute"))
    );
}

#[test]
fn read_only_flags_match_the_write_tools() {
    let writes: Vec<&str> = definitions()
        .iter()
        .filter(|tool| !tool.read_only)
        .map(|tool| tool.name)
        .collect();
    assert_eq!(
        writes,
        vec![
            "send_message",
            "react_to_message",
            "unreact_to_message",
            "edit_message",
            "delete_message",
            "send_thread_reply",
            "draft_message",
        ]
    );
}

#[test]
fn draft_message_never_sends_and_declares_its_permission_and_conflict() {
    let tool = find("draft_message").expect("draft_message");
    assert!(!tool.read_only, "a draft changes the user's composer");
    for phrase in [
        "Nothing is sent",
        "draft permission",
        "separate from send",
        "conflict",
        "does not switch",
    ] {
        assert!(tool.description.contains(phrase), "{phrase}");
    }
    let properties = tool.input_schema["properties"]
        .as_object()
        .expect("properties");
    assert!(properties.contains_key("thread_root_event_id"));
    // #1906: a reply target is staged with the draft; attachments stay out.
    assert!(properties.contains_key("reply_to_event_id"));
    assert!(!properties.contains_key("attachments"));
    assert!(!properties.contains_key("client_request_id"));
    // #1905: the replacement is opt-in and never the default.
    assert!(
        !tool.input_schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .any(|value| value == "replace")
    );
    for phrase in ["replace true", "never replaced", "user_edited"] {
        assert!(tool.description.contains(phrase), "{phrase}");
    }
    assert!(
        validate_arguments(
            "draft_message",
            &json!({"account_id": "a", "room_id": "!r", "body": "hi"})
        )
        .is_ok()
    );
    assert!(
        validate_arguments(
            "draft_message",
            &json!({"account_id": "a", "room_id": "!r", "body": "hi", "replace": true})
        )
        .is_ok()
    );
    assert!(
        validate_arguments(
            "draft_message",
            &json!({"account_id": "a", "room_id": "!r", "body": "hi", "replace": "yes"})
        )
        .is_err()
    );
    assert!(
        validate_arguments(
            "draft_message",
            &json!({"account_id": "a", "room_id": "!r", "body": "hi"})
        )
        .is_ok()
    );
    assert!(
        validate_arguments(
            "draft_message",
            &json!({"account_id": "a", "room_id": "!r", "body": "hi", "attachments": []})
        )
        .is_err()
    );
    assert!(
        validate_arguments(
            "draft_message",
            &json!({
                "account_id": "a",
                "room_id": "!r",
                "body": "hi",
                "reply_to_event_id": "$question"
            })
        )
        .is_ok()
    );
    let output = tool.output_schema.expect("typed output");
    assert_eq!(output["properties"]["status"]["const"], "staged");
    assert!(output["properties"].get("reply_to_event_id").is_some());
}

#[test]
fn message_action_tools_declare_their_permission_and_idempotency_contract() {
    let get_message = find("get_message").expect("get_message");
    assert!(get_message.read_only);
    let schema = get_message.output_schema.expect("typed output");
    for field in [
        "body",
        "content_available",
        "reactions",
        "relations_truncated",
        "edited",
        "thread_root_event_id",
        "reply_to_event_id",
    ] {
        assert!(schema["properties"].get(field).is_some(), "{field}");
    }
    for phrase in [
        "latest valid edit",
        "bounded relations page",
        "cannot decrypt",
    ] {
        assert!(get_message.description.contains(phrase), "{phrase}");
    }

    for name in [
        "react_to_message",
        "unreact_to_message",
        "edit_message",
        "delete_message",
    ] {
        let tool = find(name).expect(name);
        assert!(!tool.read_only, "{name}");
        assert!(tool.output_schema.is_some(), "{name}");
        assert!(
            tool.description.contains("message actions permission"),
            "{name}"
        );
        assert!(
            tool.input_schema["required"]
                .as_array()
                .expect("required")
                .iter()
                .any(|value| value == "account_id"),
            "{name}"
        );
    }
    for name in ["edit_message", "send_thread_reply"] {
        let tool = find(name).expect(name);
        assert!(
            tool.input_schema["required"]
                .as_array()
                .expect("required")
                .iter()
                .any(|value| value == "client_request_id"),
            "{name}"
        );
    }
    let reply = find("send_thread_reply").expect("thread reply");
    assert!(!reply.read_only);
    assert!(reply.description.contains("send permission"));
    assert!(reply.description.contains("does not post twice"));
    assert!(reply.description.contains("cannot be recalled"));
    assert!(
        reply.input_schema["properties"]
            .get("attachments")
            .is_none(),
        "thread replies do not accept attachments in v1"
    );
    // #1807: the thread is named by any of its events, and a message of that
    // thread can be quoted. The description has to say what a refusal means,
    // because a caller can only fix it from that answer.
    let properties = reply.input_schema["properties"]
        .as_object()
        .expect("properties");
    assert!(properties.contains_key("reply_to_event_id"));
    assert!(
        properties["reply_to_event_id"]["description"]
            .as_str()
            .expect("description")
            .contains("same thread"),
        "the quote target has to state its same-thread constraint"
    );
    assert!(
        reply.input_schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .all(|value| value != "reply_to_event_id"),
        "quoting stays optional"
    );
    for phrase in [
        "any message already in that thread",
        "not_in_thread",
        "nothing is sent",
    ] {
        assert!(reply.description.contains(phrase), "{phrase}");
    }
    // #1853: a reply in the room the app shows also opens that thread pane, and
    // the result names why it did not when it did not.
    assert!(reply.description.contains("also opens the thread pane"));
    assert!(reply.description.contains("not_opened"));
    assert_eq!(
        reply.output_schema.as_ref().expect("output schema")["properties"]["thread_pane"]["enum"],
        json!([
            "opened",
            "not_opened_other_room",
            "not_opened_background_account",
            "not_opened_session_changed"
        ]),
        "the result names every reason Core can leave the pane alone"
    );
    assert!(
        validate_arguments(
            "send_thread_reply",
            &json!({
                "account_id": "a", "room_id": "!r", "thread_root_event_id": "$root",
                "reply_to_event_id": "$reply", "body": "hi", "client_request_id": "uuid-1"
            })
        )
        .is_ok()
    );

    let edit = find("edit_message").expect("edit");
    assert!(edit.description.contains("media payload"));
    assert!(edit.description.contains("echoes client_request_id"));
    assert!(edit.description.contains("not_permitted"));
    let delete = find("delete_message").expect("delete");
    assert!(delete.description.contains("already_redacted"));
    let react = find("react_to_message").expect("react");
    assert!(react.description.contains("Set semantics"));
    assert_eq!(
        react.input_schema["properties"]["key"]["minLength"], 1,
        "reaction keys are never empty"
    );
}
#[test]
fn recent_activity_discovery_is_read_only_and_describes_bounded_history() {
    let tool = find("read_recent_activity").expect("Recent tool");
    assert!(tool.read_only);
    assert!(tool.description.contains("read"));
    assert!(tool.output_schema.is_some());
    assert_eq!(tool.input_schema["properties"]["limit"]["minimum"], 1);
    assert_eq!(tool.input_schema["properties"]["limit"]["maximum"], 100);
}

#[test]
fn get_draft_is_read_only_and_names_its_three_outcomes() {
    let tool = find("get_draft").expect("get_draft");
    assert!(tool.read_only, "reading a draft changes nothing");
    for phrase in [
        "without changing it",
        "draft permission",
        "sent and cleared are not told apart",
    ] {
        assert!(tool.description.contains(phrase), "{phrase}");
    }
    let output = tool.output_schema.as_ref().expect("output schema");
    assert_eq!(
        output["properties"]["status"]["enum"],
        json!(["assistant", "user_edited", "empty"])
    );
    assert_eq!(output["properties"]["body"]["type"], "string");
    assert!(tool.input_schema["properties"].get("body").is_none());
    assert!(
        tool.input_schema["properties"]
            .get("thread_root_event_id")
            .is_some()
    );
}

/// The output schema of `name`, or a failure naming the missing contract.
fn output_schema(name: &str) -> Value {
    find(name)
        .unwrap_or_else(|| panic!("{name} is not a tool"))
        .output_schema
        .unwrap_or_else(|| panic!("{name} declares no output schema (#2010)"))
}

/// Asserts a result object names exactly `expected` and describes every field.
fn declared_fields(schema: &Value, expected: &[&str], context: &str) {
    let properties = schema["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("{context}: no properties"));
    let mut actual: Vec<&str> = properties.keys().map(String::as_str).collect();
    let mut expected_sorted = expected.to_vec();
    actual.sort_unstable();
    expected_sorted.sort_unstable();
    assert_eq!(
        actual, expected_sorted,
        "{context}: the schema must name exactly the fields the host returns"
    );
    for (field, property) in properties {
        assert!(
            property["description"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{context}.{field} has no description"
        );
    }
}

/// Asserts the fields a result always carries.
fn declared_required(schema: &Value, expected: &[&str], context: &str) {
    let mut actual: Vec<&str> = schema["required"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut expected_sorted = expected.to_vec();
    actual.sort_unstable();
    expected_sorted.sort_unstable();
    assert_eq!(actual, expected_sorted, "{context}: wrong required fields");
}

/// #2010: every tool declares the shape of the result it already returns, so
/// an MCP client and `koushi <tool> --help` can name the fields before the
/// first call. The shapes match what `crates/koushi-mcp-host` puts on the wire.
#[test]
fn every_tool_declares_the_result_fields_it_returns() {
    for tool in definitions() {
        assert!(
            tool.output_schema.is_some(),
            "{}: no output schema, so no client can name its result (#2010)",
            tool.name
        );
    }

    let accounts = output_schema("list_accounts");
    declared_fields(&accounts, &["accounts"], "list_accounts");
    declared_required(&accounts, &["accounts"], "list_accounts");
    let account = &accounts["properties"]["accounts"]["items"];
    declared_fields(
        account,
        &[
            "account_id",
            "user_id",
            "homeserver",
            "display_name",
            "device_id",
            "device_display_name",
            "status",
            "consent",
            "permissions",
        ],
        "list_accounts.accounts[]",
    );
    declared_required(
        account,
        &["account_id", "status", "consent", "permissions"],
        "list_accounts.accounts[]",
    );
    declared_fields(
        &account["properties"]["permissions"],
        &["read", "send", "attachments", "message_actions", "draft"],
        "list_accounts.accounts[].permissions",
    );

    let rooms = output_schema("list_rooms");
    declared_fields(&rooms, &["rooms", "next_cursor"], "list_rooms");
    declared_required(&rooms, &["rooms", "next_cursor"], "list_rooms");
    let room = &rooms["properties"]["rooms"]["items"];
    declared_fields(
        room,
        &[
            "room_id",
            "name",
            "is_dm",
            "is_encrypted",
            "unread_messages",
            "unread_notifications",
            "unread_mentions",
            "thread_unread_messages",
            "thread_unread_mentions",
            "marked_unread",
            "parent_space_ids",
            "recency_stamp",
            "last_event",
        ],
        "list_rooms.rooms[]",
    );
    declared_fields(
        &room["properties"]["last_event"],
        &["event_id", "sender_id", "timestamp_ms", "preview"],
        "list_rooms.rooms[].last_event",
    );

    let spaces = output_schema("list_spaces");
    declared_fields(&spaces, &["spaces", "truncated"], "list_spaces");
    declared_required(&spaces, &["spaces", "truncated"], "list_spaces");
    declared_fields(
        &spaces["properties"]["spaces"]["items"],
        &[
            "space_id",
            "name",
            "raw_name",
            "alias",
            "child_count",
            "is_subspace",
            "parent_space_ids",
            "joined",
        ],
        "list_spaces.spaces[]",
    );

    let space_rooms = output_schema("list_space_rooms");
    declared_fields(
        &space_rooms,
        &["space_id", "children", "truncated"],
        "list_space_rooms",
    );
    declared_required(
        &space_rooms,
        &["space_id", "children", "truncated"],
        "list_space_rooms",
    );
    declared_fields(
        &space_rooms["properties"]["children"]["items"],
        &[
            "room_id",
            "name",
            "is_space",
            "joined",
            "suggested",
            "parent_space_ids",
            "depth",
        ],
        "list_space_rooms.children[]",
    );

    let search = output_schema("search_messages");
    declared_fields(&search, &["results", "total"], "search_messages");
    declared_required(&search, &["results", "total"], "search_messages");
    declared_fields(
        &search["properties"]["results"]["items"],
        &[
            "room_id",
            "room_name",
            "event_id",
            "snippet",
            "sender_id",
            "timestamp_ms",
        ],
        "search_messages.results[]",
    );

    let attachment = output_schema("get_attachment");
    declared_fields(
        &attachment,
        &["room_id", "event_id", "path", "mime_type", "size_bytes"],
        "get_attachment",
    );
    declared_required(
        &attachment,
        &["room_id", "event_id", "path", "mime_type", "size_bytes"],
        "get_attachment",
    );

    let send = output_schema("send_message");
    declared_fields(
        &send,
        &["room_id", "event_id", "transaction_id", "attachments"],
        "send_message",
    );
    // attachments is present only when files were sent; the three ids always are.
    declared_required(
        &send,
        &["room_id", "event_id", "transaction_id"],
        "send_message",
    );
    declared_fields(
        &send["properties"]["attachments"]["items"],
        &["event_id", "transaction_id"],
        "send_message.attachments[]",
    );
}

#[test]
fn declared_string_bounds_match_properties_and_descriptions() {
    for tool in definitions() {
        let properties = tool.input_schema["properties"]
            .as_object()
            .expect("properties");
        for bound in tool.string_bounds {
            let property = properties.get(bound.property).unwrap_or_else(|| {
                panic!(
                    "{}: string bound references unknown property {}",
                    tool.name, bound.property
                )
            });
            assert_eq!(
                property["type"], "string",
                "{}.{} must be a string property",
                tool.name, bound.property
            );
        }
    }

    for name in ["react_to_message", "unreact_to_message"] {
        let tool = find(name).expect(name);
        let bound = tool.string_bound("key").expect("reaction key bound");
        assert_eq!(bound.max_utf8_bytes, Some(MAX_REACTION_KEY_BYTES));
        assert!(bound.forbid_control_chars);
        let description = tool.input_schema["properties"]["key"]["description"]
            .as_str()
            .expect("key description");
        assert!(
            description.contains(&MAX_REACTION_KEY_BYTES.to_string()),
            "{name}: key description drifted from MAX_REACTION_KEY_BYTES"
        );
    }

    let draft = find("draft_message").expect("draft_message");
    let bound = draft.string_bound("body").expect("draft body bound");
    assert_eq!(bound.max_utf8_bytes, Some(MAX_DRAFT_BODY_BYTES));
    assert!(!bound.forbid_control_chars);
    assert!(
        draft
            .description
            .contains(&format!("{} KiB", MAX_DRAFT_BODY_BYTES / 1024)),
        "draft_message description drifted from MAX_DRAFT_BODY_BYTES"
    );
}

#[test]
fn string_bounds_check_utf8_bytes_and_control_characters() {
    let react = find("react_to_message").expect("react_to_message");
    let key_bound = react.string_bound("key").expect("key bound");
    assert!(key_bound.is_satisfied_by("👍"));
    assert!(key_bound.is_satisfied_by(&"a".repeat(MAX_REACTION_KEY_BYTES)));
    assert!(key_bound.is_satisfied_by(&"👍".repeat(MAX_REACTION_KEY_BYTES / 4)));
    assert!(!key_bound.is_satisfied_by(&"a".repeat(MAX_REACTION_KEY_BYTES + 1)));
    // 32 four-byte emoji + 1 ASCII byte = 33 chars, 129 UTF-8 bytes.
    assert!(!key_bound.is_satisfied_by(&format!("{}a", "👍".repeat(MAX_REACTION_KEY_BYTES / 4))));
    for bad in [
        "a\nb",
        "a\rb",
        "a\tb",
        "a\0b",
        "a\x1bb",
        "a\u{0085}b",
        "a\u{2028}b",
        "a\u{2029}b",
    ] {
        assert!(!key_bound.is_satisfied_by(bad), "{bad:?}");
    }

    let draft = find("draft_message").expect("draft_message");
    let body_bound = draft.string_bound("body").expect("body bound");
    assert!(body_bound.is_satisfied_by("line 1\nline 2\tindented"));
    assert!(body_bound.is_satisfied_by(&"x".repeat(MAX_DRAFT_BODY_BYTES)));
    assert!(body_bound.is_satisfied_by(&"👍".repeat(MAX_DRAFT_BODY_BYTES / 4)));
    assert!(!body_bound.is_satisfied_by(&"x".repeat(MAX_DRAFT_BODY_BYTES + 1)));
    // 5462 three-byte chars = 16386 UTF-8 bytes (> 16 KiB, even though chars < 16384).
    assert!(!body_bound.is_satisfied_by(&"あ".repeat(MAX_DRAFT_BODY_BYTES / 3 + 1)));
}
