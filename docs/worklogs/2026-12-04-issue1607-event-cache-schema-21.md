# Vendored SDK sync #1607: event-cache reader pinned to schema 21

Date: 2026-12-04. PR #2276 (`chore/1677-sdk-sync-1efb8b8b`, Refs #1607).

## Symptom

The `Rust (workspace / src-tauri / wasm)` job failed in `Workspace tests` on
`koushi-core-testkit --test contracts`:

```
event_cache_lifecycle::automatic_cache_delivers_first_sync_persisted_restore_and_new_updates
panicked at crates/koushi-core-testkit/tests/contracts/event_cache_lifecycle.rs:640:5:
assertion `left == right` failed: the ordered shutdown must leave the first event linked in the persisted cache
  left: Err("unsupported cache schema")
  right: Ok(Linked)
```

## Cause

Vendored SDK `1efb8b8b` adds `matrix-sdk-sqlite/migrations/event_cache_store/
021_events_room_session_index.sql` (an index on `events(room_id, session_id)`
for the redecryptor), so the persisted store now writes schema version 21. The
contract reader deliberately pins the layout it queries (`EVENT_CACHE_SCHEMA_VERSION`,
see the 2026-12-02 #1721 worklog) and reported the version mismatch instead of
reading it.

The 021 migration only adds an index: the `kv`, `events` and `event_chunks`
columns this reader queries are unchanged, so the pin moves to 21 with no
reader logic change.

## Change

`crates/koushi-core-testkit/tests/contracts/event_cache_lifecycle.rs`: pin
`EVENT_CACHE_SCHEMA_VERSION` to 21.

## Verification (local, rustc 1.96.0)

- `cargo test --profile ci -p koushi-core-testkit --test contracts event_cache_lifecycle` — 7 passed.
- `cargo test --profile ci --workspace --exclude sidebar-composition --exclude key-management
  --exclude koushi-desktop --exclude koushi-windows-overlay-acl` — 54 test binaries, 4911
  passed, 0 failed. The two excluded crates are the Tauri ones: this slot has no
  `glib-2.0` development package (`glib-sys` build script aborts), CI installs it.
- `cargo clippy --profile ci --workspace --all-targets --locked` (same two excludes) — clean with `-D warnings`.
- `cargo fmt --check`, `cargo deny check` — clean; no `deny.toml` or `Cargo.lock` change needed.
- Socket-based `koushi-mcp` tests need `umask 022` locally (a group-writable socket is
  rejected by the IPC client's ownership check).

## Canon consulted

`REPOSITORY_RULES.md` (agent-driven work leaves a record for SDK fork surface
changes); the contract's own comment requiring a vendor bump to move the pin
with the reader.
