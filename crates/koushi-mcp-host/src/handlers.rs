//! Tool handlers. Every handler returns a JSON value; the caller wraps it in an
//! MCP tool result.
//!
//! Every account-scoped tool first resolves the account to a live runtime, then
//! asks the consent broker for the permission it needs. The broker re-reads
//! `mcp/connections.json` on every call, so a revocation applies at once, and
//! asks the user in Koushi when the permission is missing.

use serde_json::{Value, json};
use std::sync::Arc;

use crate::BridgeAccounts;
use crate::consent::{ClientIdentity, ConsentContext, GrantSubject};
use crate::server::Shared;

use koushi_mcp::wire::{ErrorCode, WireError};
use koushi_protocol::command::{CoreCommand, TimelineCommand};
use koushi_protocol::event::{CoreEvent, TimelineEvent};
use koushi_protocol::ids::TimelineKey;
use koushi_state::{ComposerDocument, ComposerTarget, SessionInfo, SessionState};

use super::events;
use super::grants::Need;
use super::spaces;

/// Every tool the dispatcher serves. The profile isolation tests are generated
/// from this list. A test keeps it equal to the list the launcher advertises,
/// and the dispatcher serves only names in it, so a new tool cannot ship
/// without its row.
pub(crate) const TOOLS: &[&str] = &[
    "list_accounts",
    "list_rooms",
    "list_spaces",
    "list_space_rooms",
    "search_messages",
    "send_message",
    "wait_for_events",
    "wait_for_mentions",
    "read_recent_activity",
    "get_attachment",
    "read_room_messages",
    "get_message",
    "react_to_message",
    "unreact_to_message",
    "edit_message",
    "delete_message",
    "send_thread_reply",
    "draft_message",
    "get_draft",
    "get_room_state",
    "list_room_state",
    "set_room_state",
];

/// What a profiled connection may do at all, checked before any tool runs and
/// before any authorization: the profile still exists, the call names no
/// account but its own, and the bound account is still an agent account.
///
/// `account_id` stays a required argument of every tool; a profile never
/// defaults it. An omitted or malformed value falls through to the tool's own
/// "account_id is required" failure. The foreign-account failure is one
/// error, with no data and no difference between an account that exists and
/// one that does not.
fn admit_profile(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<(), WireError> {
    let Some(bound) = client.bound_account() else {
        return Ok(());
    };
    if let Some(named) = arguments
        .get("account_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        && named != bound
    {
        return Err(crate::consent::profile_account());
    }
    let GrantSubject::Profile(id) = client.subject() else {
        return Ok(());
    };
    match crate::profiles::lookup_checked(shared.broker.data_dir(), id) {
        crate::profiles::Lookup::Found(_) => {}
        crate::profiles::Lookup::Gone => return Err(crate::consent::profile_revoked()),
        crate::profiles::Lookup::Unusable => {
            return Err(crate::consent::profile_store_unusable());
        }
    }
    // An account this host does not expose answers `account_unavailable` from
    // the tool itself, as for any client.
    if let Some(account) = shared
        .accounts
        .accounts()
        .into_iter()
        .find(|account| account.id == bound)
        && !account.connection.snapshot().is_agent_account()
    {
        return Err(WireError::with_reason(
            ErrorCode::NotPermitted,
            "not_agent_account",
            "the account this profile is bound to is no longer an agent account",
        ));
    }
    Ok(())
}

/// The read-only `allowed_rooms` call (#2157): where this connection may write
/// and why a send failed. An unprofiled connection has no such restriction.
pub(crate) fn allowed_rooms(shared: &Shared, client: &ClientIdentity) -> Result<Value, WireError> {
    let GrantSubject::Profile(id) = client.subject() else {
        return Ok(
            json!({"restricted": false, "owner": {"rooms": [], "spaces": []}, "narrowing": null}),
        );
    };
    let Some(profile) = crate::profiles::lookup(shared.broker.data_dir(), id) else {
        return Err(crate::consent::profile_revoked());
    };
    let narrowing = shared.broker.active_narrowing(id);
    let mut view = crate::allowed_rooms::AllowedRoomsView::new(
        &profile.allowed_rooms,
        narrowing.as_ref(),
        std::time::Instant::now(),
    )
    .to_json();
    // A delegate row's dispatcher-chosen rooms bind reads as well as writes
    // (D16), so the agent is told, and `restricted` is true even when the
    // owner's own list is empty.
    if let (Some(delegate), Some(object)) = (profile.delegate_gate(), view.as_object_mut()) {
        object.insert("delegate".to_owned(), delegate.to_json());
        object.insert("restricted".to_owned(), Value::Bool(true));
        object.insert("applies_to_reads".to_owned(), Value::Bool(true));
    }
    Ok(view)
}

/// Refuses a write in a room the profile may not write in (#2157), before any
/// approval is raised and before anything is sent. Reads never call this.
/// Unprofiled connections have no allowed rooms and pass.
fn ensure_room_allowed(
    shared: &Shared,
    client: &ClientIdentity,
    account_id: &str,
    room_id: &str,
) -> Result<(), WireError> {
    let GrantSubject::Profile(id) = client.subject() else {
        return Ok(());
    };
    let Some(profile) = crate::profiles::lookup(shared.broker.data_dir(), id) else {
        return Err(crate::consent::profile_revoked());
    };
    let narrowing = shared.broker.active_narrowing(id);
    // A delegate row is restricted by its own list even when the owner's list
    // is empty: the early return must test it too, or that row would be open.
    let delegate = profile.delegate_gate();
    if profile.allowed_rooms.is_empty() && delegate.is_none() && narrowing.is_none() {
        return Ok(());
    }
    let spaces = account_connection(&shared.accounts, account_id)?
        .snapshot()
        .spaces
        .clone();
    crate::allowed_rooms::verdict(
        &profile.allowed_rooms,
        delegate.as_ref(),
        narrowing.as_ref().map(|narrowing| &narrowing.rooms),
        room_id,
        &spaces,
    )
    .map_err(crate::allowed_rooms::refusal_error)
}

/// The room read gate (owner-surface design, D16): for a profile the owner
/// surface created, the rooms its reads may touch are `owner ∩ delegate`.
/// Owner-created profiles and unprofiled clients keep reading every joined room.
struct ReadGate {
    owner: crate::allowed_rooms::AllowedRooms,
    delegate: crate::allowed_rooms::AllowedRooms,
    spaces: Vec<koushi_state::SpaceSummary>,
}

impl ReadGate {
    fn permits(&self, room_id: &str) -> bool {
        crate::allowed_rooms::verdict(
            &self.owner,
            Some(&self.delegate),
            None,
            room_id,
            &self.spaces,
        )
        .is_ok()
    }

    fn refusal() -> WireError {
        crate::allowed_rooms::refusal_error(crate::allowed_rooms::Refusal::Delegate)
    }
}

/// The gate for this connection, or `None` when it has none.
fn read_gate(
    shared: &Shared,
    client: &ClientIdentity,
    account_id: &str,
) -> Result<Option<ReadGate>, WireError> {
    let GrantSubject::Profile(id) = client.subject() else {
        return Ok(None);
    };
    let Some(profile) = crate::profiles::lookup(shared.broker.data_dir(), id) else {
        return Err(crate::consent::profile_revoked());
    };
    let Some(delegate) = profile.delegate_gate() else {
        return Ok(None);
    };
    let spaces = account_connection(&shared.accounts, account_id)?
        .snapshot()
        .spaces
        .clone();
    Ok(Some(ReadGate {
        owner: profile.allowed_rooms.clone(),
        delegate,
        spaces,
    }))
}

/// Refuses a read of a room outside the delegate gate, before anything is read.
fn ensure_room_readable(
    shared: &Shared,
    client: &ClientIdentity,
    account_id: &str,
    room_id: &str,
) -> Result<(), WireError> {
    match read_gate(shared, client, account_id)? {
        Some(gate) if !gate.permits(room_id) => Err(ReadGate::refusal()),
        _ => Ok(()),
    }
}

/// One `tools/call` request.
pub(crate) async fn dispatch_tool_call(
    shared: &Shared,
    client: &ClientIdentity,
    params: Value,
) -> Result<Value, WireError> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "tools/call requires a tool name",
        ));
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if let Err(error) = admit_profile(shared, client, &arguments) {
        return Ok(tool_result(Err(error)));
    }

    let result = match name {
        // The table is the gate: an arm that is not listed in `TOOLS` is never
        // reached, so no tool can be served without its isolation test row.
        other if !TOOLS.contains(&other) => Err(WireError::new(
            ErrorCode::Unsupported,
            format!("unknown tool: {other}"),
        )),
        "list_accounts" => list_accounts(shared, client),
        "list_rooms" => list_rooms(shared, client, &arguments).await,
        "list_spaces" => list_spaces(shared, client, &arguments).await,
        "list_space_rooms" => list_space_rooms(shared, client, &arguments).await,
        "search_messages" => search_messages(shared, client, &arguments).await,
        "send_message" => send_message(shared, client, &arguments).await,
        "wait_for_events" => wait_for_events(shared, client, &arguments).await,
        "wait_for_mentions" => wait_for_mentions(shared, client, &arguments).await,
        "read_recent_activity" => read_recent_activity(shared, client, &arguments).await,
        "get_attachment" => get_attachment(shared, client, &arguments).await,
        "read_room_messages" => read_room_messages(shared, client, &arguments).await,
        "get_message" => get_message(shared, client, &arguments).await,
        "react_to_message" => react_to_message(shared, client, &arguments).await,
        "unreact_to_message" => unreact_to_message(shared, client, &arguments).await,
        "edit_message" => edit_message(shared, client, &arguments).await,
        "delete_message" => delete_message(shared, client, &arguments).await,
        "send_thread_reply" => send_thread_reply(shared, client, &arguments).await,
        "draft_message" => draft_message(shared, client, &arguments).await,
        "get_draft" => get_draft(shared, client, &arguments).await,
        "get_room_state" => get_room_state(shared, client, &arguments).await,
        "list_room_state" => list_room_state(shared, client, &arguments).await,
        "set_room_state" => set_room_state(shared, client, &arguments).await,
        other => Err(WireError::new(
            ErrorCode::Unsupported,
            format!("unknown tool: {other}"),
        )),
    };

    Ok(tool_result(result))
}

