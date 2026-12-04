# Agent Notes

Operational entry point. Experimental: pruned to the contracts below by the
agent-text ablation in `docs/experiments/2026-12-04-agent-text-ablation/`.
Rules that a check can enforce live in `scripts/check-*.mjs`, not here.

## Essential contracts

- Write GitHub issues in English. Close issues whose only remaining items are
  manual checks.
- Rust owns product state and Matrix semantics. React renders Rust DTOs and
  dispatches typed commands; Tauri is a transport/platform adapter.
- The runtime uses only Element X-compatible Simplified Sliding Sync. Local QA
  accepts `--server=tuwunel`, `--server=synapse`, or `--server=both`; Linux GUI
  QA accepts `--server=tuwunel` only. Retired backend-selection commands are
  rejected.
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
  `KACHE_EXPLAIN_MISS=1 cargo build`. Keep it scoped to the invocation.
