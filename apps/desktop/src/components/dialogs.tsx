import { createTrackedObjectURL, revokeTrackedObjectURL } from "../domain/objectUrlDiagnostics";
import { ModalDialog, NativeModal } from "./ModalDialog";
// Dialog components extracted from App.tsx.
// Imports: React, lucide-react, i18n, domain types, uiShared.

import {
  type DragEvent,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState
} from "react";
import {
  Copy,
  Download,
  FileText,
  Image as ImageIcon,
  ShieldCheck,
  X
} from "lucide-react";
import { type MessageId, t, tCount } from "../i18n/messages";
import { AnimatedGifImage, isGifMimeType } from "./AnimatedGifImage";
import { uiNumberFormat } from "../domain/intlFormatCache";
import type {
  CreateRoomVisibility,
  RoomAddressAvailabilityState,
  RoomAddressPreview,
  DirectoryPreviewState,
  InviteDestinationKind,
  InviteScopeSelection,
  InviteTargetCandidateStatus,
  InviteWorkflowState,
  ResolveComposerKeyAction,
  ComposerDocument,
  SpaceLeaveCandidate,
  SuggestedRoomsOffer,
  StagedUploadFormatChoice,
  StagedUploadItem,
  StagedUploadOutputSelection,
  StagedUploadResizeChoice,
  CreateRoomAccessPreview,
  RoomAccessDraft,
  RoomAccessDraftCommand,
  RoomJoinRule,
  RoomHistoryVisibility,
  CreateRoomAccessRejection
} from "../domain/types";
import { outcomeLineText } from "./AccessChoiceDetail";
import type { MentionCandidate } from "../domain/projectionTypes";
import {
  ICON_SIZE,
  formatUploadBytes,
  formatUploadDimensions,
  operationFailureLabel,
  type ImageUploadVariantKindPayload,
  type ImageCompressionPlan
} from "../app/uiShared";
import { ImeSafeForm, ImeTextField, type ImeInlineMentionEditorHandle } from "./ImeTextControl";
import { Composer } from "./composer";
import { FloatingLayer } from "./floatingLayer";
import { Tooltip } from "./Tooltip";
import { documentFromText } from "../domain/composerDocument";
import {
  attachmentTransferHasFiles,
  filesFromAttachmentTransfer,
  ingestAttachmentFiles
} from "../domain/attachmentIngestion";
import {
  claimNativeDroppedFiles,
  subscribeNativeFileDrops,
  type NativeFileDropEvent
} from "../backend/nativeFileDropRuntime";
import { useStableEvent } from "./useStableEvent";
import { diagnosticReportPreview } from "../domain/diagnostics";
import { roomListItemLabel, spaceChildLabel } from "../domain/roomDisplayLabel";

async function writeClipboardText(value: string): Promise<void> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(value);
  }
}

// ===== ResetLocalDataConfirmationDialog =====

export function ResetLocalDataConfirmationDialog({
  isBusy,
  onCancel,
  onConfirm,
  title = t("settings.resetLocalData"),
  copy = t("settings.resetLocalDataConfirm"),
  confirmLabel = t("settings.resetLocalData")
}: {
  isBusy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
  title?: string;
  copy?: string;
  confirmLabel?: string;
}) {
  return (
    <ModalDialog title={title} className="confirmation-modal" showCloseButton={false} dismissible={!isBusy} onClose={onCancel}>
      <div className="confirmation-content">
        <p>{copy}</p>
        <div className="dialog-actions">
          <button type="button" className="dialog-button" disabled={isBusy} onClick={onCancel}>
            {t("action.cancel")}
          </button>
          <button type="button" className="dialog-button danger" disabled={isBusy} onClick={onConfirm}>
            {confirmLabel}
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}

// ===== SuggestedRoomsDialog =====

/**
 * Issue #1410: the one-time offer to join a newly joined Space's suggested
 * rooms. The rooms are Rust's `SpaceChildrenState.suggested_offer`; the join
 * command carries no room list, so this dialog can neither widen nor narrow
 * what is joined. Nothing is joined until the user chooses Join all.
 */
export function SuggestedRoomsDialog({
  offer,
  spaceName,
  onJoinAll,
  onDismiss
}: {
  offer: Exclude<SuggestedRoomsOffer, { kind: "none" }>;
  spaceName: string;
  onJoinAll: () => void;
  onDismiss: () => void;
}) {
  if (offer.kind === "completed") {
    return (
      <ModalDialog
        title={t("suggestedRooms.resultTitle")}
        className="confirmation-modal"
        showCloseButton={false}
        onClose={onDismiss}
      >
        <div className="confirmation-content leave-space-content">
          <p>{t("suggestedRooms.resultCopy")}</p>
          <ul className="leave-space-rooms" aria-label={t("suggestedRooms.listLabel")}>
            {offer.results.map((result) => (
              <li className="suggested-room-result" key={result.room_id}>
                <span className="leave-space-room-name" dir="auto">
                  {spaceChildLabel(result)}
                </span>
                <span
                  className={`leave-space-room-note ${result.failure ? "is-failed" : ""}`}
                >
                  {result.failure
                    ? t("suggestedRooms.failed", { reason: operationFailureLabel(result.failure) })
                    : t("suggestedRooms.joined")}
                </span>
              </li>
            ))}
          </ul>
          <div className="dialog-actions">
            <button type="button" className="dialog-button primary" onClick={onDismiss}>
              {t("suggestedRooms.done")}
            </button>
          </div>
        </div>
      </ModalDialog>
    );
  }
  const isJoining = offer.kind === "joining";
  return (
    <ModalDialog
      title={t("suggestedRooms.offerTitle", { space: spaceName })}
      className="confirmation-modal"
      showCloseButton={false}
      dismissible={!isJoining}
      onClose={onDismiss}
    >
      <div className="confirmation-content leave-space-content">
        <p>{t("suggestedRooms.offerCopy")}</p>
        <ul className="leave-space-rooms" aria-label={t("suggestedRooms.listLabel")}>
          {offer.rooms.map((room) => (
            <li className="suggested-room-result" key={room.room_id}>
              <span className="leave-space-room-name" dir="auto">
                {spaceChildLabel(room)}
              </span>
            </li>
          ))}
        </ul>
        <div className="dialog-actions">
          <button type="button" className="dialog-button" disabled={isJoining} onClick={onDismiss}>
            {t("suggestedRooms.skip")}
          </button>
          <button
            type="button"
            className="dialog-button primary"
            disabled={isJoining}
            aria-busy={isJoining || undefined}
            onClick={onJoinAll}
          >
            {isJoining ? t("suggestedRooms.joining") : t("suggestedRooms.joinAll")}
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}

// ===== LeaveSpaceDialog =====

export type LeaveSpaceChildChoice = "none" | "all" | "selected";

/**
 * Space-leave confirmation. The candidate rooms are the Rust projection
 * `SpaceRailItem.leave_candidates`; React owns only the user's choice and
 * passes the chosen room IDs to the Rust `leave_space` command, which
 * re-admits them against the same projection.
 */
export function LeaveSpaceDialog({
  spaceName,
  candidates,
  isBusy,
  onCancel,
  onConfirm
}: {
  spaceName: string;
  candidates: SpaceLeaveCandidate[];
  isBusy: boolean;
  onCancel: () => void;
  onConfirm: (childRoomIds: string[]) => void;
}) {
  const [choice, setChoice] = useState<LeaveSpaceChildChoice>("none");
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const chosenRoomIds =
    choice === "all"
      ? candidates.map((candidate) => candidate.room_id)
      : choice === "selected"
        ? candidates
            .map((candidate) => candidate.room_id)
            .filter((roomId) => selected.has(roomId))
        : [];
  const toggle = (roomId: string) => {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(roomId)) {
        next.delete(roomId);
      } else {
        next.add(roomId);
      }
      return next;
    });
  };
  return (
    <ModalDialog
      title={t("space.leaveConfirmTitle", { name: spaceName })}
      className="confirmation-modal"
      showCloseButton={false}
      onClose={onCancel}
    >
      <div className="confirmation-content leave-space-content">
        <p>
          {t(candidates.length > 0 ? "space.leaveConfirmCopy" : "space.leaveConfirmCopyNoRooms", {
            name: spaceName
          })}
        </p>
        {candidates.length > 0 ? (
          <div className="leave-space-choices" role="radiogroup" aria-label={t("space.leaveRoomsChoice")}>
            <label className="create-room-option">
              <input
                type="radio"
                name="leave-space-children"
                checked={choice === "none"}
                disabled={isBusy}
                onChange={() => setChoice("none")}
              />
              <span>{t("space.leaveSpaceOnly")}</span>
            </label>
            <label className="create-room-option">
              <input
                type="radio"
                name="leave-space-children"
                checked={choice === "all"}
                disabled={isBusy}
                onChange={() => setChoice("all")}
              />
              <span>{t("space.leaveAllRooms", { count: candidates.length })}</span>
            </label>
            <label className="create-room-option">
              <input
                type="radio"
                name="leave-space-children"
                checked={choice === "selected"}
                disabled={isBusy}
                onChange={() => setChoice("selected")}
              />
              <span>{t("space.leaveSelectedRooms")}</span>
            </label>
          </div>
        ) : null}
        {choice !== "none" ? (
          <ul className="leave-space-rooms" aria-label={t("space.leaveRoomsList")}>
            {candidates.map((candidate) => {
              const label = roomListItemLabel(candidate);
              return (
                <li key={candidate.room_id}>
                  <label className="leave-space-room">
                    <input
                      type="checkbox"
                      checked={choice === "all" || selected.has(candidate.room_id)}
                      disabled={isBusy || choice === "all"}
                      onChange={() => toggle(candidate.room_id)}
                    />
                    <span className="leave-space-room-name">{label}</span>
                    {candidate.in_other_space ? (
                      <span className="leave-space-room-note">{t("space.leaveRoomInOtherSpace")}</span>
                    ) : null}
                  </label>
                </li>
              );
            })}
          </ul>
        ) : null}
        <div className="dialog-actions">
          <button type="button" className="dialog-button" onClick={onCancel}>
            {t("action.cancel")}
          </button>
          <button
            type="button"
            className="dialog-button danger"
            disabled={isBusy}
            onClick={() => onConfirm(chosenRoomIds)}
          >
            {chosenRoomIds.length > 0
              ? t("space.leaveConfirmActionWithRooms", { count: chosenRoomIds.length })
              : t("space.leaveConfirmAction")}
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}