/// An MCP tool result. The text content keeps compatibility with clients that
/// read only text; `structuredContent` carries the same object, or the typed
/// error (`code`, optional stable `reason`, `message`), so a client can tell a
/// quiet result from a failure without parsing prose (#1551).
pub(crate) fn tool_result(result: Result<Value, WireError>) -> Value {
    match result {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
            "isError": false
        }),
        Err(error) => {
            let mut detail = json!({
                "code": error.code.as_str(),
                "message": error.message,
            });
            if let Some(reason) = &error.reason {
                detail["reason"] = json!(reason);
            }
            let text = format!("{}: {}", error.code.as_str(), error.message);
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": { "error": detail },
                "isError": true
            })
        }
    }
}

/// Every account is listed so a first-time client can ask for access. The
/// account id itself embeds the Matrix user ID (the canon states this
/// disclosure); display fields appear only once the client holds some
/// permission for the account.
/// `permissions` says which; a missing one is asked for in Koushi on first use.
fn list_accounts(shared: &Shared, client: &ClientIdentity) -> Result<Value, WireError> {
    let mut listed = Vec::new();
    for account in shared.accounts.accounts() {
        // A profile sees exactly its bound account and no other id.
        if client
            .bound_account()
            .is_some_and(|bound| bound != account.id)
        {
            continue;
        }
        let snapshot = account.connection.snapshot();
        let (status, session) = session_status(&snapshot.session);
        let grant = shared.broker.permissions(client.subject(), &account.id);
        let permissions = json!({
            "read": grant.read,
            "send": grant.send,
            "attachments": grant.attachments,
            "message_actions": grant.message_actions,
            "draft": grant.draft,
        });
        if grant.any() {
            let user_id = session.map(|info| info.user_id.clone());
            let homeserver = session
                .map(|info| info.homeserver.clone())
                .or_else(|| account.homeserver.clone());
            listed.push(json!({
                "account_id": account.id,
                "user_id": user_id,
                "homeserver": homeserver,
                "display_name": session.map(display_name_from_user_id),
                "status": status,
                "consent": "granted",
                "permissions": permissions,
            }));
        } else {
            listed.push(json!({
                "account_id": account.id,
                "status": status,
                "consent": "required",
                "permissions": permissions,
            }));
        }
    }
    Ok(json!({ "accounts": listed }))
}

/// Resolves the account, then checks or asks for `need`. An unknown account
/// fails before any approval is shown.
pub(crate) async fn authorize(
    shared: &Shared,
    client: &ClientIdentity,
    account_id: &str,
    need: Need,
    context: ConsentContext,
) -> Result<koushi_core::CoreConnection, WireError> {
    let connection = account_connection(&shared.accounts, account_id)?;
    shared
        .broker
        .authorize(client, account_id, need, context)
        .await?;
    // The account can be signed out or locked while the approval waited.
    ready_account_key(&connection.snapshot().session)?;
    Ok(connection)
}

fn session_status(session: &SessionState) -> (&'static str, Option<&SessionInfo>) {
    match session {
        SessionState::Ready(info) => ("ready", Some(info)),
        SessionState::Locked(info) => ("locked", Some(info)),
        SessionState::AwaitingVerification { info, .. } => ("verification_pending", Some(info)),
        SessionState::Provisional { info, .. } => ("provisional", Some(info)),
        SessionState::SignedOut => ("signed_out", None),
        _ => ("unavailable", None),
    }
}

fn display_name_from_user_id(info: &SessionInfo) -> String {
    info.user_id
        .strip_prefix('@')
        .and_then(|rest| rest.split(':').next())
        .unwrap_or(&info.user_id)
        .to_owned()
}

async fn list_rooms(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let offset = arguments
        .get("cursor")
        .and_then(Value::as_str)
        .and_then(|cursor| cursor.parse::<usize>().ok())
        .unwrap_or(0);

    let unread_only = arguments
        .get("unread_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let in_space = arguments
        .get("space_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|space_id| !space_id.is_empty());

    let snapshot = connection.snapshot();
    // The rooms of this very snapshot: a sign-out or lock while the approval
    // waited must not read as an account with no rooms (#1580).
    ready_account_key(&snapshot.session)?;
    // D16 (#2191): a delegate profile lists only rooms its gate admits.
    let gate = read_gate(shared, client, &account_id)?;
    let mut rooms: Vec<Value> = snapshot
        .rooms
        .iter()
        .filter(|room| {
            gate.as_ref().is_none_or(|gate| gate.permits(&room.room_id))
                && (!unread_only
                    || room.unread_count > 0
                    || room.notification_count > 0
                    || room.highlight_count > 0
                    || room.thread_unread_count > 0
                    || room.marked_unread)
                && in_space.is_none_or(|space_id| {
                    room.parent_space_ids
                        .iter()
                        .any(|parent| parent == space_id)
                })
        })
        .map(|room| {
            json!({
                "room_id": room.room_id,
                "name": room.display_label,
                "is_dm": room.is_dm,
                "is_encrypted": room.is_encrypted,
                "unread_messages": room.unread_count,
                "unread_notifications": room.notification_count,
                "unread_mentions": room.highlight_count,
                "thread_unread_messages": room.thread_unread_count,
                "thread_unread_mentions": room.thread_highlight_count,
                "marked_unread": room.marked_unread,
                "parent_space_ids": room.parent_space_ids,
                "recency_stamp": room.recency_stamp,
                "last_event": room.latest_event.as_ref().map(|event| json!({
                    "event_id": event.event_id,
                    "sender_id": event.sender_id,
                    "timestamp_ms": event.timestamp_ms,
                    "preview": event.preview,
                })),
            })
        })
        .collect();

    let total = rooms.len();
    let page: Vec<Value> = rooms.drain(..).skip(offset).take(limit).collect();
    let next = offset + page.len();
    Ok(json!({
        "rooms": page,
        "next_cursor": (next < total).then(|| next.to_string()),
    }))
}

async fn list_spaces(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let snapshot = connection.snapshot();
    ready_account_key(&snapshot.session)?;
    Ok(spaces::list_spaces(&snapshot.spaces))
}

async fn list_space_rooms(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let space_id = arguments
        .get("space_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|space_id| !space_id.is_empty())
        .ok_or_else(|| {
            WireError::new(
                ErrorCode::Unsupported,
                "space_id must be a non-empty Space id",
            )
        })?
        .to_owned();
    let max_depth = arguments
        .get("max_depth")
        .and_then(Value::as_u64)
        .unwrap_or(1) as usize;
    let snapshot = connection.snapshot();
    ready_account_key(&snapshot.session)?;
    spaces::space_rooms(
        &snapshot.spaces,
        &snapshot.rooms,
        &snapshot.space_children,
        &space_id,
        max_depth,
    )
    .ok_or_else(|| {
        WireError::new(
            ErrorCode::RoomNotFound,
            format!("{space_id} is not a Space this account can see"),
        )
    })
}

fn direct_search_failure(failure: koushi_core::search::DirectSearchFailure) -> WireError {
    use koushi_core::search::DirectSearchFailure as Failure;
    let (code, message) = match failure {
        Failure::AccountInactive => (ErrorCode::AccountUnavailable, "account is not signed in"),
        Failure::Capacity => (
            ErrorCode::Busy,
            "too many concurrent searches for this account",
        ),
        Failure::ForbiddenRoom => (ErrorCode::RoomNotFound, "a requested room is not joined"),
        Failure::Search(koushi_protocol::failure::SearchFailureKind::IndexUnavailable) => {
            (ErrorCode::Internal, "the search index is unavailable")
        }
        Failure::Search(_) => (ErrorCode::Internal, "search failed"),
    };
    WireError::new(code, message)
}

async fn search_messages(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectSearch,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "query is required"))?
            .trim()
            .to_owned();
        if query.is_empty() {
            return Err(WireError::new(ErrorCode::Unsupported, "query is empty"));
        }
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 100) as usize;
        let room_ids: Vec<String> = arguments
            .get("room_ids")
            .and_then(Value::as_array)
            .map(|rooms| {
                rooms
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        // D16: a delegate profile searches only the rooms its gate admits. A
        // search with no room list means "every joined room", so the gate
        // replaces it with the admitted ones; a named room outside is refused.
        let room_ids = match read_gate(shared, client, &account_id)? {
            None => room_ids,
            Some(gate) if room_ids.is_empty() => {
                let admitted: Vec<String> = connection
                    .snapshot()
                    .rooms
                    .iter()
                    .filter(|room| gate.permits(&room.room_id))
                    .map(|room| room.room_id.clone())
                    .collect();
                if admitted.is_empty() {
                    return Ok(json!({ "results": [], "total": 0 }));
                }
                admitted
            }
            Some(gate) => {
                if room_ids.iter().any(|room| !gate.permits(room)) {
                    return Err(ReadGate::refusal());
                }
                room_ids
            }
        };

        let room_names: std::collections::HashMap<String, String> = connection
            .snapshot()
            .rooms
            .iter()
            .map(|room| (room.room_id.clone(), room.display_label.clone()))
            .collect();

        let results = connection
            .direct_search(query, room_ids)
            .await
            .map_err(direct_search_failure)?;
        // The account can be signed out or locked while the search ran.
        ready_account_key(&connection.snapshot().session)?;

        let total = results.len();
        let items: Vec<Value> = results
            .into_iter()
            .take(limit)
            .map(|item| {
                let room_name = room_names
                    .get(&item.room_id)
                    .cloned()
                    .unwrap_or_else(|| item.room_id.clone());
                json!({
                    "room_id": item.room_id,
                    "room_name": room_name,
                    "event_id": item.event_id,
                    "snippet": item.snippet,
                    "sender_id": item.sender_id,
                    "timestamp_ms": item.timestamp_ms,
                })
            })
            .collect();
        Ok(json!({ "results": items, "total": total }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// Reads one page of a room's recent messages for the agent (#1530).
///
/// Koushi reads it from the account session, so a room nobody opened still
/// answers and the GUI's open room, scroll position, and pagination stay put.
async fn read_room_messages(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectRead,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        let room_id = arguments
            .get("room_id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "room_id is required"))?
            .to_owned();
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 100) as u32;
        let from = arguments
            .get("from")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned);

        ensure_room_readable(shared, client, &account_id, &room_id)?;
        let page = connection
            .read_room_messages(room_id.clone(), limit, from)
            .await
            .map_err(room_messages_failure)?;
        // The account can be signed out or locked while the read ran.
        ready_account_key(&connection.snapshot().session)?;
        let messages: Vec<Value> = page
            .messages
            .into_iter()
            .map(|message| {
                json!({
                    "event_id": message.event_id,
                    "sender_id": message.sender_id,
                    "timestamp_ms": message.timestamp_ms,
                    "body": message.body,
                    "content_available": message.content_available,
                    "kind": message.kind,
                    "is_encrypted": message.is_encrypted,
                    "is_redacted": message.is_redacted,
                })
            })
            .collect();
        Ok(json!({
            "room_id": room_id,
            "messages": messages,
            "next": page.next,
        }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// The documented refusal while Secure Backup has not admitted sends (#2165).
/// Every room-writing tool answers it, so an assistant can tell a temporary
/// lock from a fault.
fn send_not_admitted() -> WireError {
    WireError::with_reason(
        ErrorCode::NotPermitted,
        "send_not_admitted",
        "sending is unavailable until Secure Backup is ready",
    )
}

/// Maps a failed `send_message` command to the closed MCP error vocabulary
/// (#2165, #2194). The admission lock and a homeserver refusal are told apart; every other failure keeps
/// one readable sentence, and no `Debug` rendering of an internal type may
/// reach `message`.
fn send_failure(failure: koushi_core::CoreFailure) -> WireError {
    use koushi_core::{CoreFailure, TimelineFailureKind};
    match failure {
        CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::SecureBackupRequired,
        } => send_not_admitted(),
        // #2194: the homeserver refused the event (HTTP 403 `M_FORBIDDEN`,
        // e.g. the room's power levels forbid this account from posting).
        // Retrying cannot help, so it is a refusal, not a fault.
        CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::Forbidden,
        } => WireError::with_reason(
            ErrorCode::NotPermitted,
            "homeserver_refused",
            "the homeserver refused the message (HTTP 403 M_FORBIDDEN); this account may not post in the room",
        ),
        _ => WireError::new(ErrorCode::Internal, "the message could not be sent"),
    }
}

/// Maps one direct message failure to the closed MCP error vocabulary (#1628).
fn direct_message_failure(failure: koushi_core::DirectMessageFailure) -> WireError {
    use koushi_core::DirectMessageFailure as Failure;
    match failure {
        Failure::AccountInactive => {
            WireError::new(ErrorCode::AccountUnavailable, "account is not signed in")
        }
        Failure::SendNotAdmitted => send_not_admitted(),
        Failure::RoomNotFound => WireError::new(ErrorCode::RoomNotFound, "the room is not joined"),
        Failure::EventNotFound => {
            WireError::new(ErrorCode::EventNotFound, "the event is not in this room")
        }
        Failure::NotAuthor => WireError::with_reason(
            ErrorCode::NotPermitted,
            "not_author",
            "only the message's own sender can change it",
        ),
        Failure::NotAMessage => WireError::with_reason(
            ErrorCode::Unsupported,
            "not_a_message",
            "the event is not a message",
        ),
        Failure::Redacted => WireError::with_reason(
            ErrorCode::Unsupported,
            "redacted",
            "the message was already deleted",
        ),
        Failure::NotThreadRoot => WireError::with_reason(
            ErrorCode::Unsupported,
            "not_thread_root",
            "the event is a thread reply, not a thread root",
        ),
        Failure::NotInThread {
            thread_root_event_id: Some(root),
        } => WireError::with_reason(
            ErrorCode::Unsupported,
            "not_in_thread",
            format!(
                "reply_to_event_id belongs to thread {root}, not to the thread in thread_root_event_id; retry with thread_root_event_id={root}"
            ),
        ),
        Failure::NotInThread {
            thread_root_event_id: None,
        } => WireError::with_reason(
            ErrorCode::Unsupported,
            "not_in_thread",
            "reply_to_event_id is not in any thread, so send_thread_reply cannot quote it; use send_message with reply_to_event_id",
        ),
        Failure::RelationsUnavailable => WireError::with_reason(
            ErrorCode::Internal,
            "relations_unavailable",
            "Koushi could not read this message's reactions",
        ),
        Failure::Capacity => WireError::new(
            ErrorCode::Busy,
            "too many concurrent message actions for this account",
        ),
        Failure::DuplicatePending => WireError::with_reason(
            ErrorCode::Busy,
            "duplicate_pending",
            "a request with this client_request_id is still running or its outcome is unknown",
        ),
        Failure::Unavailable => {
            WireError::new(ErrorCode::Internal, "Koushi could not complete this action")
        }
    }
}

fn required_argument<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, WireError> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, format!("{name} is required")))
}

/// A reaction key is 1-128 UTF-8 bytes with no control characters or line
/// breaks, so it cannot smuggle a multi-line body into a reaction.
fn reaction_key(arguments: &Value) -> Result<&str, WireError> {
    let key = required_argument(arguments, "key")?;
    let invalid = key.len() > 128 || key.chars().any(|character| character.is_control());
    if invalid {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "a reaction key is 1-128 bytes with no control characters",
        ));
    }
    Ok(key)
}

