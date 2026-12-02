# #1939 — the section fold lands while the open room is past the bound

Status: work record for the fix. Canon: `docs/architecture/state-machine.md`,
"Sidebar Section Row Bound (#1363, #1366)"; the original design record is
`docs/plans/2026-10-12-issue1363-1366-sidebar-section-bound.md`, amended here.

## The problem

A long section shows five rows and a **Show N more** control. Expanding it puts a
fold control in the section header. With a conversation past the first five rows
open, that fold did nothing: every row stayed and only the control disappeared
(the section folded later, once a conversation inside the first five was opened).

Cause, at the single owner: `SidebarSectionBound::project` computed
`expanded = persisted_expanded || active_room_index >= visible_limit`. The header
fold dispatches `sidebar_section.expanded=false`, which the reducer stores; the
projection then set `expanded_by_active_room` and kept `expanded` true, so the
renderer drew every row again while `shows_expand_control` went false. The
control was offered in a state where pressing it could not change what was
visible.

## The choice

The issue lists three directions. This change takes option 2 (fold immediately,
keep the open conversation visible as one extra row) because it keeps the
documented invariant — the open conversation is never hidden by the bound — while
making the control honest.

- `expanded` becomes exactly the persisted preference. A fold always lands.
- `pinned_row_index: Option<usize>` replaces `expanded_by_active_room: bool`. It
  is `Some(index)` iff the bound is folded and the open conversation's index is
  at or past `visible_limit` and inside `total_count`.
- `hidden_count = total_count - visible_count - pinned_rows`, so a section the
  pin already shows in full has no hidden rows.
- `shows_expand_control` is decided by the *folded* bound, never by the state on
  screen: `total_count - visible_limit - would_pin > 0`, where `would_pin` is
  true iff a fold would pin the open conversation (its index at or past
  `visible_limit` and inside `total_count`), whether or not the section is
  currently expanded. A fold that lands on the five bounded rows plus the pinned
  row and hides nothing therefore offers no control that changes nothing.

Option 1 (withhold the control) would have left a section the user cannot fold
while reading a room past the bound; option 3 keeps a control that lies.

## Verification

- **RED** evidence that is not a compile failure. The committed assertion for
  the folded-state control is
  `sidebar_section_bound::an_expanded_bound_withholds_the_fold_control_when_folding_would_hide_no_row`
  (`project(6, true, Some(5))` must withhold the fold control). With the
  implementation in `crates/koushi-state/src/sidebar.rs` stashed and the test in
  place on the same tree:
  `cargo test -p koushi-state --test state an_expanded_bound_withholds_the_fold_control_when_folding_would_hide_no_row`
  → EXIT=101, panicking at
  `crates/koushi-state/tests/state/sidebar_section_bound.rs:547` with `folding six
  rows with the open sixth row pinned (6 - 5 - 1 = 0 hidden) changes nothing`.
  `shows_expand_control` already exists on the struct, so the test compiles and
  fails on the value. The `k1939_fold_lands_while_the_open_room_is_past_the_bound`
  probe named in the first draft of this record and in the PR body was a
  throwaway probe: it was never committed, and no test by that name exists.
- **GREEN** with the fix: `cargo test -p koushi-state --test state
  sidebar_section_bound` → EXIT=0, 17 passed. The suite includes
  `folding_the_section_lands_while_the_open_room_is_one_of_the_rows_past_the_bound`
  (fold, repeat the fold, expand again, and the reducer path the header control
  dispatches),
  `the_folded_bound_pins_only_an_open_room_it_would_otherwise_hide`
  (a pin only when the bound would hide the open row),
  `an_expanded_bound_withholds_the_fold_control_when_folding_would_hide_no_row`
  (six rows, sixth open, expanded: no control) and
  `an_expanded_bound_keeps_the_fold_control_while_folding_still_hides_a_row`
  (seven rows, sixth open, expanded: the control stays).
- Fixture: `the_frontend_bound_fixture_matches_the_rust_projection` regenerated
  `apps/desktop/src/test/sidebarSectionBounds.generated.json`
  (`UPDATE_SIDEBAR_SECTION_BOUNDS_GOLDEN=1`). The only changed row is
  `totalCount: 6, persistedExpanded: true, activeRoomIndex: 5`, whose
  `showsExpandControl` flips `true` → `false`. A second regeneration is
  byte-identical. `coreEvents.generated.json` and the DTO golden did not change.
- Renderer: `Sidebar.sectionBound.test.tsx` drives a Rust-authored bound with a
  pin and proves five bounded rows plus the pinned open row, that the pinned row
  carries `is-active`, and that no fold control is offered while the bound is
  applied; a second case proves the section with nothing hidden offers neither
  control.
- Fake parity: `withSectionBounds.test.ts` and `sidebarSectionBoundsFixture.test.ts`
  assert the pin against the generated Rust projection, and that
  `visible_count + hidden_count + pinned = total_count` for every generated case.
- Wire contracts updated in the same change: `dto.rs` / `dto/tests.rs`,
  `types.ts`, the regenerated `coreEvents.generated.json` and
  `tests/golden/frontend_app_state.json`, and the regenerated
  `apps/desktop/src/test/sidebarSectionBounds.generated.json`.
  `SNAPSHOT_SCHEMA_VERSION` 13 → 14 because the `SidebarSectionBound` wire shape
  changed.

## Files

Rust: `crates/koushi-state/src/sidebar.rs`,
`crates/koushi-state/tests/state/sidebar_section_bound.rs`,
`crates/koushi-core/src/state_delta/sidebar_preferences_tests.rs`,
`apps/desktop/src-tauri/src/dto.rs`, `apps/desktop/src-tauri/src/dto/tests.rs`.

Frontend: `apps/desktop/src/components/Shell.tsx` (`boundedSection` returns the
pinned row; `RoomSection` draws it after the bounded rows),
`apps/desktop/src/styles.css` (`.room-section-pinned`), `apps/desktop/src/domain/types.ts`,
`apps/desktop/src/test/sidebarSectionBoundsFixture.ts` and its test,
`apps/desktop/src/test/withSectionBounds.test.ts`,
`apps/desktop/src/components/Sidebar.sectionBound.test.tsx`, plus the two
regenerated JSON artifacts.

Docs: `docs/architecture/state-machine.md`, `docs/agents/state-ownership.md`,
`docs/plans/2026-10-12-issue1363-1366-sidebar-section-bound.md`,
`docs/help/rooms-and-spaces.md`.

## Not changed

`apps/desktop/e2e/sidebar-section-bound.spec.ts`: its seven synthetic rooms are
all in the section the spec opens, and the spec never opens a room past the bound,
so the pin is not on its path. Adding a pin assertion there would need a
different fixture and is left to the issue that owns the browser lane for this
control.