// ===== CreateEntityDialog =====

function createAccessRejectionText(rejection: CreateRoomAccessRejection): string {
  switch (rejection) {
    case "publicWithRestrictedAccess":
      return t("room.accessRejectionPublicWithRestrictedAccess");
    case "explicitPolicyWithInvitedOnly":
      return t("room.accessRejectionExplicitPolicyWithInvitedOnly");
    case "emptyAccessTargets":
      return t("room.accessRejectionEmptyAccessTargets");
    case "publicWithInvitedOnly":
      return t("room.accessRejectionPublicWithInvitedOnly");
  }
}

export interface CreateRoomDialogOptions {
  aliasLocalpart: string;
  encrypted: boolean;
  invitedOnly: boolean;
  topic: string;
  visibility: CreateRoomVisibility;
}

/** The attempted address of a create that failed with an alias conflict. */
export interface CreateRoomAddressConflict {
  fullAddress: string;
  server: string;
  roomName: string;
}

export function CreateEntityDialog({
  targetSpaceName = null,
  addressPreview = null,
  addressConflict = null,
  addressAvailability = null,
  onUseSuggestedAddress,
  isBusy,
  kind,
  roomOptions,
  value,
  onCancel,
  onRoomOptionsChange,
  onOpenAddressHelp,
  onSubmit,
  onValueChange,
  roomAccessDraft = null,
  createAccessPreview = null,
  createAccessSessionId = 0,
  joinedSpaces = [],
  onSetRoomAccessDraft = () => undefined
}: {
  /** The Space the room is created in (#1006); `null` at Home. */
  targetSpaceName?: string | null;
  addressPreview?: RoomAddressPreview | null;
  addressConflict?: CreateRoomAddressConflict | null;
  /** The Rust advisory check of the address currently shown (#1006). */
  addressAvailability?: RoomAddressAvailabilityState | null;
  onUseSuggestedAddress?: (localpart: string) => void;
  isBusy: boolean;
  kind: "room" | "space";
  roomOptions?: CreateRoomDialogOptions;
  value: string;
  onCancel: () => void;
  onRoomOptionsChange?: (options: CreateRoomDialogOptions) => void;
  onOpenAddressHelp?: (url: string) => void;
  onSubmit: () => void;
  onValueChange: (value: string) => void;
  /** The Rust-owned create access/history draft (#1177). */
  roomAccessDraft?: RoomAccessDraft | null;
  /** The Rust effective-proposed-tuple preview for the create draft (#1177). */
  createAccessPreview?: CreateRoomAccessPreview | null;
  /** The editor lifetime of this open create dialog (#1177); never 0. */
  createAccessSessionId?: number;
  /** The viewer's joined Spaces, for the membership allow-target picker. */
  joinedSpaces?: { id: string; name: string }[];
  onSetRoomAccessDraft?: (command: RoomAccessDraftCommand) => void;
}) {
  const isSpace = kind === "space";
  const addressInputRef = useRef<HTMLInputElement>(null);
  // Correction happens at the address field: focus it when a conflict for the
  // attempted address is shown. The draft itself is never cleared.
  useEffect(() => {
    if (addressConflict) addressInputRef.current?.focus();
  }, [addressConflict]);
  const effectiveRoomOptions =
    roomOptions ??
    ({
      aliasLocalpart: "",
      encrypted: true,
      invitedOnly: false,
      topic: "",
      visibility: "private"
    } satisfies CreateRoomDialogOptions);
  // #1177: the create dialog's access/history choices live in the Rust-owned
  // draft; this dialog only maps the rule to the legacy visibility flag the
  // create request still carries for the preset and address.
  const createScope = { kind: "create" as const, sessionId: createAccessSessionId };
  // The Rust draft owns the effective selection once it has been seeded; while
  // it is still loading, the dialog's own visibility choice is the selection
  // being rendered, and the preview only supplies the private-in-Space
  // restricted preset. This keeps the radio an optimistic control without
  // re-deriving Create's normalization.
  const createRule: RoomJoinRule =
    roomAccessDraft?.rule ??
    (effectiveRoomOptions.visibility === "public"
      ? "public"
      : createAccessPreview?.effectiveRule === "restricted"
        ? "restricted"
        : "invite");
  const createAllowTargets = roomAccessDraft?.allowTargets ?? [];
  const createHistory: RoomHistoryVisibility =
    roomAccessDraft?.history ?? createAccessPreview?.effectiveHistory ?? "shared";
  // #1416: membership is offered only when the room is created in a Space,
  // and is labelled with that Space; Home offers invite or public.
  const createAccessChoices: { value: RoomJoinRule; label: string; hint?: string }[] = [
    ...(targetSpaceName
      ? [{ value: "restricted" as const, label: t("dialog.createJoinSpaceMembers", { spaceName: targetSpaceName }) }]
      : []),
    // #1421: Rust decides availability (from the version it will create); the
    // dialog only renders the choice it reports.
    ...(targetSpaceName && createAccessPreview?.knockRestrictedAvailable
      ? [{
          value: "knockRestricted" as const,
          label: t("dialog.createJoinKnockRestricted", { spaceName: targetSpaceName })
        }]
      : []),
    ...(!targetSpaceName && createAccessPreview?.knockAvailable
      ? [{
          value: "knock" as const,
          label: t("dialog.createJoinKnock"),
          hint: t("dialog.createJoinKnockHint")
        }]
      : []),
    { value: "invite", label: t("dialog.createJoinInvite") },
    { value: "public", label: t("dialog.createJoinPublic"), hint: t("dialog.createJoinPublicHint") }
  ];
  const createHistoryChoice: "shared" | "invited" =
    createHistory === "invited" || createHistory === "joined" ? "invited" : "shared";
  const createRejection =
    createAccessPreview?.rejection != null
      ? createAccessRejectionText(createAccessPreview.rejection)
      : null;
  const title = isSpace ? t("dialog.createSpaceTitle") : t("dialog.createRoomTitle");
  const inputLabel = isSpace ? t("dialog.spaceName") : t("dialog.roomName");
  // #1023: a room's display name is optional (the SDK calculates one); a
  // Space still needs a name.
  const inputPlaceholder = isSpace ? inputLabel : t("dialog.roomNameOptional");
  const submitLabel = isSpace
    ? t("dialog.submitCreateSpace")
    : t("dialog.submitCreateRoom");
  // A create proposal with an explicit draft requires a current Rust preview:
  // its rejection (public plus restricted, or an empty allow list) must be known
  // before Create is enabled. With no draft the legacy preset path is taken and
  // always valid.
  const createHasDraft = roomAccessDraft?.rule != null || roomAccessDraft?.history != null;
  const createAccessValid =
    createAccessPreview?.rejection == null &&
    (createAccessPreview != null || !createHasDraft);
  // #1416: a public room always has an address, and Create waits for the
  // advisory check of the shown address: in use or still checking blocks it,
  // while a check that could not complete leaves the server to decide.
  const addressChecked =
    addressAvailability?.kind === "checked" &&
    addressAvailability.full_alias === addressPreview?.full_alias &&
    addressAvailability.availability !== "inUse";
  const publicAddressReady =
    addressPreview !== null && addressPreview.error === null && addressChecked;
  const canSubmit =
    (isSpace
      ? value.trim().length > 0
      : effectiveRoomOptions.visibility === "private" || publicAddressReady) &&
    (isSpace || createAccessValid) &&
    !isBusy;
  const addressInUse =
    addressAvailability?.kind === "checked" && addressAvailability.availability === "inUse";
  const [addressEditorOpen, setAddressEditorOpen] = useState(false);
  const addressEditing =
    addressEditorOpen ||
    addressConflict !== null ||
    addressInUse ||
    addressPreview?.error === "invalid" ||
    addressPreview?.error === "empty";

  function updateRoomOptions(patch: Partial<CreateRoomDialogOptions>) {
    // The private options stay as chosen while public is selected, so
    // switching back restores them; a public room is always requested
    // unencrypted and not invite-only (`createRoomRequestFromDraft`).
    onRoomOptionsChange?.({
      ...effectiveRoomOptions,
      ...patch
    });
  }

  function selectRule(rule: RoomJoinRule) {
    // Rust clears any retained target set when the new rule carries none,
    // selects the attachment Space for its members, and drops world-readable
    // history outside public (#1177, #1416).
    onSetRoomAccessDraft({ kind: "rule", scope: createScope, rule });
    updateRoomOptions({
      visibility: rule === "public" ? "public" : "private",
      invitedOnly: false
    });
  }

  function setHistory(history: RoomHistoryVisibility) {
    onSetRoomAccessDraft({ kind: "history", scope: createScope, history });
  }

  const summary = createAccessPreview
    ? [
        outcomeLineText(createAccessPreview.outcome.join),
        outcomeLineText(createAccessPreview.outcome.history),
        outcomeLineText(createAccessPreview.outcome.encryption)
      ].join(" · ")
    : null;

  return (
    <NativeModal onDismiss={onCancel} dismissible={!isBusy}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <ImeSafeForm
        className="dialog-box create-dialog"
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) {
            onSubmit();
          }
        }}
      >
        <div className="dialog-title create-dialog-header">{title}</div>
        <div className="create-dialog-body">
          <ImeTextField
            className="dialog-input"
            type="text"
            autoFocus
            aria-label={inputLabel}
            aria-describedby={isSpace ? undefined : "create-room-name-help"}
            placeholder={inputPlaceholder}
            value={value}
            syncKey={`create-${kind}-name`}
            onChange={(event) => onValueChange(event.target.value)}
          />
          {!isSpace ? (
            <p id="create-room-name-help" className="create-room-space-note">
              {t("dialog.roomNameOptionalHelp")}
            </p>
          ) : null}
          {!isSpace ? (
            <>
              <fieldset className="create-room-fieldset" disabled={isBusy}>
                <legend>{t("dialog.createWhoCanJoin")}</legend>
                {createAccessChoices.map((choice) => (
                  <label className="create-room-choice" key={choice.value}>
                    <input
                      type="radio"
                      name="create-room-access"
                      value={choice.value}
                      checked={createRule === choice.value}
                      onChange={() => selectRule(choice.value)}
                    />
                    <span className="create-room-choice-text">
                      <span dir="auto">{choice.label}</span>
                      {choice.hint && createRule === choice.value ? (
                        <span className="create-room-choice-hint">{choice.hint}</span>
                      ) : null}
                    </span>
                  </label>
                ))}
                {(createRule === "restricted" || createRule === "knockRestricted") &&
                joinedSpaces.length > 1 ? (
                  <div
                    className="create-room-allow-targets"
                    role="group"
                    aria-label={t("room.accessAllowTargets")}
                  >
                    <p className="profile-settings-hint">{t("room.accessAllowTargets")}</p>
                    {joinedSpaces.map((space) => (
                      <label className="dialog-checkbox" key={space.id}>
                        <input
                          type="checkbox"
                          checked={createAllowTargets.includes(space.id)}
                          onChange={(event) => {
                            onSetRoomAccessDraft({
                              kind: "toggleAllowTarget",
                              scope: createScope,
                              target: space.id,
                              selected: event.currentTarget.checked
                            });
                          }}
                        />
                        <span dir="auto">{space.name}</span>
                      </label>
                    ))}
                  </div>
                ) : null}
                {createRule !== "public" ? (
                  <label className="create-room-choice">
                    <input
                      type="checkbox"
                      checked={effectiveRoomOptions.encrypted}
                      aria-label={t("dialog.encryptedRoom")}
                      onChange={(event) =>
                        updateRoomOptions({ encrypted: event.currentTarget.checked })
                      }
                    />
                    <span>{t("dialog.encryptedRoom")}</span>
                  </label>
                ) : null}
                {createAccessPreview?.roomVersionPinned ? (
                  <p className="profile-settings-hint">{t("room.accessRoomVersionPinned")}</p>
                ) : null}
              </fieldset>
              <fieldset className="create-room-fieldset" disabled={isBusy}>
                <legend>{t("dialog.createEarlierMessages")}</legend>
                {(["shared", "invited"] as const).map((history) => (
                  <label className="create-room-choice" key={history}>
                    <input
                      type="radio"
                      name="create-room-history"
                      value={history}
                      checked={createHistoryChoice === history}
                      onChange={() => setHistory(history)}
                    />
                    <span className="create-room-choice-text">
                      {t(history === "shared" ? "dialog.createHistoryShared" : "dialog.createHistoryInvited")}
                    </span>
                  </label>
                ))}
                {createRule === "public" ? (
                  <label className="create-room-choice">
                    <input
                      type="checkbox"
                      checked={createHistory === "worldReadable"}
                      onChange={(event) =>
                        setHistory(event.currentTarget.checked ? "worldReadable" : "shared")
                      }
                    />
                    <span>{t("dialog.createHistoryWorldReadable")}</span>
                  </label>
                ) : null}
              </fieldset>
              <ImeTextField
                className="dialog-input"
                type="text"
                aria-label={t("dialog.roomTopic")}
                placeholder={t("dialog.roomTopic")}
                value={effectiveRoomOptions.topic}
                syncKey="create-room-topic"
                onChange={(event) =>
                  updateRoomOptions({
                    topic: event.target.value
                  })
                }
              />
              {effectiveRoomOptions.visibility === "public" ? (
                <section className="create-room-address">
                  <div id="create-room-address-label" className="create-room-address-label">
                    {t("dialog.roomAddress")}
                  </div>
                  <p className="profile-settings-hint">{t("dialog.roomAddressNameVsAddress")}</p>
                  {addressEditing ? (
                    <>
                      <div className="create-room-address-editor">
                        <span aria-hidden="true">#</span>
                        <ImeTextField
                          id="create-room-address"
                          ref={addressInputRef}
                          aria-describedby={
                            addressConflict
                              ? "create-room-address-conflict create-room-address-help create-room-address-preview"
                              : "create-room-address-help create-room-address-preview"
                          }
                          aria-invalid={
                            addressConflict !== null ||
                            addressInUse ||
                            addressPreview?.error === "invalid" ||
                            addressPreview?.error === "empty"
                          }
                          className="dialog-input"
                          type="text"
                          autoFocus={addressEditorOpen}
                          aria-label={t("dialog.roomAddress")}
                          placeholder={t("dialog.roomAddress")}
                          value={effectiveRoomOptions.aliasLocalpart}
                          syncKey="create-room-address"
                          onChange={(event) =>
                            updateRoomOptions({
                              aliasLocalpart: event.target.value
                            })
                          }
                        />
                        {addressPreview?.server_name ? (
                          <span aria-hidden="true">:{addressPreview.server_name}</span>
                        ) : null}
                      </div>
                      <p id="create-room-address-help" className="profile-settings-hint">
                        {t("dialog.roomAddressHelp")}
                        {addressPreview?.server_name
                          ? ` ${t("dialog.roomAddressScope", { server: addressPreview.server_name })}`
                          : null}{" "}
                        <a href="https://matrix.org/docs/chat_basics/public-rooms/" target="_blank" rel="noreferrer" onClick={(event) => {
                          if (onOpenAddressHelp) {
                            event.preventDefault();
                            onOpenAddressHelp(event.currentTarget.href);
                          }
                        }}>{t("dialog.roomAddressAbout")}</a>
                      </p>
                      <p id="create-room-address-preview" role="status">
                        {addressPreview?.full_alias
                          ? t("dialog.roomAddressPreview", { address: addressPreview.full_alias })
                          : t(addressPreview?.error === "empty" ? "dialog.roomAddressEmpty" : addressPreview?.error === "invalid" ? "dialog.roomAddressInvalid" : "dialog.roomAddressPending")}
                      </p>
                    </>
                  ) : (
                    <div className="create-room-address-readonly">
                      <code id="create-room-address-preview" dir="ltr">
                        {addressPreview?.full_alias ?? t("dialog.roomAddressPending")}
                      </code>
                      <button
                        type="button"
                        className="dialog-button"
                        aria-label={t("dialog.roomAddressChangeLabel")}
                        onClick={() => setAddressEditorOpen(true)}
                      >
                        {t("dialog.roomAddressChange")}
                      </button>
                    </div>
                  )}
                  {addressConflict ? (
                    <p id="create-room-address-conflict" role="alert">
                      {addressConflict.roomName.trim()
                        ? t("dialog.roomAddressInUse", {
                            fullAddress: addressConflict.fullAddress,
                            server: addressConflict.server,
                            roomName: addressConflict.roomName
                          })
                        : t("dialog.roomAddressInUseUnnamed", {
                            fullAddress: addressConflict.fullAddress,
                            server: addressConflict.server
                          })}
                    </p>
                  ) : null}
                  <RoomAddressAvailabilityNote
                    availability={addressAvailability}
                    server={addressPreview?.server_name ?? ""}
                    conflictShown={addressConflict !== null}
                    onUseSuggestedAddress={onUseSuggestedAddress}
                  />
                </section>
              ) : null}
            </>
          ) : null}
        </div>
        <div className="create-dialog-footer">
          {!isSpace && createRejection ? (
            <p className="settings-notice" role="alert">{createRejection}</p>
          ) : null}
          {!isSpace ? (
            <p className="create-room-summary" aria-live="polite">
              {summary ?? t("room.settingsLoading")}
            </p>
          ) : null}
          <div className="dialog-actions">
            <button
              className="dialog-button"
              type="button"
              aria-label={t("dialog.cancelCreate")}
              onClick={onCancel}
            >
              {t("action.cancel")}
            </button>
            <button
              className="dialog-button is-primary"
              type="submit"
              aria-label={submitLabel}
              disabled={!canSubmit}
            >
              {t("action.create")}
            </button>
          </div>
        </div>
      </ImeSafeForm>
    </NativeModal>
  );
}

