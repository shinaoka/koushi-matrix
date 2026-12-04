# Agent Notes

Operational entry point.

## Essential contracts

- Write GitHub issues in English; see the
  issue language policy. Close
  issues whose only remaining items are manual checks; see
  issue closure.
- Rust owns product state and Matrix semantics. React renders Rust DTOs and
  dispatches typed commands; Tauri is a transport/platform adapter.
- The runtime uses only Element X-compatible Simplified Sliding Sync. Local QA
  accepts `--server=tuwunel`, `--server=synapse`, or `--server=both`; Linux GUI
  QA accepts `--server=tuwunel` only. Retired backend-selection commands are
  rejected; see history.
- Reproduce behavior bugs with a failing headless check before fixing them.
  Manual GUI inspection is confirmation, not correctness evidence.
- Never put secrets or real-account private data in logs, fixtures, screenshots,
  or QA artifacts. All automated QA uses disposable local homeservers; external
  homeserver QA is retired.
- Use the checked-out `vendor/matrix-rust-sdk` as the authoritative SDK source.
  Prefer existing Element X behavior and public SDK APIs over fork extensions.
- User-editable text uses the shared IME-safe primitives; product text uses the
  message catalog. Read the relevant rules before changing either surface.
- Voice/video calls and recorded voice messages remain deferred. Do not open
  feature issues for them without explicit user approval to revisit scope.

## Rust builds

- Run Rust build commands through kache with `KACHE_EXPLAIN_MISS=1` so a cache
  miss records dependency-level digests for `kache why-miss`, for example
  `KACHE_EXPLAIN_MISS=1 cargo build`. Keep it scoped to the invocation; see
  environment.
- Never use `env!("CARGO_MANIFEST_DIR")` in test code. It records the absolute
  checkout path in dep-info, so kache rebuilds the crate in every checkout.
  For compile-time fixtures, use `include_bytes!`/`include_str!` with a path
  relative to the source file. For run-time paths, read
  `std::env::var_os("CARGO_MANIFEST_DIR")`; `cargo test` sets it.
