use serde_json::json;

use super::*;

fn ns(list: &[&str]) -> Vec<String> {
    list.iter().map(|item| (*item).to_owned()).collect()
}

fn write(
    event_type: &str,
    key: &str,
    content: serde_json::Value,
    spaces: &[&str],
) -> Result<(), RoomStateRefusal> {
    check_write(event_type, key, &content, &ns(spaces))
}

#[test]
fn a_type_inside_an_allowed_namespace_may_be_written() {
    let obj = json!({"slots": 3});
    assert_eq!(
        write(
            "org.example.swarm.broker",
            "m1",
            obj.clone(),
            &["org.example.swarm.*"]
        ),
        Ok(())
    );
    assert_eq!(
        write(
            "org.example.swarm.queue.depth",
            "",
            obj.clone(),
            &["org.example.swarm.*"]
        ),
        Ok(())
    );
    // An exact type is a namespace of one.
    assert_eq!(
        write("org.example.swarm", "", obj.clone(), &["org.example.swarm"]),
        Ok(())
    );
    assert_eq!(
        write(
            "org.example.swarm.x",
            "",
            obj,
            &["org.example.other.*", "org.example.swarm.*"]
        ),
        Ok(())
    );
}

#[test]
fn a_type_outside_every_namespace_is_refused() {
    let obj = json!({});
    for event_type in [
        "org.example.swarm",
        "org.example.swarmx.y",
        "org.example.other.y",
        "com.evil.x",
    ] {
        assert_eq!(
            write(event_type, "", obj.clone(), &["org.example.swarm.*"]),
            Err(RoomStateRefusal::OutsideNamespace),
            "{event_type}"
        );
    }
    // No namespace at all is no grant.
    assert_eq!(
        write("org.example.swarm.x", "", obj, &[]),
        Err(RoomStateRefusal::OutsideNamespace)
    );
}

#[test]
fn the_matrix_namespaces_are_refused_even_when_the_owner_listed_them() {
    let obj = json!({});
    for event_type in [
        "m.room.member",
        "m.room.power_levels",
        "m.room.encryption",
        "m.room.join_rules",
        "m.space.child",
        "M.ROOM.MEMBER",
        "m",
        "org.matrix.msc3401.call.member",
        "im.vector.modular.widgets",
        "io.element.some",
    ] {
        // Whatever the owner's list says, a reserved type is refused first.
        for list in [&["m.*"][..], &["org.matrix.*"], &["org.example.*"], &[]] {
            assert_eq!(
                write(event_type, "", obj.clone(), list),
                Err(RoomStateRefusal::ReservedEventType),
                "{event_type} / {list:?}"
            );
        }
    }
}

#[test]
fn a_namespace_the_owner_cannot_safely_grant_is_not_valid() {
    for good in [
        "org.example.swarm.*",
        "org.example.swarm",
        "com.acme.broker-1.*",
        "org.example.*",
    ] {
        assert!(valid_namespace(good), "{good}");
    }
    for bad in [
        "",
        "*",
        ".*",
        "m.*",
        "m.room.member",
        "org.matrix.*",
        "im.vector.*",
        "io.element.*",
        "org",
        "org.*",
        "Org.Example.*",
        "org.example.**",
        "org.example.*.x",
        "org..example.*",
        "org.example.swarm.*.*",
        "org example.*",
        "org.example.swarm.",
        "M.ROOM.*",
    ] {
        assert!(!valid_namespace(bad), "{bad}");
    }
    assert!(!valid_namespace(&format!(
        "org.example.{}",
        "a".repeat(200)
    )));
}

#[test]
fn the_type_the_state_key_and_the_content_have_shape_limits() {
    let obj = json!({});
    let list = ["org.example.swarm.*"];
    assert_eq!(
        write("", "", obj.clone(), &list),
        Err(RoomStateRefusal::InvalidEventType)
    );
    assert_eq!(
        write("org.example.swarm.a b", "", obj.clone(), &list),
        Err(RoomStateRefusal::InvalidEventType)
    );
    assert_eq!(
        write("org.example.swarm.x", &"k".repeat(256), obj.clone(), &list),
        Err(RoomStateRefusal::InvalidStateKey)
    );
    assert_eq!(
        write("org.example.swarm.x", "bad\nkey", obj, &list),
        Err(RoomStateRefusal::InvalidStateKey)
    );
    assert_eq!(
        write("org.example.swarm.x", "", json!([1]), &list),
        Err(RoomStateRefusal::ContentNotObject)
    );
    assert_eq!(
        write(
            "org.example.swarm.x",
            "",
            json!({"v": "x".repeat(MAX_CONTENT_BYTES)}),
            &list
        ),
        Err(RoomStateRefusal::ContentTooLarge)
    );
}

#[test]
fn a_stored_event_is_projected_to_its_visible_fields() {
    let raw = r#"{"type":"org.example.swarm.broker","state_key":"m1","sender":"@a:x",
        "event_id":"$e","origin_server_ts":9,"content":{"slots":2},
        "unsigned":{"age":5},"room_id":"!r:x"}"#;
    let event = project_event(raw).expect("projected");
    assert_eq!(event.event_type, "org.example.swarm.broker");
    assert_eq!(event.state_key, "m1");
    assert_eq!(event.sender.as_deref(), Some("@a:x"));
    assert_eq!(event.event_id.as_deref(), Some("$e"));
    assert_eq!(event.origin_server_ts, Some(9));
    assert_eq!(event.content, json!({"slots": 2}));
    assert!(project_event("not json").is_none());
}