/** Advisory availability of the address (#1006): a lookup, never a
 * reservation. The create-time conflict above stays authoritative, so while it
 * is shown only the suggestion is added. */
function RoomAddressAvailabilityNote({
  availability,
  server,
  conflictShown,
  onUseSuggestedAddress
}: {
  availability: RoomAddressAvailabilityState | null;
  server: string;
  conflictShown: boolean;
  onUseSuggestedAddress?: (localpart: string) => void;
}) {
  if (!availability || availability.kind === "idle") return null;
  const address = availability.full_alias;
  const suggestion =
    availability.kind === "checked" && availability.availability === "inUse"
      ? availability.suggestion
      : null;
  let message: string | null = null;
  if (!conflictShown) {
    if (availability.kind === "checking") {
      message = t("dialog.roomAddressChecking", { address });
    } else if (availability.availability === "available") {
      message = t("dialog.roomAddressAvailable", { address });
    } else if (availability.availability === "inUse") {
      message = t("dialog.roomAddressTaken", { address, server });
    } else {
      message = t("dialog.roomAddressCheckUnknown");
    }
  }
  return (
    <div className="create-room-address-availability" data-availability={availability.kind === "checked" ? availability.availability : "checking"}>
      {message ? <p id="create-room-address-availability" aria-live="polite">{message}</p> : null}
      {suggestion ? (
        <p className="create-room-address-suggestion">
          <span>{t("dialog.roomAddressSuggestion", { address: suggestion.full_alias })}</span>{" "}
          <button
            type="button"
            className="dialog-button"
            onClick={() => onUseSuggestedAddress?.(suggestion.localpart)}
          >
            {t("dialog.roomAddressUseSuggestion")}
          </button>
        </p>
      ) : null}
    </div>
  );
}

