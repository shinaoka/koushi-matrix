# #2605 Stage 0 — Media ownership contract

Status: stage-0 contract freeze for shinaoka/koushi-matrix#2605, investigated on
main at `31420555fb3f`. The issue's primary reproduction (one mounted overscan
row, cold and warm, acknowledgement held, scrolled out and back in) is in
[Primary reproduction](#primary-reproduction); the per-row investigation tests
below isolate one mechanism each and are read together with it, not instead of
it.
This PR changes no production behavior. Stages A1–A3 and B implement the target
column; the reproduction tests characterize current behavior and are flipped or
retired when their stage lands.

Canon links:
[Timeline Resource Lifetime](../architecture/overview.md#timeline-resource-lifetime-2545)
and
[Display media demand and release](../architecture/state-machine.md#display-media-demand-and-release-2545).

## Ownership rule and release edge

**Rule.** Every attached media source, pending request, publication and pin must
be attributable to a current consumer: a visible display slot, an explicit
viewer/player/editor/save operation, or an explicit picker/composer/settings/
preview lifetime. A mounted overscan row, retained DTO, cached metadata record
or resident quoting row is not a consumer. Removing one of several consumers
preserves every other consumer; removing the last runs the one shared cleanup
path.

**Release edge.** For a display slot, use ends at the *first committed exit from
the visible set* (not virtual unmount, not room switch, not GC): stop automatic
playback and rendering, detach sources/observables/probes, revoke owned object
URLs exactly once, abort cancellable reads, and enqueue the empty replacement.
On accepted withdrawal, remove the slot's grant and deferred work. On last
consumer release, drop the job, publication and pin. A completion for a retired
attachment is dropped. An explicit reader/save keeps its own handle and lease;
a row exit never releases it, and a completed read releases its file hold once
the independent reader owns the result.

```text
visible slot demanded
  -> validate source/path/revision against Rust projection
  -> acquire/join work under account ledger
  -> validate candidate, publish Ready + file/thumbnail hold
  -> attach only to the current attachment ID
  -> first committed visible exit: detach; accepted withdrawal drops grant
  -> last consumer: release work/publication/pin through one path
  -> late completion for retired attachment/job/session: discard only its own result
```

## Frozen contract table

The lifecycle column is `validation → acquisition → publication → attachment →
release → late completion`. Caps are the stage-0 decided values: 8 views per
renderer connection, 256 entries per view, 6 active / 16 unsettled display tasks
per account, 256 MiB display pinned bytes/disk reservation, 512 MiB unpinned
disk target with 300 s minimum residency, and the per-kind renderable-thumbnail
caps avatar 256 entries / 8 MiB / 256 KiB each, link preview 256 / 32 MiB /
32 MiB each, image pack 256 / 16 MiB / 2 MiB each, GIF 128 / 24 MiB / 8 MiB each,
with 96 MiB independent lease charges. These values are pinned by constant
assertions: `display_demand_service/tests/resources.rs` —
`repro_2605_display_demand_caps_are_the_frozen_values` (8 / 256 / 6 / 16 /
256 MiB / 4 MiB), `timeline/media_cache_budget/tests.rs` —
`repro_2605_disk_target_residency_and_lease_caps_are_the_frozen_values`
(512 MiB / 300 s / 64 leases / 30 min) and `renderable_thumbnail/tests.rs` —
`repro_2605_per_kind_thumbnail_caps_are_the_frozen_values` (per-kind caps and
96 MiB lease charge). Changing a value fails one of them.

**The 4 MiB rule and provider GIFs.** `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`
(`crates/koushi-core/src/display_demand.rs:39`, 4 MiB) bounds one automatic
preview rendition (disk entry or in-memory read) for the existing display
purposes. A provider-GIF display purpose must not inherit it: provider GIFs
keep their own cache class (`renderable_thumbnail` `GifRemote`, 128 entries /
24 MiB / 8 MiB per entry, `MAX_GIF_REMOTE_ENTRY_BYTES`). A1 therefore adds the
provider-GIF purpose with a per-purpose entry limit taken from that cache class
(8 MiB), not from `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`; its bytes stay in the
`gif-remote` thumbnail cache (charged to the 96 MiB lease budget while pinned)
and are counted once against the account's 256 MiB display pin budget. A GIF
between 4 MiB and 8 MiB is valid and must render; one over 8 MiB is refused
with a typed result, never silently dropped. The constant test asserts the
8 MiB class exceeds the 4 MiB rule, and
`renderable_thumbnail/tests.rs` —
`repro_2605_valid_provider_gif_over_4_mib_is_admitted_and_refused_above_8_mib`
behaviourally stores a valid 5 MiB animated GIF in `GifRemote` (`Ready` +
display-pinnable), proves the display ledger refuses the exact same 5 MiB size
with `SettledReason::TooLarge` under `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`, and
verifies an 8 MiB + 1 byte GIF receives `RenderableThumbnailStoreError::TooLarge`.
A1 must not start until its brief names this per-purpose limit.

| Entry point | Lifecycle | Existing owner | Target owner | Release edge | Cap | Automated check (file + name) |
| --- | --- | --- | --- | --- | --- | --- |
| Provider GIF card | Card reads picker map and fetches on mount → app-scope Pending/Ready shortcut + worker cache write → publish `GifRemoteMediaState::Ready` + gif-remote bytes → `<img>` even when paused/offscreen (still source retained) → only picker/reducer eviction, no visible-slot release → worker completion writes Ready without a current row consumer | `TimelineRemoteGifCard`, app-scope `runtime/gif_picker.rs`, `gif_picker.media_cache`, `renderable_thumbnail` gif-remote cache | Account display ledger provider-GIF slot for rows; explicit picker/composer/settings/preview owners with independent consumer tokens (A1/A2) | First committed visible exit detaches/aborts; last consumer drops job/publication/pin; picker close/replacement releases its own token; late completion discarded unless current owner validates | Display caps + GIF cache 128 entries / 24 MiB / 8 MiB entry | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Provider GIFs: the card requests the shared picker cache on mount without a display grant” and “Provider GIFs: a Ready card reported offscreen by its IntersectionObserver keeps a still source attached while paused” (the `paused` branch through the card, byte size below the inline cap, not the `oversize` branch); primary reproduction (cold/warm); planned `display_demand_service` A2 join/release test |
| Custom emoji in body | Mounted `CustomEmojiImage` without ready override asks `requestThumbnail` → service requests image-pack thumbnail via reducer `ImagePackThumbnailRequested` (single-flight/queue) → worker stores bytes + `ImagePackThumbnailUpdated` Ready → `<img loading="lazy" src>` assigned when Ready → row mount/unmount or cache eviction, not visible exit; duplicate inline occurrences request once via store map | Per-instance `CustomEmojiImage` effect; account image-pack fetcher; `image_packs.thumbnails` map | Display ledger image-pack emoji occurrence slot (body path + occurrence); shared job per eligible rendition; ready publication bound to current attachment (A1/A2) | Visible exit/replacement removes grant; last row consumer drops job/publication; renderer never reads store directly; late completion dropped on stale publication | Display caps + pack cache 256 / 16 MiB / 2 MiB entry | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Custom emoji: a mounted instance without a ready override requests a thumbnail on mount; ready rendering still assigns a lazy source”; planned AC3 sharing test |
| Custom emoji in formatted quote | Same `CustomEmojiImage` reached through `renderFormattedBody` for `reply_quote.formatted`; quote row can remain resident while out of viewport → same mount/request/store/attach path → releases only when row unmounts/evicts | Quoting row `TimelineItemRow` + `TimelineMessageBody` + `CustomEmojiImage` | Quote occurrence slot in the same display ledger with quote row identity; quote revalidation stays with #2567 boundary | First visible exit of quoting row; replacement/edit/redaction; last consumer release | Same as body emoji + view/entry/task caps | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Custom emoji…”; planned AC1/AC5 quote-emoji test |
| Custom emoji in reaction | `TimelineItemRow` maps reactions directly to `CustomEmojiImage` with `dataCustomEmojiMxc`; request on mount independent of row visibility/grant → same store/cache path | Reaction chip `TimelineItemRow` + `CustomEmojiImage` | Reaction occurrence slot `reaction:<key>`; shares job with eligible inline/quote rendition | Visible exit/reaction removal/redaction; last consumer release | Same as body emoji + view/entry/task caps | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Custom emoji…”; planned AC3 reaction removal test |
| Standalone-text suppression | `TimelineItemRow` computes `hideStandaloneRemoteGifBody` from `gif_picker.media_cache[url]?.kind === "ready"` (picker map, not display attachment/publication) | `TimelineItemRow` local render condition over picker cache | Derive from current accepted display attachment with matching ready publication; hide link only while the image can actually render | Same edge as the provider-GIF slot: visible exit/refusal/unavailable restores the link body immediately | Same as provider GIF | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — provider GIF card characterization; planned B `timeline-demand-bounds.spec.ts` standalone-GIF test |
| Gallery tiles | `RoomMediaGallery` maps every Ready item in the whole list to `<img loading="lazy">`; only Rust `media_downloads[event_id]` readiness gates attachment; no per-tile visible view or release | `RoomMediaGallery` + gallery-level Rust download commands / event-keyed `media_downloads` | Gallery-owned display view scoped by surface + pane + timeline; visible tile previews only; reuse account ledger; cached preview retained, miss keeps icon (B) | Gallery tile leaves clipped viewport or gallery closes; last gallery/timeline consumer release; pagination stays independent | 8 views (gallery and timeline coexist per surface scope), 256 entries/view, account display caps, cache caps | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Gallery and originals: RoomMediaGallery assigns lazy sources to every Ready item in the whole list”; planned AC1/AC9 gallery walk |
| Viewer adjacent prefetch | `MediaViewer` effect requests selected image, then both adjacent images once selection Ready; keeps `retriedDownloadsRef` session set; original requests are event-keyed in `media_downloads` | `MediaViewer` effect + `TimelineView` legacy `transport.downloadMedia` command + Rust reducer `media_downloads` | Explicit viewer handle per selection/operation (A3); prefetch = 0 adjacent original downloads; selection-triggered fetch only; no historical retry set; state derived from current explicit operations (Lead) | Selection change/close releases outgoing handle; late acquisition after close released immediately; failed selection retried once per selection interval at most | Explicit-reader separation; no speculative prefetch queue; file holds = 64 platform leases | `apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` — “Gallery and originals: the viewer requests both adjacent originals once the selection is ready and keeps a session retry set” and “…failed neighbour is retried once in the same viewer session”; planned AC7 |
| Explicit reader + download hold | `StartOriginal` settles authorization immediately in service; desktop viewer issues download command and `useDownloadedMediaHold` takes separate lease on configured `sourceRef`; reducer inserts event-keyed `media_downloads` | `display_demand_service.rs` `StartOriginal`, `useDownloadedMediaHold`, `linkMediaPort` download commands, `media_downloads` reducer | One Rust owner operation record per explicit viewer/player/document open with pending/owned/versioned bytes and RAII hold; completed read releases file after independent reader owns result (A3/Lead) | Viewer/player close or selection change; failed/cancelled request; logout/authorization loss/redaction override reuse; late arrival after close released; row exit never clears active reader | Explicit-reader path separate from display; 64 platform leases; account task caps count shared display work once | `crates/koushi-core/tests/core/media_ownership_2605.rs` — `repro_2605_reader_lease_capacity_evicts_the_oldest_live_lease`; `display_demand_service` `repro_2605_start_original_settles_authorization_immediately`; planned AC7/AC8 |
| Save-as | Desktop `saveMediaFile` awaits `hold_downloaded_media` before dialog, copies, then `release_downloaded_media` in `finally`; lease is process-wide aged at 30 min from acquisition, capacity evicts oldest live lease; a pending handle cannot currently authorize saving an original it has not acquired | `tauri/linkMediaPort.ts` `saveMediaFile` + `media_cache_budget` lease registry | Accepted save owns its exact original through copy/cancel/failure; native copy progress holds own operation guard until completion; hold lease is session-bound with monotonic renewal and stop at local release (A3) | Save completion/cancellation/failure releases its guard; viewer close does not release accepted save; expiry is backstop; account tab check preserved | 64 platform leases per process; capacity rejects 65th live with typed result preserving first 64; 30 min inactivity expiry, 10 min heartbeat before expiry | `crates/koushi-core/src/timeline/media_cache_budget/tests.rs` — `repro_2605_live_lease_expires_at_the_age_cap_without_renewal`; `apps/desktop/src/backend/tauri/linkMediaPort.test.ts` existing hold-before-dialog test; planned AC7/AC8 |
| Pack metadata + byte cache | Image-pack metadata `ImagePackThumbnailUpdated` inserts by MXC with no eviction bound; GIF metadata reducer cap 128 is separate from byte cache; renderable-thumbnail cache evicts per kind (pack 256/16 MiB/2 MiB; GIF 128/24 MiB/8 MiB) and `Ready` metadata can outlive evicted bytes | `koushi-state` reducer `image_packs.thumbnails` / `gif_picker.media_cache`; core `renderable_thumbnail` process cache | Matching metadata eviction bounded by cache entry cap separately from live requests; adapter workers return candidate, current owner validates/commits bytes/publication/pin; display and cache eviction share revalidated Ready (A1/A2) | Eviction/invalidation removes stale Ready so new valid demand refills; last display/consumer release drops pin; late worker cannot write stale bytes | Pack metadata/cache 256 entries / 16 MiB / 2 MiB entry; GIF metadata/cache 128 / 24 MiB / 8 MiB entry; per-kind byte caps + 96 MiB lease charges; 4 MiB generated-preview rule must not disable valid GIFs | `crates/koushi-state/src/reducer/tests.rs` — `repro_2605_image_pack_thumbnail_metadata_has_no_matching_eviction` and `repro_2605_gif_metadata_reducer_caps_itself_at_128_entries` (reducer side only); `renderable_thumbnail/tests.rs` — `repro_2605_ready_gif_metadata_outlives_its_evicted_bytes`; planned AC6 |
| No-port fallback | `TimelineView` checks `transport.displayDemand`; without port, effects call legacy `downloadMedia` for inline/file and `requestReplyQuoteThumbnail` for quotes from same display slots; no port means no grant/attachment fence and no typed release | `TimelineView` no-port compatibility effects + legacy transport commands + reducer `media_downloads` | A supported compatibility adapter obeys the same replace/release/current-consumer contract; missing port never triggers unowned automatic requests; explicit composer targets preserved outside viewport (Lead/A2) | Port loss/reconnect/startup closes the adapter path through the same release path; retained legacy paths prove equivalent cleanup | Same display caps where adapter participates; legacy path remains bounded by reducer/cache limits | `apps/desktop/src/components/TimelineView.media.test.tsx` — “no-port transport still issues legacy automatic requests for inline media and quotes”; planned AC5 port-loss/no-port equivalence test |
| Interim quote marks | `ReplyQuoteReleaseMarks::on_release` records `kept_for_interim` when an interim registration is consumed while a resident row still quotes; sweep runs only from normal relay diff batch, so projection-replacement recovery paths can retain mark/pin until a later sweep | `timeline/media.rs` release marks + relay post-diff sweep + actor quote task map/pin | Retire interim bookkeeping after all transports migrate; recovery/revalidation sweeps coordinated with #2567; one shared release path for replace/reset/close/expiry/disconnect/logout (Lead) | Resident quoting row leaves or explicit sweep; close/expiry/disconnect/logout; late worker completion dropped when no live consumer | Mark count bounded by live quote consumers; no history-sized mark map (`release_marks_do_not_grow_with_quote_churn`) | `crates/koushi-core/src/timeline/media/tests.rs` — `repro_2605_interim_quote_mark_persists_until_an_explicit_sweep`; #2567 owns recovery-sweep coverage |
| Quote revalidation | `DisplayDemandLedger::revalidate_display` skips grants whose `work.rendition.is_quote()`; generic profile/redaction/lag revalidation therefore does not revoke a quote grant; quote recovery/old-writer semantics stay in #2567 boundary | `display_demand.rs::revalidate_display` + #2567 reply-quote recovery paths | Keep quote revalidation independently verifiable with #2567; new purpose work must validate exact projected formatted/reaction/quote node before I/O and revalidate on edits/redaction/policy/generation (A1) | Quote slot replacement/close/expiry/revalidation through its own owner path; #2567 sweep clears kept marks/pins; late old-writer result discarded | Same view/entry/task caps | `crates/koushi-core/src/display_demand_service/tests/resources.rs` — `repro_2605_quote_grant_skips_generic_display_revalidation`; planned AC5 edit/redaction/quote revalidation test |

### Entry-point rows

Every remaining entry point gets one row. "Check" names the existing test that
covers the current behavior, if any, and the planned A/B test (AC numbers from
the list below); "none yet" means stage 0 adds no reproduction for it and the
planned test is its first automated check.

| Entry point | Existing owner | Target owner | Release edge | Cap | Check (current; planned) |
| --- | --- | --- | --- | --- | --- |
| **Display slots** | | | | | |
| Inline image media | `collectDisplaySlots` `inline`/`inlineMedia` → display ledger grant | Same ledger slot (unchanged) | First committed visible exit (replace without the slot); last consumer drops work/pin | Display caps; 4 MiB preview entry | `TimelineView.media.test.tsx` “routes automatic previews through the pane demand set”; `tests/core/media_ownership_2605.rs`; AC1/AC2 |
| Matrix GIFs and stickers (`m.image` GIF, `m.sticker`) | `inline`/`inlineMedia` slot (Image and Sticker kinds), rendered by `TimelineMedia` / `AnimatedGifImage` | Same slot; animated playback only while the slot is granted and visible | First committed visible exit detaches animated and still source | Display caps; 4 MiB preview entry | `collectDisplaySlots` case (Existing ownership); AC1/AC2 |
| File previews (text/PDF thumbnail) | `file`/`filePreview` slot; PDF thumbnail queue `pdfThumbnailQueue.ts` | Same slot; PDF render job owned by the slot's attachment | Visible exit aborts the queued render and revokes its object URL once | Display caps; 16 MiB PDF job reservation; 8 MiB auto-thumbnail source | `TimelineView.media.test.tsx` “routes automatic previews…”; AC2/AC6 |
| Row quote thumbnail | `quote`/`quoteThumbnail` slot; quote rendition excluded from generic revalidation | Same slot; revalidation coordinated with #2567 | Quoting row's first visible exit | Display caps | `resources.rs` `repro_2605_quote_grant_skips_generic_display_revalidation`; `TimelineView.quoteDemand2545.test.tsx`; AC1/AC5 |
| Composer quote thumbnail | `composer`/`quoteThumbnail` slot, demanded independent of viewport | Composer-lifetime consumer of the same work | Composer dismissal / reply cancel | Display caps | Existing ownership case; AC3/AC5 |
| Avatars (row senders) | `avatar` slot when avatar downloads enabled | Same slot | Row visible exit | Display caps; avatar cache 256 / 8 MiB / 256 KiB | `resources.rs` `two_panes_share_one_avatar_until_the_last_consumer_leaves`; AC1/AC3 |
| Read-receipt avatars | `receipt:<n>`/`receiptImage` slot | Same slot | Row visible exit or receipt list change | Display caps; avatar cache | `resources.rs` `media_receipts_and_links_are_owned_by_the_view_and_expire_together`; AC1 |
| Link-preview images | `link:<n>`/`linkPreview` slot (state ready) | Same slot | Row visible exit or preview hidden | Display caps; link-preview cache 256 / 32 MiB / 32 MiB | Same `resources.rs` test; AC1 |
| **Non-row GIF/emoji users** | | | | | |
| GIF picker grid (`GifPicker`) | Picker requests via `fetchRemoteGifMedia` into app-scope `gif_picker.media_cache` | Picker consumer token per visible tile on the account ledger | Picker close or tile scrolled out; last consumer drops pin | GIF cache 128 / 24 MiB / 8 MiB | `GifPicker.test.tsx` (behavior only); AC3 |
| Emoji/sticker picker (`EmojiPicker`, `StickerPicker`) | `CustomEmojiImage` per tile → `requestThumbnail` | Picker consumer token per visible tile | Picker close / tile exit | Pack cache 256 / 16 MiB / 2 MiB | `StickerPicker.test.tsx` (behavior only); AC3 |
| Composer (custom emoji chips, GIF/upload preview) | `composer.tsx` `CustomEmojiImage` and `AnimatedGifImage` | Composer-lifetime consumer token | Draft clear/send/dismiss | Pack or GIF cache | `composer.gifUpload.test.tsx` (behavior only); AC5 |
| Settings (`ImagePacksSection`) | `CustomEmojiImage` per pack image | Per-visible-tile consumers in one bounded settings scope | Tile scrolled out or settings panel close; last consumer drops pin | Bounded settings scope + pack cache 256 / 16 MiB / 2 MiB | none yet; AC3 |
| Upload staging preview dialog (`dialogs.tsx`) | `AnimatedGifImage` / `<img>` on a local `previewUrl` (renderer-owned) | Dialog-lifetime owner of its object URL | Dialog close revokes the URL once | Local blob only (no cache) | none yet; AC2 |
| **Explicit readers** (each its own handle and lease; a row exit never releases them) | | | | | |
| Inline players (`InlineMediaPlayer`, audio/video in `TimelineMedia`) | `TimelineMedia` `useDownloadedMediaHold` + download command on play | Explicit player operation (A3) | Player stop/close; row exit does not end an accepted play | 64 platform leases | `InlineMediaPlayer.test.tsx` (behavior only); AC7/AC8 |
| Direct open (`MediaViewer` from a row) | `MediaViewer` effect + `media_downloads` + `useDownloadedMediaHold` | Explicit viewer handle per selection (A3) | Selection change / close | 64 leases; no prefetch | Viewer cases in `mediaOwnershipReproduction2605.test.tsx`; AC7 |
| Quoted open (open from a reply quote) | `TimelineView` `openQuotedMedia`: opens the viewer if Ready, else legacy `downloadMedia` for the quoted event (pending quoted viewer) | Separate explicit handle; does not inherit the quote slot's grant | Viewer close | 64 leases | none yet; AC7 |
| Gallery launch (`RoomMediaGallery` → viewer/reader) | `onRegisterOpenGalleryItem` → `TimelineView` reader routing | Explicit handle per launch | Reader close | 64 leases | `TimelineView.media.test.tsx` “routes a gallery-launched audio attachment…”; AC7 |
| PDF reader (`MediaPdfViewerDialog`) | Download command + hold; renderer-side PDF document | Explicit reader operation | Dialog close releases hold and destroys the document | 64 leases | `TimelineView.pdfViewer.test.tsx` (behavior only); AC7/AC8 |
| Text reader (`MediaTextPreviewDialog`) | `readMediaBytes` on a ready `source_ref` | Explicit reader operation | Dialog close | 64 leases | none yet; AC7 |
| Markdown reader (`MarkdownDocumentPanel`) | `readMediaBytes` on a ready `source_ref` | Explicit reader operation | Panel close | 64 leases | `MarkdownDocumentPanel.test.tsx` (behavior only); AC7 |
| `MarkdownDocumentDiffPanel` — previous side | `previousDownload.source_ref` read by `readMediaMarkdownDiff` | Own explicit handle for the previous revision | Panel close / revision change; independent of the current side | 64 leases (one each side) | `MarkdownDocumentDiffPanel.test.tsx` (behavior only); AC7 |
| `MarkdownDocumentDiffPanel` — current side | `currentDownload.source_ref` read by the same call | Own explicit handle for the current revision | Same, independently | 64 leases | Same; AC7 |
| Save-as | See frozen table row | — | — | — | See frozen table |
| Copy (`onCopyText` from message bodies, code blocks and the Markdown reader) | `navigator.clipboard.writeText` of text already read by its reader; no byte hold of its own | Explicit copy operation that reads through the owning reader's handle and holds nothing after the write settles | Write completion/failure; never extends the reader's handle | 64 leases (shared with its reader) | none yet; AC7 |
| **Surfaces and transports** | | | | | |
| Thread view (`TimelineView` thread key) | Own display view per pane + thread timeline key | Same ledger, own view scope | View close/expiry | 8 views / connection | `TimelineView.threads.test.tsx` (behavior only); AC1 |
| Focused (permalink) view | Own display view per focused key | Same ledger, own view scope | View close/expiry | 8 views | `TimelineView.quoteDemand2545.test.tsx` “a distant pinned target…”; AC1 |
| Nested renderers (quotes inside formatted bodies, quoted formatted emoji) | `renderFormattedBody` → `CustomEmojiImage` outside any slot | Occurrence slots under the row (`quote:emoji:<n>`) | Row visible exit | Row's entry share of 256 / view | Primary reproduction (quoted emoji); AC5 |
| Gallery and timeline coexisting | Gallery tiles outside the ledger; timeline view on the ledger | Gallery-owned view + timeline view sharing work | Each view's own exit; last consumer releases | 8 views; shared work counted once | Gallery case; AC1/AC9 |
| No-port / legacy transport | See frozen table row | — | — | — | See frozen table |

### #2567 boundary

#2567 owns the reply-quote recovery sweep across `relay.rs`, `outbound_send.rs`
and `navigation.rs`, and the old-writer release actor test. Stage 0 does not
touch those files, does not change `display_demand.rs` production code, and
does not merge quote revalidation into the generic display revalidation path.
The quote-mark and quote-revalidation reproductions above stay independent of
the #2567 sweep so both issues remain separately verifiable.

`crates/koushi-core/src/timeline/media/release_actor_tests.rs` is shared with
open PR #2606 (`fix/2567-reply-quote-recovery`), which edits it together with
`relay.rs`, `outbound_send.rs`, `navigation.rs`, `actor.rs` and `media.rs`.
Stage 0 does not touch it. #2606 lands first; A3 then adds the planned AC7 test
(`ac7_thousand_selection_walk_retains_only_current_reader_and_active_save`) as a
new test function appended after #2606's tests, reusing its harness without
editing #2606's functions. If A3 must start before #2606 merges, the AC7 test
goes into a sibling module (`timeline/media/reader_walk_tests.rs`) instead, and
is moved after #2606 lands, so neither PR edits the other's hunks.

## Acceptance criteria → one planned automated check each

The nine items are quoted verbatim from issue #2605; each names exactly one
planned test implemented in A/B. All nine can be automated. Native WebKit
surface retention is not an AC and remains #2531.

- [ ] **AC1 · Visibility.** For room, thread, focused view and gallery, compare demand with an independently computed ordered set of eligible visible slots capped at 256. Exercise partial intersection, overscan-only, a jump, width change, hidden pane, zero height, missing measurement and unmount. Test cold and warm caches. Non-visible, refused and over-cap slots issue zero new automatic requests and own zero sources. Pending/deferred slots attach nothing. Positive controls show every eligible visible kind actually renders.
  - Planned test: `apps/desktop/e2e/timeline-demand-bounds.spec.ts` — `ac1_visibility_matches_ordered_eligible_slots_across_pane_thread_focused_and_gallery`.
- [ ] **AC2 · Immediate detach.** Hold IPC acknowledgement. At the first committed exit, the departing slot has no live attachment, animated or still source, player, owned URL, preview payload, probe, observer or media callback. Abort cancellable reads, remove queued jobs and revoke each owned object URL exactly once. Keep the layout shell. On accepted withdrawal, remove its grants and deferred work. After settlement the retired owner has zero publications, reservations, pins, handles, retries and unsettled tasks.
  - Planned test: `apps/desktop/e2e/timeline-resource-lifetime.spec.ts` — `ac2_first_committed_exit_detaches_departing_slot_while_ipc_ack_is_held`.
- [ ] **AC3 · Sharing.** Render one emoji twice in a body in pane A, once in a reaction in pane B and once in an independent picker with the same rendition. Count four uses, one fetch and one underlying cache entry. Release in both orders. The row publication ends with the last row use. The final remaining user still renders. Its release drops all live holds. Repeat for shared GIF, row plus composer quote, gallery plus viewer and viewer plus save. Replacing a set with the same shared key must not restart work.
  - Planned test: `crates/koushi-core/tests/core/display_demand.rs` — `ac3_shared_rendition_uses_one_job_and_cache_entry_across_rows_picker_and_save`.
- [ ] **AC4 · Fences.** Block an actual worker before publication. Exercise A → empty → A before acknowledgement, stale success and failure, duplicate close, reordered revisions, source replacement under the same event ID, redaction, reconnect, actor restart and same-account re-login. Re-entry receives a fresh attachment. Old results cannot attach, write cache bytes, change newer state or release a newer pin. Exercise two accounts with identical input keys. Test renew at 20 s, lost close and expiry at 60 s since the last accepted view refresh. No future traffic is needed to clean up.
  - Planned test: `crates/koushi-core/src/display_demand_service/tests/resources.rs` — `ac4_fences_blocked_worker_reentry_redaction_restart_relogin_and_two_accounts`.
- [ ] **AC5 · Authorization and compatibility.** Reject mismatched slot/path/revision, unprojected MXC, disabled or disallowed provider, and unknown or stale gallery sources before I/O. Hidden spoiler emoji have zero demand until reveal. Disable the provider mid-fetch and verify zero subsequent publication. Exercise a quoted formatted emoji, repeated emoji, local echo replacement, reaction removal, composer dismissal and picker close. Prove no fallback download in demand mode, including startup, rejection and reconnect. For each retained no-port path prove equivalent cleanup. Link the #2567 recovery results or supply equivalent coverage for any replaced paths.
  - Planned test: `crates/koushi-core/src/display_demand_service/tests/resources.rs` — `ac5_rejects_unprojected_disallowed_and_spoiler_hidden_demand_and_cleans_no_port_paths`.
- [ ] **AC6 · Bounds.** Exercise 8/9 views, 256/257 entries, 6/7 active and 16/17 unsettled jobs with mixed kinds. The renderer trims, an oversized direct replacement empties that view, excess work defers without blocking acknowledgement, and cancelled work remains counted until settlement. Verify fair resumption and no duplicate charge. Prove display-budget and independent-lease saturation at the byte limit and one byte over, including the documented lone oversized original exception. Test pack cache 256 entries / 16 MiB / 2 MiB per entry and GIF cache 128 / 24 MiB / 8 MiB at each independent limit and one beyond. Check pinned saturation, eviction, stale Ready recovery, repeated failures, no refetch loop and a valid GIF over 4 MiB.
  - Planned test: `crates/koushi-core/tests/core/display_demand.rs` — `ac6_bounds_views_entries_tasks_disk_and_thumbnail_caches_at_each_limit`.
- [ ] **AC7 · Explicit readers.** Walk 1,000 distinct selections with the gallery closed. After each settle, only the current selection and independently active operations may retain download state. No previous/next original request occurs before selection. Verify missing, failed, retried and cancelled reads. Close the viewer during a save, replace the source and force an over-budget pass. The accepted save reads the old original byte-for-byte, new opens see only the new original, and the last close removes both holds. Verify no preview is ever saved as the original.
  - Planned test: `crates/koushi-core/src/timeline/media/release_actor_tests.rs` — `ac7_thousand_selection_walk_retains_only_current_reader_and_active_save`.
- [ ] **AC8 · Lease boundaries.** With 64 live holds the next acquisition fails without evicting any. Release one and retry successfully. Check one tick before expiry and exactly at expiry, a renewed reader surviving past the original deadline, lost renewal, duplicate or foreign release, late acquisition after close, dialog cancel, copy failure, disconnect, logout and shutdown. Verify actual managed file readability during a forced budget pass and eligibility for eviction after the final release and residency window.
  - Planned test: `crates/koushi-core/src/timeline/media_cache_budget/tests.rs` — `ac8_lease_capacity_renewal_expiry_foreign_release_and_managed_file_readability`.
  - Real command/state path (session-epoch-bound leases through `AccountRuntimeManager`, the state the Tauri `hold_downloaded_media` / `renew_downloaded_media_lease` / `release_downloaded_media` commands call, with a fake monotonic clock): `crates/koushi-core/src/account_runtime_manager/tests.rs` — `ac8_leases_follow_the_account_session_through_the_manager_path`.
- [ ] **AC9 · Long walk and regression guard.** Extend `timeline-demand-bounds.spec.ts` with mixed synthetic 100 / 1,000 / 10,000 row walks at identical geometry. Return to the exact initial viewport and also close all consumers. Separately scroll a gallery with more ready items than fit. At each settled return require the same live owner sets and per-kind counts as the starting viewport, zero retired work and no history-sized map or queue. At full close require zero live media resources. Report bounded cache entries/bytes separately. Count DOM sources, Blob count/bytes, players, reads, pending/retiring jobs, published entries, pinned bytes and leases. Include a positive control for every probe and a failing bypass fixture. Preserve anchoring, focus, pagination, accessibility, IME and drafts.
  - Planned test: `apps/desktop/e2e/timeline-demand-bounds.spec.ts` — `ac9_long_walk_returns_same_live_owner_sets_and_closes_to_zero_media`.

## Policy decisions (verbatim from #2605; no values changed here)

- **Viewer.** Default to zero speculative original downloads for unselected neighbours. This changes the optimization in #1810. Keep swipe/keyboard navigation, thumbnails, selection-triggered fetch, counters and older-page loading. Existing cache bytes may remain unpinned. Do not introduce a hidden prefetch queue.
- **File holds.** Keep the existing 64 platform lease limit per process. Reclaim expired leases first. Reject the 65th live acquisition with a typed capacity result and preserve the first 64. Renew only for a live external reader before 30 minutes of inactivity, using a 10-minute heartbeat. Expire at 30 minutes since last accepted renewal even without further writes. Use monotonic time and session-bound tokens. A native copy in progress holds its own operation guard until completion. Stop renewal at local release. A lost renderer cancels unaccepted work and releases its leases, with expiry as the backstop.
- **Budgets.** Keep 8 views per renderer connection, 256 entries per view, 6 active and 16 unsettled display tasks per account. Preserve the existing fair order, shared task places, 256 MiB display disk reservation rules and explicit-reader separation. Keep the 512 MiB unpinned disk target and 300 s minimum residency. Do not interpret those as a live memory limit. Keep the [per-kind thumbnail budgets](https://github.com/shinaoka/koushi-matrix/blob/31420555fb3f9b1b04a35d5d25ef9a0f7567eb9d/crates/koushi-core/src/renderable_thumbnail.rs#L20-L32) including 96 MiB independent lease charges. Bound idle Ready/Failed metadata by the matching cache entry cap, separately from live requests. Provider GIFs retain their 8 MiB limit in their own cache class. The 4 MiB generated-preview rule must not silently disable valid GIFs.

Proposal → review lines (issue values remain the plan; the review decides, and
the lead asks the owner before implementation):

- Viewer: proposal → review: none — keep adjacent prefetch = 0. The reproduction confirms current main prefetches both neighbours and keeps a session retry set; review should confirm deleting that optimization and retry set is intended.
- File holds: proposal → review: none — keep typed capacity rejection at 65th plus 10-minute heartbeat / 30-minute inactivity renewal. The reproduction confirms current main has no renewal API and evicts the oldest live lease; review should confirm the renewal/token surface before A3.
- Budgets: proposal → review: none — keep all stated values. The reproduction confirms current main has an unbounded image-pack metadata map and separate 128-entry GIF metadata/byte caches; review should confirm matching metadata eviction is added without changing the stated numeric caps or the 4 MiB GIF rule.

## Primary reproduction

`apps/desktop/src/components/mediaOwnershipReproduction2605.test.tsx` —
“#2605 stage-0 primary reproduction: a mounted overscan row” has two cases,
**cold caches** and **warm caches**. One `TimelineView` (20 rows, 60 px each,
300 px viewport) opens at its live edge with the target row on screen. The row
holds a provider GIF card, two identical inline custom emoji in its formatted
body, a quoted custom emoji (`reply_quote.formatted`) and a custom-emoji
reaction, all the same MXC. The display-demand port is the headless fake Core
with every `replace` acknowledgement held. The row is then scrolled one
screen down (out of the measured viewport, still mounted in the overscan) and
back. The cold case also publishes Ready into both caches while the row is
offscreen. Each phase records three ledgers separately:

| Ledger | Cold (current main) | Warm (current main) |
| --- | --- | --- |
| Network/cache requests (`requestThumbnail`, `fetchRemoteGifMedia`) | 5 on mount: 4 emoji requests for one rendition (one per instance) + 1 GIF; none withdrawn on exit, none added on re-entry | 0 |
| DOM `src` assignments on the row's `<img>` | None until Ready; the offscreen completion assigns all 5 (4 emoji + GIF still) to the offscreen row; re-entry switches only the GIF to animated | 5 on mount (GIF still, then animated once observed); exit switches only the GIF to still; the 4 emoji sources stay attached offscreen |
| Display-demand grant/lease calls | 1 replace in flight, 0 entries for the row's five media, 0 media handles, 0 legacy downloads | Same |

What the headless run cannot reproduce, and why:

- **Actual network and Rust worker I/O.** jsdom has no `koushi-thumbnail://`
  protocol and no Rust worker; the test records the requests that reach the
  transport/runtime boundary and simulates completion by publishing Ready into
  the store. The worker-side single-flight (does the reducer collapse the four
  emoji requests into one fetch?) is covered on the Rust side by the shared
  caches rows, not by this test.
- **Real layout and IntersectionObserver.** Geometry is mocked
  (`mockTimelineRects`) and the observer is driven by the test to mirror it;
  the GIF's 120 px `rootMargin` is not exercised.
- **Image decode and WebKit surface retention.** A DOM `src` assignment is
  observed, not the browser's fetch/decode or retained surface (#2531).
- **The real Rust ledger's view of these media.** The fake Core receives no
  entry for them because no display purpose exists for provider GIFs or
  custom emoji; the absence is the finding. Ledger behavior for existing
  purposes is in the Rust rows below.
- **Release of a held acknowledgement on scroll.** With the acknowledgement
  held the view issues no further replace, so this test cannot show what a
  committed exit would send; AC2 (`timeline-resource-lifetime.spec.ts`)
  covers it in a browser.

## Reproduction list (current main at 31420555f)

These isolate one mechanism each and support the primary reproduction above;
they are not a substitute for it. All are characterizing and currently **pass**; commands
were run from the repository root unless noted. `CARGO_BUILD_JOBS=8
RUST_TEST_THREADS=4` and `KACHE_EXPLAIN_MISS=1` were used for Cargo.

| Investigation row | Command | Result | What it shows |
| --- | --- | --- | --- |
| Existing ownership | `cargo test -p koushi-core --test core media_ownership_2605` and `cd apps/desktop && ./node_modules/.bin/vitest run src/components/mediaOwnershipReproduction2605.test.tsx` | PASS (2 core tests; 9 UI tests incl. the 2 primary cases) | Two pane views share one ledger work; last consumer close releases grants. `collectDisplaySlots` covers composer/row quotes, inline media, avatar, receipt and link preview, but has no provider-GIF slot. |
| Provider GIFs | `cd apps/desktop && ./node_modules/.bin/vitest run src/components/mediaOwnershipReproduction2605.test.tsx` (Provider GIFs cases) | PASS | Card fetches picker cache on mount with no display grant/attachment (exact call list); a Ready card whose IntersectionObserver reports it offscreen is `paused` (not `oversize`) and keeps its still `src` attached. |
| Custom emoji | Same vitest file (Custom emoji case) | PASS | Mounted `CustomEmojiImage` without ready override calls `requestThumbnail` on mount; ready render assigns lazy `src`. |
| Shared caches | `cargo test -p koushi-state --lib repro_2605` and `cargo test -p koushi-core --lib repro_2605` | PASS (2 state tests; 9 core lib tests incl. 3 cap-constant tests and the 5 MiB / 8 MiB+1 provider-GIF behavioural test) | Image-pack metadata grows to 300 entries with no matching eviction; the reducer caps GIF metadata at 128 on its own; a Ready GIF record survives eviction of its bytes from the 128-entry byte cache; a valid 5 MiB GIF is admitted as Ready and pinnable in `GifRemote`, refused as `TooLarge` by `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`, and refused above 8 MiB with `RenderableThumbnailStoreError::TooLarge`. |
| Gallery and originals | Same vitest file (Gallery and originals cases) | PASS | Gallery assigns lazy `src` to all three Ready list items without viewport scoping; viewer requests exactly the two adjacent originals (not the Ready selection) once selection Ready, and retries each failed neighbour exactly once across repeated state updates. |
| Actual reader ownership | `cargo test -p koushi-core --test core media_ownership_2605`, `cargo test -p koushi-core --lib repro_2605` | PASS | 65th live lease evicts lease 0 (no capacity result); live lease expires at the 30-minute age cap with no renewal; service settles explicit `StartOriginal` authorization immediately without dispatching pending work. |
| Compatibility | `cd apps/desktop && ./node_modules/.bin/vitest run src/components/TimelineView.media.test.tsx -t "stage-0 compatibility"` and `cargo test -p koushi-core --lib repro_2605` | PASS | No-port transport still issues legacy `downloadMedia` and `requestReplyQuoteThumbnail` automatic requests; interim quote mark persists until explicit sweep; a quote grant whose source is Replaced survives revalidation while an avatar grant revoked in the same pass shows the pass ran. |

## Files untouched for #2567 independence

Stage 0 did not touch `crates/koushi-core/src/timeline/relay.rs`,
`crates/koushi-core/src/timeline/outbound_send.rs`,
`crates/koushi-core/src/timeline/navigation.rs`,
`crates/koushi-core/src/timeline/media/release_actor_tests.rs`, or the
production code of `crates/koushi-core/src/display_demand.rs` and
`crates/koushi-core/src/timeline/media.rs`. The new reproduction tests in
`crates/koushi-core/src/timeline/media/tests.rs` cover only the existing release
mark/sweep unit and do not replace or pre-empt #2567's recovery-sweep tests.
