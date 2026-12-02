# A sender without a display name is named by the Matrix account name (#2215)

Canon consulted: `REPOSITORY_RULES.md`, `docs/policies/engineering-rules.md`
(rule 14), `docs/agents/state-ownership.md` ("Profiles and local aliases",
"Timeline sender display"), `docs/agents/verification.md`,
`docs/help-maintenance.md`.

## Root cause

`resolve_optional_user_display_name` in
`crates/koushi-state/src/state/profile.rs` is the single Rust producer of the
people-facing label: `TimelineItem.sender_label`, `ReplyQuote.sender_label`,
`ThreadSummaryDto.latest_sender_label`, `ReactionSender.display_label`,
`LiveTypingUser.display_label`, read-receipt reader names, pinned rows and the
files view all resolve through it. It returned `None` once the local alias, the
upstream name, the cached profile and the own profile were all absent or blank,
so a known sender whose display name was missing or an empty string rendered the
localized unknown-user label ("Unknown user") in the row header and, from that
same label, in the avatar initial — while the profile still opened the real
Matrix ID.

`derive_display_label_updates_for_user_ids`
(`crates/koushi-core/src/event_projection.rs`), the producer of the
`TimelineEvent::DisplayLabelsUpdated` relabel patch, bypassed the optional
resolver and used `resolve_user_display_name`, which falls back to the whole
MXID. A profile refresh could therefore put `@user:server` on a row whose first
projection said "Unknown user".

An empty local alias also shadowed the display name: the resolver kept
`Some("")` for a cleared alias instead of falling through.

## What changed

- `resolve_optional_user_display_name` now ends its precedence chain with the
  Matrix account name — the localpart of the user id, mirroring the SDK's
  `RoomMember::name()` — and filters blank local aliases so a cleared alias
  falls through to the display name and then the account name. It still returns
  `None` for a value with no usable localpart (empty, blank, not a Matrix user
  id), so the localized unknown-user label keeps its place for those.
- `derive_display_label_updates_for_user_ids` uses the same resolver and keeps
  the DTO field non-optional with `unwrap_or_default()`, so a relabel and the row
  projection cannot disagree.
- `docs/help/messaging.md` ("Read who sent a message"), engineering rule 14 and
  the state-ownership sender-label section state the account-name fallback.

React is unchanged: it keeps `peopleFacingLabel`'s unknown-user fallback for an
absent label and never joins sender ids to `local_aliases`.

## Verification

- New: `cargo test -p koushi-state --test state
  profile_state::timeline_sender_label_falls_back_to_matrix_account_name`
  (absent, empty, blank-upstream and uncached senders, alias precedence, real
  display name, and the non-user-id values that must stay `None`).
- New: `cargo test -p koushi-core --lib
  event_projection::tests::timeline_sender_labels_fall_back_to_matrix_account_name`
  (row, reply quote, thread summary and reaction previews on `InitialItems`, plus
  a `Set` diff on `ItemsUpdated`).
- New: `TimelineView.sender-avatar.test.tsx` "renders the projected account name
  on the sender header and fallback avatar".
- Updated: `derive_display_label_updates_resolves_from_profile_state` (relabel
  carries the account name instead of the MXID),
  `optional_people_facing_label_preserves_precedence_without_mxid_fallback`, and
  `typing_user_labels_follow_profile_and_local_alias_updates_without_mxid_fallback`
  (typing users share the resolver).