// ===== ImageCompressionDialog =====

export function ImageCompressionDialog({
  plan,
  onCancel,
  onChoose
}: {
  plan: ImageCompressionPlan;
  onCancel: () => void;
  onChoose: (choice: ImageUploadVariantKindPayload, saveDefault: boolean) => void;
}) {
  const [saveDefault, setSaveDefault] = useState(false);

  return (
    <NativeModal onDismiss={onCancel}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("composer.imageCompressionTitle")}
    >
      <div className="dialog-box image-compression-dialog">
        <div className="dialog-title">{t("composer.imageCompressionTitle")}</div>
        <div className="image-compression-preview">
          <img src={plan.compressed.previewUrl} alt={t("composer.imageCompressionPreviewAlt")} />
        </div>
        <div className="image-compression-options">
          <button
            className="image-compression-option"
            type="button"
            onClick={() => onChoose("Original", saveDefault)}
          >
            <span>{t("composer.imageCompressionOriginal")}</span>
            <strong>
              {formatUploadBytes(plan.original.byteCount)} · {formatUploadDimensions(plan.original.dimensions)}
            </strong>
          </button>
          <button
            className="image-compression-option is-preferred"
            type="button"
            autoFocus
            onClick={() => onChoose("Compressed", saveDefault)}
          >
            <span>{t("composer.imageCompressionCompressed")}</span>
            <strong>
              {formatUploadBytes(plan.compressed.byteCount)} · {formatUploadDimensions(plan.compressed.dimensions)}
            </strong>
          </button>
        </div>
        <label className="dialog-checkbox">
          <input
            type="checkbox"
            checked={saveDefault}
            onChange={(event) => setSaveDefault(event.currentTarget.checked)}
          />
          <span>{t("composer.imageCompressionSaveDefault")}</span>
        </label>
        <div className="dialog-actions">
          <button className="dialog-button" type="button" onClick={onCancel}>
            {t("dialog.cancel")}
          </button>
        </div>
      </div>
    </NativeModal>
  );
}

// ===== DiagnosticDialog =====

type DiagnosticsAction = "copy" | "save";
type DiagnosticsStatus =
  | { kind: "idle" }
  | { kind: "busy"; action: DiagnosticsAction }
  | { kind: "done"; action: DiagnosticsAction }
  | { kind: "failed"; action: DiagnosticsAction };

function diagnosticsStatusMessage(status: DiagnosticsStatus): MessageId | null {
  switch (status.kind) {
    case "idle":
      return null;
    case "busy":
      return status.action === "save" ? "diagnostics.saving" : "diagnostics.copying";
    case "done":
      return status.action === "save" ? "diagnostics.saved" : "diagnostics.copied";
    case "failed":
      return status.action === "save" ? "diagnostics.saveFailed" : "diagnostics.copyFailed";
  }
}

export function DiagnosticDialog({
  report,
  onClose,
  onSaveReport
}: {
  report: string | null;
  onClose: () => void;
  /** Adapter-owned native save dialog; resolves false when the user dismisses it. */
  onSaveReport?: () => Promise<boolean>;
}) {
  const [status, setStatus] = useState<DiagnosticsStatus>({ kind: "idle" });
  const statusMessageId = report === null ? "diagnostics.collecting" : diagnosticsStatusMessage(status);

  async function copyReport() {
    if (report === null) {
      return;
    }
    setStatus({ kind: "busy", action: "copy" });
    try {
      await writeClipboardText(report);
      setStatus({ kind: "done", action: "copy" });
    } catch {
      setStatus({ kind: "failed", action: "copy" });
    }
  }

  async function saveReport() {
    if (!onSaveReport) {
      return;
    }
    setStatus({ kind: "busy", action: "save" });
    try {
      const saved = await onSaveReport();
      setStatus(saved ? { kind: "done", action: "save" } : { kind: "idle" });
    } catch {
      setStatus({ kind: "failed", action: "save" });
    }
  }

  return (
    <NativeModal onDismiss={onClose}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("diagnostics.title")}
    >
      <div className="dialog-box diagnostics-dialog">
        <div className="dialog-title-row">
          <div className="dialog-title">{t("diagnostics.title")}</div>
          <Tooltip
            label={t("action.close", { title: t("diagnostics.title") })}
            placement="below"
            align="end"
          >
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("action.close", { title: t("diagnostics.title") })}
                onClick={onClose}
                {...tooltipProps}
              >
                <X size={ICON_SIZE.small} />
              </button>
            )}
          </Tooltip>
        </div>
        <p className="diagnostics-privacy-note">
          <ShieldCheck size={ICON_SIZE.small} aria-hidden="true" />
          <span>{t("diagnostics.privacyNote")}</span>
        </p>
        <pre className="diagnostics-output">{report === null ? null : diagnosticReportPreview(report)}</pre>
        <p className="diagnostics-status" role="status">
          {statusMessageId ? t(statusMessageId) : null}
        </p>
        <div className="dialog-actions">
          {onSaveReport ? (
            <button
              className="dialog-button"
              type="button"
              aria-label={t("diagnostics.save")}
              disabled={report === null || status.kind === "busy"}
              onClick={() => {
                void saveReport();
              }}
            >
              <Download size={ICON_SIZE.small} />
              <span>{t("diagnostics.save")}</span>
            </button>
          ) : null}
          <button
            className="dialog-button is-primary"
            type="button"
            aria-label={t("diagnostics.copy")}
            disabled={report === null || status.kind === "busy"}
            onClick={() => {
              void copyReport();
            }}
          >
            <Copy size={ICON_SIZE.small} />
            <span>{t("diagnostics.copy")}</span>
          </button>
        </div>
      </div>
    </NativeModal>
  );
}

