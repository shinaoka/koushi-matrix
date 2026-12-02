# `wait_for_mentions` describes the feed that ships (#2259)

The `wait_for_mentions` tool description carried two sentences that contradicted
each other and the shipped intake:

- the delivered-mention list said the feed records "an m.mentions user id, a
  keyword highlight from the push rules, a direct message, or an invite";
- the known gaps said "only m.mentions.user_ids is honoured (no @room, no legacy
  body mentions)".

## What ships

An event becomes a `mention` row when the push actions the SDK computed for it
contain the highlight tweak, **or** when its own `m.mentions.user_ids` names the
account:

- `crates/koushi-core/src/mention_feed/intake.rs:109` —
  `actions.iter().any(Action::is_highlight)`; `:35` — `push_highlight ||
  names_account` → `MentionKind::Mention` (`:104` reads `m.mentions` from the
  event itself, so a mute does not hide that half).
- `Action::is_highlight` is only `SetTweak(Tweak::Highlight(true))`
  (`ruma-common` `src/push/action.rs:68`).
- Koushi's own rule model gives that tweak to the same rules that name the
  account in the body: `.m.rule.is_user_mention` and
  `.m.rule.contains_display_name` / `.m.rule.contains_user_name` write
  `NotifyHighlightWithSound`
  (`crates/koushi-sdk/src/account_notifications.rs:169-190`), the modern and
  legacy `@room` rules — `.m.rule.is_room_mention` and `.m.rule.roomnotif` —
  write `NotifyHighlight` (`:192-206`), and `RuleActions::NotifyHighlight` is
  `[Notify, SetTweak(Highlight(true))]` (`:74`). Keyword rules write the same
  shape (`crates/koushi-sdk/src/account_notifications/keyword_rules.rs`).
- `MentionKind::Mention` is documented as "`m.mentions` or a
  keyword/user-name highlight" (`crates/koushi-core/src/mention_feed.rs:52`).
- Canon already agrees: `docs/architecture/overview.md:2540-2545` lists push
  highlights as a shipped source, and `:2596` puts "push-rule highlights do not
  count" under Target (#2131), not shipped.

So the "no @room, no legacy body mentions" clause was false. The issue text
guessed that push-rule highlights might not cover `@room`; the code shows they
do, because both `@room` rules and the legacy body rules carry the highlight
tweak. The honest residual caveat is the reverse one: a body that names the
account is only a row while the account's own push rule still matches, because
the highlight fact comes from the account's ruleset.

## What changed

`crates/koushi-mcp/src/tools.rs` — the `wait_for_mentions` description only.

- The delivered-mention list now names the push-rule sources: "(an m.mentions
  user id, a push-rule highlight from an @room or a display-name/user-name body
  match, a keyword rule, a direct message, or an invite)".
- The false known-gap clause is replaced by the true one: "because a highlight
  is whatever the account's own push rules produce for the event, a body that
  names the account is not a row once the owner turns that rule off"; the two
  real gaps (undecryptable event, edit that adds a mention) are unchanged.

No other file needed an edit: `docs/architecture/overview.md` and
`docs/architecture/state-machine.md` already describe the shipped behaviour, and
no unit, integration or CLI golden test pins the removed clause (the CLI
`surface.golden.txt` pins only option names, and `tests/cli/tool_table.rs`
compares the rendered help to the description itself). No behaviour change, no
new tool, no generated copy: the string in `tools.rs` is the source of truth for
both `tools/list` and `koushi <tool> --help`.

## Verification

One command per row, on the worker slot, `CARGO_BUILD_JOBS=4`.

| Command | Exit |
| --- | --- |
| `cargo test -p koushi-mcp --lib` | 0 (28 passed) |
| `cargo fmt --check` | 0 |
| `cargo clippy -p koushi-mcp --all-targets` | 0 |
| `cargo test -p koushi-mcp --test cli` (help renders the description) | 0 (38 passed, 1 ignored) |
| `git diff --check` | 0 |

The `vendor/matrix-rust-sdk` submodule was empty in this slot; it was
initialised at the pinned `d81c2cbcaa29c708bb845a88fba93fcd2bcd203f` before the
cargo gates. No other gate applied: no `apps/desktop` file, no `.mjs` file.