/// A caller-generated id used as the retry key. It becomes a transaction id
/// label, so it is restricted to the characters those ids use.
fn client_request_id(arguments: &Value) -> Result<&str, WireError> {
    let id = required_argument(arguments, "client_request_id")?;
    let valid = id.len() <= 128
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-._:".contains(character));
    if !valid {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "client_request_id must be at most 128 characters of ASCII letters, digits, - . _ or :",
        ));
    }
    Ok(id)
}

/// `state_key` of a room-state call: empty when omitted, a string otherwise.
fn state_key_argument(arguments: &Value) -> Result<String, WireError> {
    match arguments.get("state_key") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(key)) => Ok(key.clone()),
        Some(_) => Err(WireError::new(
            ErrorCode::Unsupported,
            "state_key must be a string",
        )),
    }
}

fn room_state_failure(failure: koushi_core::room_state::RoomStateFailure) -> WireError {
    use koushi_core::room_state::RoomStateFailure as Failure;
    match failure {
        Failure::AccountInactive => {
            WireError::new(ErrorCode::AccountUnavailable, "account is not signed in")
        }
        Failure::RoomNotFound => WireError::new(ErrorCode::RoomNotFound, "the room is not joined"),
        Failure::Refused(refusal) => WireError::with_reason(
            ErrorCode::NotPermitted,
            refusal.reason(),
            match refusal {
                koushi_core::room_state::RoomStateRefusal::ReservedEventType => {
                    "m.* and other protocol event types can never be written; nothing was sent"
                }
                koushi_core::room_state::RoomStateRefusal::OutsideNamespace => {
                    "that event type is outside the namespaces the owner allowed for this profile; nothing was sent"
                }
                _ => "the state event is not acceptable; nothing was sent",
            },
        ),
        Failure::Forbidden => WireError::with_reason(
            ErrorCode::NotPermitted,
            "homeserver_forbidden",
            "the homeserver refused: this account's power level does not allow that state event",
        ),
        Failure::Unavailable => WireError::new(
            ErrorCode::Internal,
            "Koushi could not complete the room state operation",
        ),
    }
}

fn state_event_json(event: &koushi_core::room_state::RoomStateEvent) -> Value {
    json!({
        "type": event.event_type,
        "state_key": event.state_key,
        "sender": event.sender,
        "event_id": event.event_id,
        "origin_server_ts": event.origin_server_ts,
        "content": event.content,
    })
}

/// Reads one room state event (#2160). Any joined room, like other reads.
async fn get_room_state(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_type = required_argument(arguments, "type")?.to_owned();
    let state_key = state_key_argument(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let response = connection
        .room_state(koushi_core::room_state::RoomStateRequest::Get {
            room_id: room_id.clone(),
            event_type: event_type.clone(),
            state_key: state_key.clone(),
        })
        .await
        .map_err(room_state_failure)?;
    // The account can be signed out or locked while the read ran.
    ready_account_key(&connection.snapshot().session)?;
    let koushi_core::room_state::RoomStateResponse::Event(event) = response else {
        return Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different request",
        ));
    };
    Ok(json!({
        "room_id": room_id,
        "type": event_type,
        "state_key": state_key,
        "event": event.as_ref().map(state_event_json),
    }))
}

/// Lists the room state events of one type (#2160).
async fn list_room_state(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_type = required_argument(arguments, "type")?.to_owned();
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let response = connection
        .room_state(koushi_core::room_state::RoomStateRequest::List {
            room_id: room_id.clone(),
            event_type: event_type.clone(),
        })
        .await
        .map_err(room_state_failure)?;
    ready_account_key(&connection.snapshot().session)?;
    let koushi_core::room_state::RoomStateResponse::Events { events, truncated } = response else {
        return Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different request",
        ));
    };
    Ok(json!({
        "room_id": room_id,
        "type": event_type,
        "events": events.iter().map(state_event_json).collect::<Vec<_>>(),
        "truncated": truncated,
    }))
}

/// The namespaces this connection may write room state in, from the profile
/// row (#2160). Only a profile can hold the grant: an unprofiled client has no
/// row, and a profile whose owner listed nothing has none either. The list is
/// the owner's; nothing the caller sends reaches it.
fn state_write_namespaces(
    shared: &Shared,
    client: &ClientIdentity,
) -> Result<Vec<String>, WireError> {
    let not_granted = || {
        WireError::with_reason(
            ErrorCode::NotPermitted,
            "state_write_not_granted",
            "the owner has not allowed this profile to write room state; nothing was sent",
        )
    };
    let GrantSubject::Profile(id) = client.subject() else {
        return Err(not_granted());
    };
    let Some(profile) = crate::profiles::lookup(shared.broker.data_dir(), id) else {
        return Err(crate::consent::profile_revoked());
    };
    if profile.state_namespaces.is_empty() {
        return Err(not_granted());
    }
    Ok(profile.state_namespaces)
}