// ===== UserIdDialog =====

export function UserIdDialog({
  inputLabel,
  isBusy,
  submitLabel,
  title,
  value,
  onCancel,
  onSubmit,
  onValueChange
}: {
  inputLabel: string;
  isBusy: boolean;
  submitLabel: string;
  title: string;
  value: string;
  onCancel: () => void;
  onSubmit: () => void;
  onValueChange: (value: string) => void;
}) {
  const canSubmit = value.trim().length > 0 && !isBusy;

  return (
    <NativeModal onDismiss={onCancel} dismissible={!isBusy}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <ImeSafeForm
        className="dialog-box"
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) {
            onSubmit();
          }
        }}
      >
        <div className="dialog-title">{title}</div>
        <ImeTextField
          className="dialog-input"
          type="text"
          autoFocus
          aria-label={inputLabel}
          placeholder={inputLabel}
          spellCheck={false}
          value={value}
          syncKey={title}
          onChange={(event) => onValueChange(event.target.value)}
        />
        <div className="dialog-actions">
          <button
            className="dialog-button"
            type="button"
            aria-label={t("action.cancel")}
            onClick={onCancel}
          >
            {t("action.cancel")}
          </button>
          <button
            className="dialog-button is-primary"
            type="submit"
            aria-label={submitLabel}
            disabled={!canSubmit}
          >
            {submitLabel}
          </button>
        </div>
      </ImeSafeForm>
    </NativeModal>
  );
}

function isInviteCandidateSelectable(
  status: InviteTargetCandidateStatus,
  destinationKind: InviteDestinationKind
): boolean {
  if (status === "selectable") {
    return true;
  }
  return (
    destinationKind === "room" &&
    (status === "alreadyInSpace" || status === "invitedToSpace")
  );
}

export function InviteTargetsDialog({
  isBusy,
  query,
  title,
  workflow,
  onCancel,
  onOpenRecovery,
  onOpenRoomInfo,
  onQueryChange,
  onRemoveTarget,
  onScopeChange,
  onSelectCandidate,
  onSubmit
}: {
  isBusy: boolean;
  query: string;
  title: string;
  workflow: InviteWorkflowState;
  onCancel: () => void;
  onOpenRecovery?: () => void;
  onOpenRoomInfo?: () => void;
  onQueryChange: (value: string) => void;
  onRemoveTarget: (userId: string) => void;
  onScopeChange: (scope: InviteScopeSelection) => void;
  onSelectCandidate: (userId: string) => void;
  onSubmit: () => void;
}) {
  const searchRef = useRef<HTMLInputElement>(null);
  const isPending = workflow.operation.kind === "pending";
  const isCompleted = workflow.operation.kind === "completed";
  const canSubmit = workflow.selected_targets.length > 0 && !isBusy && !isPending;
  const historyPolicy = workflow.history_policy;
  const selectedScope = workflow.selected_scope ?? workflow.scope_plan?.default_scope ?? {
    kind: "roomOnly" as const
  };
  const destinationKind = workflow.scope_plan?.destination_kind ?? "room";

  return (
    <NativeModal onDismiss={onCancel} dismissible={!isBusy} initialFocusRef={searchRef}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <ImeSafeForm
        className="dialog-box invite-target-dialog"
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) {
            onSubmit();
          }
        }}
      >
        <div className="dialog-title invite-dialog-header">{title}</div>
        <div className="invite-dialog-body">
        {workflow.operation.kind === "completed" && workflow.operation.notice ? (
          <div className="invite-target-notice" role="status">
            {/* The Rust notice is fixed product text for the already-in-Space
                outcome; render it from the catalog so every locale reads it
                in its own language (#1461). */}
            {workflow.operation.results.some((result) => result.kind === "alreadyInSpace")
              ? t("dialog.inviteAlreadyInSpace")
              : workflow.operation.notice}
          </div>
        ) : null}
        <div className="invite-selected-targets" aria-label={t("dialog.inviteSelectedTargets")}>
          {workflow.selected_targets.map((target) => (
            <span className="invite-selected-target" key={target.user_id}>
              <span dir="auto">{target.display_label}</span>
              <Tooltip label={t("dialog.removeInviteTarget")} placement="above" align="end">
                {(tooltipProps) => (
                  <button
                    type="button"
                    aria-label={t("dialog.removeInviteTarget")}
                    onClick={() => onRemoveTarget(target.user_id)}
                    {...tooltipProps}
                  >
                    <X size={ICON_SIZE.micro} aria-hidden="true" />
                  </button>
                )}
              </Tooltip>
            </span>
          ))}
        </div>
        <ImeTextField
          className="dialog-input"
          type="text"
          autoFocus
          aria-label={t("dialog.inviteSearch")}
          ref={searchRef}
          placeholder={t("dialog.inviteSearch")}
          spellCheck={false}
          value={query}
          syncKey={title}
          onChange={(event) => onQueryChange(event.target.value)}
        />
        <div className="invite-target-candidates" aria-label={t("dialog.inviteCandidates")}>
          {workflow.query.candidates.map((candidate) => (
            <button
              type="button"
              key={candidate.user_id}
              className="invite-target-candidate"
              disabled={!isInviteCandidateSelectable(candidate.status, destinationKind)}
              onClick={() => onSelectCandidate(candidate.user_id)}
            >
              <span dir="auto">{candidate.display_label}</span>
              <span dir="auto">{candidate.user_id}</span>
            </button>
          ))}
          {workflow.query.explicit_user_id ? (
            <button
              type="button"
              className="invite-target-candidate"
              disabled={
                !isInviteCandidateSelectable(
                  workflow.query.explicit_user_id.status,
                  destinationKind
                )
              }
              onClick={() => onSelectCandidate(workflow.query.explicit_user_id!.user_id)}
            >
              <span dir="auto">{workflow.query.explicit_user_id.display_label}</span>
              <span dir="auto">
                {workflow.query.explicit_user_id.status === "invalidMatrixId"
                  ? t("dialog.inviteInvalidMatrixId")
                  : workflow.query.explicit_user_id.user_id}
              </span>
            </button>
          ) : null}
        </div>
        {historyPolicy ? (
          <section className="invite-history-summary" aria-label={t("dialog.inviteHistory")}>
            <h3>{t("dialog.inviteHistory")}</h3>
            <p>{inviteHistorySummary(historyPolicy.current_visibility)}</p>
            {historyPolicy.encrypted && inviteHistoryIncludesEarlier(historyPolicy.current_visibility) ? (
              <p className="profile-settings-hint">{t("dialog.inviteHistoryEncryptedShared")}</p>
            ) : null}
            {historyPolicy.can_edit && onOpenRoomInfo ? (
              <button className="inline-link-button" type="button" onClick={onOpenRoomInfo}>
                {t("dialog.inviteHistoryChange")}
              </button>
            ) : null}
          </section>
        ) : null}
        {historyPolicy?.readiness === "recoveryRequired" ? (
          <div className="settings-notice" role="alert">
            <span>{t("dialog.inviteHistoryRecovery")}</span>
            {onOpenRecovery ? (
              <button className="inline-link-button" type="button" onClick={onOpenRecovery}>
                {t("settings.openRecovery")}
              </button>
            ) : null}
          </div>
        ) : null}
        {workflow.scope_plan ? (
          <div className="invite-scope-options" aria-label={t("dialog.inviteScope")}>
            {workflow.scope_plan.options.map((option) => {
              const checked = inviteScopeKey(option.scope) === inviteScopeKey(selectedScope);
              return (
                <label className="invite-scope-option" key={inviteScopeKey(option.scope)}>
                  <input
                    type="radio"
                    name="invite-scope"
                    checked={checked}
                    onChange={() => onScopeChange(option.scope)}
                  />
                  <span>{option.label}</span>
                </label>
              );
            })}
          </div>
        ) : null}
        </div>
        <div className="invite-dialog-footer">
        <div className="dialog-actions">
          <button
            className="dialog-button"
            type="button"
            aria-label={isCompleted ? t("action.done") : t("action.cancel")}
            onClick={onCancel}
          >
            {isCompleted ? t("action.done") : t("action.cancel")}
          </button>
          <button
            className="dialog-button is-primary"
            type="submit"
            disabled={!canSubmit}
            aria-label={t("dialog.sendInvite")}
          >
            {t("action.invite")}
          </button>
        </div>
        </div>
      </ImeSafeForm>
    </NativeModal>
  );
}

function inviteScopeKey(scope: InviteScopeSelection): string {
  return scope.kind === "roomOnly" ? "roomOnly" : `parent:${scope.space_id}`;
}

