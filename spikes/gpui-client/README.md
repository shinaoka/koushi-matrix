# Experimental GPUI client (issue #2566)

A native Koushi window: GPUI Kit draws it, the unchanged Koushi Rust core runs
it. The shipping Tauri/React client is untouched, and this folder is its own
Cargo workspace.

| Path | Role |
|---|---|
| `bridge` | Headless. Owns the async runtime and Core, submits typed commands, coalesces snapshots, and turns timeline diffs into list operations. |
| `app` | GPUI views. They render Core state and dispatch commands; no product state of their own. |
| `scripts/sandbox.mjs` | Disposable local Tuwunel seeded with synthetic rooms. |
| `scripts/drive.sh` | Operates and photographs the real window. |

The client refuses every homeserver that is not on this computer: credentials
are kept in a plain file store that is meant for disposable accounts only.

## Try it

```bash
cd spikes/gpui-client
node scripts/sandbox.mjs serve            # leave running
node scripts/sandbox.mjs viewer me        # in another shell
cargo run -p koushi-gpui-client -- --data-dir ../../artifacts/gpui-sandbox/profiles/me --login ../../artifacts/gpui-sandbox/me.json
node scripts/sandbox.mjs say main "Hello"
```

## Check it

```bash
node scripts/sandbox.mjs viewer e2e       # a new name for every run
KOUSHI_GPUI_LOGIN=$PWD/../../artifacts/gpui-sandbox/e2e.json cargo test -p koushi-gpui-bridge -- --include-ignored
```