/// Sets one custom-namespace state event (#2160). Needs the owner's namespace
/// grant (its own, not one of the five permissions, so no dialog can add it),
/// the profile's allowed rooms still apply, and Core refuses `m.*` and anything
/// outside the namespaces before anything is sent.
async fn set_room_state(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_type = required_argument(arguments, "type")?.to_owned();
    let state_key = state_key_argument(arguments)?;
    let content = match arguments.get("content") {
        Some(content) if content.is_object() => content.clone(),
        _ => {
            return Err(WireError::new(
                ErrorCode::Unsupported,
                "content must be a JSON object",
            ));
        }
    };
    let allowed_namespaces = state_write_namespaces(shared, client)?;
    let connection = account_connection(&shared.accounts, &account_id)?;
    ensure_room_allowed(shared, client, &account_id, &room_id)?;
    ready_account_key(&connection.snapshot().session)?;
    if !connection.snapshot().conversation_access().send_admitted {
        return Err(send_not_admitted());
    }
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectSend,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        let response = connection
            .room_state(koushi_core::room_state::RoomStateRequest::Set {
                room_id: room_id.clone(),
                event_type: event_type.clone(),
                state_key: state_key.clone(),
                content,
                allowed_namespaces,
            })
            .await
            .map_err(room_state_failure)?;
        let koushi_core::room_state::RoomStateResponse::Set { event_id } = response else {
            return Err(WireError::new(
                ErrorCode::Internal,
                "Koushi answered a different request",
            ));
        };
        Ok(json!({
            "room_id": room_id,
            "type": event_type,
            "state_key": state_key,
            "event_id": event_id,
        }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// Reads one message-like event by id for an out-of-band caller (#1628).
async fn get_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_id = required_argument(arguments, "event_id")?.to_owned();
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectRead,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        ensure_room_readable(shared, client, &account_id, &room_id)?;
        let view = match connection
            .direct_message_action(koushi_core::DirectMessageRequest::Read {
                room_id: room_id.clone(),
                event_id: event_id.clone(),
            })
            .await
            .map_err(direct_message_failure)?
        {
            koushi_core::DirectMessageResponse::Read(view) => view,
            _ => {
                return Err(WireError::new(
                    ErrorCode::Internal,
                    "Koushi answered a different action",
                ));
            }
        };
        // The account can be signed out or locked while the read ran.
        ready_account_key(&connection.snapshot().session)?;
        Ok(json!({
            "room_id": view.room_id,
            "event_id": view.event_id,
            "sender_id": view.sender_id,
            "timestamp_ms": view.timestamp_ms,
            "kind": view.kind,
            "is_encrypted": view.is_encrypted,
            "is_redacted": view.is_redacted,
            "content_available": view.content_available,
            "body": view.body,
            "edited": view.edited.map(|edit| json!({
                "event_id": edit.event_id,
                "timestamp_ms": edit.timestamp_ms,
            })),
            "reactions": view.reactions.into_iter().map(|reaction| json!({
                "key": reaction.key,
                "count": reaction.count,
                "mine": reaction.mine,
            })).collect::<Vec<_>>(),
            "relations_truncated": view.relations_truncated,
            "thread_root_event_id": view.thread_root_event_id,
            "reply_to_event_id": view.reply_to_event_id,
        }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// Authorizes `message_actions` and returns the account connection (#1628).
///
/// The approval is raised before any target detail is read, so an approval can
/// be shown for a call that then fails. Every target verdict (own author,
/// message kind, redacted, thread root) belongs to Core, which reads the target
/// inside the operation immediately before it submits.
async fn authorize_message_action(
    shared: &Shared,
    client: &ClientIdentity,
    account_id: &str,
    room_id: &str,
) -> Result<koushi_core::CoreConnection, WireError> {
    ensure_room_allowed(shared, client, account_id, room_id)?;
    authorize(
        shared,
        client,
        account_id,
        Need::MessageActions,
        ConsentContext {
            room_label: joined_room_label(
                &account_connection(&shared.accounts, account_id)?,
                room_id,
            ),
            message_preview: None,
        },
    )
    .await
}

/// Adds this account's reaction with set semantics (#1628).
async fn react_to_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_id = required_argument(arguments, "event_id")?.to_owned();
    let key = reaction_key(arguments)?.to_owned();
    let connection = authorize_message_action(shared, client, &account_id, &room_id).await?;
    match connection
        .direct_message_action(koushi_core::DirectMessageRequest::React {
            room_id,
            event_id,
            key,
        })
        .await
        .map_err(direct_message_failure)?
    {
        koushi_core::DirectMessageResponse::React(outcome) => Ok(json!({
            "added": outcome.added,
            "reaction_event_id": outcome.reaction_event_id,
        })),
        _ => Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different action",
        )),
    }
}

/// Removes every own reaction with `key` (#1628).
async fn unreact_to_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_id = required_argument(arguments, "event_id")?.to_owned();
    let key = reaction_key(arguments)?.to_owned();
    let connection = authorize_message_action(shared, client, &account_id, &room_id).await?;
    match connection
        .direct_message_action(koushi_core::DirectMessageRequest::Unreact {
            room_id,
            event_id,
            key,
        })
        .await
        .map_err(direct_message_failure)?
    {
        koushi_core::DirectMessageResponse::Unreact(removed) => Ok(json!({ "removed": removed })),
        _ => Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different action",
        )),
    }
}

/// Replaces this account's own message text (#1628).
async fn edit_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_id = required_argument(arguments, "event_id")?.to_owned();
    let body = required_argument(arguments, "body")?.to_owned();
    let request_id = client_request_id(arguments)?.to_owned();
    // Core's retry ledger answers a repeated key; every call is authorized
    // first, so a repeat never answers after the grant or the session went away.
    let connection = authorize_message_action(shared, client, &account_id, &room_id).await?;
    let formatting = connection
        .snapshot()
        .settings
        .values
        .composer
        .formatting_options();
    match connection
        .direct_message_action(koushi_core::DirectMessageRequest::Edit {
            room_id,
            event_id,
            body,
            formatting,
            retry: Some(koushi_core::DirectRetryKey {
                subject: client.subject().key(),
                client_request_id: request_id.clone(),
            }),
        })
        .await
        .map_err(direct_message_failure)?
    {
        koushi_core::DirectMessageResponse::Edit(outcome) => Ok(json!({
            "edit_event_id": outcome.edit_event_id,
            // A direct edit sends one event without the queue, so there is
            // no SDK transaction id; the caller's retry key is echoed here
            // for correlation.
            "transaction_id": request_id,
        })),
        _ => Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different action",
        )),
    }
}

/// Redacts this account's own message (#1628).
async fn delete_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let event_id = required_argument(arguments, "event_id")?.to_owned();
    let connection = authorize_message_action(shared, client, &account_id, &room_id).await?;
    match connection
        .direct_message_action(koushi_core::DirectMessageRequest::Delete { room_id, event_id })
        .await
        .map_err(direct_message_failure)?
    {
        koushi_core::DirectMessageResponse::Delete(outcome) => Ok(json!({
            "redaction_event_id": outcome.redaction_event_id,
            "already_redacted": outcome.already_redacted,
        })),
        _ => Err(WireError::new(
            ErrorCode::Internal,
            "Koushi answered a different action",
        )),
    }
}

/// The optional `mentions` argument (#2154): `None` when absent, otherwise the
/// exact user ids the event mentions, an empty list meaning nobody. Anything
/// that is not an array of valid Matrix user ids is `invalid_params`, checked
/// before a send is attempted.
fn mentions_argument(arguments: &Value) -> Result<Option<Vec<String>>, WireError> {
    let invalid =
        |message: &str| WireError::with_reason(ErrorCode::Unsupported, "invalid_params", message);
    match arguments.get("mentions") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                let id = item
                    .as_str()
                    .filter(|id| koushi_core::is_valid_user_id(id))
                    .ok_or_else(|| {
                        invalid(
                            "invalid_params: mentions must be Matrix user ids like @name:server",
                        )
                    })?;
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_owned());
                }
            }
            Ok(Some(ids))
        }
        Some(_) => Err(invalid(
            "invalid_params: mentions must be an array of user ids",
        )),
    }
}