function inviteHistorySummary(visibility: RoomHistoryVisibility): string {
  switch (visibility) {
    case "shared":
    case "worldReadable":
      return t("dialog.inviteHistoryShared");
    case "invited":
      return t("dialog.inviteHistoryInvited");
    case "joined":
      return t("dialog.inviteHistoryJoined");
  }
}

function inviteHistoryIncludesEarlier(visibility: RoomHistoryVisibility): boolean {
  return visibility === "shared" || visibility === "worldReadable";
}

// ===== ReportReasonDialog =====

export function ReportReasonDialog({
  reason,
  title,
  onCancel,
  onReasonChange,
  onSubmit
}: {
  reason: string;
  title: string;
  onCancel: () => void;
  onReasonChange: (reason: string) => void;
  onSubmit: () => void;
}) {
  const canSubmit = reason.trim().length > 0;

  return (
    <NativeModal onDismiss={onCancel}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <ImeSafeForm
        className="dialog-box"
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) {
            onSubmit();
          }
        }}
      >
        <div className="dialog-title">{title}</div>
        <label className="dialog-input-label">
          <span>{t("dialog.reportReasonLabel")}</span>
          <ImeTextField
            className="dialog-input"
            type="text"
            autoFocus
            aria-label={t("dialog.reportReasonLabel")}
            placeholder={t("dialog.reportReasonPlaceholder")}
            value={reason}
            syncKey="report-reason"
            onChange={(event) => onReasonChange(event.target.value)}
          />
        </label>
        <div className="dialog-actions">
          <button
            className="dialog-button"
            type="button"
            aria-label={t("action.cancel")}
            onClick={onCancel}
          >
            {t("action.cancel")}
          </button>
          <button
            className="dialog-button is-primary"
            type="submit"
            aria-label={t("action.report")}
            disabled={!canSubmit}
          >
            {t("action.report")}
          </button>
        </div>
      </ImeSafeForm>
    </NativeModal>
  );
}

// ===== UploadStagingDialog =====

export function UploadStagingDialog({
  items,
  onClear,
  onUpdateCaption,
  onSelectOutput,
  onRetryPreparation,
  onUseOriginal,
  onSendAttachments,
  loadPreview,
  resolveComposerKeyAction,
  surface,
  mentionCandidates = [],
  mentionCandidatesLoading = false,
  onMentionQueryChange,
  mathModeEnabled = true,
  recentEmojis = [],
  onMathModeChange = () => undefined,
  onRecentEmojisChange = () => undefined,
  roomName = t("panel.thread"),
  onAttachFiles,
  canEdit = true
}: {
  items: StagedUploadItem[];
  /**
   * #1748: Rust's send admission for this conversation. False keeps an
   * already-staged batch visible and deletable but does not offer the send.
   */
  canEdit?: boolean;
  onClear: () => void | Promise<void>;
  onUpdateCaption: (stagedId: string, document: ComposerDocument) => void | Promise<void>;
  onSelectOutput: (
    stagedId: string,
    selection: StagedUploadOutputSelection
  ) => void | Promise<void>;
  onRetryPreparation: (stagedId: string) => void | Promise<void>;
  onUseOriginal: (stagedId: string) => void | Promise<void>;
  /**
   * Sends the staged attachments. This is deliberately separate from the
   * composer's send: it never touches the message draft, just as the composer's
   * send never touches these attachments.
   */
  onSendAttachments: () => void | Promise<void>;
  loadPreview: (stagedId: string, variantId: string) => Promise<number[]>;
  resolveComposerKeyAction: ResolveComposerKeyAction;
  surface: "main" | "thread";
  mentionCandidates?: MentionCandidate[];
  mentionCandidatesLoading?: boolean;
  onMentionQueryChange?: (query: string | null) => void;
  mathModeEnabled?: boolean;
  recentEmojis?: string[];
  onMathModeChange?: (enabled: boolean) => void | Promise<void>;
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  roomName?: string;
  /**
   * #1904: stages files the user drops on this dialog. The captions are
   * editor-only composers and cannot carry attachments themselves, so the
   * dialog is the drop target for the next file.
   */
  onAttachFiles?: (files: File[]) => void | Promise<void>;
}) {
  const firstCaptionRef = useRef<ImeInlineMentionEditorHandle>(null);
  const dialogRef = useRef<HTMLElement | null>(null);
  // The dialog exists to caption and send the staged files, so its first
  // caption editor takes focus. The clear action is destructive and explains
  // itself with a bubble, so opening on it showed that explanation every time
  // an attachment was staged.
  useLayoutEffect(() => {
    firstCaptionRef.current?.focus();
  }, []);
  // #1904: a file dropped anywhere on the open dialog joins the staged list.
  // Without this the caption editor was the only thing under the cursor, so the
  // drop was addressed to a surface that cannot carry attachments.
  const stageDroppedFiles = async (files: File[]) => {
    if (!canEdit || !onAttachFiles) {
      return;
    }
    try {
      await ingestAttachmentFiles(files, onAttachFiles);
    } catch {
      // Staging failure is reported through the Rust-owned operation/event path.
    }
  };
  const onDialogDragOver = (event: DragEvent<HTMLElement>) => {
    if (!canEdit || !onAttachFiles || !attachmentTransferHasFiles(event.dataTransfer)) {
      return;
    }
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
  };
  const onDialogDrop = (event: DragEvent<HTMLElement>) => {
    event.preventDefault();
    if (!canEdit || !onAttachFiles) {
      return;
    }
    void stageDroppedFiles(filesFromAttachmentTransfer(event.dataTransfer));
  };
  // WebKitGTK hides dragged files from HTML5 DataTransfer, so the Linux build
  // hit-tests the dialog itself while the drop is native.
  const onNativeFileDrop = useStableEvent((event: NativeFileDropEvent) => {
    if (!canEdit || !onAttachFiles || event.kind !== "drop") {
      return;
    }
    const node = dialogRef.current;
    const rect = node?.getBoundingClientRect();
    if (
      !node ||
      !rect ||
      event.x < rect.left ||
      event.x > rect.right ||
      event.y < rect.top ||
      event.y > rect.bottom
    ) {
      return;
    }
    void claimNativeDroppedFiles().then((files) => {
      // Reading the bytes is asynchronous; the dialog (and the room's staging
      // list with it) may be gone by now, so never stage into what replaced it.
      if (node.isConnected) {
        void stageDroppedFiles(files);
      }
    });
  });
  useEffect(() => {
    if (!canEdit || !onAttachFiles) {
      return;
    }
    return subscribeNativeFileDrops(onNativeFileDrop);
  }, [canEdit, onAttachFiles, onNativeFileDrop]);
  const sendable = uploadStagingItemsAreSendable(items);
  const canSendAttachments = canEdit && sendable;
  const sendButtonRef = useRef<HTMLButtonElement>(null);
  const pendingCaptionUpdatesRef = useRef(new Set<Promise<void>>());
  const sendAttachments = async () => {
    if (!canSendAttachments) return;
    const pendingUpdates = [...pendingCaptionUpdatesRef.current];
    const results = await Promise.allSettled(pendingUpdates);
    if (results.some((result) => result.status === "rejected")) return;
    try {
      await onSendAttachments();
    } catch {
      // The owning command reports send failures through its normal state path.
    }
  };

  return (
    <FloatingLayer>
      <NativeModal onDismiss={onClear} aria-label={t("upload.dialogTitle")} className="dialog-overlay upload-staging-overlay">
        <section
          ref={dialogRef}
          className="upload-staging-dialog"
          onDragOver={onDialogDragOver}
          onDrop={onDialogDrop}
        >
          <div className="upload-staging-header">
            <h2>{t("upload.dialogTitle")}</h2>
            <Tooltip label={t("upload.clear")} placement="below" align="end">
              {(tooltipProps) => (
                <button
                  className="icon-button"
                  type="button"
                  aria-label={t("upload.clear")}
                  onClick={onClear}
                  {...tooltipProps}
                >
                  <X size={ICON_SIZE.small} />
                </button>
              )}
            </Tooltip>
          </div>
          <div className={`upload-staging-list${items.length === 1 ? " is-single" : ""}`}>
            {items.map((item, index) => (
              <article
                className={`upload-staging-item${
                  item.kind.kind === "image" && item.preparation.kind === "ready"
                    ? " has-preview"
                    : ""
                }`}
                key={item.staged_id}
              >
                {/* The filename heads the card and stays pinned at the top of the
                    scroll box, so the file a caption belongs to is always named. */}
                <div className="upload-staging-file">
                  {item.kind.kind === "image" ? (
                    <ImageIcon size={ICON_SIZE.control} aria-hidden="true" />
                  ) : (
                    <FileText size={ICON_SIZE.control} aria-hidden="true" />
                  )}
                  <span className="upload-staging-name" dir="auto">
                    {item.filename || t("composer.attachmentFallback")}
                  </span>
                  <span className="upload-staging-meta">
                    {formatUploadBytes(item.byte_count)}
                  </span>
                </div>
                {item.kind.kind === "image" && item.preparation.kind === "ready" ? (
                  <PreparedUploadPreview item={item} loadPreview={loadPreview} />
                ) : null}
                {/* Output choices and the caption follow the fitted preview. */}
                <div className="upload-staging-controls">
                  {item.preparation.kind === "preparing" ? (
                    <p className="upload-staging-status">{t("upload.preparing")}</p>
                  ) : item.preparation.kind === "failed" ? (
                    <div className="upload-staging-failure">
                      <p className="upload-staging-status is-error">{t("upload.preparationFailed")}</p>
                      <p className="upload-staging-status is-error">{t(`upload.preparationFailure.${item.preparation.failure_kind}`)}</p>
                      <div className="upload-staging-failure-actions">
                        <button className="dialog-button" type="button" onClick={() => void onRetryPreparation(item.staged_id)}>
                          {t("upload.retryPreparation")}
                        </button>
                        {item.preparation.can_use_original ? (
                          <button className="dialog-button" type="button" onClick={() => void onUseOriginal(item.staged_id)}>
                            {t("upload.useOriginal")}
                          </button>
                        ) : null}
                      </div>
                    </div>
                  ) : item.kind.kind === "image" ? (
                    <UploadOutputToolbar
                      item={item}
                      preparation={item.preparation}
                      onSelectOutput={onSelectOutput}
                    />
                  ) : null}
                  <div className="upload-staging-caption">
                    <Composer
                      editorOnly
                      surface={surface}
                      canEdit={canEdit}
                      composerMode={{ kind: "plain" }}
                      isSending={false}
                      stagedUploadsReady={canSendAttachments}
                      mathModeEnabled={mathModeEnabled}
                      recentEmojis={recentEmojis}
                      onRecentEmojisChange={onRecentEmojisChange}
                      mentionCandidates={mentionCandidates}
                      mentionCandidatesLoading={mentionCandidatesLoading}
                      resolveComposerKeyAction={resolveComposerKeyAction}
                      document={item.caption ?? documentFromText("")}
                      draftKey={item.staged_id}
                      editorHandleRef={index === 0 ? firstCaptionRef : undefined}
                      ariaLabel={t("upload.captionForFile", { filename: item.filename })}
                      placeholder={t("upload.captionForFile", { filename: item.filename })}
                      roomName={roomName}
                      // Escape in the caption resolves to Rust's `cancel` and
                      // the composer consumes that key before the modal's own
                      // Escape handling. Dismissing the dialog is this
                      // caption's cancel action, exactly like the clear button.
                      onCancel={onClear}
                      onCancelReply={() => undefined}
                      onDocumentChange={(document) => {
                        const update = Promise.resolve(onUpdateCaption(item.staged_id, document));
                        pendingCaptionUpdatesRef.current.add(update);
                        void update.then(
                          () => pendingCaptionUpdatesRef.current.delete(update),
                          () => pendingCaptionUpdatesRef.current.delete(update)
                        );
                      }}
                      onMathModeChange={onMathModeChange}
                      onMentionQueryChange={onMentionQueryChange}
                      onSend={sendAttachments}
                      onSendStagedUploads={canSendAttachments ? sendAttachments : undefined}
                      onTabToSend={
                        index === items.length - 1 && canSendAttachments
                          ? () => sendButtonRef.current?.focus()
                          : undefined
                      }
                    />
                  </div>
                </div>
              </article>
            ))}
          </div>
          <div className="upload-staging-actions">
            <button
              ref={sendButtonRef}
              className="dialog-button primary upload-staging-send"
              type="button"
              disabled={!canSendAttachments}
              onClick={sendAttachments}
            >
              {t("upload.sendAttachments")}
            </button>
          </div>
        </section>
      </NativeModal>
    </FloatingLayer>
  );
}

