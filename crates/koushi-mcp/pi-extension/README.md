# Koushi for Pi

A Pi package (#2127) that wakes a Pi session when a Matrix message mentions its
agent account, and gives Pi native tools to read and reply. The user guide is
`docs/help/ai-assistants.md` ("Launch an agent session in Pi"); the contract is in
`docs/architecture/overview.md` ("Pi adapter").

```bash
npm ci
npm test            # unit tests against a mocked IPC host
npx tsc --noEmit
pi -e . --koushi-profile <id> --koushi-profile-secret-file <path>
```

Layout:

| File | Role |
| --- | --- |
| `src/extension.ts` | Opt-in flags, tools, injection, receipt by `message_end` |
| `src/subscriber.ts` | `subscribe` / `ack`, dedupe, reconnect, every `SubEnd` reason |
| `src/transport.ts` | The real socket and the protocol 2 `hello` |
| `src/tools.ts` | Native tools forwarding to the launcher's `tools/call` |
| `src/wake-text.ts` | The `<koushi_wake>` envelope (also the receipt's key) |
| `src/wire.ts` | Wire types; `PROTOCOL_VERSION` |

Versioning: the package version is its own semver. `package.json`
`koushi.ipcProtocol` is the IPC protocol it speaks and must equal the launcher's
`PROTOCOL_VERSION` (`crates/koushi-mcp/src/wire.rs`); `test/package.test.ts` and
`crates/koushi-mcp/tests/pi_extension.rs` fail when they differ. The package is
`private` until it is decided where to publish it. Type checking uses Pi 1.4.0's
declarations; run `npm ci` before `npx tsc`.

The tests use node's type stripping, so only erasable TypeScript syntax is used
(no parameter properties, enums or namespaces).