/// Posts a plain-text reply under a visible thread root (#1628), optionally
/// quoting one message of that thread (#1807).
///
/// The reply reuses the composer's thread content shape and the direct send
/// queue that `send_message` already uses, so no thread timeline is mounted.
/// `thread_root_event_id` may name any event of the thread; Core resolves its
/// root. `reply_to_event_id` must be in that same thread, and Core refuses the
/// call before anything is sent when it is not.
async fn send_thread_reply(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let root_event_id = required_argument(arguments, "thread_root_event_id")?.to_owned();
    let reply_to_event_id = arguments
        .get("reply_to_event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let body = required_argument(arguments, "body")?.to_owned();
    let mentions = mentions_argument(arguments)?;
    let request_id = client_request_id(arguments)?.to_owned();
    // Core's retry ledger answers a repeated key at the submission below; every
    // call is authorized first, so a repeat never answers after the grant or
    // the session went away.
    let connection = account_connection(&shared.accounts, &account_id)?;
    ensure_room_allowed(shared, client, &account_id, &room_id)?;
    let room_label = joined_room_label(&connection, &room_id);
    shared
        .broker
        .authorize(
            client,
            &account_id,
            Need::Send,
            ConsentContext {
                room_label,
                message_preview: (!body.trim().is_empty()).then(|| body.clone()),
            },
        )
        .await?;
    ready_account_key(&connection.snapshot().session)?;
    // #2165: admission is local state, so it is checked before the thread
    // root is looked up on the server. Offline, that lookup fails first and
    // would hide the lock behind a generic failure. Core re-checks at
    // submission, so this is an early answer, not a second authority.
    if !connection.snapshot().conversation_access().send_admitted {
        return Err(send_not_admitted());
    }
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectSend,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        // The target must be a visible message-like event of the thread; Core
        // resolves the root when it is a thread reply. The read is bounded by
        // the same budget as `get_message`.
        let view = match connection
            .direct_message_action(koushi_core::DirectMessageRequest::Read {
                room_id: room_id.clone(),
                event_id: root_event_id.clone(),
            })
            .await
            .map_err(direct_message_failure)?
        {
            koushi_core::DirectMessageResponse::Read(view) => view,
            _ => {
                return Err(WireError::new(
                    ErrorCode::Internal,
                    "Koushi answered a different action",
                ));
            }
        };
        if view.is_redacted {
            return Err(direct_message_failure(
                koushi_core::DirectMessageFailure::Redacted,
            ));
        }
        // The grant is re-read immediately before the send, so a revocation
        // during the read is honored.
        shared
            .broker
            .authorize(client, &account_id, Need::Send, ConsentContext::default())
            .await?;
        let snapshot = connection.snapshot();
        ready_account_key(&snapshot.session)?;
        let formatting = snapshot.settings.values.composer.formatting_options();
        match connection
            .direct_message_action(koushi_core::DirectMessageRequest::ThreadReply {
                room_id: room_id.clone(),
                root_event_id: root_event_id.clone(),
                reply_to_event_id: reply_to_event_id.clone(),
                body,
                formatting,
                mentions,
                retry: Some(koushi_core::DirectRetryKey {
                    subject: client.subject().key(),
                    client_request_id: request_id,
                }),
            })
            .await
            .map_err(direct_message_failure)?
        {
            koushi_core::DirectMessageResponse::ThreadReply(outcome) => {
                // #1853: Core stamps the pane decision before it answers, so a
                // missing one is an answer from a different action.
                let Some(thread_pane) = outcome.thread_pane else {
                    return Err(WireError::new(
                        ErrorCode::Internal,
                        "Koushi answered a different action",
                    ));
                };
                Ok(json!({
                    "event_id": outcome.event_id,
                    "transaction_id": outcome.transaction_id,
                    "thread_pane": match thread_pane {
                        koushi_core::DirectThreadPaneOutcome::Opened => "opened",
                        koushi_core::DirectThreadPaneOutcome::OtherRoom => "not_opened_other_room",
                        koushi_core::DirectThreadPaneOutcome::BackgroundAccount
                            => "not_opened_background_account",
                        koushi_core::DirectThreadPaneOutcome::SessionChanged
                            => "not_opened_session_changed",
                    },
                }))
            }
            _ => Err(WireError::new(
                ErrorCode::Internal,
                "Koushi answered a different action",
            )),
        }
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// Stages plain text in a room's or a thread's composer without sending it
/// (#1644).
///
/// The draft goes through Core's Rust draft store, the only composer write an
/// MCP call may make. It never selects a room, account, pane, or thread.
/// A non-empty or busy composer answers `conflict`, with one exception: #1905
/// `replace` overwrites the target when it still holds exactly the unedited
/// draft an assistant staged there (`get_draft` status `assistant`). Every
/// other case stays a `conflict` that changes nothing.
async fn draft_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let body = arguments
        .get("body")
        .and_then(Value::as_str)
        .filter(|body| !body.trim().is_empty())
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "body is empty"))?
        .to_owned();
    if body.len() > koushi_state::MAX_PERSISTED_COMPOSER_DRAFT_BYTES {
        return Err(WireError::with_reason(
            ErrorCode::Unsupported,
            "body_too_long",
            "body is longer than a composer draft can hold (16 KiB)",
        ));
    }
    if arguments.get("attachments").is_some() {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "draft_message stages plain text only; attachments are not supported",
        ));
    }
    let reply_to_event_id = arguments
        .get("reply_to_event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);
    let thread_root_event_id = arguments
        .get("thread_root_event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);
    let replace = match arguments.get("replace") {
        None => false,
        Some(Value::Bool(replace)) => *replace,
        Some(_) => {
            return Err(WireError::new(
                ErrorCode::Unsupported,
                "replace must be true or false",
            ));
        }
    };

    // As for a send, the approval previews the text, and the room only when
    // this account has joined it; whether it exists is decided after consent.
    let connection = account_connection(&shared.accounts, &account_id)?;
    shared
        .broker
        .authorize(
            client,
            &account_id,
            Need::Draft,
            ConsentContext {
                room_label: joined_room_label(&connection, &room_id),
                message_preview: Some(body.clone()),
            },
        )
        .await?;
    ready_account_key(&connection.snapshot().session)?;
    // #2164: while sending is not admitted the message box is read-only, so a
    // staged draft could be neither edited, sent nor cleared. Admission is
    // local state, so it is checked before the thread-root and reply-target
    // reads below (the #2165 ordering) and before anything is staged.
    if !connection.snapshot().conversation_access().send_admitted {
        return Err(send_not_admitted());
    }
    if joined_room_label(&connection, &room_id).is_none() {
        return Err(WireError::new(
            ErrorCode::RoomNotFound,
            "the room is not joined",
        ));
    }

    let target = match &thread_root_event_id {
        None => koushi_state::ComposerTarget::Main {
            room_id: room_id.clone(),
        },
        Some(root_event_id) => {
            // The same root rule as `send_thread_reply`: a visible message that
            // is not itself a thread reply.
            let view = match connection
                .direct_message_action(koushi_core::DirectMessageRequest::Read {
                    room_id: room_id.clone(),
                    event_id: root_event_id.clone(),
                })
                .await
                .map_err(direct_message_failure)?
            {
                koushi_core::DirectMessageResponse::Read(view) => view,
                _ => {
                    return Err(WireError::new(
                        ErrorCode::Internal,
                        "Koushi answered a different action",
                    ));
                }
            };
            if view.is_redacted {
                return Err(direct_message_failure(
                    koushi_core::DirectMessageFailure::Redacted,
                ));
            }
            if view.thread_root_event_id.is_some() {
                return Err(direct_message_failure(
                    koushi_core::DirectMessageFailure::NotThreadRoot,
                ));
            }
            // A revocation during the read is honored before the write.
            shared
                .broker
                .authorize(client, &account_id, Need::Draft, ConsentContext::default())
                .await?;
            koushi_state::ComposerTarget::Thread {
                room_id: room_id.clone(),
                root_event_id: root_event_id.clone(),
            }
        }
    };

    // #1906: the reply target is checked by reading it, never guessed. Core
    // resolves the event inside that joined room and decides the target rules,
    // so a draft takes the same relation `send_message` would send.
    if let Some(reply_to_event_id) = &reply_to_event_id {
        let is_thread_root = thread_root_event_id.as_deref() == Some(reply_to_event_id.as_str());
        // A thread's own root was read above, so it is not read twice.
        if !is_thread_root {
            let view = match connection
                .direct_message_action(koushi_core::DirectMessageRequest::Read {
                    room_id: room_id.clone(),
                    event_id: reply_to_event_id.clone(),
                })
                .await
                .map_err(direct_message_failure)?
            {
                koushi_core::DirectMessageResponse::Read(view) => view,
                _ => {
                    return Err(WireError::new(
                        ErrorCode::Internal,
                        "Koushi answered a different action",
                    ));
                }
            };
            if let Some(failure) = view.draft_reply_target_failure(thread_root_event_id.as_deref())
            {
                return Err(direct_message_failure(failure));
            }
        }
        // A revocation during the read is honored before the write.
        shared
            .broker
            .authorize(client, &account_id, Need::Draft, ConsentContext::default())
            .await?;
    }

    connection
        .stage_assistant_draft(koushi_core::AssistantDraftRequest {
            target,
            document: ComposerDocument::from_plain_text(body),
            reply_to_event_id: reply_to_event_id.clone(),
            client_name: client.label().to_string(),
            subject: client.subject().key(),
            replace,
        })
        .await
        .map_err(assistant_draft_failure)?;
    Ok(json!({
        "room_id": room_id,
        "thread_root_event_id": thread_root_event_id,
        "reply_to_event_id": reply_to_event_id,
        "status": "staged",
    }))
}

/// Reads back the draft in a composer (#1809).
///
/// The read-only counterpart of `draft_message`: an assistant that staged a
/// draft can learn whether the user kept, edited, or cleared it, which
/// `draft_message` alone answers only as `conflict`. It reads the same
/// `ComposerDraftStore` projection the GUI shows, writes nothing, and reports
/// no identity: only the status and the text.
async fn get_draft(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = required_argument(arguments, "room_id")?.to_owned();
    let thread_root_event_id = arguments
        .get("thread_root_event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);
    let connection = account_connection(&shared.accounts, &account_id)?;
    // Composer text is the user's own words, so reading it needs the grant that
    // lets an assistant write one. The approval names the room only: it never
    // shows a draft the user did not send.
    shared
        .broker
        .authorize(
            client,
            &account_id,
            Need::Draft,
            ConsentContext {
                room_label: joined_room_label(&connection, &room_id),
                message_preview: None,
            },
        )
        .await?;
    let snapshot = connection.snapshot();
    ready_account_key(&snapshot.session)?;
    if joined_room_label(&connection, &room_id).is_none() {
        return Err(WireError::new(
            ErrorCode::RoomNotFound,
            "the room is not joined",
        ));
    }
    let target = match &thread_root_event_id {
        None => ComposerTarget::Main {
            room_id: room_id.clone(),
        },
        Some(root_event_id) => ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        },
    };
    let composer = match &thread_root_event_id {
        None => snapshot.composer_drafts.composer_for_room(&room_id),
        Some(root_event_id) => snapshot
            .composer_drafts
            .composer_for_thread(&room_id, root_event_id),
    };
    // The same rule the renderer keys composer adoption on, so `assistant` is
    // exactly the state `draft_message` may `replace`: the marker holds the
    // revision the assistant wrote at, so an unchanged revision is still that
    // text. Every later revision — a hand edit, or a send that keeps the text
    // (#1130) — reads back as `user_edited`, the answer that never claims the
    // user's words for the assistant.
    let status = if composer.document.is_empty() {
        "empty"
    } else if snapshot
        .composer_drafts
        .assistant_draft_is_untouched_by(&target, Some(&client.subject().key()))
    {
        "assistant"
    } else {
        "user_edited"
    };
    // Another subject's untouched draft is not this connection's to read: its
    // status says only that it is not theirs, and its body is withheld. (A
    // draft the user has since edited is the user's own text and is returned.)
    let foreign = snapshot
        .composer_drafts
        .assistant_draft_is_untouched(&target)
        && status != "assistant";
    Ok(json!({
        "status": status,
        "body": if foreign { "" } else { composer.draft.as_str() },
        "reply_to_event_id": match &composer.mode {
            koushi_state::ComposerMode::Plain => None,
            koushi_state::ComposerMode::Reply {
                in_reply_to_event_id,
            } => Some(in_reply_to_event_id.clone()),
        },
    }))
}

fn assistant_draft_failure(failure: koushi_core::AssistantDraftFailure) -> WireError {
    use koushi_core::AssistantDraftFailure as Failure;
    match failure {
        Failure::AccountInactive => {
            WireError::new(ErrorCode::AccountUnavailable, "account is not signed in")
        }
        Failure::RoomNotFound => WireError::new(ErrorCode::RoomNotFound, "the room is not joined"),
        Failure::Conflict => WireError::new(
            ErrorCode::Conflict,
            "the composer already holds a draft or is in use; nothing was changed",
        ),
        Failure::Unavailable => WireError::with_reason(
            ErrorCode::Busy,
            "drafts_loading",
            "Koushi has not loaded this account's drafts yet; try again shortly",
        ),
    }
}

fn room_messages_failure(failure: koushi_core::RoomMessagesFailure) -> WireError {
    use koushi_core::RoomMessagesFailure as Failure;
    let (code, message) = match failure {
        Failure::AccountInactive => (ErrorCode::AccountUnavailable, "account is not signed in"),
        Failure::RoomNotFound => (ErrorCode::RoomNotFound, "the room is not joined"),
        Failure::Unavailable => (
            ErrorCode::Internal,
            "Koushi could not read this room's messages",
        ),
    };
    WireError::new(code, message)
}

async fn send_message(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = arguments
        .get("room_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "room_id is required"))?
        .to_owned();
    let body = arguments
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let attachments = attachment_paths(arguments)?;
    if attachments.is_empty() && body.trim().is_empty() {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "body is empty and no attachments were given",
        ));
    }
    let in_reply_to = arguments
        .get("reply_to_event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    if in_reply_to.is_some() && !attachments.is_empty() {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "reply_to_event_id cannot be combined with attachments; send the reply and the files separately",
        ));
    }
    let mentions = mentions_argument(arguments)?;
    if mentions.is_some() && !attachments.is_empty() {
        return Err(WireError::new(
            ErrorCode::Unsupported,
            "mentions cannot be combined with attachments; send the message and the files separately",
        ));
    }
    let client_request_id = arguments
        .get("client_request_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    // A call that can never succeed (relative path, missing file, over the
    // limits) fails before it raises an approval. Contents are read only after
    // consent.
    if !attachments.is_empty() {
        koushi_core::local_upload::check_local_paths(&attachments).map_err(local_upload_failure)?;
    }

    // The approval shows the message as context, and the room only when it is
    // one this account has joined. Whether the room exists is decided after
    // consent, so an unapproved client cannot probe membership.
    let mut connection = account_connection(&shared.accounts, &account_id)?;
    ensure_room_allowed(shared, client, &account_id, &room_id)?;
    let room_label = joined_room_label(&connection, &room_id);
    shared
        .broker
        .authorize(
            client,
            &account_id,
            Need::Send,
            ConsentContext {
                room_label: room_label.clone(),
                message_preview: (!body.trim().is_empty()).then(|| body.clone()),
            },
        )
        .await?;
    // Before the attachments permission can be asked: the account is checked
    // again after the approval wait, so a signed-out or locked account never
    // raises a second dialog.
    ready_account_key(&connection.snapshot().session)?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectSend,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        // Sending local files is file access: it also needs the attachments
        // permission, asked separately like every other permission.
        if !attachments.is_empty() {
            shared
                .broker
                .authorize(
                    client,
                    &account_id,
                    Need::Attachments,
                    ConsentContext {
                        room_label,
                        message_preview: None,
                    },
                )
                .await?;
        }
        let snapshot = connection.snapshot();
        // The account can be signed out or locked while the approval waited.
        let account_key = ready_account_key(&snapshot.session)?;
        let key = TimelineKey::room(account_key, room_id.clone());
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        if !attachments.is_empty() {
            return Box::pin(send_attachments(
                &mut connection,
                &snapshot,
                AttachmentSend {
                    key,
                    room_id,
                    body,
                    paths: attachments,
                    client_request_id,
                    deadline,
                },
            ))
            .await;
        }

        let request_id = connection.next_request_id();
        // Caller-supplied ids make a retried send idempotent at the core.
        let transaction_id = client_request_id
            .map(|id| format!("mcp-{id}"))
            .unwrap_or_else(|| format!("mcp-{}", request_id.sequence));
        let document = ComposerDocument::from_plain_text(body);
        let command = match in_reply_to {
            Some(event_id) => TimelineCommand::SendReply {
                request_id,
                key: key.clone(),
                transaction_id: transaction_id.clone(),
                in_reply_to_event_id: event_id,
                document,
                explicit_mentions: mentions,
            },
            None => TimelineCommand::SendText {
                request_id,
                key: key.clone(),
                transaction_id: transaction_id.clone(),
                document,
                explicit_mentions: mentions,
            },
        };
        connection
            .command(CoreCommand::Timeline(command))
            .await
            .map_err(|_| WireError::new(ErrorCode::Internal, "send could not be submitted"))?;
        let (transaction_id, event_id) =
            wait_send_completed(&mut connection, request_id, &key, deadline).await?;
        Ok(json!({
            "room_id": room_id,
            "event_id": event_id,
            "transaction_id": transaction_id,
        }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

/// `attachments[].path`, in order. An absent or empty array means none.
fn attachment_paths(arguments: &Value) -> Result<Vec<std::path::PathBuf>, WireError> {
    let Some(list) = arguments.get("attachments") else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "attachments must be an array"))?;
    list.iter()
        .map(|item| {
            item.get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    WireError::new(
                        ErrorCode::Unsupported,
                        "every attachment needs a non-empty path",
                    )
                })
        })
        .collect()
}