/**
 * Attachments may be sent once every item has a prepared output and none is
 * still recompressing, so the bytes that upload are the ones the dialog shows.
 */
export function uploadStagingItemsAreSendable(items: StagedUploadItem[]): boolean {
  return (
    items.length > 0 &&
    items.every(
      (item) => item.preparation.kind === "ready" && item.preparation.pending == null
    )
  );
}

/** Resize options, in the order the toolbar renders them. */
const UPLOAD_RESIZE_OPTIONS: ReadonlyArray<{
  value: StagedUploadResizeChoice;
  labelId: MessageId;
}> = [
  { value: "original", labelId: "upload.resizeOriginal" },
  { value: "half", labelId: "upload.resizeHalf" },
  { value: "quarter", labelId: "upload.resizeQuarter" },
  { value: "eighth", labelId: "upload.resizeEighth" }
];

/** Format options, in the order the toolbar renders them. */
const UPLOAD_FORMAT_OPTIONS: ReadonlyArray<{
  value: StagedUploadFormatChoice;
  labelId: MessageId;
}> = [
  { value: "keep", labelId: "upload.formatKeep" },
  { value: "webp", labelId: "upload.formatWebp" },
  { value: "jpeg", labelId: "upload.formatJpeg" },
  { value: "png", labelId: "upload.formatPng" }
];

/**
 * Two independent compact segmented controls plus one result summary.
 *
 * The pressed state comes from the Rust-owned selection, never from a local
 * click: a click only dispatches the chosen pair.
 */
function UploadOutputToolbar({
  item,
  preparation,
  onSelectOutput
}: {
  item: StagedUploadItem;
  preparation: Extract<StagedUploadItem["preparation"], { kind: "ready" }>;
  onSelectOutput: (
    stagedId: string,
    selection: StagedUploadOutputSelection
  ) => void | Promise<void>;
}) {
  const { selected } = preparation;
  const prepared = preparation.variants.find(
    (variant) =>
      variant.resize === selected.resize && variant.format_choice === selected.format
  );
  const recompressing = preparation.pending != null && prepared === undefined;
  const isGif = isGifMimeType(item.mime_type);
  return (
    <div className="upload-output-toolbar">
      {isGif ? (
        <span className="upload-output-group-label">{t("upload.gifAnimationPreserved")}</span>
      ) : (
        <>
          <div
            className="upload-output-group"
            role="radiogroup"
            aria-label={t("upload.resizeChoice")}
          >
            <span className="upload-output-group-label">{t("upload.resizeChoice")}</span>
            {UPLOAD_RESIZE_OPTIONS.map((option) => (
              <button
                className="upload-output-option"
                type="button"
                key={option.value}
                role="radio"
                aria-checked={selected.resize === option.value}
                onClick={() =>
                  void onSelectOutput(item.staged_id, {
                    resize: option.value,
                    format: selected.format
                  })
                }
              >
                {t(option.labelId)}
              </button>
            ))}
          </div>
          <div
            className="upload-output-group"
            role="radiogroup"
            aria-label={t("upload.formatChoice")}
          >
            <span className="upload-output-group-label">{t("upload.formatChoice")}</span>
            {UPLOAD_FORMAT_OPTIONS.map((option) => (
              <button
                className="upload-output-option"
                type="button"
                key={option.value}
                role="radio"
                aria-checked={selected.format === option.value}
                onClick={() =>
                  void onSelectOutput(item.staged_id, {
                    resize: selected.resize,
                    format: option.value
                  })
                }
              >
                {t(option.labelId)}
              </button>
            ))}
          </div>
        </>
      )}
      <div
        className="upload-output-summary"
        role="status"
        aria-label={t("upload.outputSummary")}
        data-upload-output-state={recompressing ? "recompressing" : "ready"}
      >
        {recompressing ? (
          <span>{t("upload.recompressing")}</span>
        ) : prepared ? (
          <>
            <span>{formatPreparedDimensions(prepared.width, prepared.height)}</span>
            <span>{formatUploadBytes(prepared.byte_count)}</span>
            {prepared.savings_percent > 0 ? (
              <span>{t("upload.savings", { percent: prepared.savings_percent })}</span>
            ) : null}
          </>
        ) : (
          <span>{t("upload.preparing")}</span>
        )}
      </div>
    </div>
  );
}

function formatPreparedDimensions(width: number | null, height: number | null): string {
  return width === null || height === null
    ? "—"
    : formatUploadDimensions({ width, height });
}

function detectPreviewMimeType(bytes: Uint8Array): string {
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return "image/jpeg";
  }
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  ) {
    return "image/png";
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return "image/webp";
  }
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x47 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x38 &&
    (bytes[4] === 0x37 || bytes[4] === 0x39) &&
    bytes[5] === 0x61
  ) {
    return "image/gif";
  }
  return "";
}

