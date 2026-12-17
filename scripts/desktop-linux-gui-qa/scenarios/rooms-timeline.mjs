import { existsSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { sendReadMarkers, sendRoomMessage } from "../../lib/local-homeserver-qa.mjs";
import { parseQaTitle,safeTimestamp,timestamp } from "../evidence.mjs";
import { cleanupLocalGuiScenario,recordLocalGuiEvidence,startLocalGuiScenario,waitForAuthScreen,waitForComposerSendSettled,waitForLocalLoginReady,waitForLocalSendSuccess,writeLocalLoginPipe } from "../local-session.mjs";
import { timeoutMs } from "../options.mjs";
import { sleep } from "../runtime.mjs";
import { MESSAGE_COMPOSER_SELECTOR,clickLatestMessageRedactButtonByText,clickMenuItemByText,clickRoomMemberAliasClear,clickVisibleButtonByAriaLabel,clickVisibleButtonByAriaLabelInElement,clickVisibleButtonByTextPrefix,clickVisibleMenuItemByText,clickWorkspaceButton,driveTimelineToBottom,elementCount,getRoomEvent,localDatetimeInputValue,openRoomContextMenu,scrollTimelineToTop,selectComposerText,selectRoomByName,setDatetimeLocalValue,setSyntheticFileInput,setTextInputValueByLabel,timelineDateJumpDiagnostics,waitForActiveRoomName,waitForCjkVisualContract,waitForDocumentText,waitForElementAttribute,waitForElementCount,waitForElementCountGreaterThan,waitForLatestEventMessageRow,waitForLatestEventMessageRowByText,waitForLatestMessageActionButton,waitForMessageSourceDialog,waitForPinnedRegionCleared,waitForPinnedRegionVisible,waitForQaTitle,waitForReplyLanded,waitForRichFormattedTimeline,waitForRoomInSection,waitForRoomManagementTopic,waitForRoomMemberAlias,waitForRoomMemberRole,waitForEditableValue,waitForTimelineAwayFromBottom,waitForTimelineFocusedContextReady,waitForTimelineScrollable,waitForTimelineScrolledToBottom,waitForTimelineSenderLabel,waitForTimelineViewMounted,waitForWorkspaceActive,waitForWorkspaceButton,writePngFixture } from "../webdriver.mjs";

export async function runLocalSendScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    const message = `Koushi GUI QA ${timestamp()}`;
    await composer.click();
    await composer.setValue(message);
    await session.browser.keys("Enter");
    await waitForLocalSendSuccess(session.browser, timeoutMs);
    await recordLocalGuiEvidence(session);
    console.log("gui_local_send=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalCreateRoomScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const baselineRooms = parseQaTitle(
      await session.browser.execute(() => document.title)
    ).rooms;

    const createButton = await session.browser.$('button[aria-label="Create room"]');
    await createButton.waitForDisplayed({ timeout: timeoutMs });
    await createButton.click();
    const nameInput = await session.browser.$('input[aria-label="Room name"]');
    await nameInput.waitForDisplayed({ timeout: timeoutMs });
    await nameInput.setValue(`QA Room ${timestamp()}`);
    const submit = await session.browser.$('button[aria-label="Submit create room"]');
    await submit.click();

    await waitForQaTitle(
      session.browser,
      (status) => status.rooms > baselineRooms,
      timeoutMs,
      "local GUI create room"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_create_room=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalCreateSpaceScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const baselineSpaces = parseQaTitle(
      await session.browser.execute(() => document.title)
    ).spaces;

    const createButton = await session.browser.$('button[aria-label="Create space"]');
    await createButton.waitForDisplayed({ timeout: timeoutMs });
    await createButton.click();
    const nameInput = await session.browser.$('input[aria-label="Space name"]');
    await nameInput.waitForDisplayed({ timeout: timeoutMs });
    await nameInput.setValue(`QA Space ${timestamp()}`);
    const submit = await session.browser.$('button[aria-label="Submit create space"]');
    await submit.click();

    await waitForQaTitle(
      session.browser,
      (status) => status.spaces > baselineSpaces,
      timeoutMs,
      "local GUI create space"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_create_space=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalSpacesNavScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const baselineSpaces = parseQaTitle(
      await session.browser.execute(() => document.title)
    ).spaces;
    const spaceName = `QA Nav Space ${safeTimestamp()}`;
    const createButton = await session.browser.$('button[aria-label="Create space"]');
    await createButton.waitForDisplayed({ timeout: timeoutMs });
    await createButton.click();
    const nameInput = await session.browser.$('input[aria-label="Space name"]');
    await nameInput.waitForDisplayed({ timeout: timeoutMs });
    await nameInput.setValue(spaceName);
    const submit = await session.browser.$('button[aria-label="Submit create space"]');
    await submit.click();
    await waitForQaTitle(
      session.browser,
      (status) => status.spaces > baselineSpaces,
      timeoutMs,
      "local GUI spaces navigation create"
    );
    await waitForWorkspaceButton(session.browser, spaceName, timeoutMs, "created space");

    await clickWorkspaceButton(session.browser, "Home", timeoutMs, "local GUI spaces home");
    await waitForWorkspaceActive(session.browser, "Home", true, timeoutMs, "local GUI spaces home");
    console.log("gui_local_spaces_home=ok");

    await clickWorkspaceButton(session.browser, spaceName, timeoutMs, "local GUI spaces select");
    await waitForWorkspaceActive(
      session.browser,
      spaceName,
      true,
      timeoutMs,
      "local GUI spaces select"
    );
    console.log("gui_local_spaces_nav=ok");

    const spaceInfo = await session.browser.$('button[aria-label="Space info and settings"]');
    await spaceInfo.waitForDisplayed({ timeout: timeoutMs });
    await spaceInfo.click();
    await waitForQaTitle(
      session.browser,
      (status) => status.panel === "spaceInfo",
      timeoutMs,
      "local GUI spaces info panel"
    );
    await waitForDocumentText(
      session.browser,
      [spaceName],
      timeoutMs,
      "local GUI spaces info panel"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_spaces_info=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalReplyScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    // A reply needs a real, server-acked event to target. Send one first so a
    // timeline row with a reply affordance exists.
    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue(`QA reply root ${timestamp()}`);
    await session.browser.keys("Enter");
    await waitForLocalSendSuccess(session.browser, timeoutMs);

    // The reply action sits in a hover-revealed `.message-actions` container
    // (opacity:0 until `.message:hover`/`:focus-within`), so move the pointer
    // over it before interacting. Then open reply mode and confirm the composer
    // surfaced the Rust-backed reply state (Cancel reply affordance).
    const replyButton = await session.browser.$('[aria-label="Reply to message"]');
    await replyButton.waitForExist({ timeout: timeoutMs });
    await replyButton.moveTo();
    await replyButton.waitForDisplayed({ timeout: timeoutMs });
    await replyButton.click();
    const cancelReply = await session.browser.$('[aria-label="Cancel reply"]');
    await cancelReply.waitForDisplayed({ timeout: timeoutMs });

    // Send the reply and wait for it to land (a new timeline row, or a
    // `data-reply="true"` row when the reply relation is surfaced).
    const baselineMessages = await session.browser.execute(
      () => document.querySelectorAll(".message").length
    );
    await composer.click();
    await composer.setValue(`QA reply body ${timestamp()}`);
    await session.browser.keys("Enter");
    await waitForReplyLanded(session.browser, baselineMessages, timeoutMs);
    await recordLocalGuiEvidence(session);
    console.log("gui_local_reply=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalRoomTagsScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const roomName = "QA Seed Room";
    await waitForRoomInSection(
      session.browser,
      "rooms",
      roomName,
      true,
      timeoutMs,
      "local GUI room tag baseline"
    );
    await waitForRoomInSection(
      session.browser,
      "favourites",
      roomName,
      false,
      timeoutMs,
      "local GUI room tag baseline"
    );

    await openRoomContextMenu(session.browser, "rooms", roomName);
    await clickMenuItemByText(session.browser, "Add to Favourites", timeoutMs);
    await waitForRoomInSection(
      session.browser,
      "favourites",
      roomName,
      true,
      timeoutMs,
      "local GUI room tag set"
    );
    await waitForRoomInSection(
      session.browser,
      "rooms",
      roomName,
      false,
      timeoutMs,
      "local GUI room tag set"
    );
    console.log("gui_local_room_tag_set=ok");

    await openRoomContextMenu(session.browser, "favourites", roomName);
    await clickMenuItemByText(session.browser, "Remove from Favourites", timeoutMs);
    await waitForRoomInSection(
      session.browser,
      "rooms",
      roomName,
      true,
      timeoutMs,
      "local GUI room tag remove"
    );
    await waitForRoomInSection(
      session.browser,
      "favourites",
      roomName,
      false,
      timeoutMs,
      "local GUI room tag remove"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_room_tag_removed=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalRoomManagementScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const roomInfoButton = await session.browser.$('button[aria-label="Room info"]');
    await roomInfoButton.waitForDisplayed({ timeout: timeoutMs });
    await roomInfoButton.click();

    // Issue #1008: the topic is edited in its own property card.
    const editTopicButton = await session.browser.$(
      '[data-setting-property="topic"] button[aria-label="Edit topic"]'
    );
    await editTopicButton.waitForDisplayed({ timeout: timeoutMs });
    await editTopicButton.click();
    const topicInput = await session.browser.$(
      '[data-setting-property="topic"] textarea[aria-label="Room topic"]'
    );
    await topicInput.waitForDisplayed({ timeout: timeoutMs });
    await topicInput.setValue(session.roomManagementTopic);
    const saveTopicButton = await session.browser.$(
      '[data-setting-property="topic"] button[aria-label="Save topic"]'
    );
    await saveTopicButton.waitForDisplayed({ timeout: timeoutMs });
    await saveTopicButton.click();
    await waitForRoomManagementTopic(
      session.browser,
      session.roomManagementTopic,
      timeoutMs,
      "local GUI room management topic"
    );
    console.log("gui_local_room_topic=ok");

    await waitForElementCount(
      session.browser,
      ".room-member-row",
      1,
      timeoutMs,
      "local GUI room management member baseline"
    );
    const roleSelect = await session.browser.$('select[aria-label^="Member role for"]');
    await roleSelect.waitForDisplayed({ timeout: timeoutMs });
    await roleSelect.selectByAttribute("value", "50");
    await waitForRoomMemberRole(
      session.browser,
      "Moderator",
      "50",
      timeoutMs,
      "local GUI room management role"
    );
    console.log("gui_local_room_role=ok");

    const kickButton = await session.browser.$('.room-member-row button[data-action="kick"]');
    await kickButton.waitForDisplayed({ timeout: timeoutMs });
    await kickButton.click();
    await waitForElementCount(
      session.browser,
      ".room-member-row",
      0,
      timeoutMs,
      "local GUI room management kick"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_room_kick=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalActivityScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const activityButton = await session.browser.$('button[aria-label="Activity"]');
    await activityButton.waitForDisplayed({ timeout: timeoutMs });
    await activityButton.click();
    const activityMain = await session.browser.$('main[aria-labelledby="activity-title"]');
    await activityMain.waitForDisplayed({ timeout: timeoutMs });
    console.log("gui_local_activity_open=ok");

    const unreadTabSelector = "//button[@role='tab' and normalize-space()='Unread']";
    const unreadTab = await session.browser.$(unreadTabSelector);
    await unreadTab.waitForDisplayed({ timeout: timeoutMs });
    await unreadTab.click();
    await waitForElementAttribute(
      session.browser,
      unreadTabSelector,
      "aria-selected",
      "true",
      timeoutMs,
      "local GUI activity unread tab"
    );
    console.log("gui_local_activity_unread_tab=ok");

    const recentTabSelector = "//button[@role='tab' and normalize-space()='Recent']";
    const recentTab = await session.browser.$(recentTabSelector);
    await recentTab.waitForDisplayed({ timeout: timeoutMs });
    await recentTab.click();
    await waitForElementAttribute(
      session.browser,
      recentTabSelector,
      "aria-selected",
      "true",
      timeoutMs,
      "local GUI activity recent tab"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_activity_recent_tab=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalExploreScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const baselineRooms = parseQaTitle(await session.browser.execute(() => document.title)).rooms;
    const exploreButton = await session.browser.$('button[aria-label="Explore"]');
    await exploreButton.waitForDisplayed({ timeout: timeoutMs });
    await exploreButton.click();

    const searchInput = await session.browser.$('input[aria-label="Search term"]');
    await searchInput.waitForDisplayed({ timeout: timeoutMs });
    await searchInput.setValue(session.directoryRoomName);
    const searchButton = await session.browser.$('button[aria-label="Search"]');
    await searchButton.click();

    await waitForDocumentText(
      session.browser,
      [session.directoryRoomName],
      timeoutMs,
      "local GUI public directory query"
    );
    console.log("gui_local_explore_query=ok");

    const joinButton = await session.browser.$(
      `button[aria-label=${JSON.stringify(`Join ${session.directoryRoomName}`)}]`
    );
    await joinButton.waitForDisplayed({ timeout: timeoutMs });
    await joinButton.click();

    await waitForQaTitle(
      session.browser,
      (status) => status.rooms > baselineRooms,
      timeoutMs,
      "local GUI public directory join"
    );
    await waitForRoomInSection(
      session.browser,
      "rooms",
      session.directoryRoomName,
      true,
      timeoutMs,
      "local GUI public directory joined room"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_explore_join=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

async function waitForReceiptCount(browser, expectedCount, timeout, description) {
  const startedAt = Date.now();
  while (Date.now() - startedAt < timeout) {
    const matched = await browser.execute((count) =>
      [...document.querySelectorAll('.message-receipts')].some((element) =>
        (element.getAttribute('aria-label') ?? '').startsWith(`Read by ${count}:`)
      ), expectedCount);
    if (matched) return;
    await sleep(250);
  }
  throw new Error(`${description} did not observe Read by ${expectedCount}`);
}

export async function runLocalReceiptReadersScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForDocumentText(
      session.browser,
      [session.readerSeedBody],
      timeoutMs,
      "local GUI receipt-reader seed"
    );
    // Publish one helper marker only after the previous marker is visible. This
    // is an observation barrier, not a timing delay: it proves that each
    // incremental sliding-sync receipt update is accumulated by Core.
    for (const [index, helper] of session.readerHelpers.entries()) {
      await sendReadMarkers(
        session.credentials.homeserver,
        helper.accessToken,
        session.seedRoomId,
        session.readerEventId
      );
      await waitForReceiptCount(
        session.browser,
        index + 1,
        timeoutMs,
        `local GUI receipt reader ${index + 1}`
      );
    }
    await waitForDocumentText(
      session.browser,
      ["+2"],
      timeoutMs,
      "local GUI compact receipt overflow"
    );
    const receiptAnchor = await session.browser.$(
      '.message-receipts[aria-label^="Read by 5"]'
    );
    await receiptAnchor.waitForDisplayed({ timeout: timeoutMs });
    await receiptAnchor.click();
    await waitForElementCount(
      session.browser,
      ".receipt-tooltip",
      1,
      timeoutMs,
      "local GUI receipt-reader popup"
    );
    await waitForDocumentText(
      session.browser,
      session.readerDisplayNames,
      timeoutMs,
      "local GUI receipt-reader rows"
    );
    console.log("gui_local_reader_subscribe=ok");

    await session.browser.keys("Escape");
    await waitForElementCount(
      session.browser,
      ".receipt-tooltip",
      0,
      timeoutMs,
      "local GUI receipt-reader close"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_reader_close=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalMessageActionsScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForQaTitle(
      session.browser,
      (status) =>
        status.timeline_room === true &&
        status.timeline_subscribed === true,
      timeoutMs,
      "local GUI message actions timeline room"
    );
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await sleep(1000);
    const seedBaselineMessages = await elementCount(session.browser, ".message");
    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue("QA message action seed");
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI message actions seed");
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      seedBaselineMessages,
      timeoutMs,
      "local GUI message actions seed message render"
    );

    const actionButton = await waitForLatestMessageActionButton(session.browser, timeoutMs);
    await actionButton.moveTo();
    await actionButton.waitForDisplayed({ timeout: timeoutMs });
    await actionButton.click();
    await clickVisibleMenuItemByText(session.browser, "View source", timeoutMs);
    await waitForMessageSourceDialog(session.browser, timeoutMs);
    console.log("gui_local_message_source=ok");

    const closeSource = await session.browser.$('button[aria-label="Close message source"]');
    await closeSource.waitForDisplayed({ timeout: timeoutMs });
    await closeSource.click();

    const baselineMessages = await elementCount(session.browser, ".message[data-event-id]");
    const forwardActionButton = await waitForLatestMessageActionButton(session.browser, timeoutMs);
    await forwardActionButton.moveTo();
    await forwardActionButton.waitForDisplayed({ timeout: timeoutMs });
    await forwardActionButton.click();
    await clickVisibleMenuItemByText(session.browser, "Forward", timeoutMs);
    await clickVisibleMenuItemByText(session.browser, "QA Seed Room", timeoutMs);
    await waitForElementCountGreaterThan(
      session.browser,
      ".message[data-event-id]",
      baselineMessages,
      timeoutMs,
      "local GUI message forward"
    );
    console.log("gui_local_message_forward=ok");

    const redactedBaselineMessages = await elementCount(
      session.browser,
      '.message[data-redacted="true"]'
    );
    const hideRedactedBody = "QA hide redacted seed";
    const hideRedactedBaselineMessages = await elementCount(session.browser, ".message");
    const hideRedactedComposer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await hideRedactedComposer.waitForDisplayed({ timeout: timeoutMs });
    await hideRedactedComposer.click();
    await hideRedactedComposer.clearValue();
    // WebKit's bulk element-send-keys loses Shift/case in this editable.
    // Exercise real key presses, including explicit modifier lifetimes.
    for (const character of hideRedactedBody) {
      const key = session.browser.action("key");
      const uppercase = /[A-Z]/.test(character);
      if (uppercase) key.down("\uE008");
      key.down(character.toLowerCase()).up(character.toLowerCase());
      if (uppercase) key.up("\uE008");
      await key.perform();
    }
    await waitForEditableValue(session.browser, MESSAGE_COMPOSER_SELECTOR, hideRedactedBody, timeoutMs, "redaction seed input");
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(
      session.browser,
      timeoutMs,
      "local GUI hide redacted seed"
    );
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      hideRedactedBaselineMessages,
      timeoutMs,
      "local GUI hide redacted seed message render"
    );
    await clickLatestMessageRedactButtonByText(session.browser, hideRedactedBody, timeoutMs);
    const userSettings = await session.browser.$('button[aria-label="User settings"]');
    await userSettings.waitForDisplayed({ timeout: timeoutMs });
    await userSettings.click();
    const hideDeletedToggleSelector =
      '//button[@role="switch" and @aria-label="Hide deleted messages"]';
    const hideDeletedToggle = await session.browser.$(hideDeletedToggleSelector);
    await hideDeletedToggle.waitForDisplayed({ timeout: timeoutMs });
    // #2166: the Rust default leaves a placeholder, so check it is shown first,
    // then opt in to hiding to verify both projections.
    await waitForElementAttribute(session.browser, hideDeletedToggleSelector, "aria-checked", "false", timeoutMs, "default hide redacted setting");
    await waitForElementCountGreaterThan(
      session.browser,
      '.message[data-redacted="true"]',
      redactedBaselineMessages,
      timeoutMs,
      "local GUI redacted message render"
    );
    await waitForDocumentText(
      session.browser,
      ["Message deleted"],
      timeoutMs,
      "local GUI redacted message placeholder"
    );
    await hideDeletedToggle.click();
    await waitForElementAttribute(
      session.browser,
      hideDeletedToggleSelector,
      "aria-checked",
      "true",
      timeoutMs,
      "hide redacted setting after toggle"
    );
    await waitForElementCount(
      session.browser,
      '.message[data-redacted="true"]',
      redactedBaselineMessages,
      timeoutMs,
      "local GUI hide redacted projection"
    );

    await recordLocalGuiEvidence(session);
    console.log("gui_local_hide_redacted=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalPinsScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForQaTitle(
      session.browser,
      (status) => status.timeline_room === true && status.timeline_subscribed === true,
      timeoutMs,
      "local GUI pins timeline room"
    );
    await waitForTimelineViewMounted(session.browser, timeoutMs);

    const row = await waitForLatestEventMessageRow(
      session.browser,
      timeoutMs,
      "local GUI pin target"
    );
    await row.moveTo();
    await clickVisibleButtonByAriaLabelInElement(
      row,
      "Pin message",
      timeoutMs,
      "local GUI pin message"
    );
    await waitForPinnedRegionVisible(session.browser, timeoutMs, "local GUI pin set");
    console.log("gui_local_pin_set=ok");

    await row.moveTo();
    await clickVisibleButtonByAriaLabelInElement(
      row,
      "Unpin message",
      timeoutMs,
      "local GUI unpin message"
    );
    await waitForPinnedRegionCleared(session.browser, timeoutMs, "local GUI pin clear");

    await recordLocalGuiEvidence(session);
    console.log("gui_local_pin_removed=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalSavedMessagesScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    const dismissOwnSessionsModal = async () => {
      await session.browser.execute(() => {
        const modal = document.querySelector(".unverified-own-sessions-modal");
        if (!modal) return;
        const laterButton = modal.querySelector(".dialog-actions button:not(.is-primary)");
        if (laterButton instanceof HTMLElement) {
          laterButton.click();
        }
      });
    };
    const modalDeadline = Date.now() + 3000;
    while (Date.now() < modalDeadline) {
      const hasModal = (await elementCount(session.browser, ".unverified-own-sessions-modal")) > 0;
      if (hasModal) {
        await dismissOwnSessionsModal();
        break;
      }
      await sleep(200);
    }
    await dismissOwnSessionsModal();
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForQaTitle(
      session.browser,
      (status) => status.timeline_room === true && status.timeline_subscribed === true,
      timeoutMs,
      "local GUI saved messages timeline room"
    );
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await sleep(1000);
    await dismissOwnSessionsModal();

    const seedBaselineMessages = await elementCount(session.browser, ".message");
    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue("QA saved message seed");
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI saved message seed");
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      seedBaselineMessages,
      timeoutMs,
      "local GUI saved message seed render"
    );

    const actionButton = await waitForLatestMessageActionButton(session.browser, timeoutMs);
    await actionButton.moveTo();
    await actionButton.waitForDisplayed({ timeout: timeoutMs });
    await actionButton.click();
    await clickVisibleMenuItemByText(session.browser, "Save message", timeoutMs);

    const savedRailButton = await session.browser.$('button[aria-label="Saved messages"]');
    await savedRailButton.waitForDisplayed({ timeout: timeoutMs });
    await savedRailButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, ".saved-messages-row")) >= 1,
      { timeout: timeoutMs, timeoutMsg: "saved message row did not appear in Saved view" }
    );
    console.log("gui_local_saved_message_save=ok");

    const jumpButton = await session.browser.$(".saved-messages-row-open");
    await jumpButton.waitForDisplayed({ timeout: timeoutMs });
    await jumpButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, ".saved-messages-panel")) === 0,
      { timeout: timeoutMs, timeoutMsg: "Saved panel did not close after jump-to-source" }
    );
    console.log("gui_local_saved_message_jump=ok");

    await savedRailButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, ".saved-messages-row")) >= 1,
      { timeout: timeoutMs, timeoutMsg: "saved message row missing when reopening Saved view" }
    );
    const unsaveButton = await session.browser.$(".saved-messages-row-unsave");
    await unsaveButton.waitForDisplayed({ timeout: timeoutMs });
    await unsaveButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, ".saved-messages-row")) === 0,
      { timeout: timeoutMs, timeoutMsg: "saved message row did not clear after unsave" }
    );

    await recordLocalGuiEvidence(session);
    console.log("gui_local_saved_message_unsave=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalStickersScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const dismissOwnSessionsModal = async () => {
      await session.browser.execute(() => {
        const modal = document.querySelector(".unverified-own-sessions-modal");
        if (!modal) return;
        const laterButton = modal.querySelector(".dialog-actions button:not(.is-primary)");
        if (laterButton instanceof HTMLElement) {
          laterButton.click();
        }
      });
    };
    await dismissOwnSessionsModal();

    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForQaTitle(
      session.browser,
      (status) => status.timeline_room === true && status.timeline_subscribed === true,
      timeoutMs,
      "local GUI stickers timeline room"
    );
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await dismissOwnSessionsModal();

    // 1. Open Account Settings and manage personal pack (create, upload image, rename shortcode, export).
    const accountSettingsButton = await session.browser.$('button[aria-label="Account Settings"]');
    await accountSettingsButton.waitForDisplayed({ timeout: timeoutMs });
    await accountSettingsButton.click();
    const imagePacksSection = await session.browser.$("#settings-image-packs");
    await imagePacksSection.waitForDisplayed({ timeout: timeoutMs });

    await setTextInputValueByLabel(session.browser, "QA Sticker Pack", "Pack name");
    const createPackButton = await session.browser.$(
      "//section[@id='settings-image-packs']//button[normalize-space()='Create pack']"
    );
    await createPackButton.waitForEnabled({ timeout: timeoutMs });
    await createPackButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, '.image-pack-card[data-pack-id="account"]')) >= 1,
      { timeout: timeoutMs, timeoutMsg: "account image pack card did not appear after creation" }
    );

    const pngFilename = "qa-sticker.png";
    const pngPath = join(session.runDir, pngFilename);
    writePngFixture(pngPath, 16, 16);
    await setTextInputValueByLabel(session.browser, "wave_raw", "Shortcode");
    await setTextInputValueByLabel(session.browser, "QA Sticker Wave", "Description");
    await setSyntheticFileInput(
      session.browser,
      'input[type="file"][aria-label="Upload image file"]',
      pngPath,
      pngFilename,
      "image/png",
      readFileSync(pngPath)
    );
    const addImageButton = await session.browser.$(
      "//section[@id='settings-image-packs']//button[normalize-space()='Add image']"
    );
    await addImageButton.waitForEnabled({ timeout: timeoutMs });
    await addImageButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, '.image-pack-item[data-image-shortcode="wave_raw"]')) >= 1,
      { timeout: timeoutMs, timeoutMsg: "uploaded pack image did not appear in pack list" }
    );

    await setTextInputValueByLabel(session.browser, "qawave", "New shortcode (wave_raw)");
    const renameButton = await session.browser.$(
      "//li[@data-image-shortcode='wave_raw']//button[normalize-space()='Rename']"
    );
    await renameButton.waitForEnabled({ timeout: timeoutMs });
    await renameButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, '.image-pack-item[data-image-shortcode="qawave"]')) >= 1,
      { timeout: timeoutMs, timeoutMsg: "renamed shortcode qawave did not appear in pack list" }
    );

    const exportButton = await session.browser.$(
      "//div[@data-pack-id='account']//button[normalize-space()='Export JSON']"
    );
    await exportButton.waitForEnabled({ timeout: timeoutMs });
    await exportButton.click();
    await session.browser.waitUntil(
      async () =>
        await session.browser.execute(() => {
          const pre = document.querySelector(".image-packs-exported-json");
          return Boolean(pre?.textContent && pre.textContent.includes('"qawave"'));
        }),
      { timeout: timeoutMs, timeoutMsg: "exported MSC2545 JSON did not render with qawave" }
    );
    console.log("gui_local_stickers_pack_crud=ok");

    // Close Account Settings modal.
    const closeModalButton = await session.browser.$(
      ".user-settings-modal .app-modal-header button.icon-button"
    );
    await closeModalButton.waitForDisplayed({ timeout: timeoutMs });
    await closeModalButton.click();
    await session.browser.waitUntil(
      async () => (await elementCount(session.browser, ".user-settings-modal")) === 0,
      { timeout: timeoutMs, timeoutMsg: "account settings modal did not close" }
    );

    // 2. Pick a sticker from Sticker Picker -> m.sticker appears in Rust timeline.
    const baselineStickers = await elementCount(
      session.browser,
      '.message-media[data-media-kind="Sticker"]'
    );
    const stickerTrigger = await session.browser.$('button[aria-label="Send sticker"]');
    await stickerTrigger.waitForDisplayed({ timeout: timeoutMs });
    await stickerTrigger.click();
    const stickerChoice = await session.browser.$('button[data-sticker-shortcode="qawave"]');
    await stickerChoice.waitForDisplayed({ timeout: timeoutMs });
    await stickerChoice.click();
    await waitForElementCountGreaterThan(
      session.browser,
      '.message-media[data-media-kind="Sticker"]',
      baselineStickers,
      timeoutMs,
      "local GUI m.sticker render"
    );
    await session.browser.waitUntil(
      async () =>
        await session.browser.execute(() => {
          const img = document.querySelector(
            '.message-media[data-media-kind="Sticker"][data-download-state="ready"] img.message-media-sticker-image'
          );
          return Boolean(
            img instanceof HTMLImageElement &&
              img.getAttribute("src") &&
              img.complete &&
              img.naturalWidth > 0
          );
        }),
      { timeout: timeoutMs, timeoutMsg: "m.sticker image did not finish downloading and rendering" }
    );
    console.log("gui_local_stickers_send=ok");

    // 3. Type custom-emoji shortcode in composer -> resolves to pack image in composer and in sent message.
    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue("Hi :qawave:");
    await session.browser.waitUntil(
      async () =>
        await session.browser.execute(() => {
          const chip = document.querySelector(
            '.composer-resolved-emojis [data-resolved-shortcode="qawave"]'
          );
          if (!chip) return false;
          const img = chip.querySelector('img[data-mxc-uri^="mxc://"]');
          return Boolean(
            img instanceof HTMLImageElement &&
              img.getAttribute("src") &&
              img.complete &&
              img.naturalWidth > 0
          );
        }),
      { timeout: timeoutMs, timeoutMsg: "custom emoji :qawave: did not resolve to its pack image in composer" }
    );
    const baselineMessages = await elementCount(session.browser, ".message");
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI custom emoji send");
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      baselineMessages,
      timeoutMs,
      "local GUI custom emoji message render"
    );
    await session.browser.waitUntil(
      async () =>
        await session.browser.execute(() => {
          const img = document.querySelector(
            'img.custom-emoji-inline[data-mx-emoticon][data-mxc-uri^="mxc://"]'
          );
          return Boolean(
            img instanceof HTMLImageElement &&
              img.getAttribute("src") &&
              img.complete &&
              img.naturalWidth > 0
          );
        }),
      { timeout: timeoutMs, timeoutMsg: "sent custom emoji image did not render in timeline" }
    );
    console.log("gui_local_stickers_composer_shortcode=ok");

    // 4. React with custom emoji from EmojiPicker -> resolves to pack image as a reaction.
    const latestRow = await waitForLatestEventMessageRow(session.browser, timeoutMs);
    await latestRow.moveTo();
    const reactButton = await latestRow.$('button[aria-label="Add reaction"]');
    await reactButton.waitForDisplayed({ timeout: timeoutMs });
    await reactButton.click();
    const moreReactionsButton = await session.browser.$(".quick-reaction-more");
    await moreReactionsButton.waitForDisplayed({ timeout: timeoutMs });
    await moreReactionsButton.click();
    const customEmojiOption = await session.browser.$('button[data-custom-shortcode="qawave"]');
    await customEmojiOption.waitForDisplayed({ timeout: timeoutMs });
    await customEmojiOption.click();
    await session.browser.waitUntil(
      async () =>
        await session.browser.execute(() => {
          const img = document.querySelector(
            '.reaction-pill img.reaction-custom-emoji[data-custom-emoji-mxc^="mxc://"]'
          );
          return Boolean(
            img instanceof HTMLImageElement &&
              img.getAttribute("src") &&
              img.complete &&
              img.naturalWidth > 0
          );
        }),
      { timeout: timeoutMs, timeoutMsg: "custom emoji reaction image did not render on message" }
    );
    console.log("gui_local_stickers_reaction_shortcode=ok");

    await recordLocalGuiEvidence(session);
    console.log("gui_local_stickers=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalPollsScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    const dismissOwnSessionsModal = async () => {
      await session.browser.execute(() => {
        const modal = document.querySelector(".unverified-own-sessions-modal");
        if (!modal) return;
        const laterButton = modal.querySelector(".dialog-actions button:not(.is-primary)");
        if (laterButton instanceof HTMLElement) {
          laterButton.click();
        }
      });
    };
    const modalDeadline = Date.now() + 3000;
    while (Date.now() < modalDeadline) {
      const hasModal = (await elementCount(session.browser, ".unverified-own-sessions-modal")) > 0;
      if (hasModal) {
        await dismissOwnSessionsModal();
        break;
      }
      await sleep(200);
    }
    await dismissOwnSessionsModal();
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForQaTitle(
      session.browser,
      (status) => status.timeline_room === true && status.timeline_subscribed === true,
      timeoutMs,
      "local GUI polls timeline room"
    );
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await sleep(1000);
    await dismissOwnSessionsModal();

    const plusButton = await session.browser.$('[data-testid="composer-plus-button"]');
    await plusButton.waitForDisplayed({ timeout: timeoutMs });
    await plusButton.click();

    const createPollMenuItem = await session.browser.$('[data-testid="composer-create-poll-item"]');
    await createPollMenuItem.waitForDisplayed({ timeout: timeoutMs });
    await createPollMenuItem.click();

    const creatorDialog = await session.browser.$('[data-testid="poll-creator-dialog"]');
    await creatorDialog.waitForDisplayed({ timeout: timeoutMs });

    const questionInput = await session.browser.$('[data-testid="poll-question-input"]');
    await questionInput.waitForDisplayed({ timeout: timeoutMs });
    await questionInput.setValue("QA lunch poll");

    const optionZero = await session.browser.$('[data-testid="poll-option-input-0"]');
    await optionZero.waitForDisplayed({ timeout: timeoutMs });
    await optionZero.setValue("Ramen");

    const optionOne = await session.browser.$('[data-testid="poll-option-input-1"]');
    await optionOne.waitForDisplayed({ timeout: timeoutMs });
    await optionOne.setValue("Sushi");

    const submitButton = await session.browser.$('[data-testid="poll-create-submit"]');
    await submitButton.waitForEnabled({ timeout: timeoutMs });
    await submitButton.click();

    await session.browser.waitUntil(
      async () =>
        (await elementCount(session.browser, '[data-testid="poll-creator-dialog"]')) === 0 &&
        (await elementCount(session.browser, '[data-testid="poll-bubble"]')) >= 1,
      { timeout: timeoutMs, timeoutMsg: "poll bubble did not render after start_poll" }
    );
    await session.browser.waitUntil(
      async () =>
        session.browser.execute(() => {
          const bubble = document.querySelector('[data-testid="poll-bubble"]');
          if (!bubble) return false;
          const options = bubble.querySelectorAll("[data-poll-option-id]");
          return options.length === 2 && bubble.getAttribute("data-poll-ended") === "false";
        }),
      { timeout: timeoutMs, timeoutMsg: "poll bubble did not expose 2 open options" }
    );
    console.log("gui_local_poll_create=ok");

    const firstOption = await session.browser.$('[data-testid="poll-bubble"] [data-poll-option-id]');
    await firstOption.waitForDisplayed({ timeout: timeoutMs });
    await firstOption.click();

    await session.browser.waitUntil(
      async () =>
        session.browser.execute(() => {
          const bubble = document.querySelector('[data-testid="poll-bubble"]');
          if (!bubble) return false;
          const options = Array.from(bubble.querySelectorAll("[data-poll-option-id]"));
          if (options.length < 2) return false;
          const first = options[0];
          const firstCount = first.querySelector('[data-testid="poll-option-count"]')?.textContent?.trim() ?? "";
          const summary = bubble.querySelector('[data-testid="poll-summary"]')?.textContent?.trim() ?? "";
          return (
            first.getAttribute("aria-pressed") === "true" &&
            firstCount === "1 vote" &&
            summary === "1 vote"
          );
        }),
      { timeout: timeoutMs, timeoutMsg: "Rust-owned poll tally did not update after cast_poll_vote" }
    );
    console.log("gui_local_poll_vote=ok");

    const endButton = await session.browser.$('[data-testid="poll-end-button"]');
    await endButton.waitForDisplayed({ timeout: timeoutMs });
    await endButton.click();

    await session.browser.waitUntil(
      async () =>
        session.browser.execute(() => {
          const bubble = document.querySelector('[data-testid="poll-bubble"]');
          if (!bubble) return false;
          const ended = bubble.getAttribute("data-poll-ended") === "true";
          const endBtnGone = bubble.querySelector('[data-testid="poll-end-button"]') === null;
          const options = Array.from(bubble.querySelectorAll("[data-poll-option-id]"));
          const allLocked =
            options.length === 2 &&
            options.every((opt) => opt instanceof HTMLButtonElement && opt.disabled);
          const firstIsWinner = options[0]?.getAttribute("data-poll-winner") === "true";
          return ended && endBtnGone && allLocked && firstIsWinner;
        }),
      { timeout: timeoutMs, timeoutMsg: "poll did not finalize and lock options after end_poll" }
    );

    await recordLocalGuiEvidence(session);
    console.log("gui_local_poll_end=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalComposerScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue("@qa");

    const mentionOption = await session.browser.$('button[role="option"]');
    await mentionOption.waitForDisplayed({ timeout: timeoutMs });
    await mentionOption.click();
    await waitForElementCountGreaterThan(
      session.browser,
      ".composer-mention-pills .mention-pill",
      0,
      timeoutMs,
      "local GUI mention pill"
    );
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI mention send");
    console.log("gui_local_mention=ok");

    await composer.click();
    await composer.setValue("world");
    await selectComposerText(session.browser);
    const boldButton = await session.browser.$('button[aria-label="Bold"]');
    await boldButton.waitForDisplayed({ timeout: timeoutMs });
    await boldButton.click();
    await waitForEditableValue(
      session.browser,
      MESSAGE_COMPOSER_SELECTOR,
      "**world**",
      timeoutMs,
      "local GUI bold markdown"
    );
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI markdown send");
    console.log("gui_local_markdown=ok");

    await composer.click();
    await composer.setValue("/me waves");
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI slash send");
    await recordLocalGuiEvidence(session);
    console.log("gui_local_slash=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

/**
 * Closes the scheduled-message edit form. Its Cancel button has no accessible
 * name of its own and its text (`Cancel`) is a prefix of every other row's
 * `Cancel scheduled send`, so click it inside the form element only.
 */
async function clickScheduledEditCancel(browser) {
  const clicked = await browser.execute(() => {
    const form = document.querySelector("form.scheduled-message-edit");
    if (!form) {
      return false;
    }
    const button = Array.from(form.querySelectorAll("button")).find(
      (candidate) => (candidate.textContent ?? "").trim() === "Cancel"
    );
    if (!(button instanceof HTMLButtonElement)) {
      return false;
    }
    button.click();
    return true;
  });
  if (!clicked) {
    throw new Error("scheduled send edit Cancel button was not found");
  }
}

export async function runLocalScheduledSendScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);

    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue(`QA scheduled body ${safeTimestamp()}`);

    const sendLater = await session.browser.$('button[aria-label="Send later"]');
    await sendLater.waitForDisplayed({ timeout: timeoutMs });
    await sendLater.click();

    const scheduleInput = await session.browser.$('input[aria-label="Scheduled send time"]');
    await scheduleInput.waitForDisplayed({ timeout: timeoutMs });
    const scheduledValue = await localDatetimeInputValue(
      session.browser,
      Date.now() + 24 * 60 * 60_000
    );
    await setDatetimeLocalValue(session.browser, scheduledValue, "Scheduled send time");
    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Schedule send",
      timeoutMs,
      "local GUI scheduled send create"
    );
    await waitForDocumentText(
      session.browser,
      ["Scheduled messages", "Local fallback"],
      timeoutMs,
      "local GUI scheduled send create"
    );
    await waitForEditableValue(
      session.browser,
      MESSAGE_COMPOSER_SELECTOR,
      "",
      timeoutMs,
      "local GUI scheduled send draft clear"
    );
    console.log("gui_local_scheduled_create=ok");

    const editButton = await session.browser.$('button[aria-label="Edit scheduled send"]');
    await editButton.waitForDisplayed({ timeout: timeoutMs });
    await editButton.click();
    const editedValue = await localDatetimeInputValue(
      session.browser,
      Date.now() + 48 * 60 * 60_000
    );
    await setDatetimeLocalValue(session.browser, editedValue, "Scheduled send time");
    // #1124: the moment must be movable with the mouse, without the native
    // picker or the control's keyboard segments.
    const beforeAdjust = await session.browser.execute(() => {
      const input = Array.from(document.querySelectorAll("input")).find(
        (candidate) => candidate.getAttribute("aria-label") === "Scheduled send time"
      );
      return input instanceof HTMLInputElement ? input.value : null;
    });
    await clickVisibleButtonByAriaLabel(
      session.browser,
      "1 hour later",
      timeoutMs,
      "local GUI scheduled send adjust"
    );
    const afterAdjust = await session.browser.execute(() => {
      const input = Array.from(document.querySelectorAll("input")).find(
        (candidate) => candidate.getAttribute("aria-label") === "Scheduled send time"
      );
      return input instanceof HTMLInputElement ? input.value : null;
    });
    const expectedAdjust = await session.browser.execute(
      (value) => {
        const shifted = new Date(`${value}:00`);
        shifted.setHours(shifted.getHours() + 1);
        const pad = (part) => String(part).padStart(2, "0");
        return [
          shifted.getFullYear(),
          "-",
          pad(shifted.getMonth() + 1),
          "-",
          pad(shifted.getDate()),
          "T",
          pad(shifted.getHours()),
          ":",
          pad(shifted.getMinutes())
        ].join("");
      },
      editedValue
    );
    if (afterAdjust !== expectedAdjust) {
      throw new Error(
        `local GUI scheduled send adjust did not move the time by one hour (expected=${expectedAdjust} after=${afterAdjust})`
      );
    }
    console.log("gui_local_scheduled_adjust=ok");

    // The edit form's submit is labelled `Save scheduled send` but its visible
    // text is `Save`, so match the accessible name instead of the text.
    await clickVisibleButtonByAriaLabel(
      session.browser,
      "Save scheduled send",
      timeoutMs,
      "local GUI scheduled send reschedule"
    );
    await waitForElementCount(
      session.browser,
      'section[aria-label="Scheduled messages"]',
      1,
      timeoutMs,
      "local GUI scheduled send reschedule"
    );
    // The edit form closes itself as soon as the command is dispatched, so the
    // save click alone proves nothing. Reopen the row and read the time back
    // from the Rust-projected item before claiming the reschedule landed.
    const reopenEdit = await session.browser.$('button[aria-label="Edit scheduled send"]');
    await reopenEdit.waitForDisplayed({ timeout: timeoutMs });
    await reopenEdit.click();
    await waitForEditableValue(
      session.browser,
      'input[aria-label="Scheduled send time"]',
      expectedAdjust,
      timeoutMs,
      "local GUI scheduled send reschedule"
    );
    await clickScheduledEditCancel(session.browser);
    console.log("gui_local_scheduled_reschedule=ok");

    const cancelButton = await session.browser.$('button[aria-label="Cancel scheduled send"]');
    await cancelButton.waitForDisplayed({ timeout: timeoutMs });
    await cancelButton.click();
    await waitForElementCount(
      session.browser,
      'section[aria-label="Scheduled messages"]',
      0,
      timeoutMs,
      "local GUI scheduled send cancel"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_scheduled_cancel=ok");

    // #1124: prove the scheduled message actually leaves the client on Linux.
    // The create/reschedule/cancel steps above never observe a fired message.
    const fireBody = `QA scheduled fire ${safeTimestamp()}`;
    await composer.click();
    await composer.setValue(fireBody);
    const fireLater = await session.browser.$('button[aria-label="Send later"]');
    await fireLater.waitForDisplayed({ timeout: timeoutMs });
    await fireLater.click();
    const fireInput = await session.browser.$('input[aria-label="Scheduled send time"]');
    await fireInput.waitForDisplayed({ timeout: timeoutMs });
    // The shared formatter truncates seconds, so keep the fuse far enough ahead
    // that a truncated value is still in the future.
    const fireValue = await localDatetimeInputValue(
      session.browser,
      Date.now() + 90_000
    );
    await setDatetimeLocalValue(session.browser, fireValue, "Scheduled send time");
    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Schedule send",
      timeoutMs,
      "local GUI scheduled send fire create"
    );
    await waitForEditableValue(
      session.browser,
      MESSAGE_COMPOSER_SELECTOR,
      "",
      timeoutMs,
      "local GUI scheduled send fire draft clear"
    );
    await waitForLatestEventMessageRowByText(
      session.browser,
      fireBody,
      timeoutMs + 120_000,
      "local GUI scheduled send fire"
    );
    console.log("gui_local_scheduled_fire=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalTimelineNavigationScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await waitForTimelineScrollable(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation seed"
    );

    await driveTimelineToBottom(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation initial bottom"
    );
    const baselineMessages = await elementCount(session.browser, ".message");
    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue(`QA timeline navigation baseline ${safeTimestamp()}`);
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation baseline"
    );
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      baselineMessages,
      timeoutMs,
      "local GUI timeline navigation baseline render"
    );
    await driveTimelineToBottom(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation baseline bottom"
    );

    await scrollTimelineToTop(session.browser);
    await waitForTimelineAwayFromBottom(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation top viewport"
    );
    const beforeUnreadMessages = await elementCount(session.browser, ".message");
    let dateJumpEventId = null;
    for (let index = 0; index < 3; index += 1) {
      const response = await sendRoomMessage(
        session.credentials.homeserver,
        session.helperAccessToken,
        session.seedRoomId,
        `QA timeline navigation unread ${index} ${safeTimestamp()}`,
        `qa-timeline-nav-${index}-${safeTimestamp()}`
      );
      dateJumpEventId = response.event_id ?? dateJumpEventId;
    }
    await waitForElementCountGreaterThan(
      session.browser,
      ".message",
      beforeUnreadMessages,
      timeoutMs,
      "local GUI timeline navigation unread render"
    );

    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Jump to first unread",
      timeoutMs,
      "local GUI timeline navigation first unread"
    );
    await waitForDocumentText(
      session.browser,
      ["Unread messages"],
      timeoutMs,
      "local GUI timeline navigation unread divider"
    );
    console.log("gui_local_timeline_unread_jump=ok");

    await scrollTimelineToTop(session.browser);
    await waitForTimelineAwayFromBottom(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation bottom setup viewport"
    );
    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Jump to bottom",
      timeoutMs,
      "local GUI timeline navigation bottom"
    );
    await waitForTimelineScrolledToBottom(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation bottom"
    );
    console.log("gui_local_timeline_bottom_jump=ok");

    if (!dateJumpEventId) {
      throw new Error("local GUI timeline navigation date setup did not capture an event id");
    }
    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Jump to date",
      timeoutMs,
      "local GUI timeline navigation date dialog"
    );
    const dateInput = await session.browser.$('input[aria-label="Jump to date"]');
    await dateInput.waitForDisplayed({ timeout: timeoutMs });
    const dateJumpEvent = await getRoomEvent(
      session.credentials.homeserver,
      session.helperAccessToken,
      session.seedRoomId,
      dateJumpEventId
    );
    const localDateValue = await localDatetimeInputValue(
      session.browser,
      dateJumpEvent.origin_server_ts
    );
    await setDatetimeLocalValue(session.browser, localDateValue);
    const dateInputDiagnostics = await timelineDateJumpDiagnostics(
      session.browser,
      localDateValue
    );
    if (
      !dateInputDiagnostics.inputExists ||
      !dateInputDiagnostics.valuePresent ||
      !dateInputDiagnostics.valueMatchesExpected ||
      !dateInputDiagnostics.valid
    ) {
      throw new Error(
        `local GUI timeline navigation date input did not accept the synthetic value. Diagnostics: ${JSON.stringify(
          dateInputDiagnostics
        )}`
      );
    }
    await clickVisibleButtonByTextPrefix(
      session.browser,
      "Open date in timeline",
      timeoutMs,
      "local GUI timeline navigation date submit"
    );
    await waitForTimelineFocusedContextReady(
      session.browser,
      timeoutMs,
      "local GUI timeline navigation focused context title"
    );
    await waitForDocumentText(
      session.browser,
      ["Focused context"],
      timeoutMs,
      "local GUI timeline navigation date jump"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_timeline_date_jump=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalAliasScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);
    await waitForTimelineViewMounted(session.browser, timeoutMs);
    await waitForTimelineSenderLabel(
      session.browser,
      session.aliasMemberDisplayName,
      timeoutMs,
      "local GUI alias timeline original label"
    );

    const actionButton = await waitForLatestMessageActionButton(session.browser, timeoutMs);
    await actionButton.moveTo();
    await actionButton.waitForDisplayed({ timeout: timeoutMs });
    await actionButton.click();
    await clickVisibleMenuItemByText(
      session.browser,
      `Set alias for ${session.aliasMemberDisplayName}`,
      timeoutMs
    );
    const aliasInput = await session.browser.$('input[aria-label="Alias"]');
    await aliasInput.waitForDisplayed({ timeout: timeoutMs });
    await aliasInput.setValue(session.aliasLocalDisplayName);
    const saveAliasButton = await session.browser.$("//button[normalize-space()='Save alias']");
    await saveAliasButton.waitForDisplayed({ timeout: timeoutMs });
    await saveAliasButton.click();

    await waitForTimelineSenderLabel(
      session.browser,
      session.aliasLocalDisplayName,
      timeoutMs,
      "local GUI alias timeline set"
    );
    const roomInfoButton = await session.browser.$('button[aria-label="Room info"]');
    await roomInfoButton.waitForDisplayed({ timeout: timeoutMs });
    await roomInfoButton.click();
    await waitForRoomMemberAlias(
      session.browser,
      session.aliasLocalDisplayName,
      session.aliasMemberDisplayName,
      timeoutMs,
      "local GUI alias member set"
    );
    console.log("gui_local_alias_set=ok");

    await clickRoomMemberAliasClear(session.browser, session.aliasLocalDisplayName, timeoutMs);
    await waitForTimelineSenderLabel(
      session.browser,
      session.aliasMemberDisplayName,
      timeoutMs,
      "local GUI alias timeline clear"
    );
    await waitForRoomMemberAlias(
      session.browser,
      session.aliasMemberDisplayName,
      null,
      timeoutMs,
      "local GUI alias member clear"
    );
    await recordLocalGuiEvidence(session);
    console.log("gui_local_alias_clear=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalRichFormattingScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);

    await waitForRichFormattedTimeline(session.browser, session.richFormatted, "pre-wrap", timeoutMs);

    const userSettings = await session.browser.$('button[aria-label="User settings"]');
    await userSettings.waitForDisplayed({ timeout: timeoutMs });
    await userSettings.click();
    const wrapToggleSelector =
      '//button[@role="switch" and @aria-label="Wrap long lines in code blocks"]';
    const wrapToggle = await session.browser.$(wrapToggleSelector);
    await wrapToggle.waitForDisplayed({ timeout: timeoutMs });
    await waitForElementAttribute(
      session.browser,
      wrapToggleSelector,
      "aria-checked",
      "true",
      timeoutMs,
      "code block wrap setting before toggle"
    );
    await wrapToggle.click();
    await waitForElementAttribute(
      session.browser,
      wrapToggleSelector,
      "aria-checked",
      "false",
      timeoutMs,
      "code block wrap setting after toggle"
    );
    await waitForRichFormattedTimeline(session.browser, session.richFormatted, "pre", timeoutMs);

    await recordLocalGuiEvidence(session);
    console.log("gui_local_rich_formatting=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

export async function runLocalCjkScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    await waitForDocumentText(
      session.browser,
      [session.cjkRoomName],
      timeoutMs,
      "local GUI CJK room name"
    );

    const composer = await session.browser.$(MESSAGE_COMPOSER_SELECTOR);
    await composer.waitForDisplayed({ timeout: timeoutMs });
    await composer.click();
    await composer.setValue(session.cjkMessageBody);
    await session.browser.keys("Enter");
    await waitForComposerSendSettled(session.browser, timeoutMs, "local GUI CJK send");
    await waitForDocumentText(
      session.browser,
      [session.cjkMessageBody],
      timeoutMs,
      "local GUI CJK message render"
    );
    await waitForCjkVisualContract(
      session.browser,
      {
        roomName: session.cjkRoomName,
        messageBody: session.cjkMessageBody
      },
      timeoutMs
    );

    await recordLocalGuiEvidence(session);
    console.log("gui_local_cjk=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}

const HISTORY_EXPORT_TOP_LEVEL_KEYS = ["room_name", "room_creator", "topic", "export_date", "exported_by", "messages"];

function clearHistoryExportDir(directory) {
  for (const name of readdirSync(directory)) rmSync(join(directory, name), { recursive: true, force: true });
}

// Reads the one room of the one export folder created in the chosen
// directory. A room is built in a hidden `.partial` folder and renamed into
// place only when complete, so a leftover one would mean a partial export.
function readHistoryExport(directory, description) {
  const folders = readdirSync(directory).filter((name) => existsSync(join(directory, name, "koushi-export.json")));
  if (folders.length !== 1 || readdirSync(directory).length !== 1) {
    throw new Error(`${description}: expected exactly one export folder`);
  }
  const exportDir = join(directory, folders[0]);
  if (!existsSync(join(exportDir, "index.html"))) throw new Error(`${description}: no table of contents`);
  const rooms = readdirSync(join(exportDir, "rooms"));
  if (rooms.length !== 1 || rooms[0].startsWith(".")) {
    throw new Error(`${description}: expected exactly one committed room folder, found ${rooms.length} entries`);
  }
  const roomDir = join(exportDir, "rooms", rooms[0]);
  for (const file of ["events.jsonl", "room.json", "attachments.json", "index.html"]) {
    if (!existsSync(join(roomDir, file))) throw new Error(`${description}: room folder lacks ${file}`);
  }
  return JSON.parse(readFileSync(join(roomDir, "messages.json"), "utf8"));
}

function assertElementExportShape(exported, seedBodies, expectedSeedCount, description) {
  const keys = Object.keys(exported);
  if (JSON.stringify(keys) !== JSON.stringify(HISTORY_EXPORT_TOP_LEVEL_KEYS)) {
    throw new Error(`${description}: top-level keys differ from Element's chat export (${keys.length} keys)`);
  }
  if (exported.room_name !== "QA Seed Room" || !Array.isArray(exported.messages)) {
    throw new Error(`${description}: room_name or messages has the wrong shape`);
  }
  const seedEvents = exported.messages.filter(
    (event) => event.type === "m.room.message" && seedBodies.includes(event.content?.body)
  );
  const wellFormed = exported.messages.every(
    (event) => typeof event.event_id === "string" && typeof event.sender === "string" && Number.isInteger(event.origin_server_ts)
  );
  if (seedEvents.length !== expectedSeedCount || !wellFormed) {
    throw new Error(
      `${description}: expected ${expectedSeedCount} seed messages, found ${seedEvents.length}; well_formed=${wellFormed}`
    );
  }
}

async function waitForHistoryExportResult(browser, timeout, description) {
  const selector = '[data-testid="history-export-state"][data-export-result]';
  const startedAt = Date.now();
  let last = null;
  while (Date.now() - startedAt < timeout) {
    last = await browser.execute((query) => {
      const element = document.querySelector(query);
      return element
        ? { result: element.getAttribute("data-export-result"), text: (element.textContent ?? "").trim() }
        : null;
    }, selector);
    if (last) return last;
    await sleep(250);
  }
  throw new Error(`${description}: no export result within ${timeout}ms`);
}

async function clickHistoryExportDialogButton(browser, label, timeout) {
  const button = await browser.$(
    `//dialog[@aria-label='Download history']//button[normalize-space()='${label}']`
  );
  await button.waitForEnabled({ timeout });
  await button.click();
}

async function exportedEventCount(browser) {
  const text = await browser.execute(
    () => document.querySelector('[data-testid="history-export-rooms"]')?.textContent ?? ""
  );
  const match = /Done: (\d+) events/.exec(text);
  return match ? Number(match[1]) : null;
}

export async function runLocalRoomHistoryExportScenario() {
  const session = await startLocalGuiScenario();
  try {
    await waitForAuthScreen(session.browser, timeoutMs);
    await writeLocalLoginPipe(session.qaLoginPipePath, session.credentials);
    await waitForLocalLoginReady(session, timeoutMs);
    const seeds = session.historyExportSeedBodies;
    const directory = session.historyExportDir;
    // A fresh Tuwunel user is also joined to the server's admin room.
    await selectRoomByName(session.browser, "QA Seed Room", timeoutMs);
    await waitForActiveRoomName(session.browser, "QA Seed Room", timeoutMs);

    const roomInfoButton = await session.browser.$('button[aria-label="Room info"]');
    await roomInfoButton.waitForDisplayed({ timeout: timeoutMs });
    await roomInfoButton.click();
    const openButton = await session.browser.$("//section[@aria-label='Download history']//button[normalize-space()='Download']");
    await openButton.waitForDisplayed({ timeout: timeoutMs });
    await openButton.click();
    await session.browser.$("//dialog[@aria-label='Download history']").waitForDisplayed({ timeout: timeoutMs });

    // All available history, the default range.
    clearHistoryExportDir(directory);
    await clickHistoryExportDialogButton(session.browser, "Choose folder and download", timeoutMs);
    const all = await waitForHistoryExportResult(session.browser, timeoutMs, "local GUI full history export");
    if (all.result !== "completed") throw new Error(`local GUI full history export settled as ${all.result}`);
    const allExport = readHistoryExport(directory, "local GUI full history export");
    assertElementExportShape(allExport, seeds, seeds.length, "local GUI full history export");
    if ((await exportedEventCount(session.browser)) !== allExport.messages.length) {
      throw new Error("local GUI full history export count differs from the saved file");
    }
    console.log(`gui_local_history_export_all=ok exported=${allExport.messages.length}`);

    // A past period holds none of the seeded messages.
    await clickHistoryExportDialogButton(session.browser, "Start a new download", timeoutMs);
    const periodRadio = await session.browser.$("//dialog[@aria-label='Download history']//label[normalize-space()='Period']//input");
    await periodRadio.waitForEnabled({ timeout: timeoutMs });
    await periodRadio.click();
    const zoneText = await session.browser.execute(
      () => document.querySelector('[data-testid="history-export-time-zone"]')?.textContent ?? ""
    );
    if (!/^Dates use the \S+ time zone\. The end date is included\.$/.test(zoneText)) {
      throw new Error("local GUI period export does not show its time zone");
    }
    const today = await session.browser.execute(
      () => Array.from(document.querySelectorAll("input")).find((input) => input.getAttribute("aria-label") === "End date")?.value ?? ""
    );
    if (!/^\d{4}-\d{2}-\d{2}$/.test(today)) throw new Error("local GUI period export has no default end date");
    await setDatetimeLocalValue(session.browser, "2000-01-01", "Start date");
    await setDatetimeLocalValue(session.browser, "2000-01-02", "End date");
    clearHistoryExportDir(directory);
    await clickHistoryExportDialogButton(session.browser, "Choose folder and download", timeoutMs);
    const past = await waitForHistoryExportResult(session.browser, timeoutMs, "local GUI past period export");
    if (past.result !== "completed" || (await exportedEventCount(session.browser)) !== 0) {
      throw new Error(`local GUI past period export settled as ${past.result}`);
    }
    const pastExport = readHistoryExport(directory, "local GUI past period export");
    assertElementExportShape(pastExport, seeds, 0, "local GUI past period export");
    if (pastExport.messages.length !== 0) throw new Error("local GUI past period export is not empty");

    // Today's period, in the zone the dialog named, holds every seed. This
    // assumes setup and this step fall on the same civil day in that zone.
    await clickHistoryExportDialogButton(session.browser, "Start a new download", timeoutMs);
    await setDatetimeLocalValue(session.browser, today, "Start date");
    await setDatetimeLocalValue(session.browser, today, "End date");
    clearHistoryExportDir(directory);
    await clickHistoryExportDialogButton(session.browser, "Choose folder and download", timeoutMs);
    const current = await waitForHistoryExportResult(session.browser, timeoutMs, "local GUI current period export");
    if (current.result !== "completed") throw new Error(`local GUI current period export settled as ${current.result}`);
    const currentExport = readHistoryExport(directory, "local GUI current period export");
    assertElementExportShape(currentExport, seeds, seeds.length, "local GUI current period export");
    if (currentExport.messages.length > allExport.messages.length) {
      throw new Error("local GUI current period export holds more than the full history");
    }
    console.log(`gui_local_history_export_period=ok exported=${currentExport.messages.length}`);

    await clickHistoryExportDialogButton(session.browser, "Done", timeoutMs);
    await recordLocalGuiEvidence(session);
    console.log("gui_local_room_history_export=ok");
  } finally {
    await cleanupLocalGuiScenario(session);
  }
}