fn local_upload_failure(failure: koushi_core::local_upload::LocalUploadFailure) -> WireError {
    use koushi_core::local_upload::LocalUploadFailure as Failure;
    let (code, message) = match failure {
        Failure::NoFiles => (ErrorCode::Unsupported, "no attachments were given"),
        Failure::TooManyFiles => (
            ErrorCode::Unsupported,
            "at most 10 attachments can be sent per call",
        ),
        Failure::NotAbsolute => (ErrorCode::Unsupported, "attachment paths must be absolute"),
        Failure::NotARegularFile => (
            ErrorCode::Unsupported,
            "an attachment path is not a regular file",
        ),
        Failure::Unreadable => (ErrorCode::Unsupported, "an attachment file cannot be read"),
        Failure::TooLarge => (
            ErrorCode::AttachmentTooLarge,
            "attachments are limited to 50 MB per file and 100 MB per call",
        ),
        Failure::Empty => (ErrorCode::Unsupported, "an attachment file is empty"),
        Failure::PreparationFailed => (
            ErrorCode::Internal,
            "Koushi could not prepare an attachment for upload",
        ),
    };
    WireError::new(code, message)
}

/// One attachment send request, after consent.
struct AttachmentSend<'a> {
    key: TimelineKey,
    room_id: String,
    body: String,
    paths: Vec<std::path::PathBuf>,
    client_request_id: Option<&'a str>,
    deadline: tokio::time::Instant,
}

/// Sends each local file as its own media message through the Core upload
/// command the composer's staged uploads end in, without touching composer
/// state. Every file is read and prepared before the first one is sent, so a
/// bad file sends nothing; a delivery failure part-way says how many were
/// already sent.
async fn send_attachments(
    connection: &mut koushi_core::CoreConnection,
    snapshot: &koushi_state::AppState,
    send: AttachmentSend<'_>,
) -> Result<Value, WireError> {
    let AttachmentSend {
        key,
        room_id,
        body,
        paths,
        client_request_id,
        deadline,
    } = send;
    let SessionState::Ready(info) = &snapshot.session else {
        return Err(WireError::new(
            ErrorCode::AccountUnavailable,
            "account is not ready to send",
        ));
    };
    let expected_account = koushi_core::store::session_key_id_from_info(info);
    let caption = (!body.trim().is_empty()).then(|| ComposerDocument::from_plain_text(body));
    let requests = koushi_core::local_upload::prepare_local_uploads(
        paths,
        caption,
        snapshot.settings.values.composer.formatting_options(),
        snapshot
            .settings
            .values
            .media
            .image_upload_compression_policy,
        None,
    )
    .await
    .map_err(local_upload_failure)?;
    let total = requests.len();
    let base = client_request_id
        .map(|id| format!("mcp-{id}"))
        .unwrap_or_else(|| format!("mcp-{}", connection.next_request_id().sequence));
    let mut sent = Vec::with_capacity(total);
    for (index, request) in requests.into_iter().enumerate() {
        let request_id = connection.next_request_id();
        let submitted = connection
            .command(CoreCommand::Timeline(TimelineCommand::UploadAndSendMedia {
                request_id,
                expected_account: expected_account.clone(),
                key: key.clone(),
                transaction_id: format!("{base}-{index}"),
                request,
            }))
            .await
            .map_err(|_| WireError::new(ErrorCode::Internal, "send could not be submitted"));
        let outcome = match submitted {
            Ok(()) => wait_send_completed(connection, request_id, &key, deadline).await,
            Err(error) => Err(error),
        };
        match outcome {
            Ok((transaction_id, event_id)) => sent.push(json!({
                "event_id": event_id,
                "transaction_id": transaction_id,
            })),
            Err(error) if sent.is_empty() => return Err(error),
            Err(error) => {
                return Err(WireError::new(
                    error.code,
                    format!(
                        "{} after {} of {total} attachments were sent",
                        error.message,
                        sent.len()
                    ),
                ));
            }
        }
    }
    let first = sent.first().cloned().unwrap_or(Value::Null);
    Ok(json!({
        "room_id": room_id,
        "event_id": first["event_id"],
        "transaction_id": first["transaction_id"],
        "attachments": sent,
    }))
}