function PreparedUploadPreview({
  item,
  loadPreview
}: {
  item: StagedUploadItem;
  loadPreview: (stagedId: string, variantId: string) => Promise<number[]>;
}) {
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewIsGif, setPreviewIsGif] = useState<boolean | null>(null);
  const [actualSizeOpen, setActualSizeOpen] = useState(false);
  const previewButtonRef = useRef<HTMLButtonElement>(null);
  const activePreviewUrlRef = useRef<string | null>(null);
  const selectedVariantId =
    item.preparation.kind === "ready"
      ? item.preparation.variants.find(
          (variant) =>
            item.preparation.kind === "ready" &&
            variant.resize === item.preparation.selected.resize &&
            variant.format_choice === item.preparation.selected.format
        )?.variant_id ?? null
      : null;

  // The preview renders the Rust-owned bounded preview rendition, independent
  // of whichever outbound resize/format variant the user selects. Any ready
  // variant on the item resolves to that cached preview rendition, so anchor
  // on one stable variant and avoid reloading when upload quality changes.
  const previewVariantId =
    item.preparation.kind === "ready"
      ? item.preparation.variants.find(
          (variant) =>
            variant.resize === "original" && variant.format_choice === "keep"
        )?.variant_id ??
        item.preparation.variants[0]?.variant_id ??
        null
      : null;

  const recompressing =
    item.preparation.kind === "ready" &&
    item.preparation.pending != null &&
    selectedVariantId === null;

  useEffect(() => {
    let cancelled = false;
    let pendingObjectUrl: string | null = null;
    if (!previewVariantId) {
      return () => {
        cancelled = true;
      };
    }
    void loadPreview(item.staged_id, previewVariantId)
      .then((bytes) => {
        if (cancelled || bytes.length === 0) return;
        const byteArray = new Uint8Array(bytes);
        const detectedMime = detectPreviewMimeType(byteArray);
        const nextObjectUrl = createTrackedObjectURL(
          new Blob([byteArray], { type: detectedMime })
        );
        if (cancelled) {
          revokeTrackedObjectURL(nextObjectUrl);
          return;
        }
        pendingObjectUrl = nextObjectUrl;
        const previousObjectUrl = activePreviewUrlRef.current;
        activePreviewUrlRef.current = nextObjectUrl;
        setPreviewIsGif(detectedMime ? detectedMime === "image/gif" : null);
        setPreviewUrl(nextObjectUrl);
        pendingObjectUrl = null;
        if (previousObjectUrl && previousObjectUrl !== nextObjectUrl) {
          revokeTrackedObjectURL(previousObjectUrl);
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      if (pendingObjectUrl) {
        revokeTrackedObjectURL(pendingObjectUrl);
        pendingObjectUrl = null;
      }
    };
  }, [item.staged_id, loadPreview, previewVariantId]);

  useEffect(() => {
    return () => {
      const activeObjectUrl = activePreviewUrlRef.current;
      activePreviewUrlRef.current = null;
      if (activeObjectUrl) revokeTrackedObjectURL(activeObjectUrl);
    };
  }, []);

  const renderAsGif = previewIsGif ?? isGifMimeType(item.mime_type);

  return (
    <div className="upload-preview-shell">
      <div
        className="upload-preview-viewport"
        data-preview-mode="fit"
        data-recompressing={recompressing ? "true" : undefined}
      >
        {previewUrl ? (
          <Tooltip label={t("upload.previewActualSize")} placement="above">
            {(tooltipProps) => (
              <button
                type="button"
                ref={previewButtonRef}
                className="upload-preview-open"
                aria-label={t("upload.previewActualSize")}
                onClick={() => setActualSizeOpen(true)}
                {...tooltipProps}
              >
                {renderAsGif ? (
                  <AnimatedGifImage
                    className="upload-staging-preview"
                    src={previewUrl}
                    alt={t("upload.previewAlt")}
                  />
                ) : (
                  <img className="upload-staging-preview" src={previewUrl} alt={t("upload.previewAlt")} />
                )}
              </button>
            )}
          </Tooltip>
        ) : (
          <div className="upload-staging-preview-placeholder" aria-label={t("upload.previewAlt")} />
        )}
        {recompressing ? <span className="upload-preview-progress" role="presentation" /> : null}
      </div>
      {actualSizeOpen && previewUrl ? (
        <UploadActualSizePreview
          returnFocusRef={previewButtonRef}
          url={previewUrl}
          filename={item.filename}
          onClose={() => {
            setActualSizeOpen(false);
            // WebKit does not focus buttons on pointer activation, so native
            // dialog focus restoration alone cannot return to this trigger.
            previewButtonRef.current?.focus();
          }}
        />
      ) : null}
    </div>
  );
}

function UploadActualSizePreview({ url, filename, onClose, returnFocusRef }: {
  url: string;
  filename: string;
  onClose: () => void;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
}) {
  return (
    <FloatingLayer>
      <NativeModal
        returnFocusRef={returnFocusRef}
        onDismiss={onClose}
        className="upload-actual-size-dialog"
        aria-label={t("upload.previewActualSize")}
      >
        <div className="upload-staging-header">
          <h2 dir="auto">{filename}</h2>
          <Tooltip
            label={t("action.close", { title: t("upload.previewActualSize") })}
            placement="below"
            align="end"
          >
            {(tooltipProps) => (
              <button
                type="button"
                className="icon-button"
                aria-label={t("action.close", { title: t("upload.previewActualSize") })}
                onClick={onClose}
                {...tooltipProps}
              >
                <X size={ICON_SIZE.small} />
              </button>
            )}
          </Tooltip>
        </div>
        <div className="upload-actual-size-viewport" tabIndex={0}>
          <img src={url} alt={t("upload.previewAlt")} />
        </div>
      </NativeModal>
    </FloatingLayer>
  );
}

// ===== DirectoryPreviewDialog =====

/**
 * Confirm what a room actually is before joining it.
 *
 * Everything shown is Rust-projected `DirectoryPreviewState`; this component
 * decides nothing about joinability, it only renders the projection and
 * dispatches the two decisions the user can make.
 */
export function DirectoryPreviewDialog({
  isBusy,
  preview,
  onCancel,
  onConfirm
}: {
  isBusy: boolean;
  preview: Exclude<DirectoryPreviewState, { kind: "closed" }>;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const title = t("directory.previewTitle");

  const room = preview.kind === "ready" ? preview.room : null;
  const isSpace = room?.room_type === "m.space";
  const alias = room?.canonical_alias?.trim() || null;
  const displayName =
    room === null
      ? null
      : room.name.trim() ||
        alias ||
        t(isSpace ? "directory.unnamedSpace" : "directory.unnamedRoom");
  const alreadyJoined = room?.membership === "joined";
  // Only an outright invite-only rule makes a plain join pointless. `unknown`
  // stays offered: the server simply did not say, and refusing on silence
  // would block rooms that do accept the join.
  const joinBlockedReason: MessageId | null = alreadyJoined
    ? "directory.previewAlreadyJoined"
    : room?.joinability === "inviteOnly"
      ? "directory.previewInviteOnly"
      : room?.joinability === "restricted"
        ? "directory.previewRestricted"
        : room?.joinability === "unknown"
          ? "directory.previewUnknownJoinRule"
          : null;
  const canConfirm = room !== null && !isBusy;

  return (
    <NativeModal onDismiss={onCancel} dismissible={!isBusy}
      className="dialog-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <div className="dialog-box directory-preview">
        <div className="dialog-title">{title}</div>
        {preview.kind === "loading" ? (
          <div className="directory-preview-status">{t("directory.previewLoading")}</div>
        ) : null}
        {preview.kind === "failed" ? (
          <div className="directory-preview-status" role="alert">
            {t("directory.previewFailed", {
              reason: operationFailureLabel(preview.failureKind)
            })}
          </div>
        ) : null}
        {room && displayName ? (
          <div className="directory-preview-room">
            <h2 className="directory-preview-name">
              <span dir="auto">{displayName}</span>
              {isSpace ? (
                <span className="directory-result-type">{t("directory.spaceBadge")}</span>
              ) : null}
            </h2>
            {alias ? <div className="directory-preview-alias" dir="auto">{alias}</div> : null}
            {room.topic ? <p className="directory-preview-topic" dir="auto">{room.topic}</p> : null}
            <div className="directory-preview-meta">
              {tCount("directory.memberCount", room.joined_members, {
                count: uiNumberFormat().format(room.joined_members)
              })}
            </div>
            {joinBlockedReason ? (
              <div className="directory-preview-note">{t(joinBlockedReason)}</div>
            ) : null}
          </div>
        ) : null}
        <div className="dialog-actions">
          <button type="button" className="ghost" onClick={onCancel}>
            {t("directory.previewCancel")}
          </button>
          {room ? (
            <button
              type="button"
              className="primary"
              disabled={!canConfirm}
              onClick={onConfirm}
            >
              {alreadyJoined ? t("directory.previewOpenRoom") : t("directory.join")}
            </button>
          ) : null}
        </div>
      </div>
    </NativeModal>
  );
}