/// Waits for this request's `SendCompleted` and returns its transaction and
/// event ids, or the typed failure.
async fn wait_send_completed(
    connection: &mut koushi_core::CoreConnection,
    request_id: koushi_protocol::ids::RequestId,
    key: &TimelineKey,
    deadline: tokio::time::Instant,
) -> Result<(String, String), WireError> {
    loop {
        let event = tokio::time::timeout_at(deadline, connection.recv_event())
            .await
            .map_err(|_| {
                WireError::with_reason(
                    ErrorCode::Timeout,
                    "send_unanswered",
                    "the homeserver did not answer in time; the message may still be sent",
                )
            })?;
        match event {
            Ok(CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id: completed,
                key: completed_key,
                transaction_id,
                event_id,
            })) if completed == request_id && &completed_key == key => {
                return Ok((transaction_id, event_id));
            }
            Ok(CoreEvent::OperationFailed {
                request_id: completed,
                failure,
            }) if completed == request_id => {
                return Err(send_failure(failure));
            }
            Ok(_) => continue,
            Err(_) => {
                return Err(WireError::new(
                    ErrorCode::Internal,
                    "event stream lagged during send",
                ));
            }
        }
    }
}

/// The whole `wait_for_events` call, approval wait included, stays under this
/// many seconds (Codex's default tool timeout; the launcher allows 70).
const WAIT_CALL_BUDGET_SECS: u64 = 60;

async fn read_recent_activity(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let query = crate::recent_activity::Query::parse(arguments)?;
    let account_id = required_account_id(arguments)?;
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectRead,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        let read = connection
            .read_recent_activity()
            .await
            .map_err(|_| WireError::new(ErrorCode::AccountUnavailable, "account is not ready"))?;
        let current = account_connection(&shared.accounts, &account_id)?;
        if !connection.shares_runtime_with(&current)
            || !shared
                .broker
                .allows(client.subject(), &account_id, Need::Read)
        {
            return Err(WireError::new(
                ErrorCode::AccountUnavailable,
                "account or authorization changed during the read",
            ));
        }
        let gate = read_gate(shared, client, &account_id)?;
        let state = current.snapshot();
        if !read.matches_session(&state) {
            return Err(WireError::new(
                ErrorCode::AccountUnavailable,
                "session changed during the read",
            ));
        }
        if !read.matches_notification_modes(&state) {
            return Err(WireError::with_reason(
                ErrorCode::ResyncRequired,
                "filter_changed",
                "Activity filters changed during the read. Start a new read without cursor.",
            ));
        }
        let eligible = state
            .rooms
            .iter()
            .filter(|room| {
                gate.as_ref().is_none_or(|gate| gate.permits(&room.room_id))
                    && room.tags.low_priority.is_none()
                    && !state
                        .room_notification_settings
                        .get(&room.room_id)
                        .is_some_and(|settings| {
                            settings.mode == koushi_state::RoomNotificationMode::Mute
                        })
            })
            .map(|room| room.room_id.clone())
            .collect();
        shared.activity_pages.read(
            client.subject(),
            &account_id,
            query,
            arguments.get("cursor").and_then(Value::as_str),
            current,
            read,
            &eligible,
            &state.room_notification_settings,
        )
    }
    .await;
    operation.finish(result.is_ok());
    result
}

async fn wait_for_events(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let started = tokio::time::Instant::now();
    let account_id = required_account_id(arguments)?;
    authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let cursor = arguments.get("cursor").and_then(Value::as_str);
    let remaining = WAIT_CALL_BUDGET_SECS.saturating_sub(started.elapsed().as_secs());
    let timeout_s = arguments
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(25)
        .min(remaining);

    let mut waited = events::wait_for_events(&shared.log, &account_id, cursor, timeout_s).await?;
    // The account can be signed out or locked while the wait ran: a quiet feed
    // of an account that is no longer usable is not an empty result (#1580).
    account_connection(&shared.accounts, &account_id)?;
    // D16: a record of a room outside the delegate gate is not returned. The
    // cursor still advances over it, so the agent does not see a gap.
    if let Some(gate) = read_gate(shared, client, &account_id)?
        && let Some(events) = waited.get_mut("events").and_then(Value::as_array_mut)
    {
        events.retain(|event| {
            event
                .get("room_id")
                .and_then(Value::as_str)
                .is_some_and(|room| gate.permits(room))
        });
    }
    Ok(waited)
}

/// `wait_for_mentions` (#2110): the exact, durable mention feed. The feed and
/// its allow-list live in the core; this only authorizes, long-polls and maps a
/// rejected cursor to `resync_required`.
async fn wait_for_mentions(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let started = tokio::time::Instant::now();
    let account_id = required_account_id(arguments)?;
    authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    let feed = shared
        .accounts
        .mention_feed(&account_id)
        .ok_or_else(|| WireError::new(ErrorCode::AccountUnavailable, "account is not ready"))?;
    let remaining =
        std::time::Duration::from_secs(WAIT_CALL_BUDGET_SECS).saturating_sub(started.elapsed());
    let timeout = std::time::Duration::from_millis(
        arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(25_000)
            .min(50_000),
    )
    .min(remaining);
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(50, |limit| limit.clamp(1, 100) as usize);
    // A cursor that is present but not a string is a caller bug; treating it
    // as absent would redeliver the whole log.
    let cursor = match arguments.get("cursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(cursor)) => Some(cursor.as_str()),
        Some(_) => {
            return Err(WireError::with_reason(
                ErrorCode::Unsupported,
                "invalid_params",
                "invalid_params: cursor must be a string",
            ));
        }
    };
    if !feed.is_healthy() {
        return Err(WireError::new(
            ErrorCode::AccountUnavailable,
            "the mention log could not be saved; mentions may have been missed",
        ));
    }

    let map_rejection = |rejection: koushi_core::mention_feed::CursorRejection| {
        WireError::with_reason(
            ErrorCode::ResyncRequired,
            rejection.reason(),
            format!(
                "{}: {}. Mentions may have been missed. Call wait_for_mentions without a cursor to receive everything still retained, and de-duplicate by room and event id.",
                rejection.reason(),
                rejection.explanation()
            ),
        )
    };

    // D16 (#2191): a delegate profile never surfaces mentions from rooms outside
    // `owner ∩ delegate`, and keeps waiting over skipped rows until an admitted
    // mention arrives or the timeout elapses. Non-delegate profiles are unchanged.
    let gated = read_gate(shared, client, &account_id)?.is_some();
    let page = if !gated {
        feed.wait(cursor, timeout, limit)
            .await
            .map_err(map_rejection)?
    } else {
        wait_for_gated_mentions(&feed, cursor, timeout, limit, |entries| {
            let gate = read_gate(shared, client, &account_id)?;
            Ok(match gate {
                Some(gate) => entries
                    .into_iter()
                    .filter(|entry| gate.permits(&entry.room_id))
                    .collect(),
                None => entries,
            })
        })
        .await?
    };
    // The wait can last a minute: the account can be signed out or locked, the
    // grant revoked, or the feed fail to save while it ran.
    account_connection(&shared.accounts, &account_id)?;
    authorize(
        shared,
        client,
        &account_id,
        Need::Read,
        ConsentContext::default(),
    )
    .await?;
    if !feed.is_healthy() {
        return Err(WireError::new(
            ErrorCode::AccountUnavailable,
            "the mention log could not be saved; mentions may have been missed",
        ));
    }
    Ok(json!({
        "mentions": page.entries.iter().map(|entry| mention_row(&feed, &account_id, entry)).collect::<Vec<_>>(),
        "cursor": page.cursor,
        "coverage": "exact_mentions",
    }))
}

/// Loops `MentionFeed::wait` for a room-gated delegate profile (D16, #2191),
/// skipping disallowed-room rows while keeping within `timeout`, returning the
/// cursor past the last skipped row, and failing immediately if the feed
/// becomes unhealthy mid-skip.
async fn wait_for_gated_mentions(
    feed: &koushi_core::mention_feed::MentionFeed,
    cursor: Option<&str>,
    timeout: std::time::Duration,
    limit: usize,
    mut filter: impl FnMut(
        Vec<koushi_core::mention_feed::MentionEntry>,
    ) -> Result<Vec<koushi_core::mention_feed::MentionEntry>, WireError>,
) -> Result<koushi_core::mention_feed::MentionPage, WireError> {
    let map_rejection = |rejection: koushi_core::mention_feed::CursorRejection| {
        WireError::with_reason(
            ErrorCode::ResyncRequired,
            rejection.reason(),
            format!(
                "{}: {}. Mentions may have been missed. Call wait_for_mentions without a cursor to receive everything still retained, and de-duplicate by room and event id.",
                rejection.reason(),
                rejection.explanation()
            ),
        )
    };
    let deadline = tokio::time::Instant::now() + timeout;
    let mut next_cursor: Option<String> = cursor.map(str::to_owned);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let page = feed
            .wait(next_cursor.as_deref(), left, limit)
            .await
            .map_err(map_rejection)?;
        if page.entries.is_empty() {
            break Ok(page);
        }
        let entries = filter(page.entries)?;
        if !entries.is_empty() {
            break Ok(koushi_core::mention_feed::MentionPage {
                entries,
                cursor: page.cursor,
            });
        }
        if !feed.is_healthy() {
            return Err(WireError::new(
                ErrorCode::AccountUnavailable,
                "the mention log could not be saved; mentions may have been missed",
            ));
        }
        next_cursor = Some(page.cursor);
    }
}

/// One wake-feed row as `wait_for_mentions` and the push subscription send it.
/// Carries no message body: the agent reads it with the tools its grant allows.
pub(crate) fn mention_row(
    feed: &koushi_core::mention_feed::MentionFeed,
    account_id: &str,
    entry: &koushi_core::mention_feed::MentionEntry,
) -> Value {
    let mut row = json!({
        "cursor": feed.cursor_for(entry.seq),
        "account_id": account_id,
        "room_id": entry.room_id,
        "event_id": entry.event_id,
        "sender_id": entry.sender,
        "timestamp_ms": entry.timestamp_ms,
        "thread_root_event_id": entry.thread_root,
        "kind": entry.kind.as_str(),
    });
    // Recorded at intake, never read from the event at push time. Absent means
    // unknown (a row from before they were recorded, or an invite).
    // `mime_type` and `size_bytes` are the sender's declared hint, not a
    // guarantee: nothing may trust them for serving; `get_attachment` returns
    // the real values for the fetched file.
    if let Some(kind) = entry.message_kind {
        row["message_kind"] = json!(kind.as_str());
    }
    if let Some(mime) = &entry.mime_type {
        row["mime_type"] = json!(mime);
    }
    if let Some(size) = entry.size_bytes {
        row["size_bytes"] = json!(size);
    }
    // The sending device and the trust the E2EE layer judged when the event was
    // decrypted (#2159), recorded at intake and never re-judged. A hint, not a
    // verdict: the allow-list matched on the user id alone, so a row from an
    // `unverified` or `unknown` device was still admitted. A consumer that
    // starts jobs decides for itself whether to require `verified`. A stolen
    // token on a new device shows as `unverified`; the device id is a label.
    if let Some(device) = &entry.sender_device_id {
        row["sender_device_id"] = json!(device);
    }
    if let Some(trust) = entry.sender_trust {
        row["sender_trust"] = json!(trust.as_str());
    }
    row
}

/// Downloads one file of a message into Koushi's managed media cache and
/// returns its absolute path. Koushi chooses the destination; the caller never
/// does.
async fn get_attachment(
    shared: &Shared,
    client: &ClientIdentity,
    arguments: &Value,
) -> Result<Value, WireError> {
    let account_id = required_account_id(arguments)?;
    let room_id = arguments
        .get("room_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "room_id is required"))?
        .to_owned();
    let event_id = arguments
        .get("event_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "event_id is required"))?
        .to_owned();
    let thumbnail = arguments
        .get("thumbnail")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // The profile-aware path shared by every tool: a profile is checked against
    // its own `attachments` grant, a named client against its stored grant.
    let connection = account_connection(&shared.accounts, &account_id)?;
    // D16, before any approval can be raised: an unattended swarm cannot answer
    // a dialog for a room it may not read.
    ensure_room_readable(shared, client, &account_id, &room_id)?;
    let room_label = joined_room_label(&connection, &room_id);
    let connection = authorize(
        shared,
        client,
        &account_id,
        Need::Attachments,
        ConsentContext {
            room_label,
            message_preview: None,
        },
    )
    .await?;
    let operation = connection.begin_navigation_operation(
        koushi_diagnostics::NavigationCause::DirectAttachment,
        koushi_diagnostics::NavigationOrigin::Mcp,
    );
    let result = async {
        let attachment = connection
            .fetch_attachment(room_id.clone(), event_id.clone(), thumbnail)
            .await
            .map_err(attachment_failure)?;
        ensure_cache_containment(&shared.accounts, &account_id, &attachment.path)?;
        // The account can be signed out or locked while the download ran.
        ready_account_key(&connection.snapshot().session)?;
        Ok(json!({
            "room_id": room_id,
            "event_id": event_id,
            "path": attachment.path.to_string_lossy(),
            "mime_type": attachment.mime_type,
            "size_bytes": attachment.size_bytes,
        }))
    }
    .await;
    operation.finish(result.is_ok());
    result
}

fn attachment_failure(failure: koushi_core::AttachmentFetchFailure) -> WireError {
    use koushi_core::AttachmentFetchFailure as Failure;
    let (code, message) = match failure {
        Failure::AccountInactive => (ErrorCode::AccountUnavailable, "account is not signed in"),
        Failure::RoomNotFound => (ErrorCode::RoomNotFound, "the room is not joined"),
        Failure::EventNotFound => (ErrorCode::EventNotFound, "the event is unknown to the room"),
        Failure::Unsupported => (ErrorCode::Unsupported, "the event carries no attachment"),
        Failure::DownloadFailed => (
            ErrorCode::Internal,
            "Koushi could not download this attachment",
        ),
    };
    WireError::new(code, message)
}

/// Refuse any returned path that leaves the account's media cache.
fn ensure_cache_containment(
    accounts: &Arc<dyn BridgeAccounts>,
    account_id: &str,
    path: &std::path::Path,
) -> Result<(), WireError> {
    let cache = accounts
        .accounts()
        .into_iter()
        .find(|account| account.id == account_id)
        .map(|account| account.media_cache_dir)
        .ok_or_else(|| WireError::new(ErrorCode::Internal, "unknown account cache"))?;
    let canonical_cache = cache
        .canonicalize()
        .map_err(|_| WireError::new(ErrorCode::Internal, "unknown account cache"))?;
    let canonical_path = path
        .canonicalize()
        .map_err(|_| WireError::new(ErrorCode::Internal, "attachment path is unavailable"))?;
    if canonical_path.starts_with(&canonical_cache) {
        Ok(())
    } else {
        Err(WireError::new(
            ErrorCode::Internal,
            "download finished outside Koushi's media cache",
        ))
    }
}

/// The room's label, only when the account has joined it. Used as approval
/// context; membership itself is enforced after consent by the tool.
fn joined_room_label(connection: &koushi_core::CoreConnection, room_id: &str) -> Option<String> {
    connection
        .snapshot()
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| room.display_label.clone())
}

/// The account's live connection. A missing, signed-out, locked, or
/// still-restoring account fails the request before any approval exists, so an
/// unavailable account never reads as one with no rooms or no activity.
pub(crate) fn account_connection(
    accounts: &Arc<dyn BridgeAccounts>,
    account_id: &str,
) -> Result<koushi_core::CoreConnection, WireError> {
    let connection = accounts
        .accounts()
        .into_iter()
        .find(|account| account.id == account_id)
        .map(|account| account.connection)
        .ok_or_else(|| WireError::new(ErrorCode::AccountUnavailable, "unknown account"))?;
    ready_account_key(&connection.snapshot().session)?;
    Ok(connection)
}

fn required_account_id(arguments: &Value) -> Result<String, WireError> {
    arguments
        .get("account_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| WireError::new(ErrorCode::Unsupported, "account_id is required"))
}

/// The signed-in account key. Only a ready session is a usable account: a
/// signed-out, locked, restoring, or still-verifying one answers
/// `account_unavailable`.
pub(crate) fn ready_account_key(
    session: &SessionState,
) -> Result<koushi_protocol::ids::AccountKey, WireError> {
    match session {
        SessionState::Ready(info) => Ok(koushi_core::store::account_key_from_info(info)),
        _ => Err(WireError::new(
            ErrorCode::AccountUnavailable,
            "account is not signed in",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repeated `client_request_id` that Core's ledger holds is `busy` with a
    /// stable reason, distinct from the account's action cap (#1660).
    #[test]
    fn a_pending_retry_key_is_busy_with_its_own_reason() {
        let pending = direct_message_failure(koushi_core::DirectMessageFailure::DuplicatePending);
        assert_eq!(pending.code, ErrorCode::Busy);
        assert_eq!(pending.reason.as_deref(), Some("duplicate_pending"));
        let capacity = direct_message_failure(koushi_core::DirectMessageFailure::Capacity);
        assert_eq!(capacity.code, ErrorCode::Busy);
        assert_eq!(capacity.reason, None);
    }

    /// A quote target outside the thread has to leave the caller able to fix
    /// the call: the refusal names the thread that event does belong to (#1807).
    #[test]
    fn a_quote_target_outside_the_thread_names_the_thread_to_use() {
        let elsewhere = direct_message_failure(koushi_core::DirectMessageFailure::NotInThread {
            thread_root_event_id: Some("$other-root".to_owned()),
        });
        assert_eq!(elsewhere.code, ErrorCode::Unsupported);
        assert_eq!(elsewhere.reason.as_deref(), Some("not_in_thread"));
        assert!(
            elsewhere.message.contains("$other-root"),
            "the retry needs the root it belongs to: {}",
            elsewhere.message
        );

        let main_timeline =
            direct_message_failure(koushi_core::DirectMessageFailure::NotInThread {
                thread_root_event_id: None,
            });
        assert_eq!(main_timeline.code, ErrorCode::Unsupported);
        assert_eq!(main_timeline.reason.as_deref(), Some("not_in_thread"));
        assert!(
            main_timeline.message.contains("send_message"),
            "an event outside any thread belongs on the main timeline path: {}",
            main_timeline.message
        );
    }

    /// When a feed becomes unhealthy while the gated `wait_for_mentions` skip
    /// loop is discarding disallowed rows, it must fail immediately with
    /// `AccountUnavailable` instead of looping back into `feed.wait` for the
    /// remaining timeout.
    #[tokio::test]
    async fn gated_wait_for_mentions_exits_skip_loop_immediately_when_feed_is_unhealthy() {
        use koushi_core::mention_feed::{
            MentionCandidate, MentionFeed, MentionKind, RecordOutcome,
        };
        use std::sync::atomic::{AtomicBool, Ordering};

        let ok = Arc::new(AtomicBool::new(true));
        let ok_flag = Arc::clone(&ok);
        let feed =
            MentionFeed::open(None, 0, move |_| ok_flag.load(Ordering::SeqCst)).expect("open feed");
        let candidate = |room: &str, event: &str| MentionCandidate {
            room_id: room.to_owned(),
            event_id: Some(event.to_owned()),
            sender: "@alice:example.invalid".to_owned(),
            timestamp_ms: koushi_core::mention_feed::now_ms(),
            thread_root: None,
            kind: MentionKind::Mention,
            message_kind: None,
            mime_type: None,
            size_bytes: None,
            sender_device_id: None,
            sender_trust: None,
        };
        assert_eq!(
            feed.record(candidate("!outside:x", "$e1")).await,
            RecordOutcome::Recorded
        );
        ok.store(false, Ordering::SeqCst);
        assert_eq!(
            feed.record(candidate("!outside:x", "$e2")).await,
            RecordOutcome::Failed
        );
        assert!(!feed.is_healthy());

        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            wait_for_gated_mentions(
                &feed,
                None,
                std::time::Duration::from_secs(60),
                10,
                |entries| {
                    Ok(entries
                        .into_iter()
                        .filter(|entry| entry.room_id == "!allowed:x")
                        .collect())
                },
            ),
        )
        .await
        .expect("skip loop must exit immediately when feed is unhealthy, not wait 60s");
        let err = result.expect_err("unhealthy feed must return an error");
        assert_eq!(err.code, ErrorCode::AccountUnavailable);
    }
}

#[cfg(test)]
#[path = "send_failure_tests.rs"]
mod send_failure_tests;
