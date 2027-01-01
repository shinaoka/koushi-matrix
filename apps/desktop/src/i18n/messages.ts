import { ko } from "./messages.ko";
import { zhHans } from "./messages.zhHans";
import { zhHant } from "./messages.zhHant";

/** Catalog ids are the Rust `CatalogLocale` wire values and valid BCP 47 tags. */
export type Locale = "en" | "ja" | "zh-Hans" | "zh-Hant" | "ko" | "pseudo";

export type MessageId =
  | "access.public"
  | "access.inviteOnly"
  | "access.conditionsApply"
  | "access.spaceMembersCanJoin"
  | "access.canRequest"
  | "access.knockRestrictedLabel"
  | "access.privateReserved"
  | "access.unknown"
  | "access.checking"
  | "access.publicDescription"
  | "access.inviteOnlyDescription"
  | "access.inviteOnlyDmDescription"
  | "access.conditionsDescription"
  | "access.spaceMembersCanJoinDescription"
  | "access.requestDescription"
  | "access.knockRestrictedDescription"
  | "access.knockRestrictedSpaceDescription"
  | "access.privateReservedDescription"
  | "access.unknownDescription"
  | "access.checkingDescription"
  | "access.labelSeparator"
  | "access.conditionSummarySeparator"
  | "access.allowedRooms"
  | "access.restrictedNoUsableConditionsDescription"
  | "access.restrictedNoUsableConditionsCanRequestDescription"
  | "help.title"
  | "help.askAi"
  | "help.copyRepositoryUrl"
  | "help.urlCopied"
  | "help.copyFailed"
  | "settings.categories"
  | "settings.categoryAccount"
  | "settings.categorySessions"
  | "settings.categoryPreferences"
  | "settings.categoryHelp"
  | "settings.accountSettings"
  | "settings.appSettings"
  | "accountTabs.addAccount"
  | "accountTabs.select"
  | "accountTabs.restoring"
  | "accountTabs.authenticating"
  | "accountTabs.needsVerification"
  | "accountTabs.ready"
  | "accountTabs.inviteCount"
  | "accountTabs.signedOut"
  | "accountTabs.loggingOut"
  | "accountTabs.error"
  | "accountTabs.identityMismatch"
  | "accountTabs.removeFromList"
  | "accountTabs.cancelAddAccount"
  | "accountTabs.menuAccountSettings"
  | "accountTabs.menuSignOut"
  | "accountTabs.menuSignOutAndRemove"
  | "accountTabs.menuSignInAgain"
  | "accountTabs.menuRemoveTab"
  | "accountTabs.deviceSummary"
  | "accountTabs.deviceIdOnly"

  | "action.add"
  | "action.back"
  | "action.create"
  | "action.invite"
  | "action.cancel"
  | "action.close"
  | "action.continue"
  | "action.createRoom"
  | "action.createSpace"
  | "action.done"
  | "action.restartSync"
  | "action.recover"
  | "action.recovering"
  | "action.report"
  | "action.send"
  | "action.sending"
  | "activity.highlightBadge"
  | "activity.loadMore"
  | "activity.loading"
  | "activity.resolvingUnread"
  | "activity.resolveFailed"
  | "activity.retryResolution"
  | "activity.markAllRead"
  | "activity.markReadFailed"
  | "activity.markRoomRead"
  | "activity.noPreview"
  | "activity.noRecent"
  | "activity.noUnread"
  | "activity.openItem"
  | "activity.recent"
  | "activity.tabs"
  | "activity.unread"
  | "activity.unreadBadge"
  | "auth.checking"
  | "auth.checkLoginMethods"
  | "auth.connecting"
  | "auth.continue"
  | "auth.createAccount"
  | "auth.createAccountHint"
  | "auth.deviceName"
  | "auth.encryptionRecovery"
  | "app.about"
  | "app.title"
  | "app.versionMismatch.title"
  | "app.versionMismatch.detail"
  | "menu.accountSettings"
  | "menu.appSettings"
  | "action.importElementKeys"
  | "menu.aboutKoushi"
  | "menu.signOut"
  | "accountMenu.signOutAccount"
  | "accountMenu.accountSettingsFor"
  | "menu.toggleRightPanel"
  | "menu.koushiHelp"
  | "menu.checkForUpdates"
  | "menu.zoomIn"
  | "menu.zoomOut"
  | "menu.actualSize"
  | "menu.toggleFullscreen"
  | "menu.file"
  | "menu.edit"
  | "menu.view"
  | "menu.help"
  | "menu.undo"
  | "menu.redo"
  | "menu.cut"
  | "menu.copy"
  | "menu.paste"
  | "menu.selectAll"
  | "menu.closeWindow"
  | "menu.quit"
  | "menu.recreateWebview"
  | "webviewRecreate.deferredAttachment"
  | "webviewRecreate.deferredDraft"
  | "webviewRecreate.deferredNotReady"
  | "webviewRecreate.deferredSend"
  | "webviewRecreate.quit"
  | "webviewRecreate.recoveryMessage"
  | "webviewRecreate.recoveryTitle"
  | "webviewRecreate.retry"
  | "menu.showKoushi"
  | "auth.failureForbidden"
  | "auth.failureInvalidCredentials"
  | "auth.failureNetwork"
  | "auth.failureRateLimited"
  | "auth.failureSdk"
  | "auth.failureStore"
  | "auth.failureTimeout"
  | "auth.failureUnsupported"
  | "auth.cancelBrowserSignIn"
  | "auth.flowOidc"
  | "auth.flowPassword"
  | "auth.flowSso"
  | "auth.flowToken"
  | "auth.flowUnknown"
  | "auth.matrixAccount"
  | "auth.matrixDesktop"
  | "auth.noLoginMethods"
  | "auth.notChecked"
  | "auth.password"
  | "auth.recoveryKey"
  | "auth.recoverySecret"
  | "auth.securityPhrase"
  | "auth.sessionLocked"
  | "auth.ssoAuthorizationFailed"
  | "auth.ssoBrowserLaunchFailed"
  | "auth.ssoInvalidAuthorizationUrl"
  | "auth.signIn"
  | "auth.supportedRecoveryMethods"
  | "auth.usernameOrMatrixId"
  | "auth.changeServer"
  | "auth.continueWithMethod"
  | "auth.loginFailureMatrixIdHint"
  | "auth.matrixId"
  | "auth.matrixIdHelp"
  | "auth.matrixIdPlaceholder"
  | "auth.orSignInWithPassword"
  | "auth.passwordSignInUnavailable"
  | "auth.server"
  | "auth.ssoHelp"
  | "auth.useServerFromMatrixId"
  | "auth.useOtherServer"
  | "auth.useDefaultServer"
  | "composer.attachedFile"
  | "composer.attachmentFallback"
  | "composer.attachFile"
  | "composer.attachFileInput"
  | "composer.bold"
  | "composer.code"
  | "composer.dropFiles"
  | "composer.emoji"
  | "composer.emojiClipped"
  | "composer.emojiList"
  | "composer.emojiResize"
  | "composer.emojiSizeSaveFailed"
  | "composer.emojiSearch"
  | "composer.emojiRecent"
  | "composer.italic"
  | "composer.link"
  | "composer.list"
  | "composer.quote"
  | "composer.mathMode"
  | "composer.mathModeOff"
  | "composer.mathModeOn"
  | "composer.preview"
  | "composer.previewEmpty"
  | "composer.previewNotAvailable"
  | "composer.previewFailed"
  | "composer.mention"
  | "composer.inlineMention"
  | "composer.mentionLoading"
  | "composer.mentionRoomNotification"
  | "composer.mentionRoomNotificationDescription"
  | "composer.mentionSuggestions"
  | "composer.mentionUsers"
  | "composer.messageComposer"
  | "composer.sendBlockedSecureBackup"
  | "composer.sendBlockedSecureBackupRecheck"
  | "composer.sendBlockedSecureBackupSettings"
  | "composer.imageCompressionCompressed"
  | "composer.imageCompressionOriginal"
  | "composer.imageCompressionPreviewAlt"
  | "composer.imageCompressionSaveDefault"
  | "composer.imageCompressionTitle"
  | "composer.placeholder"
  | "composer.assistantDraftMarker"
  | "composer.assistantDraftDismiss"
  | "composer.replying"
  | "composer.sendingAs"
  | "composer.slashCommandUnavailable"
  | "composer.sendRefusedSecureBackup"
  | "composer.sendRefusedInvalidSendState"
  | "composer.removeAttachment"
  | "composer.cancelReply"
  | "upload.captionForFile"
  | "upload.ask"
  | "upload.clear"
  | "upload.compressed"
  | "upload.dialogTitle"
  | "upload.original"
  | "upload.preparing"
  | "upload.preparationFailed"
  | "upload.totalTooLarge"
  | "upload.tooManyFiles"
  | "upload.fileTooLarge"
  | "upload.preparationFailure.empty"
  | "upload.preparationFailure.unsupported"
  | "upload.preparationFailure.decode"
  | "upload.preparationFailure.encode"
  | "upload.preparationFailure.missingPreparedBytes"
  | "upload.retryPreparation"
  | "upload.useOriginal"
  | "upload.previewAlt"
  | "upload.previewMode"
  | "upload.previewFit"
  | "upload.previewActualSize"
  | "upload.savings"
  | "upload.sizeChoice"
  | "upload.resizeChoice"
  | "upload.formatChoice"
  | "upload.resizeOriginal"
  | "upload.resizeHalf"
  | "upload.resizeQuarter"
  | "upload.resizeEighth"
  | "upload.formatKeep"
  | "upload.formatWebp"
  | "upload.formatJpeg"
  | "upload.formatPng"
  | "upload.outputSummary"
  | "upload.recompressing"
  | "upload.outputReady"
  | "upload.sendAttachments"
  | "window.title"
  | "navigation.failed"
  | "navigation.failedDismiss"
  | "navigation.opening"
  | "context.editMessage"
  | "context.addToFavourites"
  | "context.addToLowPriority"
  | "context.ignoreUser"
  | "context.leaveSpace"
  | "context.leaveRoom"
  | "context.leaveConversation"
  | "room.leaveConfirmTitle"
  | "room.leaveConfirmTitleDm"
  | "room.leaveConfirmCopy"
  | "room.leaveConfirmCopyDm"
  | "room.leaveConfirmAction"
  | "room.leaveConfirmActionDm"
  | "space.leaveConfirmTitle"
  | "space.leaveConfirmCopy"
  | "space.leaveConfirmCopyNoRooms"
  | "space.leaveRoomsChoice"
  | "space.leaveSpaceOnly"
  | "space.leaveAllRooms"
  | "space.leaveSelectedRooms"
  | "space.leaveRoomsList"
  | "space.leaveRoomInOtherSpace"
  | "space.leaveConfirmAction"
  | "space.leaveConfirmActionWithRooms"
  | "context.copySelectedText"
  | "context.openKeyboardSettings"
  | "context.openRoomInfo"
  | "context.openSpaceInfo"
  | "context.openThread"
  | "context.openUserInfo"
  | "context.openUserSettings"
  | "context.redactMessage"
  | "context.removeFromFavourites"
  | "context.removeFromLowPriority"
  | "context.searchInRoom"
  | "context.searchWebForSelectedText"
  | "context.reportContent"
  | "context.reportRoom"
  | "context.reportUser"
  | "context.selectRoom"
  | "context.switchAccount"
  | "context.unignoreUser"
  | "dialog.cancel"
  | "dialog.cancelCreate"
  | "dialog.createRoomTitle"
  | "dialog.createSpaceTitle"
  | "dialog.encryptedRoom"
  | "dialog.invitedOnlyRoomInSpace"
  | "dialog.inviteCandidates"
  | "dialog.inviteHistory"
  | "dialog.inviteHistoryChange"
  | "dialog.inviteHistoryEncryptedShared"
  | "dialog.inviteHistoryInvited"
  | "dialog.inviteHistoryJoined"
  | "dialog.inviteHistoryRecovery"
  | "dialog.inviteHistoryShared"
  | "dialog.inviteInvalidMatrixId"
  | "dialog.invitePeopleTitle"
  | "dialog.inviteScope"
  | "dialog.inviteSearch"
  | "dialog.inviteSearchHelp"
  | "dialog.inviteSearching"
  | "dialog.inviteNoResults"
  | "dialog.invitePerson"
  | "dialog.inviteSearchFailed"
  | "dialog.inviteSelectedTargets"
  | "dialog.inviteAlreadyInSpace"
  | "dialog.matrixUserId"
  | "dialog.newDmTitle"
  | "dialog.privateRoom"
  | "dialog.publicRoom"
  | "dialog.roomAddress"
  | "room.shareUrl"
  | "room.shareLinkCopied"
  | "room.shareLinkCopyFailed"
  | "dialog.roomAddressInUse"
  | "dialog.roomAddressInUseUnnamed"
  | "dialog.roomAddressChecking"
  | "dialog.roomAddressAvailable"
  | "dialog.roomAddressTaken"
  | "dialog.roomAddressCheckUnknown"
  | "dialog.roomAddressSuggestion"
  | "dialog.roomAddressUseSuggestion"
  | "dialog.roomAddressScope"
  | "dialog.roomAddressAbout"
  | "dialog.roomAddressHelp"
  | "dialog.roomAddressPreview"
  | "dialog.roomAddressEmpty"
  | "dialog.roomAddressInvalid"
  | "dialog.roomAddressPending"
  | "dialog.roomAddressChange"
  | "dialog.roomAddressChangeLabel"
  | "dialog.roomAddressNameVsAddress"
  | "dialog.createWhoCanJoin"
  | "dialog.createJoinSpaceMembers"
  | "dialog.createJoinInvite"
  | "dialog.createJoinPublic"
  | "dialog.createJoinPublicHint"
  | "dialog.createJoinKnock"
  | "dialog.createJoinKnockHint"
  | "dialog.createJoinKnockRestricted"
  | "dialog.createEarlierMessages"
  | "dialog.createHistoryShared"
  | "dialog.createHistoryInvited"
  | "dialog.createHistoryWorldReadable"
  | "dialog.roomTopic"
  | "dialog.roomVisibility"
  | "dialog.sendInvite"
  | "dialog.removeInviteTarget"
  | "dialog.roomName"
  | "dialog.roomNameOptional"
  | "dialog.roomNameOptionalHelp"
  | "dialog.spaceName"
  | "dialog.startDm"
  | "dialog.reportReasonLabel"
  | "dialog.reportReasonPlaceholder"
  | "dialog.reportReasonTitle"
  | "dialog.submitCreateRoom"
  | "dialog.submitCreateSpace"
  | "diagnostics.collecting"
  | "diagnostics.copied"
  | "diagnostics.copy"
  | "diagnostics.copyFailed"
  | "diagnostics.copying"
  | "diagnostics.open"
  | "diagnostics.privacyNote"
  | "diagnostics.save"
  | "diagnostics.saveFailed"
  | "diagnostics.saved"
  | "diagnostics.saving"
  | "diagnostics.title"
  | "emoji.category.people"
  | "emoji.category.nature"
  | "emoji.category.foods"
  | "emoji.category.activity"
  | "emoji.category.places"
  | "emoji.category.objects"
  | "emoji.category.symbols"
  | "emoji.category.flags"
  | "emoji.noResults"
  | "files.empty"
  | "files.error"
  | "files.filterKinds"
  | "files.filterPlaceholder"
  | "files.kind.audio"
  | "files.kind.file"
  | "files.kind.image"
  | "files.kind.sticker"
  | "files.kind.video"
  | "files.loading"
  | "files.sort.filename"
  | "files.sort.newestFirst"
  | "files.sort.oldestFirst"
  | "files.sort.sender"
  | "files.sortLabel"
  | "files.title"
  | "help.learnMore"
  | "help.userTrust.deviceStateBody"
  | "help.userTrust.deviceStateTitle"
  | "help.userTrust.effectiveTrustBody"
  | "help.userTrust.effectiveTrustTitle"
  | "help.userTrust.explain"
  | "help.userTrust.identityResetBody"
  | "help.userTrust.identityResetTitle"
  | "help.userTrust.title"
  | "help.userTrust.unverifiedBody"
  | "help.userTrust.unverifiedTitle"
  | "help.userTrust.verifiedBody"
  | "help.userTrust.verifiedTitle"
  | "directory.failureForbidden"
  | "directory.failureInvalid"
  | "directory.failureNetwork"
  | "directory.failureNotFound"
  | "directory.failureSdk"
  | "directory.failureTimeout"
  | "directory.failureTooLarge"
  | "directory.guestCanJoin"
  | "directory.join"
  | "directory.joinFailed"
  | "directory.joining"
  | "directory.joinRoom"
  | "directory.memberCount"
  | "directory.memberCountOne"
  | "directory.noAlias"
  | "directory.previewAlreadyJoined"
  | "directory.previewCancel"
  | "directory.previewFailed"
  | "directory.previewInviteOnly"
  | "directory.previewLoading"
  | "directory.previewOpenRoom"
  | "directory.previewRestricted"
  | "directory.previewTitle"
  | "directory.previewUnknownJoinRule"
  | "directory.noResults"
  | "directory.results"
  | "directory.search"
  | "directory.addressHelper"
  | "directory.addressIsUser"
  | "directory.addressLabel"
  | "directory.addressNotRecognized"
  | "directory.addressPlaceholder"
  | "directory.joinSectionTitle"
  | "directory.preview"
  | "directory.roomBadge"
  | "directory.searchSectionTitle"
  | "directory.searchServerHelper"
  | "directory.searchTermLabel"
  | "directory.searchFailed"
  | "directory.searching"
  | "directory.searchPlaceholder"
  | "directory.searchServer"
  | "directory.searchServerPlaceholder"
  | "directory.spaceBadge"
  | "directory.unnamedRoom"
  | "directory.unnamedSpace"
  | "directory.worldReadable"
  | "invite.accept"
  | "invite.acceptFailed"
  | "invite.decline"
  | "invite.declineFailed"
  | "invite.forbidden"
  | "invite.fromInviter"
  | "invite.invalidInvite"
  | "invite.noPending"
  | "invite.noTopic"
  | "invite.pendingInvites"
  | "invite.preview"
  | "invite.summary"
  | "invite.tabs"
  | "invite.topic"
  | "invite.unknownInviter"
  | "mediaGallery.close"
  | "mediaGallery.encrypted"
  | "mediaGallery.empty"
  | "mediaGallery.loadingOlder"
  | "mediaGallery.loadOlderFailed"
  | "mediaGallery.retry"
  | "mediaGallery.next"
  | "mediaGallery.noPreview"
  | "mediaGallery.open"
  | "mediaGallery.openItem"
  | "mediaGallery.previous"
  | "mediaGallery.position"
  | "mediaGallery.region"
  | "mediaGallery.viewerTitle"
  | "mediaGallery.zoomIn"
  | "mediaGallery.zoomOut"
  | "panel.context"
  | "panel.keyboard"
  | "panel.focusedContext"
  | "panel.recovery"
  | "panel.roomInfo"
  | "panel.search"
  | "panel.spaceInfo"
  | "panel.thread"
  | "panel.userSettings"
  | "panel.people"
  | "panel.profile"
  | "people.membership"
  | "people.membershipJoined"
  | "people.membershipInvited"
  | "people.membershipKnocked"
  | "people.membershipUnknown"
  | "people.knockRequests"
  | "people.knockAccept"
  | "people.knockDecline"
  | "people.memberCount"
  | "people.memberCountOne"
  | "people.memberActions"
  | "people.openProfile"
  | "people.searchMembers"
  | "people.noSearchResults"
  | "people.you"
  | "people.sendMessage"
  | "people.setAlias"
  | "people.unknownUser"
  | "people.security.title"
  | "people.security.scope"
  | "people.security.details"
  | "people.security.detailsFor"
  | "people.security.retry"
  | "people.security.devicesLabel"
  | "people.security.devicesChecking"
  | "people.security.devicesUnavailable"
  | "people.security.devicesAllConfirmed"
  | "people.security.devicesSomeUnconfirmed"
  | "people.security.devicesNone"
  | "people.security.devicesNoIdentity"
  | "people.security.devicesAllConfirmedExplain"
  | "people.security.devicesSomeUnconfirmedExplain"
  | "people.unverifiedDevices.badgeLabel"
  | "people.unverifiedDevices.tooltipTitle"
  | "people.unverifiedDevices.tooltipBody"
  | "people.unverifiedDevices.openUserInfo"
  | "people.unverifiedDevices.sendAdvisory"
  | "people.unverifiedDevices.advisoryLanguage"
  | "people.unverifiedDevices.advisoryPreview"
  | "people.unverifiedDevices.createDmTitle"
  | "people.unverifiedDevices.createDmBody"
  | "people.unverifiedDevices.createDmConfirm"
  | "people.unverifiedDevices.keptExistingDraft"
  | "dm.unverifiedDeviceAdvisory"
  | "people.security.devicesNoneExplain"
  | "people.security.devicesNoIdentityExplain"
  | "people.security.devicesUnavailableExplain"
  | "people.security.devicesHowItWorks"
  | "people.security.devicesCount"
  | "people.security.devicesInvalidCount"
  | "people.security.devicesDehydratedCount"
  | "people.security.deviceOrdinal"
  | "people.security.deviceOwnerSigned"
  | "people.security.deviceNotOwnerSigned"
  | "people.security.deviceSignatureInvalid"
  | "people.security.deviceNoIdentity"
  | "people.security.identityLabel"
  | "people.security.identityVerified"
  | "people.security.identityNotVerified"
  | "people.security.identityChanged"
  | "people.security.identityUnknown"
  | "people.security.identityVerifiedExplain"
  | "people.security.identityNotVerifiedExplain"
  | "people.security.identityChangedExplain"
  | "people.security.identityUnknownExplain"
  | "people.security.verifyUser"
  | "people.security.verifyAgain"
  | "people.security.verifyConfirmTitle"
  | "people.security.verifyChatExistingEncrypted"
  | "people.security.verifyChatExistingUnencrypted"
  | "people.security.verifyChatNew"
  | "people.security.verifyHow"
  | "people.security.verifySend"
  | "people.security.verifyRequiresCrossSigning"
  | "people.security.verifyBusy"
  | "people.security.verifyWaiting"
  | "people.security.verifyIncoming"
  | "people.security.verifyAccept"
  | "people.security.verifyStarting"
  | "people.security.verifyCompare"
  | "people.security.verifyEmojiList"
  | "people.security.verifyMatch"
  | "people.security.verifyNoMatch"
  | "people.security.verifyConfirming"
  | "people.security.verifyDone"
  | "people.security.verifyFailedCancelled"
  | "people.security.verifyFailedMismatch"
  | "people.security.verifyFailedTimeout"
  | "people.security.verifyFailedOther"
  | "room.members"
  | "room.ban"
  | "room.banMember"
  | "room.avatarUrl"
  | "room.avatar"
  | "room.editAvatar"
  | "room.accessAndHistory"
  | "room.accessAndHistoryHint"
  | "room.accessChooseLabel"
  | "room.accessChooseHistory"
  | "room.accessDetailsLabel"
  | "room.accessDetailsConfirmed"
  | "room.accessDetailsUnsaved"
  | "room.accessChoiceSpaceMembers"
  | "room.accessChoiceSpaceMembersPinned"
  | "room.accessChoicePublicSummary"
  | "room.accessChoiceInviteSummary"
  | "room.accessChoiceKnockSummary"
  | "room.accessChoiceSpaceMembersSummary"
  | "room.accessChoiceConditionsSummary"
  | "room.accessAllowTargets"
  | "room.accessAllowTargetsHint"
  | "room.accessNoJoinedSpaces"
  | "room.accessUnavailableUnsupported"
  | "room.accessUnavailableNotInspected"
  | "room.accessUnavailableNotSettable"
  | "room.accessRejectionPublicWithRestrictedAccess"
  | "room.accessRejectionExplicitPolicyWithInvitedOnly"
  | "room.accessRejectionEmptyAccessTargets"
  | "room.accessRejectionPublicWithInvitedOnly"
  | "room.accessRoomVersionPinned"
  | "room.accessOutcomeJoinNotVerified"
  | "room.accessOutcomeJoinPublic"
  | "room.accessOutcomeJoinInvite"
  | "room.accessOutcomeJoinPrivate"
  | "room.accessOutcomeJoinKnock"
  | "room.accessOutcomeJoinUnknown"
  | "room.accessOutcomeJoinSpaceMembers"
  | "room.accessOutcomeJoinMembershipRoute"
  | "room.accessOutcomeJoinNoRoute"
  | "room.accessOutcomeJoinConditionsUnverifiedContent"
  | "room.accessOutcomeJoinUnsupportedContent"
  | "room.accessOutcomeJoinCanRequest"
  | "room.accessOutcomeHistoryWorldReadable"
  | "room.accessOutcomeHistoryShared"
  | "room.accessOutcomeHistoryInvited"
  | "room.accessOutcomeHistoryJoined"
  | "room.accessOutcomeEncrypted"
  | "room.accessOutcomeNotEncrypted"
  | "room.accessOutcomeDirectoryPublic"
  | "room.accessOutcomeDirectoryPrivate"
  | "room.accessOutcomeDirectoryUnavailable"
  | "room.accessOutcomeDirectoryFailed"
  | "room.accessOutcomeDirectoryLoading"
  | "room.accessOutcomeDirectoryWillBePublic"
  | "room.accessOutcomeDirectoryWillBePrivate"
  | "room.copyShareLink"
  | "room.directMessage"
  | "room.dmList"
  | "room.editRoles"
  | "room.editSettings"
  | "room.exactVerifiedResults"
  | "room.files"
  | "room.globalDmList"
  | "room.invitePeople"
  | "room.historyInvited"
  | "room.historyJoined"
  | "room.historyShared"
  | "room.historyVisibility"
  | "room.changeHistoryVisibility"
  | "room.historyInvitedDescription"
  | "room.historyJoinedDescription"
  | "room.historySharedDescription"
  | "room.historySharedEncryptedHint"
  | "room.historyNonRetroactive"
  | "room.historyRecoveryRequired"
  | "room.historyWorldReadableDescription"
  | "room.statusHistoryLimitedDescription"
  | "room.statusHistorySharedDescription"
  | "room.statusHistoryWorldReadableDescription"
  | "room.encryptedDescription"
  | "room.notEncryptedDescription"
  | "room.historyWorldReadableWarning"
  | "room.historyWorldReadable"
  | "room.joinRule"
  | "room.changeJoinRule"
  | "room.joinRuleInvite"
  | "room.joinRuleKnock"
  | "room.joinRulePrivate"
  | "room.joinRulePublic"
  | "room.joinRuleRestricted"
  | "room.joinRuleKnockRestricted"
  | "room.joinRuleUnknown"
  | "room.kick"
  | "room.kickMember"
  | "room.encryptionDebugging"
  | "room.forceEncryptionKeyRotation"
  | "room.forceEncryptionKeyRotationHint"
  | "room.forceEncryptionKeyRotationConfirm"
  | "room.confirmRotation"
  | "room.rotationDiscardCompleted"
  | "room.rotationDiscardFailed"
  | "room.details"
  | "room.messageMember"
  | "room.startDirectMessageConfirmTitle"
  | "room.startDirectMessageConfirmBody"
  | "room.startDirectMessageConfirmAction"
  | "room.aliasDialogTitle"
  | "room.aliasInput"
  | "room.clearAlias"
  | "room.clearAliasForMember"
  | "room.editAlias"
  | "room.editAliasForMember"
  | "room.memberOriginalName"
  | "room.setAlias"
  | "room.setAliasForMember"
  | "room.noMembers"
  | "room.noTopic"
  | "room.noRoomSelected"
  | "room.namePlaceholderEmpty"
  | "room.namePlaceholderEmptyWas"
  | "room.noSpaces"
  | "room.notifications"
  | "room.notifyModeAll"
  | "room.notifyModeMentions"
  | "room.notifyModeMute"
  | "room.operationFailed"
  | "room.settingForbidden"
  | "room.settingNoPermission"
  | "room.settingUnsupportedPolicyCondition"
  | "room.settingPolicyNotVerified"
  | "room.people"
  | "room.rolePermissions"
  | "room.memberRole"
  | "room.memberRoleFor"
  | "room.noAvatar"
  | "room.roleAdministrator"
  | "room.roleCreator"
  | "room.roleModerator"
  | "room.roleUser"
  | "room.roomInfo"
  | "room.roomScoped"
  | "room.roomSettings"
  | "room.repair"
  | "room.repairTimeline"
  | "room.repairTimelineHint"
  | "room.status"
  | "room.statusEncrypted"
  | "room.statusHistoryLimited"
  | "room.statusHistoryShared"
  | "room.statusHistoryWorldReadable"
  | "room.statusNotEncrypted"
  | "room.statusShowSetting"
  | "room.saveAccess"
  | "room.saveHistoryVisibility"
  | "room.saveJoinRule"
  | "room.saveAvatar"
  | "room.saveName"
  | "room.saveTopic"
  | "room.searchIndex"
  | "room.settingsLoading"
  | "room.spaces"
  | "room.subscribed"
  | "room.summary"
  | "room.tabs"
  | "room.rightPanelToggle"
  | "room.returnToInvite"
  | "room.timeline"
  | "room.topic"
  | "room.topicLabel"
  | "room.editTopic"
  | "room.type"
  | "room.unban"
  | "room.unbanMember"
  | "room.unread"
  | "room.unreadCount"
  | "room.unreadBreakdown"
  | "room.mutedUnreadBreakdown"
  | "room.lowPriorityUnreadBreakdown"
  | "room.lowPriorityMutedUnreadBreakdown"
  | "roomList.category"
  | "roomList.categoryDms"
  | "roomList.categoryRooms"
  | "roomList.categorySummary"
  | "roomList.categorySummaryWithHighlights"
  | "roomList.filterRooms"
  | "roomList.filterUnread"
  | "roomList.filterPeople"
  | "roomList.filterFavourites"
  | "roomList.filterInvites"
  | "roomList.filterDmsPlaceholder"
  | "roomList.filterRoomsPlaceholder"
  | "roomList.filterConversationsPlaceholder"
  | "roomList.clearFilter"
  | "roomList.noMatchingDms"
  | "roomList.noMatchingRooms"
  | "roomList.noMatchingConversations"
  | "roomList.sort"
  | "roomList.sortLabel"
  | "roomList.sortRecent"
  | "roomList.sortName"
  | "roomList.sectionOptions"
  | "roomList.showMore"
  | "roomList.showMoreInSection"
  | "roomList.showFewer"
  | "roomList.showFewerInSection"
  | "spaceAddRooms.action"
  | "spaceAddRooms.title"
  | "spaceAddRooms.scope"
  | "spaceAddRooms.search"
  | "spaceAddRooms.listLabel"
  | "spaceAddRooms.empty"
  | "spaceAddRooms.noMatches"
  | "spaceAddRooms.addAccessible"
  | "spaceAddRooms.adding"
  | "spaceAddRooms.added"
  | "spaceAddRooms.retry"
  | "spaceAddRooms.retryAccessible"
  | "spaceAddRooms.failed"
  | "spaceAddRooms.failedForbidden"
  | "spaceAddRooms.createdLinkFailedTitle"
  | "spaceAddRooms.createdLinkFailed"
  | "spaceAddRooms.createdLinkFailedForbidden"
  | "spaceAddRooms.createdLinkFailedUnnamed"
  | "spaceAddRooms.createdLinkFailedForbiddenUnnamed"
  | "roomList.sectionUnreadAccessible"
  | "roomList.loading"
  | "roomList.failed"
  | "roomList.provisionalCached"
  | "room.markAsRead"
  | "room.markAllAsRead"
  | "room.markAsUnread"
  | "room.manuallyMarkedUnread"
  | "search.indexingPending"
  | "search.noExactMatches"
  | "search.matchAttachmentFileName"
  | "search.matchMessage"
  | "search.resultCountMany"
  | "search.resultCountOne"
  | "search.searching"
  | "search.failed"
  | "search.searchingFor"
  | "search.tooShort"
  | "search.scopeAll"
  | "search.scopeRoom"
  | "search.scopeSpace"
  | "sessionStatus.authentication"
  | "sessionStatus.authOauth"
  | "sessionStatus.authPassword"
  | "sessionStatus.authSso"
  | "sessionStatus.authToken"
  | "sessionStatus.backupDisabled"
  | "sessionStatus.backupReady"
  | "sessionStatus.backupNotReady"
  | "sessionStatus.checking"
  | "sessionStatus.connectionUnavailable"
  | "sessionStatus.copyDeviceId"
  | "sessionStatus.crossSigned"
  | "sessionStatus.deviceName"
  | "sessionStatus.failed"
  | "sessionStatus.failureSdk"
  | "sessionStatus.failureTimedOut"
  | "sessionStatus.failureUnavailable"
  | "sessionStatus.failureConnectivityUnavailable"
  | "sessionStatus.failureAuthentication"
  | "sessionStatus.failureNetwork"
  | "sessionStatus.failureServer"
  | "sessionStatus.identity"
  | "sessionStatus.identityMissing"
  | "sessionStatus.identityUnverified"
  | "sessionStatus.identityVerified"
  | "sessionStatus.keyBackup"
  | "sessionStatus.lastChecked"
  | "sessionStatus.notChecked"
  | "sessionStatus.notCrossSigned"
  | "sessionStatus.ownerCrossSigning"
  | "sessionStatus.recheck"
  | "sessionStatus.retry"
  | "sessionStatus.runtimeAlertSecureBackup"
  | "sessionStatus.runtimeWarnings"
  | "sessionStatus.sync"
  | "sessionStatus.syncError"
  | "sessionStatus.syncRunning"
  | "sessionStatus.syncStarting"
  | "sessionStatus.syncStopped"
  | "sessionStatus.title"
  | "sessionStatus.unavailable"
  | "sessionStatus.unverified"
  | "sessionStatus.unknown"
  | "sessionStatus.verification"
  | "sessionStatus.verified"
  | "settings.accounts"
  | "settings.appearance"
  | "settings.language"
  | "settings.languageEnglish"
  | "settings.languageJapanese"
  | "settings.languageSimplifiedChinese"
  | "settings.languageTraditionalChinese"
  | "settings.languageKorean"
  | "settings.accountSwitcher"
  | "settings.current"
  | "settings.checkLocalEncryption"
  | "settings.credentialStore"
  | "settings.credentialStoreLinux"
  | "settings.credentialStoreMacos"
  | "settings.credentialStoreWindows"
  | "settings.device"
  | "settings.emojiFont"
  | "settings.emojiPickerSize"
  | "settings.emojiPickerSizeDefault"
  | "settings.emojiPickerSizeReset"
  | "settings.quickReactions"
  | "settings.quickReactionsDescription"
  | "settings.quickReactionsStatusDefault"
  | "settings.quickReactionsStatusCustom"
  | "settings.quickReactionsReset"
  | "settings.quickReactionsEmpty"
  | "settings.quickReactionsAddInput"
  | "settings.quickReactionsPlaceholder"
  | "settings.quickReactionsAdd"
  | "settings.quickReactionsPickEmoji"
  | "settings.quickReactionsMoveUp"
  | "settings.quickReactionsMoveDown"
  | "settings.quickReactionsRemove"
  | "settings.quickReactionsDuplicate"
  | "settings.quickReactionsLimitReached"
  | "settings.quickReactionsSaveFailed"
  | "settings.fontInter"
  | "settings.fontSystem"
  | "settings.general"
  | "settings.homeserver"
  | "settings.keyboard"
  | "settings.keyboardDescription"
  | "settings.timeline"
  | "settings.display"
  | "settings.displayDensity"
  | "settings.densityCompact"
  | "settings.densityDefault"
  | "settings.densityComfortable"
  | "settings.codeBlockWrap"
  | "settings.hideRedacted"
  | "settings.showRoomAndMemberChanges"
  | "settings.showRoomAndMemberChangesDescription"
  | "settings.closeToTray"
  | "settings.closeToTrayDescription"
  | "settings.clearWebKitMemoryCache"
  | "settings.clearWebKitMemoryCacheDescription"
  | "settings.roomHistory"
  | "settings.roomHistoryDescription"
  | "settings.roomHistoryInputLabel"
  | "settings.roomHistoryUnit"
  | "settings.roomHistoryEffective"
  | "settings.roomHistoryDefault"
  | "settings.roomHistoryRange"
  | "settings.roomHistoryZeroNote"
  | "settings.roomHistoryEffectsNote"
  | "settings.roomHistorySaveFailed"
  | "settings.roomHistoryRetry"
  | "settings.autoUpdate"
  | "settings.autoUpdateDescription"
  | "settings.includePrereleases"
  | "settings.includePrereleasesDescription"
  | "settings.updateIdle"
  | "settings.updateTitle"
  | "settings.updateUnsupported"
  | "settings.updatePackageManaged"
  | "settings.updateCommandFailed"
  | "settings.updateCheck"
  | "settings.updateUpToDate"
  | "settings.updateChecking"
  | "settings.updateAvailable"
  | "settings.updateAvailableManual"
  | "settings.updateReleasePage"
  | "settings.updateAvailableTitle"
  | "settings.updateAvailableConfirm"
  | "settings.updateDownload"
  | "settings.updateIgnore"
  | "settings.categoryAssistants"
  | "settings.assistantsEnable"
  | "settings.assistantsEnableDescription"
  | "settings.assistantsKeys"
  | "settings.agentAccounts"
  | "settings.agentAccountsDescription"
  | "settings.agentAccountSwitch"
  | "settings.agentAccountHideTab"
  | "settings.agentAccountHideTabDescription"
  | "settings.agentAccountOpenSettings"
  | "settings.agentAccountNotSignedIn"
  | "settings.agentAccountForget"
  | "settings.allowedSenders"
  | "settings.allowedSendersGuarantee"
  | "settings.allowedSendersDefault"
  | "settings.allowedSendersImplicit"
  | "settings.allowedSendersExcluded"
  | "settings.allowedSendersAdded"
  | "settings.allowedSendersExclude"
  | "settings.allowedSendersRestore"
  | "settings.allowedSendersRemove"
  | "settings.allowedSendersAddLabel"
  | "settings.allowedSendersAdd"
  | "settings.allowedSendersInvalid"
  | "settings.assistantsBridgeFailed"
  | "settings.assistantsStoreUnreadable"
  | "settings.assistantsStoreWriteFailed"
  | "settings.assistantsConnected"
  | "settings.assistantsNone"
  | "settings.assistantsSelfDeclared"
  | "settings.assistantsLastUsed"
  | "settings.assistantsVersion"
  | "settings.assistantsAccount"
  | "settings.assistantsRead"
  | "settings.assistantsSend"
  | "settings.assistantsAttachments"
  | "settings.assistantsMessageActions"
  | "settings.assistantsDraft"
  | "settings.assistantsDenied"
  | "settings.assistantsPermissionLabel"
  | "settings.assistantsNotRequested"
  | "settings.assistantsUnknownAccount"
  | "settings.assistantsRemove"
  | "settings.assistantsRemoveLabel"
  | "settings.assistantsConnect"
  | "settings.assistantsClients"
  | "settings.assistantsClientOther"
  | "settings.assistantsConnectCommand"
  | "settings.assistantsConnectYaml"
  | "settings.assistantsConnectJson"
  | "settings.assistantsCopy"
  | "settings.assistantsCopied"
  | "settings.assistantsCopyFailed"
  | "settings.assistantsLauncherMissing"
  | "settings.assistantsLauncherTranslocated"
  | "settings.assistantsLauncherEphemeral"
  | "mcp.approveReadTitle"
  | "mcp.approveSendTitle"
  | "mcp.approveAttachmentsTitle"
  | "mcp.approveMessageActionsTitle"
  | "mcp.approveDraftTitle"
  | "mcp.requestedBy"
  | "mcp.wantsRead"
  | "mcp.wantsSend"
  | "mcp.wantsAttachments"
  | "mcp.wantsMessageActions"
  | "mcp.wantsDraft"
  | "mcp.readCan"
  | "mcp.readCanRooms"
  | "mcp.readCanMessages"
  | "mcp.readCanSearch"
  | "mcp.readCannot"
  | "mcp.messageActionsCan"
  | "mcp.messageActionsCanReact"
  | "mcp.messageActionsCanEdit"
  | "mcp.messageActionsCanDelete"
  | "mcp.messageActionsCannot"
  | "mcp.sendPreviewHeading"
  | "mcp.sendPreviewHeadingRoom"
  | "mcp.sendNoLongerWaiting"
  | "mcp.sendExplain"
  | "mcp.draftPreviewHeading"
  | "mcp.draftPreviewHeadingRoom"
  | "mcp.draftNoLongerWaiting"
  | "mcp.draftExplain"
  | "mcp.attachmentsExplain"
  | "mcp.attachmentsRoom"
  | "mcp.selfDeclared"
  | "mcp.deny"
  | "mcp.allowRead"
  | "mcp.allowSend"
  | "mcp.allowAttachments"
  | "mcp.allowMessageActions"
  | "mcp.allowDraft"
  | "mcp.moreWaiting"
  | "mcp.saveFailed"
  | "mcp.moreMessagesWaiting"
  | "settings.assistantsPending"
  | "settings.assistantsRegister"
  | "settings.assistantsRegisterTitle"
  | "settings.assistantsRegisterExplain"
  | "settings.assistantsRegisterRun"
  | "settings.assistantsRegisterRunning"
  | "settings.assistantsRegistered"
  | "settings.assistantsRegisterNotFound"
  | "settings.assistantsRegisterFailed"
  | "settings.assistantsRegisterFailedNoCode"
  | "settings.assistantsRegisterTimedOut"
  | "settings.assistantsRegisterInProgress"
  | "settings.assistantsRegisterUnsafe"
  | "settings.assistantsRegisterUnavailable"
  | "settings.assistantsCreateExtension"
  | "settings.assistantsExtensionExplain"
  | "settings.assistantsExtensionOpened"
  | "settings.assistantsExtensionSaved"
  | "settings.assistantsExtensionFailed"
  | "settings.assistantsOutdated"
  | "settings.updateIgnored"
  | "settings.updateDownloading"
  | "settings.updateReady"
  | "settings.updateRestart"
  | "settings.updateInstalling"
  | "settings.updateCheckFailed"
  | "settings.updateInstallFailed"
  | "settings.notificationDesktopDescription"
  | "settings.notificationOsBannerBlocked"
  | "settings.notificationOsSoundBlocked"
  | "settings.notificationOsBadgeBlocked"
  | "settings.notificationOsNotNow"
  | "settings.notificationOsDontRemind"
  | "settings.notificationOsPermissionDenied"
  | "settings.notificationOsPermissionNotDetermined"
  | "settings.notificationOsPermissionAllow"
  | "settings.notificationOsPermissionOpenSettings"
  | "settings.notificationRetry"
  | "settings.notificationLoading"
  | "settings.notificationCategories"
  | "settings.notificationCategoriesDescription"
  | "settings.notificationCategoryDirectMessages"
  | "settings.notificationCategoryGroupMessages"
  | "settings.notificationCategoryMentions"
  | "settings.notificationCategoryInvites"
  | "settings.notificationCategoryMixed"
  | "settings.notificationAccountMuted"
  | "settings.notificationAccountUnmute"
  | "settings.emailNotifications"
  | "settings.emailNotificationsDescription"
  | "settings.emailNotificationsToggle"
  | "settings.emailNotificationsSendingTo"
  | "settings.emailNotificationsUnverifiedTarget"
  | "settings.emailNotificationsOff"
  | "settings.emailNotificationsNeedsEmail"
  | "settings.emailNotificationsUnverifiedPushers"
  | "settings.emailNotificationsTarget"
  | "settings.emailVerified"
  | "settings.emailVerifiedActive"
  | "settings.emailNotificationsNeedsRegisteredEmail"
  | "settings.emailRegisteredHeading"
  | "settings.emailRegisteredDescription"
  | "settings.emailRegisteredNone"
  | "settings.emailWhyShown"
  | "settings.emailWhyShownDetail"
  | "settings.emailManagedByAccount"
  | "settings.emailUnsupported"
  | "settings.emailUnsupportedExisting"
  | "settings.emailPending"
  | "settings.emailResent"
  | "settings.emailResend"
  | "settings.emailConfirm"
  | "settings.emailAdd"
  | "settings.emailAddAnother"
  | "settings.emailAddressLabel"
  | "settings.emailAddHint"
  | "settings.emailSendVerification"
  | "settings.notificationFailureUnsupported"
  | "settings.notificationFailureEmailInUse"
  | "settings.notificationFailureEmailDenied"
  | "settings.notificationFailureInvalidEmail"
  | "settings.notificationFailureEmailNotVerified"
  | "settings.notificationFailureEmailNotRegistered"
  | "settings.notificationFailureAuthRejected"
  | "settings.notificationFailureRateLimited"
  | "settings.notificationFailureNetwork"
  | "settings.notificationFailureServer"
  | "settings.notificationFailureForbidden"
  | "settings.notificationCategoryUnavailable"
  | "settings.notificationEncryptedMentionsCaveat"
  | "settings.notificationEncryptedEventPushCaveat"
  | "settings.emailNotificationsOn"
  | "settings.notificationBadges"
  | "settings.notificationDesktop"
  | "settings.notificationMessagePreviews"
  | "settings.notificationMessagePreviewsDescription"
  | "settings.notificationSound"
  | "settings.notificationDelivery"
  | "settings.notificationsTabList"
  | "settings.notificationsTabHomeserver"
  | "settings.notificationDeliveryPickTitle"
  | "settings.notificationDeliveryPickResend"
  | "settings.notificationDeliveryPickSmtp"
  | "settings.notificationDeliveryPickServerChan"
  | "settings.notificationDeliveryNewDestinationOf"
  | "settings.notificationDeliverySave"
  | "settings.notificationDeliverySaving"
  | "settings.notificationDeliverySaveFailed"
  | "settings.notificationDeliveryUnsaved"
  | "settings.notificationDeliveryFieldsRequired"
  | "settings.notificationDeliverySecretRequired"
  | "settings.notificationDeliverySecretReenter"
  | "settings.notificationDeliveryConsentRequired"
  | "settings.notificationDeliveryChipDirectMessages"
  | "settings.notificationDeliveryChipMentions"
  | "settings.notificationDeliveryChipKeywords"
  | "settings.notificationDeliveryChipWatched"
  | "settings.notificationDeliveryChipNoTargets"
  | "settings.notificationDeliveryChipNamesOnly"
  | "settings.notificationDeliveryChipPrefix"
  | "settings.notificationDeliveryChipFull"
  | "settings.notificationDeliveryChipDwell"
  | "settings.notificationDeliveryChipsLabel"
  | "settings.notificationDeliveryDescription"
  | "settings.notificationDeliveryTriggers"
  | "settings.notificationDeliveryDirectMessages"
  | "settings.notificationDeliveryMentions"
  | "settings.notificationDeliveryKeywords"
  | "settings.notificationDeliveryDwell"
  | "settings.notificationDeliveryDwellDescription"
  | "settings.notificationDeliveryInterval"
  | "settings.notificationDeliveryIntervalDescription"
  | "settings.notificationDeliveryOnlyUnfocused"
  | "settings.notificationDeliveryWatched"
  | "settings.notificationDeliveryWatchedDescription"
  | "settings.notificationDeliveryWatchedAdd"
  | "settings.notificationDeliveryWatchedEmpty"
  | "settings.notificationDeliveryWatchedLimit"
  | "settings.notificationDeliveryWatchedRemove"
  | "settings.notificationDeliverySinks"
  | "settings.notificationDeliveryAddSink"
  | "settings.notificationDeliverySinkLimit"
  | "settings.notificationDeliverySinkName"
  | "settings.notificationDeliverySinkFrom"
  | "settings.notificationDeliverySinkTo"
  | "settings.notificationDeliverySinkHost"
  | "settings.notificationDeliverySinkPort"
  | "settings.notificationDeliverySinkUsername"
  | "settings.notificationDeliverySinkSecret"
  | "settings.notificationDeliverySinkSecretSet"
  | "settings.notificationDeliverySinkSecretMissing"
  | "settings.notificationDeliverySinkTest"
  | "settings.notificationDeliverySinkTestSending"
  | "settings.notificationDeliverySinkRemove"
  | "settings.notificationDeliverySinkDelete"
  | "settings.notificationDeliverySinkDeleteConfirm"
  | "settings.notificationDeliverySinkDeleteAction"
  | "settings.notificationDeliveryNeverSent"
  | "settings.notificationDeliveryResultInvalidSecret"
  | "settings.notificationDeliveryResultNotPermitted"
  | "settings.notificationDeliveryResultRejected"
  | "settings.notificationDeliveryResultRateLimited"
  | "settings.notificationDeliveryResultTransport"
  | "settings.notificationHomeserverSource"
  | "settings.notificationsOs"
  | "settings.notificationsOsDescription"
  | "settings.notificationsOsUnsupported"
  | "settings.notificationsHomeserver"
  | "settings.notificationDeliveryKeywordsHint"
  | "settings.notificationDeliveryWatchedPick"
  | "settings.notificationDeliveryWatchedRooms"
  | "settings.notificationDeliveryWatchedSpaces"
  | "settings.notificationDeliveryWatchedUnknown"
  | "settings.notificationDeliverySinkKindResend"
  | "settings.notificationDeliverySinkKindSmtp"
  | "settings.notificationDeliverySinkKindServerChan"
  | "settings.notificationDeliveryResultAccepted"
  | "settings.notificationDeliveryAcceptedHint"
  | "settings.notificationDeliveryRunningNote"
  | "settings.notificationDeliveryConfigured"
  | "settings.notificationDeliveryNotConfigured"
  | "settings.notificationDeliveryStatusConfigured"
  | "settings.notificationDeliveryStatusNeedsCredential"
  | "settings.notificationDeliveryStatusNeedsTargets"
  | "settings.notificationDeliveryStatusIncomplete"
  | "settings.notificationDeliverySinkToPlaceholder"
  | "settings.notificationDeliveryResendToHint"
  | "settings.notificationDeliveryCredentials"
  | "settings.notificationDeliveryResendHint"
  | "settings.notificationDeliverySecretResend"
  | "settings.notificationDeliverySecretServerChan"
  | "settings.notificationDeliveryAdvanced"
  | "settings.notificationDeliveryServerChanIntro"
  | "settings.notificationDeliveryServerChanStepLogin"
  | "settings.notificationDeliveryServerChanStepSendKey"
  | "settings.notificationDeliveryServerChanStepChannel"
  | "settings.notificationDeliveryServerChanOpen"
  | "settings.notificationDeliveryServerChanLimits"
  | "settings.notificationDeliveryServerChanKeySctp"
  | "settings.notificationDeliveryServerChanKeyMalformed"
  | "settings.notificationDeliveryContent"
  | "settings.notificationDeliveryContentNamesOnly"
  | "settings.notificationDeliveryContentPrefix"
  | "settings.notificationDeliveryContentFull"
  | "settings.notificationDeliveryContentPrefixCount"
  | "settings.notificationDeliveryContentNeedsKey"
  | "settings.notificationDeliveryContentLimit"
  | "settings.notificationDeliveryContentFallback"
  | "settings.notificationDeliveryContentPlaintext"
  | "settings.notificationDeliveryContentIndependent"
  | "settings.notificationDeliveryContentAlwaysSent"
  | "settings.notificationDeliveryPartnerAlias"
  | "settings.notificationDeliveryPartnerAliasHint"
  | "settings.notificationDeliveryPreview"
  | "settings.notificationDeliveryPreviewHint"
  | "settings.notificationDeliveryPreviewSender"
  | "settings.notificationDeliveryPreviewSubject"
  | "settings.notificationDeliveryPreviewTitle"
  | "settings.notificationDeliveryPreviewBody"
  | "settings.notificationDeliveryPreviewSampleAlias"
  | "settings.notificationDeliveryPreviewSampleMessage"
  | "settings.notificationDeliveryConsentTitle"
  | "settings.notificationDeliveryConsentBody"
  | "settings.notificationDeliveryConsentServerChanRecipient"
  | "settings.notificationDeliveryConsentRebind"
  | "settings.notificationDeliveryConsentAcknowledge"
  | "settings.notificationDeliveryTiming"
  | "settings.notificationDeliverySecondsAsMinutes"
  | "settings.notificationDeliveryOutcome"
  | "settings.notificationDeliveryLastAttempt"
  | "settings.notificationDeliveryTestNeedsSecret"
  | "settings.emailNotificationsServerSupport"
  | "settings.emailNotificationsServerUnavailable"
  | "settings.notificationDeliverySinkEndpoint"
  | "settings.notificationDeliverySinkEndpointDefault"
  | "settings.notificationDeliverySinkPreset"
  | "settings.notificationDeliverySinkPresetCustom"
  | "settings.notificationDeliverySinkPresetHint"
  | "settings.notificationDeliverySinkTls"
  | "settings.notificationDeliverySinkTlsImplicit"
  | "settings.notificationDeliverySinkTlsStartTls"
  | "settings.notificationDeliverySinkUsernameFullAddress"
  | "settings.notificationDeliverySinkSecretRetired"
  | "settings.notificationDeliverySinkEmpty"
  | "settings.notificationDeliverySinkFailed"
  | "settings.notificationDeliveryResultRateLimitedAfter"
  | "settings.notificationDeliverySecretHint.qqMail"
  | "settings.notificationDeliverySecretHint.gmail"
  | "settings.notificationDeliverySecretHint.icloud"
  | "settings.notificationKeywordHeading"
  | "settings.notificationKeywordEmpty"
  | "settings.notificationKeywordAdd"
  | "settings.notificationKeywordRemove"
  | "settings.notificationKeywordDisabled"
  | "settings.notificationKeywordHint"
  | "settings.notificationKeywordErrorEmpty"
  | "settings.notificationKeywordErrorTooLong"
  | "settings.notificationKeywordErrorDuplicate"
  | "settings.notificationKeywordErrorLimit"
  | "settings.notificationKeywordErrorUnknownRule"
  | "settings.sendReadReceipts"
  | "settings.sendTypingNotifications"
  | "settings.notifications"
  | "settings.localStore"
  | "settings.localStoreLabel"
  | "settings.localData"
  | "settings.localDataResetAvailable"
  | "settings.localEncryption"
  | "settings.localEncryptionChecking"
  | "settings.localEncryptionHealthy"
  | "settings.localEncryptionLocked"
  | "settings.localEncryptionMissing"
  | "settings.localEncryptionResetRequired"
  | "settings.localEncryptionResetting"
  | "settings.localEncryptionUnavailable"
  | "settings.localEncryptionUnknown"
  | "settings.matrixAccount"
  | "settings.messagingPrivacy"
  | "settings.notRestored"
  | "settings.openRecovery"
  | "settings.propertyEdit"
  | "settings.propertyChange"
  | "settings.propertySave"
  | "settings.propertyClear"
  | "settings.propertySaving"
  | "settings.propertySaved"
  | "settings.preferences"
  | "settings.profile"
  | "settings.profileAvatar"
  | "settings.profileDisplayName"
  | "settings.profileDisplayNamePlaceholder"
  | "settings.profileSavingAvatar"
  | "settings.profileSavingDisplayName"
  | "settings.profileUpdate"
  | "settings.profileUploadAvatar"
  | "settings.searchIndex"
  | "settings.security"
  | "settings.securityPrivacy"
  | "settings.accountManagement"
  | "settings.manageAccount"
  | "ownSessions.title"
  | "ownSessions.account"
  | "ownSessions.counts"
  | "ownSessions.explain"
  | "ownSessions.unverifiedList"
  | "ownSessions.lastSeen"
  | "ownSessions.review"
  | "ownSessions.later"
  | "ownSessions.otherSessions"
  | "ownSessions.none"
  | "ownSessions.notChecked"
  | "ownSessions.signOutHint"
  | "ownSessions.explainInKoushi"
  | "ownSessions.explainOtherClient"
  | "ownSessions.signOutHintInKoushi"
  | "ownSessions.signOutHintOtherClient"
  | "ownSessions.signOut"
  | "ownSessions.signOutUnverified"
  | "ownSessions.signOutTitle"
  | "ownSessions.signOutIntro"
  | "ownSessions.signOutList"
  | "ownSessions.signOutConsequence"
  | "ownSessions.signOutPassword"
  | "ownSessions.signOutNoPassword"
  | "ownSessions.signOutAction"
  | "ownSessions.signOutWorking"
  | "ownSessions.signOutWrongPassword"
  | "ownSessions.signOutPasswordRequired"
  | "ownSessions.signOutUnsupported"
  | "ownSessions.signOutRateLimited"
  | "settings.manageAccountHint"
  | "settings.changePassword"
  | "settings.changePasswordLabel"
  | "settings.changePasswordConfirm"
  | "settings.changePasswordMismatch"
  | "settings.passwordChanged"
  | "settings.deactivateAccount"
  | "settings.dangerZone"
  | "settings.deactivateAccountEntryHint"
  | "settings.deactivateAccountTarget"
  | "settings.deactivateAccountIntro"
  | "settings.deactivateAccountConsequenceDisable"
  | "settings.deactivateAccountConsequenceRooms"
  | "settings.deactivateAccountConsequenceIdentity"
  | "settings.deactivateAccountConsequenceMessages"
  | "settings.deactivateAccountDeleteMessages"
  | "settings.deactivateAccountDeleteMessagesNotice"
  | "settings.deactivateAccountPassword"
  | "settings.deactivateAccountFinalConfirmTitle"
  | "settings.deactivateAccountFinalConfirm"
  | "settings.deactivateAccountFinalAction"
  | "settings.deactivateAccountWorking"
  | "settings.deactivateAccountWrongPassword"
  | "settings.accountDeactivated"
  | "settings.accountManagementFailed"
  | "settings.signOut"
  | "settings.signOutAccount"
  | "settings.signOutAccountTitle"
  | "settings.signOutAndRemoveTitle"
  | "settings.signOutTarget"
  | "settings.signOutBody"
  | "settings.signOutAndRemoveBody"
  | "settings.signOutOthersStay"
  | "settings.signOutConfirmAction"
  | "settings.signOutAndRemoveAction"
  | "settings.keyManagement"
  | "settings.roomKeyExport"
  | "settings.roomKeyExportDestination"
  | "settings.roomKeyExportIdle"
  | "settings.roomKeyExporting"
  | "settings.roomKeyExportedUnknown"
  | "settings.roomKeyExportedCount"
  | "settings.roomKeyExportFailed"
  | "settings.exportRoomKeys"
  | "settings.chooseRoomKeyExportFile"
  | "settings.roomKeyImport"
  | "settings.roomKeyImportSource"
  | "settings.roomKeyImportIdle"
  | "settings.roomKeyImporting"
  | "settings.roomKeyImportedCount"
  | "settings.roomKeyImportFailed"
  | "settings.importRoomKeys"
  | "settings.chooseRoomKeyImportFile"
  | "settings.migrateToKoushi"
  | "settings.migrateIntro"
  | "settings.migrateRecommended"
  | "settings.migrateKeyFileTitle"
  | "settings.migrateKeyFileCopy"
  | "settings.migrateRecoveryTitle"
  | "settings.migrateRecoveryCopy"
  | "settings.migrateRecoverySecret"
  | "settings.migrateRecoveryAction"
  | "settings.migrateRequestFailed"
  | "settings.migrateElementTitle"
  | "settings.migrateElementCopy"
  | "settings.migrateElementCopyRunning"
  | "settings.migrateElementAction"
  | "settings.migrateElementConfirm"
  | "settings.migrateElementConfirmBody"
  | "settings.migrateElementStaged"
  | "settings.migrateElementFailed"
  | "settings.migrateVerifyTitle"
  | "settings.migrateVerifyCopy"
  | "settings.migrateVerifyAction"
  | "settings.migrateVerifyFallback"
  | "settings.migrateVerifyFallbackKeyFile"
  | "settings.migrateVerifyFallbackRecovery"
  | "settings.migrateNothingTitle"
  | "settings.migrateNothingCopy"
  | "settings.migrateNothingAction"
  | "settings.migrateNothingElementWeb"
  | "settings.migrateDetectInstalled"
  | "settings.migrateDetectRunning"
  | "settings.migrateDetectAbsent"
  | "settings.migrateDetectImportDisabled"
  | "settings.migrateDetectPlatformUnsupported"
  | "settings.migrateDetectElementX"
  | "settings.migrateDetectUnknown"
  | "settings.roomKeyPassphrasePromptExport"
  | "settings.roomKeyPassphrasePromptImport"
  | "settings.roomKeyPassphrase"
  | "settings.secureBackup"
  | "settings.secureBackupPassphrase"
  | "settings.recoveryKeyDestination"
  | "settings.setupSecureBackup"
  | "settings.secureBackupIdle"
  | "settings.secureBackupSettingUp"
  | "settings.secureBackupEnabled"
  | "settings.secureBackupFailed"
  | "settings.recoveryKeyReady"
  | "settings.recoveryKeySaved"
  | "settings.createNewRecoveryKey"
  | "settings.recoveryKey"
  | "settings.recoveryKeyShowHint"
  | "settings.recoveryKeyGateBlocks"
  | "settings.changeSecureBackupPassphrase"
  | "settings.oldSecureBackupSecret"
  | "settings.newSecureBackupPassphrase"
  | "settings.updateSecureBackupPassphrase"
  | "settings.passphraseChangeIdle"
  | "settings.passphraseChangeChanging"
  | "settings.passphraseChangeChanged"
  | "settings.passphraseChangeRecoveryKeySaved"
  | "settings.passphraseChangeFailed"
  | "settings.resetLocalData"
  | "settings.resetLocalDataConfirm"
  | "gate.resetForNewDevice"
  | "gate.resetForNewDeviceConfirm"
  | "settings.session"
  | "settings.sessionSecretLabel"
  | "settings.sessionSecret"
  | "settings.saving"
  | "settings.switch"
  | "settings.userId"
  | "settings.theme"
  | "settings.themeDark"
  | "settings.themeLight"
  | "settings.themeSystem"
  | "settings.twemojiColr"
  | "settings.typography"
  | "settings.uiFont"
  | "scheduled.cancel"
  | "scheduled.attachmentsUnsupported"
  | "scheduled.bodyInput"
  | "scheduled.edit"
  | "scheduled.localFallback"
  | "scheduled.localFallbackNotice"
  | "scheduled.panelEmpty"
  | "savedMessages.title"
  | "savedMessages.saveAction"
  | "savedMessages.unsaveAction"
  | "savedMessages.jumpToMessage"
  | "savedMessages.refresh"
  | "savedMessages.retry"
  | "savedMessages.loading"
  | "savedMessages.refreshing"
  | "savedMessages.empty"
  | "savedMessages.emptyHint"
  | "savedMessages.savedAt"
  | "savedMessages.saving"
  | "savedMessages.unsaving"
  | "savedMessages.loadFailed"
  | "savedMessages.operationFailed"
  | "savedMessages.errorNotSaved"
  | "savedMessages.errorForbidden"
  | "savedMessages.errorNetwork"
  | "composer.sticker"
  | "composer.stickerPicker"
  | "composer.stickerSearch"
  | "composer.stickerEmpty"
  | "composer.stickerNoResults"
  | "settings.gifPicker"
  | "settings.gifPickerDescription"
  | "settings.gifPickerEnabled"
  | "settings.gifPickerEnabledHint"
  | "settings.gifPickerProvider"
  | "settings.gifPickerProviderGiphy"
  | "settings.gifPickerRating"
  | "settings.gifPickerRatingG"
  | "settings.gifPickerRatingPg"
  | "settings.gifPickerRatingPg13"
  | "settings.gifPickerRatingR"
  | "settings.gifPickerApiKey"
  | "settings.gifPickerApiKeyHint"
  | "settings.gifPickerApiKeySet"
  | "settings.gifPickerApiKeyMissing"
  | "settings.gifPickerApiKeySave"
  | "settings.gifPickerApiKeyRemove"
  | "settings.gifPickerApiKeySaving"
  | "settings.gifPickerApiKeyClearing"
  | "settings.gifPickerErrorInvalidSecret"
  | "settings.gifPickerErrorStoreUnavailable"
  | "composer.gifPicker"
  | "composer.gifButton"
  | "composer.gifSearch"
  | "composer.gifTrending"
  | "composer.gifLoading"
  | "composer.gifNoResults"
  | "composer.gifLoadMore"
  | "composer.gifRetry"
  | "composer.gifPoweredByGiphy"
  | "composer.gifErrorMissingKey"
  | "composer.gifErrorOpenSettings"
  | "composer.gifErrorInvalidKey"
  | "composer.gifErrorRateLimited"
  | "composer.gifErrorOffline"
  | "composer.gifErrorGeneric"
  | "composer.gifSelect"
  | "composer.gifPendingLabel"
  | "composer.gifPendingRemove"
  | "timeline.gifRemoteLabel"
  | "timeline.gifRemoteLoading"
  | "timeline.gifRemoteOpenLink"
  | "timeline.gifPausedBadge"
  | "upload.gifAnimationPreserved"
  | "composer.stickerSend"
  | "composer.customEmojiResolved"
  | "emoji.customPacks"
  | "emoji.customPackPersonal"
  | "emoji.customPackRoom"
  | "imagePacks.title"
  | "imagePacks.description"
  | "imagePacks.refresh"
  | "imagePacks.loading"
  | "imagePacks.scopeLabel"
  | "imagePacks.scopeAccount"
  | "imagePacks.scopeRoom"
  | "imagePacks.roomSelectLabel"
  | "imagePacks.stateKeyLabel"
  | "imagePacks.stateKeyPlaceholder"
  | "imagePacks.createTitle"
  | "imagePacks.displayNameLabel"
  | "imagePacks.displayNamePlaceholder"
  | "imagePacks.usageEmoticon"
  | "imagePacks.usageSticker"
  | "imagePacks.createButton"
  | "imagePacks.deletePack"
  | "imagePacks.exportPack"
  | "imagePacks.exportedTitle"
  | "imagePacks.copyExported"
  | "imagePacks.importTitle"
  | "imagePacks.importJsonLabel"
  | "imagePacks.importJsonPlaceholder"
  | "imagePacks.importReplace"
  | "imagePacks.importButton"
  | "imagePacks.addImageTitle"
  | "imagePacks.shortcodeLabel"
  | "imagePacks.shortcodePlaceholder"
  | "imagePacks.bodyLabel"
  | "imagePacks.bodyPlaceholder"
  | "imagePacks.imageFileLabel"
  | "imagePacks.imageMxcLabel"
  | "imagePacks.imageMxcPlaceholder"
  | "imagePacks.addImageButton"
  | "imagePacks.renameShortcodeLabel"
  | "imagePacks.renameShortcodeButton"
  | "imagePacks.removeImage"
  | "imagePacks.empty"
  | "imagePacks.packEmpty"
  | "imagePacks.working"
  | "imagePacks.saved"
  | "imagePacks.loadFailed"
  | "imagePacks.errorInvalidShortcode"
  | "imagePacks.errorDuplicateShortcode"
  | "imagePacks.errorInvalidMxc"
  | "imagePacks.errorInvalidJson"
  | "imagePacks.errorInvalidImage"
  | "imagePacks.errorPackAlreadyExists"
  | "imagePacks.errorNotFound"
  | "imagePacks.errorForbidden"
  | "imagePacks.errorNetwork"
  | "imagePacks.errorGeneric"
  | "composer.moreActions"
  | "poll.createAction"
  | "poll.dialogTitle"
  | "poll.questionLabel"
  | "poll.questionPlaceholder"
  | "poll.kindLabel"
  | "poll.kindDisclosed"
  | "poll.kindUndisclosed"
  | "poll.optionsLabel"
  | "poll.maxSelectionsLabel"
  | "poll.optionPlaceholder"
  | "poll.addOption"
  | "poll.removeOption"
  | "poll.createSubmit"
  | "poll.endAction"
  | "poll.endedBadge"
  | "poll.undisclosedBadge"
  | "poll.undisclosedNotice"
  | "poll.voteCountOne"
  | "poll.voteCountMany"
  | "poll.totalVotesOne"
  | "poll.totalVotesMany"
  | "poll.finalResultsWithVotesOne"
  | "poll.finalResultsWithVotesMany"
  | "poll.winnerLabel"
  | "scheduled.persistenceFailed"
  | "scheduled.save"
  | "scheduled.schedule"
  | "scheduled.sendLater"
  | "scheduled.sendLaterWithCount"
  | "scheduled.serverDelayedEvents"
  | "scheduled.threadReply"
  | "scheduled.timeInput"
  | "scheduled.timeEarlierHour"
  | "scheduled.timeEarlierTenMinutes"
  | "scheduled.timeLaterTenMinutes"
  | "scheduled.timeLaterHour"
  | "scheduled.title"
  | "scheduled.mixedDelivery"
  | "trust.acceptVerification"
  | "trust.closeVerification"
  | "trust.confirmSas"
  | "trust.cancelIdentityReset"
  | "trust.continueIdentityReset"
  | "trust.crossSigning"
  | "trust.declineVerification"
  | "trust.deviceBlocked"
  | "trust.deviceCount"
  | "trust.deviceOrdinal"
  | "trust.deviceUnknown"
  | "trust.deviceUnverified"
  | "trust.deviceVerified"
  | "trust.deviceCrossSigned"
  | "trust.deviceNotCrossSigned"
  | "trust.devices"
  | "trust.enableKeyBackup"
  | "trust.encryption"
  | "trust.failureCancelled"
  | "trust.failureForbidden"
  | "trust.failureInvalidPassphrase"
  | "trust.failureMismatch"
  | "trust.failureNetwork"
  | "trust.failureSdk"
  | "trust.failureTimeout"
  | "trust.identityReset"
  | "trust.identityResetAuthUnknown"
  | "trust.identityResetPassword"
  | "trust.keyBackup"
  | "trust.noDevices"
  | "trust.resetIdentity"
  | "trust.resetIdentityConfirmTitle"
  | "trust.resetIdentityConfirmBody"
  | "trust.resetIdentityConfirmAction"
  | "trust.sasEmoji"
  | "trust.sasEmojiList"
  | "trust.setupCrossSigning"
  | "trust.statusAwaitingAuth"
  | "trust.statusBootstrapping"
  | "trust.statusConfirming"
  | "trust.statusDisabled"
  | "trust.statusEnabled"
  | "trust.statusEnabling"
  | "trust.statusFailed"
  | "trust.statusFailedReason"
  | "trust.statusIdle"
  | "trust.statusInProgress"
  | "trust.statusMissing"
  | "trust.statusNeedsAttention"
  | "trust.statusNotTrusted"
  | "trust.statusResetting"
  | "trust.statusRestoringBackup"
  | "trust.statusRestoringBackupOpen"
  | "trust.statusSasPresented"
  | "trust.statusTrusted"
  | "trust.statusUnknown"
  | "trust.statusVerificationAccepted"
  | "trust.statusVerificationRequested"
  | "trust.statusVerificationWaiting"
  | "trust.statusVerified"
  | "trust.userIdentityReset"
  | "trust.userUnverified"
  | "trust.userVerified"
  | "trust.verification"
  | "gate.title"
  | "gate.sessionExpired"
  | "gate.sessionExpiredCopy"
  | "gate.verifying"
  | "gate.finishing"
  | "gate.preparing"
  | "gate.checking"
  | "gate.discovering"
  | "gate.rejecting"
  | "gate.locked"
  | "gate.otherDevice"
  | "gate.verifyRecoveryKey"
  | "gate.noRecoveryKeyTitle"
  | "gate.noRecoveryKeyCopy"
  | "gate.deviceVerificationDialogTitle"
  | "gate.deviceVerificationDialogPrepare"
  | "gate.deviceVerificationDialogCopy"
  | "gate.useRecoveryKey"
  | "gate.tryDeviceVerificationAnyway"
  | "gate.deviceVerificationWaiting"
  | "gate.deviceVerificationTimeoutNextSteps"
  | "gate.duplicateOneTimeKeyTitle"
  | "gate.duplicateOneTimeKeyCopy"
  | "gate.match"
  | "gate.mismatch"
  | "gate.recoverySecret"
  | "gate.recover"
  | "gate.passphrase"
  | "gate.bootstrap"
  | "gate.saved"
  | "gate.retry"
  | "gate.cleanupOffer"
  | "gate.cleanupDialogTitle"
  | "gate.cleanupDialogCopy"
  | "gate.cleanupConfirm"
  | "gate.cleanupResolving"
  | "gate.cleanupRemoving"
  | "gate.cleanupAccountPassword"
  | "gate.cleanupContinue"
  | "gate.cleanupRemoteFailed"
  | "gate.cleanupRetryRemote"
  | "gate.cleanupEraseAnywayOffer"
  | "gate.cleanupEraseAnywayTitle"
  | "gate.cleanupEraseAnywayCopy"
  | "gate.cleanupEraseAnywayConfirm"
  | "gate.cleanupResettingLocal"
  | "gate.cleanupErasingLocal"
  | "gate.cleanupLocalFailed"
  | "gate.cleanupRetryLocal"
  | "gate.cleanupCommandFailed"
  | "gate.signOut"
  | "gate.secureBackupTitle"
  | "gate.secureBackupChecking"
  | "gate.secureBackupInactive"
  | "gate.secureBackupNeedsRecovery"
  | "gate.secureBackupRecoveryKey"
  | "gate.secureBackupRecover"
  | "gate.secureBackupSetupTitle"
  | "gate.secureBackupSetupCopy"
  | "gate.secureBackupPassphrase"
  | "gate.secureBackupRecoveryKeyDestination"
  | "gate.secureBackupRecoveryKeyTitle"
  | "gate.secureBackupRecoveryKeyCopy"
  | "gate.secureBackupCopyRecoveryKey"
  | "gate.secureBackupRecoveryKeyCopied"
  | "gate.recoveryKeyKeepFirst"
  | "gate.recoveryKeySaveGuide"
  | "gate.recoveryKeySaveGuideMacos"
  | "gate.recoveryKeySaveGuideWindows"
  | "gate.recoveryKeySaveGuideLinux"
  | "gate.recoveryKeyPasteNow"
  | "gate.recoveryKeyPasteNowMacos"
  | "gate.recoveryKeyPasteNowWindows"
  | "gate.recoveryKeyPasteNowLinux"
  | "gate.newKeyTitle"
  | "gate.newKeyCopy"
  | "gate.createRecoveryKey"
  | "gate.addPassphrase"
  | "gate.enterKeyTitle"
  | "gate.enterKeyCopy"
  | "gate.noKeyOnAccount"
  | "gate.noKeyButton"
  | "gate.keepQuestion"
  | "gate.keepNothing"
  | "gate.keepMessages"
  | "gate.otherAppQuestion"
  | "gate.otherAppCopy"
  | "gate.otherAppHaveKey"
  | "gate.otherAppNone"
  | "gate.elementTitle"
  | "gate.elementCopy"
  | "gate.elementTake"
  | "gate.elementSkip"
  | "gate.elementTaking"
  | "gate.elementTakingCopy"
  | "gate.elementOtherAccount"
  | "gate.elementNotStored"
  | "gate.elementTaken"
  | "gate.startOverKeysAfterElement"
  | "gate.openKeyFile"
  | "gate.keyFileUnusable"
  | "gate.keepKeyHere"
  | "gate.keepKeyHereHint"
  | "gate.useKeptKey"
  | "gate.copyAndOpenPasswords"
  | "settings.recoveryKeyOnlyOnce"
  | "settings.keptKey"
  | "settings.keptKeyNone"
  | "settings.keptKeyFailed"
  | "settings.keptKeyRemove"
  | "settings.keptKeyRemoveTitle"
  | "settings.keptKeyRemoveBody"
  | "settings.signOutKeepKey"
  | "keyQuestion.title"
  | "keyQuestion.copy"
  | "keyQuestion.yes"
  | "keyQuestion.no"
  | "keyQuestion.later"
  | "keyQuestion.count"
  | "timeline.jumpToDate"
  | "timeline.jumpToDateCopy"
  | "timeline.jumpToDateGo"
  | "gate.startOverTitle"
  | "gate.startOverCopy"
  | "gate.startOverKeys"
  | "gate.startOverKeysUnknown"
  | "gate.startOver"
  | "gate.startOverAnyway"
  | "gate.startOverPassword"
  | "gate.startOverConfirm"
  | "gate.startOverBrowserTitle"
  | "gate.startOverBrowserCopy"
  | "gate.startOverOpenPage"
  | "gate.startOverNoPage"
  | "gate.startOverWaiting"
  | "gate.startOverWorking"
  | "gate.startOverRefused"
  | "gate.startOverTimedOut"
  | "gate.startOverFailed"
  | "gate.startOverNotTrusted"
  | "gate.deviceWaitTitle"
  | "gate.deviceFailed"
  | "gate.deviceMismatchTitle"
  | "gate.deviceMismatchCopy"
  | "gate.deviceRetry"
  | "gate.secureBackupRecoveryKeyCopyFailed"
  | "gate.secureBackupSaveRecoveryKeyToFile"
  | "gate.secureBackupRecoveryKeySavedToFile"
  | "gate.secureBackupRecoveryKeySaveFailed"
  | "gate.secureBackupRecoveryKeyLost"
  | "gate.secureBackupResetRecoveryKey"
  | "gate.secureBackupResetRecoveryKeyTitle"
  | "gate.secureBackupResetRecoveryKeyWarning"
  | "gate.secureBackupResetRecoveryKeyConfirm"
  | "gate.secureBackupSetup"
  | "gate.secureBackupExplicitDisabledTitle"
  | "gate.secureBackupExplicitDisabledCopy"
  | "gate.migrateOffer"
  | "gate.migrateOfferCopy"
  | "gate.secureBackupReenable"
  | "gate.secureBackupReenableConfirm"
  | "gate.secureBackupCreating"
  | "gate.secureBackupDeliveryTitle"
  | "gate.secureBackupDeliveryRequired"
  | "gate.secureBackupRecoveryKeyConfirmFailed"
  | "gate.secureBackupUploading"
  | "gate.secureBackupPendingZero"
  | "gate.secureBackupPendingOne"
  | "gate.secureBackupPendingTwoToTen"
  | "gate.secureBackupPendingElevenToOneHundred"
  | "gate.secureBackupPendingOverOneHundred"
  | "gate.secureBackupPendingUnknown"
  | "gate.secureBackupRetrying"
  | "gate.secureBackupFailureNetwork"
  | "gate.secureBackupFailureRateLimited"
  | "gate.secureBackupFailureInvalidRecoveryKey"
  | "gate.secureBackupFailureBackupKeyMismatch"
  | "gate.secureBackupFailureSecretStorageIncomplete"
  | "gate.secureBackupFailureArtifactDelivery"
  | "gate.secureBackupFailureForbidden"
  | "gate.secureBackupFailureTimeout"
  | "gate.secureBackupFailureSdk"
  | "gate.secureBackupFailureServerResponse"
  | "gate.secureBackupFailureUnauthorized"
  | "gate.secureBackupDetailNoResponse"
  | "gate.secureBackupDetailTimeout"
  | "gate.secureBackupDetailFirstSync"
  | "gate.secureBackupDetailHttpStatus"
  | "gate.secureBackupDetailHttpResponse"
  | "gate.secureBackupDetailLocal"
  | "gate.secureBackupActionRetry"
  | "gate.secureBackupActionWaitAndRetry"
  | "gate.secureBackupActionRetryLater"
  | "gate.secureBackupActionSignInAgain"
  | "gate.secureBackupActionContactAdmin"
  | "gate.secureBackupActionLocalRetry"
  | "gate.secureBackupRetry"
  | "gate.secureBackupDiagnostics"
  | "gate.secureBackupCommandFailed"
  | "gate.secureBackupRuntimeDegraded"
  | "gate.secureBackupRuntimeBlocked"
  | "slidingSync.blockedTitle"
  | "slidingSync.unsupported"
  | "slidingSync.unreachable"
  | "slidingSync.invalidResponse"
  | "slidingSync.changeHomeserver"
  | "gate.failureCancelled"
  | "gate.failureForbidden"
  | "gate.failureNoProof"
  | "gate.failureSdk"
  | "gate.verificationCommandFailed"
  | "gate.rejectNoProof"
  | "gate.rejectUser"
  | "space.allRooms"
  | "space.canonicalName"
  | "space.canonicalNameHint"
  | "space.childRooms"
  | "space.names"
  | "space.nameUnset"
  | "space.directMessages"
  | "space.invite"
  | "space.localIcon"
  | "space.localIconHint"
  | "space.editLocalIcon"
  | "space.saveLocalIcon"
  | "space.clearLocalIcon"
  | "space.localPresentationFailed"
  | "space.localIconPlaceholder"
  | "space.localName"
  | "space.localNameHint"
  | "space.editLocalName"
  | "space.saveLocalName"
  | "space.clearLocalName"
  | "space.localNamePlaceholder"
  | "space.noUnread"
  | "space.roomMembership"
  | "space.spacePreferences"
  | "space.description"
  | "space.moveDown"
  | "space.moveUp"
  | "space.noDescription"
  | "space.descriptionShowMore"
  | "space.descriptionShowLess"
  | "space.editDescription"
  | "space.saveDescription"
  | "space.clearDescription"
  | "space.descriptionShared"
  | "space.descriptionLoading"
  | "space.descriptionNoPermission"
  | "space.access"
  | "space.accessScope"
  | "space.accessCurrent"
  | "space.accessLoading"
  | "space.accessPublic"
  | "space.accessInvite"
  | "space.accessKnock"
  | "space.accessRestricted"
  | "space.accessKnockRestricted"
  | "space.accessPrivate"
  | "space.accessUnknown"
  | "space.accessCheckingPermission"
  | "space.accessNoPermission"
  | "space.accessMakePublic"
  | "space.accessMakePrivate"
  | "space.accessConfirmPublic"
  | "space.accessConfirmPrivate"
  | "space.accessReplacesRule"
  | "space.accessSaving"
  | "space.accessSaved"
  | "space.accessFailed"
  | "space.accessForbidden"
  | "space.summary"
  | "sync.failed"
  | "sync.failedWithReason"
  | "sync.reasonAuth"
  | "sync.reasonHttp"
  | "sync.reasonInternal"
  | "sync.reasonNetworkError"
  | "sync.reasonNetworkOffline"
  | "sync.reasonStalled"
  | "sync.reasonStore"
  | "sync.reconnecting"
  | "sync.reconnectingWithReason"
  | "sync.running"
  | "sync.starting"
  | "sync.stopped"
  | "shortcut.activateButton"
  | "shortcut.cancelAutocomplete"
  | "shortcut.cancelReplyOrEdit"
  | "shortcut.categoryAccessibility"
  | "shortcut.categoryAutocomplete"
  | "shortcut.categoryComposer"
  | "shortcut.categoryNavigation"
  | "shortcut.categoryRoom"
  | "shortcut.categoryRoomList"
  | "shortcut.closeDialogOrMenu"
  | "shortcut.collapseRoomListSection"
  | "shortcut.composerSendShortcut"
  | "shortcut.enterSends"
  | "shortcut.expandRoomListSection"
  | "shortcut.filterRooms"
  | "shortcut.formatBold"
  | "shortcut.formatCode"
  | "shortcut.formatItalics"
  | "shortcut.formatLink"
  | "shortcut.formatQuote"
  | "shortcut.togglePreview"
  | "shortcut.noteTogglePreviewAdapted"
  | "shortcut.goHome"
  | "shortcut.jumpToFirstMessage"
  | "shortcut.jumpToLatestMessage"
  | "shortcut.jumpToOldestUnread"
  | "shortcut.modEnterSends"
  | "shortcut.newLine"
  | "shortcut.nextAutocompleteSelection"
  | "shortcut.nextLandmark"
  | "shortcut.nextRoomInList"
  | "shortcut.nextVisitedRoomOrSpace"
  | "shortcut.noteCallsDeferred"
  | "shortcut.noteGoHomeAdapted"
  | "shortcut.noteUploadUiDeferred"
  | "shortcut.openAppSettings"
  | "shortcut.parityAdapted"
  | "shortcut.parityDeferred"
  | "shortcut.parityNotApplicable"
  | "shortcut.paritySame"
  | "shortcut.previousAutocompleteSelection"
  | "shortcut.previousLandmark"
  | "shortcut.previousRoomInList"
  | "shortcut.previousVisitedRoomOrSpace"
  | "shortcut.searchInRoom"
  | "shortcut.selectNextRoom"
  | "shortcut.selectNextUnreadRoom"
  | "shortcut.selectPreviousRoom"
  | "shortcut.selectPreviousUnreadRoom"
  | "shortcut.selectRoomInRoomList"
  | "shortcut.sendMessage"
  | "shortcut.shortcutKeys"
  | "shortcut.showKeyboardSettings"
  | "shortcut.scrollTimelineDown"
  | "shortcut.scrollTimelineUp"
  | "shortcut.toggleFullscreen"
  | "shortcut.zoomIn"
  | "shortcut.zoomOut"
  | "shortcut.resetZoom"
  | "shortcut.toggleMicrophone"
  | "shortcut.toggleRightPanel"
  | "shortcut.toggleSpacePanel"
  | "shortcut.uploadFile"
  | "timeline.conversation"
  | "timeline.conversationStart"
  | "timeline.openReplacementRoom"
  | "timeline.notice.roomCreate"
  | "timeline.notice.roomPowerLevels"
  | "timeline.notice.roomGuestAccess"
  | "timeline.notice.roomEncryption"
  | "timeline.notice.spaceParent"
  | "timeline.notice.roomJoinRules"
  | "timeline.notice.roomHistoryVisibility"
  | "timeline.notice.roomPinnedEvents"
  | "timeline.notice.roomPinnedEventPinned"
  | "timeline.notice.roomPinnedEventUnpinned"
  | "timeline.notice.profileDisplayNameChanged"
  | "timeline.notice.profileAvatarChanged"
  | "timeline.notice.profileDisplayNameAndAvatarChanged"
  | "timeline.notice.profileUpdated"
  | "timeline.noticeGroupToggle"
  | "timeline.notice.roomNameSet"
  | "timeline.notice.roomNameChanged"
  | "timeline.notice.roomNameRemoved"
  | "timeline.notice.roomNameChangedGeneric"
  | "timeline.notice.roomTopicSet"
  | "timeline.notice.roomTopicChanged"
  | "timeline.notice.roomTopicRemoved"
  | "timeline.notice.roomAvatarChanged"
  | "timeline.notice.roomAvatarRemoved"
  | "timeline.notice.roomThirdPartyInvite"
  | "timeline.notice.roomUpgraded"
  | "timeline.notice.malformedEvent"
  | "timeline.notice.unsupportedMessage"
  | "timeline.notice.unableToDecrypt"
  | "timeline.notice.poll"
  | "timeline.notice.liveLocation"
  | "timeline.notice.call"
  | "timeline.editedMessage"
  | "timeline.latestReplyAt"
  | "timeline.timestampToday"
  | "timeline.timestampYesterday"
  | "accessToken.title"
  | "accessToken.explanation"
  | "accessToken.clipboardWarning"
  | "accessToken.reveal"
  | "accessToken.hide"
  | "accessToken.copy"
  | "accessToken.loading"
  | "accessToken.copied"
  | "accessToken.failed"
  | "accessToken.copyFailed"
  | "accessToken.unavailable"
  | "timeline.editMessage"
  | "timeline.editBody"
  | "timeline.loading"
  | "timeline.gapRepairing"
  | "timeline.gapRepairFailed"
  | "timeline.threadRootNotVisible"
  | "timeline.messagesTab"
  | "timeline.openingThread"
  | "timeline.threadLoadFailed"
  | "timeline.threadRetry"
  | "timeline.presenceAway"
  | "timeline.presenceOffline"
  | "timeline.presenceOnline"
  | "timeline.addReaction"
  | "timeline.quickReactions"
  | "timeline.quickReactWith"
  | "timeline.moreReactions"
  | "timeline.reactionSummary"
  | "timeline.reactionPicker"
  | "timeline.reactionOption"
  | "timeline.reactionSenderOverflow"
  | "timeline.reactionSenderUnknown"
  | "timeline.reactionSenders"
  | "timeline.readBy"
  | "timeline.readReceiptOverflow"
  | "timeline.readReceiptFailed"
  | "timeline.readMarker"
  | "timeline.readStateSyncing"
  | "timeline.readStateNotSynced"
  | "timeline.readStateReasonAuthentication"
  | "timeline.readStateReasonRateLimited"
  | "timeline.readStateReasonTimeout"
  | "timeline.readStateReasonTransport"
  | "timeline.readStateReasonServer"
  | "timeline.readStateReasonCapacity"
  | "timeline.readStateReasonSdk"
  | "timeline.unreadMarker"
  | "timeline.jumpToFirstUnread"
  | "timeline.jumpToBottom"
  | "timeline.olderMessages"
  | "timeline.latest"
  | "timeline.navigation"
  | "timeline.saveEdit"
  | "timeline.cancelEdit"
  | "timeline.redactMessage"
  | "timeline.redactMessageConfirm"
  | "timeline.redactedMessage"
  | "timeline.revealSpoiler"
  | "timeline.pinMessage"
  | "timeline.spoiler"
  | "timeline.unpinMessage"
  | "timeline.pinnedMessages"
  | "timeline.pinnedMessagesCount"
  | "timeline.pinnedMessage"
  | "timeline.pinnedMessagesEmpty"
  | "timeline.pinnedEventUnableToDecrypt"
  | "timeline.pinnedEventUnavailable"
  | "timeline.replyQuoteFailed"
  | "timeline.replyQuoteKindAudio"
  | "timeline.replyQuoteKindFile"
  | "timeline.replyQuoteKindImage"
  | "timeline.replyQuoteKindSticker"
  | "timeline.replyQuoteKindVideo"
  | "timeline.replyQuoteLoading"
  | "timeline.replyQuoteMissing"
  | "timeline.replyQuoteUnavailable"
  | "timeline.replyQuoteUnknownSender"
  | "timeline.replyQuoteUnsupported"
  | "timeline.replyQuoteThumbnailOpen"
  | "timeline.openOriginalMessage"
  | "timeline.replyToMessage"
  | "timeline.replyInThread"
  | "timeline.messageActions"
  | "timeline.copyMessage"
  | "timeline.copyCode"
  | "timeline.copyPermalink"
  | "timeline.viewSource"
  | "timeline.removeMessage"
  | "timeline.recoveryCheckingLocal"
  | "timeline.recoveryCheckingBackup"
  | "timeline.recoveryRequestingDevices"
  | "timeline.recoveryRepairingOlm"
  | "timeline.recoveryWaitingForKey"
  | "timeline.recoveryRetrying"
  | "timeline.recoveryRecovered"
  | "timeline.recoveryTemporarilyFailed"
  | "timeline.recoveryExhausted"
  | "timeline.recoveryUnrecoverable"
  | "timeline.recoveryGuidanceAnotherDevice"
  | "timeline.recoveryGuidanceBackup"
  | "timeline.recoveryGuidanceSenderMessage"
  | "timeline.recoveryGuidanceRepost"
  | "timeline.keyRequestAwaiting"
  | "timeline.keyRequestStillWaiting"
  | "timeline.keyRequestWithheld"
  | "timeline.keyRequestUnavailable"
  | "timeline.keyRequestUnauthorised"
  | "timeline.keyRequestUnverified"
  | "timeline.keyRequestBlacklisted"
  | "timeline.keyRequestRecovered"
  | "timeline.keyRequestToast"
  | "timeline.requestRoomKey"
  | "timeline.importElementKeys"
  | "historyKeys.request"
  | "historyKeys.requestAll"
  | "historyKeys.requested"
  | "historyKeys.sending"
  | "historyKeys.retry"
  | "historyKeys.explanation"
  | "historyKeys.troubleshooting"
  | "historyKeys.warning"
  | "historyKeys.verify"
  | "historyKeys.network"
  | "historyKeys.limit"
  | "historyKeys.membership"
  | "historyKeys.visibility"
  | "historyKeys.noRecipients"
  | "historyKeys.rateLimit"
  | "historyKeys.storage"
  | "historyKeys.invalid"
  | "timeline.forwardMessage"
  | "timeline.messageSource"
  | "timeline.closeMessageSource"
  | "timeline.sourceEventId"
  | "timeline.copyEventId"
  | "timeline.encryptionDetails"
  | "timeline.megolmSessionFingerprint"
  | "timeline.megolmMessageIndex"
  | "timeline.copyMegolmSessionFingerprint"
  | "timeline.megolmRotationReason"
  | "timeline.megolmReasonInitial"
  | "timeline.megolmReasonExpiredTime"
  | "timeline.megolmReasonExpiredMessageCount"
  | "timeline.megolmReasonMembershipOrDeviceChange"
  | "timeline.megolmReasonEncryptionSettingsChanged"
  | "timeline.megolmReasonExplicitDiscard"
  | "timeline.megolmReasonFullMemberListReload"
  | "timeline.megolmReasonRoomSubscription"
  | "timeline.megolmReasonLimitedSyncResponse"
  | "timeline.megolmReasonKeyShareFailure"
  | "timeline.megolmReasonStoreMissing"
  | "timeline.megolmReasonInvalidated"
  | "timeline.megolmReasonUnknown"
  | "timeline.megolmReasonNotRetained"
  | "timeline.originalEventSource"
  | "timeline.copyOriginalEventSource"
  | "timeline.sourceSender"
  | "timeline.sourceBody"
  | "timeline.sourceMetadata"
  | "timeline.sourceNoBody"
  | "timeline.sourceHasMedia"
  | "timeline.threadComposer"
  | "timeline.threadPlaceholder"
  | "timeline.unsent"
  | "timeline.sending"
  | "timeline.notSent"
  | "timeline.emptyThread"
  | "timeline.emptyRoom"
  | "timeline.notSentTextKept"
  | "timeline.openFailed"
  | "timeline.sendWaiting"
  | "timeline.cancelledSend"
  | "timeline.sent"
  | "timeline.resendSend"
  | "timeline.deleteSend"
  | "timeline.cancelSend"
  | "timeline.unsentBar"
  | "timeline.resendAll"
  | "timeline.cancelAll"
  | "timeline.downloadMedia"
  | "timeline.downloadDefaultImageName"
  | "timeline.encryptedMedia"
  | "timeline.mediaUploadProgress"
  | "timeline.mediaDownloadPending"
  | "timeline.mediaDownloadFailed"
  | "timeline.mediaDownloadTooLarge"
  | "timeline.mediaDownloadRetry"
  | "timeline.mediaOpenFile"
  | "timeline.mediaTextPreviewOpen"
  | "timeline.mediaTextPreviewFailed"
  | "timeline.mediaDocumentOpen"
  | "timeline.mediaDocumentContents"
  | "timeline.mediaDocumentReply"
  | "timeline.mediaDocumentReplyBlock"
  | "timeline.mediaDocumentVersion"
  | "timeline.mediaDocumentDiffWithPrevious"
  | "timeline.mediaDocumentDiffRegion"
  | "timeline.mediaDocumentDiffVersions"
  | "timeline.mediaDocumentDiffStats"
  | "timeline.mediaDocumentDiffLoading"
  | "timeline.mediaDocumentDiffEmpty"
  | "timeline.mediaDocumentDiffFailed"
  | "timeline.mediaPdfPreviewOpen"
  | "timeline.mediaPdfTooLarge"
  | "timeline.mediaPlayerTooLarge"
  | "timeline.mediaPlayerUnsupportedFormat"
  | "timeline.mediaPlayerPlay"
  | "timeline.mediaPlayerPause"
  | "timeline.mediaPlayerMute"
  | "timeline.mediaPlayerUnmute"
  | "timeline.mediaPlayerSeek"
  | "timeline.mediaPlayerVolume"
  | "timeline.mediaPdfPreviewFailed"
  | "timeline.pdfViewerPage"
  | "timeline.pdfViewerPrevious"
  | "timeline.pdfViewerNext"
  | "timeline.pdfViewerZoomIn"
  | "timeline.pdfViewerZoomOut"
  | "timeline.pdfViewerZoomLevel"
  | "timeline.pdfViewerFitWidth"
  | "timeline.pdfViewerLoading"
  | "timeline.pdfViewerThumbnail"
  | "timeline.pdfContentPartial"
  | "timeline.mediaAudioPlayer"
  | "timeline.mediaVideoPlayer"
  | "timeline.mediaDetails"
  | "timeline.mediaDetailsTitle"
  | "timeline.closeMediaDetails"
  | "timeline.threadReplyCountOne"
  | "timeline.threadReplyCountMany"
  | "timeline.threadRoot"
  | "timeline.threadSummaryWithBody"
  | "timeline.threadSummaryWithPreview"
  | "timeline.threadSummaryWithSender"
  | "timeline.threadNotificationCount"
  | "timeline.typingMany"
  | "timeline.typingOne"
  | "timeline.threadReply"
  | "timeline.replyToThreadAuthor"
  | "timeline.openThreadSummary"
  | "timeline.viewReplies"
  | "workspace.activity"
  | "workspace.createSpace"
  | "workspace.explore"
  | "workspace.homeAttention"
  | "workspace.railActivityAbove"
  | "workspace.railActivityBelow"
  | "workspace.railMentionsAbove"
  | "workspace.railMentionsBelow"
  | "workspace.filters"
  | "workspace.home"
  | "workspace.invites"
  | "workspace.favourites"
  | "workspace.lowPriority"
  | "workspace.newDm"
  | "workspace.notJoined"
  | "roomList.membershipInvited"
  | "roomList.membershipKnocked"
  | "roomList.membershipNotJoined"
  | "roomList.membershipUnknown"
  | "roomList.suggested"
  | "roomList.suggestedDescription"
  | "space.suggestToMembers"
  | "space.suggestToMembersFor"
  | "space.suggestSaving"
  | "space.suggestFailed"
  | "suggestedRooms.offerTitle"
  | "suggestedRooms.offerCopy"
  | "suggestedRooms.listLabel"
  | "suggestedRooms.joinAll"
  | "suggestedRooms.skip"
  | "suggestedRooms.joining"
  | "suggestedRooms.resultTitle"
  | "suggestedRooms.resultCopy"
  | "suggestedRooms.joined"
  | "suggestedRooms.failed"
  | "suggestedRooms.done"
  | "workspace.people"
  | "workspace.rooms"
  | "workspace.resizeRoomList"
  | "workspace.resizeRightPanel"
  | "workspace.scheduledMessages"
  | "workspace.search"
  | "workspace.searchEverywhere"
  | "workspace.searchInRoom"
  | "workspace.searchPlaceholder"
  | "workspace.searchScope"
  | "workspace.spaceInfoSettings"
  | "workspace.threads"
  | "workspace.userSettings"
  | "workspace.workspaces"
  | "spaceMembers.title"
  | "spaceMembers.search"
  | "spaceMembers.navLabel"
  | "spaceMembers.navAccessible"
  | "spaceMembers.joinedCount"
  | "spaceMembers.joinedCountOne"
  | "spaceMembers.sectionJoined"
  | "spaceMembers.sectionInvited"
  | "spaceMembers.sectionChildOnly"
  | "spaceMembers.childRoomContext"
  | "spaceMembers.childRoomCountOne"
  | "spaceMembers.childRoomCount"
  | "spaceMembers.invite"
  | "spaceMembers.inviting"
  | "spaceMembers.invited"
  | "spaceMembers.joined"
  | "spaceMembers.invitePending"
  | "spaceMembers.inviteFailed"
  | "spaceMembers.cancelInvite"
  | "spaceMembers.cancelInvitePending"
  | "spaceMembers.cancelInviteFailed"
  | "spaceMembers.loadFailed"
  | "spaceMembers.inviteSettingsUnavailable"
  | "spaceMembers.inviteOperationPending"
  | "spaceMembers.noResults"
  | "spaceMembers.roleSelect"
  | "spaceMembers.roleUpdateFailed"
  | "spaceMembers.roleReload"
  | "spaceMembers.roleConfirmTitle"
  | "spaceMembers.roleConfirmCopy"
  | "spaceMembers.roleConfirmAction"
  | "threads.empty"
  | "threads.error"
  | "threads.loading"
  | "threads.open"
  | "threads.replyCount"
  | "threads.replyCountOne"
  | "threads.openUnreadRoot"
  | "threads.title"
  | "settings.searchHistory"
  | "settings.searchHistoryCrawler"
  | "settings.searchHistoryPause"
  | "settings.searchHistoryResume"
  | "settings.searchHistoryRebuild"
  | "settings.searchHistoryRebuildConfirm"
  | "settings.searchHistoryBudget"
  | "settings.searchHistoryBudgetDescription"
  | "settings.searchHistorySpeed"
  | "settings.searchHistorySpeedStandard"
  | "settings.searchHistorySpeedFast"
  | "settings.searchHistorySpeedSlow"
  | "settings.searchHistorySpeedPaused"
  | "settings.searchHistorySpeedCurrent"
  | "settings.searchHistoryIncludeCaptions"
  | "settings.searchHistoryIncludeFilenames"
  | "settings.searchHistoryActivity"
  | "settings.searchHistoryIndexingProgress"
  | "settings.searchHistoryPausedProgress"
  | "settings.searchHistoryActivitySummary"
  | "settings.searchHistoryActivityIdle"
  | "settings.searchHistoryActivityLastIndexed"
  | "settings.searchHistoryActivityJustNow"
  | "settings.searchHistoryActivityMinutesAgo"
  | "settings.searchHistoryActivityHoursAgo"
  | "settings.searchHistoryActivityDaysAgo"
  | "settings.searchHistoryActivityHint"
  | "settings.searchHistoryRoomStatus"
  | "settings.searchHistoryRoomIdle"
  | "settings.searchHistoryRoomQueued"
  | "settings.searchHistoryRoomRunning"
  | "settings.searchHistoryRoomWaitingForLiveSearch"
  | "settings.searchHistoryRoomCompleted"
  | "settings.searchHistoryRoomFailed"
  | "settings.searchHistoryStartRoom"
  | "settings.searchHistoryReindexRoom"
  | "settings.searchHistoryStopRoom"
  | "settings.searchHistoryRoomUnknown"
  | "settings.urlPreviews"
  | "settings.urlPreviewsEnabled"
  | "settings.urlPreviewsDescription"
  | "settings.urlPreviewsUnencrypted"
  | "settings.urlPreviewsUnencryptedDescription"
  | "settings.urlPreviewsEncrypted"
  | "settings.urlPreviewsEncryptedDescription"
  | "settings.urlPreviewsEncryptedNotice"
  | "settings.urlPreviewsEnabledForRoom"
  | "timeline.linkPreviewHide"
  | "timeline.linkPreviewFailed"
  | "timeline.linkPreviewLoading"
  | "historyExport.section"
  | "historyExport.spaceSection"
  | "historyExport.open"
  | "historyExport.hint"
  | "historyExport.spaceHint"
  | "historyExport.title"
  | "historyExport.spaceTitle"
  | "historyExport.range"
  | "historyExport.rangeAll"
  | "historyExport.rangePeriod"
  | "historyExport.startDate"
  | "historyExport.endDate"
  | "historyExport.timeZone"
  | "historyExport.invalidPeriod"
  | "historyExport.availability"
  | "historyExport.plaintextWarning"
  | "historyExport.attachments"
  | "historyExport.resumeHint"
  | "historyExport.save"
  | "historyExport.folderDialogTitle"
  | "historyExport.preparing"
  | "historyExport.roomsProgress"
  | "historyExport.phasePending"
  | "historyExport.phaseFetching"
  | "historyExport.phaseAttachments"
  | "historyExport.phaseRendering"
  | "historyExport.phaseCompleted"
  | "historyExport.phaseSkipped"
  | "historyExport.phaseFailed"
  | "historyExport.roomFailedNetwork"
  | "historyExport.roomFailedSdk"
  | "historyExport.roomFailedWrite"
  | "historyExport.attachmentsFailed"
  | "historyExport.undecryptable"
  | "historyExport.stopping"
  | "historyExport.stop"
  | "historyExport.continuesInBackground"
  | "historyExport.completed"
  | "historyExport.completedWithFailures"
  | "historyExport.stopped"
  | "historyExport.failed"
  | "historyExport.failedInvalidRange"
  | "historyExport.failedRoomNotFound"
  | "historyExport.failedSpaceNotFound"
  | "historyExport.failedDestination"
  | "historyExport.failedManifestMismatch"
  | "historyExport.failedWrite"
  | "historyExport.failedNoSpace"
  | "historyExport.failedNetwork"
  | "historyExport.failedSdk"
  | "historyExport.notStarted"
  | "historyExport.busy"
  | "historyExport.retryFailed"
  | "historyExport.resume"
  | "historyExport.again"
  | "historyExport.periodTooEarly"
  | "historyExport.summaryRunning"
  | "historyExport.page.edited"
  | "historyExport.page.inReplyTo"
  | "historyExport.page.replyUnavailable"
  | "historyExport.page.threadReply"
  | "historyExport.page.threadRootLink"
  | "historyExport.page.redacted"
  | "historyExport.page.undecryptable"
  | "historyExport.page.notRetrieved"
  | "historyExport.page.tooLarge"
  | "historyExport.page.reactions"
  | "historyExport.page.timesInZone"
  | "historyExport.page.exportedAt"
  | "historyExport.page.rangeAll"
  | "historyExport.page.rangePeriod"
  | "historyExport.page.roomsHeading"
  | "historyExport.page.statusCompleted"
  | "historyExport.page.statusSkipped"
  | "historyExport.page.statusFailed"
  | "historyExport.page.statusPending"
  | "historyExport.page.eventsCount"
  | "historyExport.page.attachmentsCount"
  | "historyExport.page.failedAttachmentsCount"
  | "historyExport.page.stateJoined"
  | "historyExport.page.stateLeft"
  | "historyExport.page.stateInvited"
  | "historyExport.page.stateRemoved"
  | "historyExport.page.stateBanned"
  | "historyExport.page.stateRenamed"
  | "historyExport.page.stateTopic"
  | "historyExport.page.stateAvatar"
  | "historyExport.page.stateOther"

type MessageValues = Record<string, string | number>;
export type Catalog = Record<MessageId, string>;
export type PseudoLocaleMode = "accented" | "bidi";
type ActivePseudoLocaleMode = PseudoLocaleMode | "none";

let activeLocale: Locale = "en";
let activePseudoLocale: ActivePseudoLocaleMode = "none";

export function getActiveLocale(): Locale {
  return activeLocale;
}

export function setActiveLocaleProfile(
  locale: Locale,
  pseudoLocale: ActivePseudoLocaleMode = "none"
): void {
  activeLocale = locale;
  activePseudoLocale = pseudoLocale;
}

const pseudoAccentMap: Record<string, string> = {
  A: "Å",
  B: "ß",
  C: "Ç",
  D: "Ð",
  E: "É",
  F: "Ƒ",
  G: "Ĝ",
  H: "Ħ",
  I: "Î",
  J: "Ĵ",
  K: "Ķ",
  L: "Ŀ",
  M: "Ṁ",
  N: "Ñ",
  O: "Ø",
  P: "Þ",
  Q: "Ǫ",
  R: "Ŕ",
  S: "Š",
  T: "Ŧ",
  U: "Û",
  V: "Ṽ",
  W: "Ŵ",
  X: "Ẋ",
  Y: "Ý",
  Z: "Ž",
  a: "å",
  b: "ƀ",
  c: "ç",
  d: "ð",
  e: "é",
  f: "ƒ",
  g: "ĝ",
  h: "ħ",
  i: "î",
  j: "ĵ",
  k: "ķ",
  l: "ŀ",
  m: "ṁ",
  n: "ñ",
  o: "ø",
  p: "þ",
  q: "ǫ",
  r: "ŕ",
  s: "š",
  t: "ŧ",
  u: "û",
  v: "ṽ",
  w: "ŵ",
  x: "ẋ",
  y: "ý",
  z: "ž"
};

export function pseudoLocalize(input: string, mode: PseudoLocaleMode = "accented"): string {
  const chunks = input.split(/(\{[a-zA-Z0-9_]+\})/g);
  const expanded = chunks
    .map((chunk) => {
      if (/^\{[a-zA-Z0-9_]+\}$/.test(chunk)) {
        return chunk;
      }
      return Array.from(chunk)
        .map((char) => pseudoAccentMap[char] ?? char)
        .join("");
    })
    .join("");

  if (mode === "bidi") {
    return `[!! \u202e${expanded}\u202c !!]`;
  }

  return `[!! ${expanded} !!]`;
}

const en: Catalog = {
  // #1327: one access-condition vocabulary for rooms and Spaces. A padlock means
  // encryption only, so participation uses its own icons and labels.
  "access.public": "Public",
  "access.inviteOnly": "Invite only",
  "access.conditionsApply": "Conditions apply",
  "access.spaceMembersCanJoin": "Space members can join",
  "access.canRequest": "Can request",
  "access.knockRestrictedLabel": "Space / request",
  "access.privateReserved": "Not joinable",
  "access.unknown": "Unknown",
  "access.checking": "Checking",
  "access.publicDescription":
    "Public. Anyone can join. Who can read message history is a separate setting.",
  "access.inviteOnlyDescription":
    "Invite only. Only invited people can join. Being a member of the Space is not enough.",
  "access.inviteOnlyDmDescription": "Invite only. Only invited people can join.",
  "access.conditionsDescription":
    "Conditions apply. People who meet the room's join conditions, or who are invited, can join.",
  "access.spaceMembersCanJoinDescription":
    "Space members can join. Members of {space}, or invited people, can join. Joining the Space does not join this room automatically.",
  "access.requestDescription":
    "Join request. You can ask to join, and you join once a member approves the request.",
  "access.knockRestrictedDescription":
    "Space / request. People who meet the room's join conditions, or whose join request is approved, can join.",
  "access.knockRestrictedSpaceDescription":
    "Space / request. Members of {space}, or people whose join request is approved, can join. Joining the Space does not join this room automatically.",
  "access.privateReservedDescription":
    "Not joinable. There is no ordinary way to join this room, and an invitation alone may not be enough.",
  "access.unknownDescription": "Unknown. This app does not recognize these join conditions.",
  "access.checkingDescription": "Checking. The join conditions are not available yet.",
  "access.labelSeparator": ", ",
  "access.conditionSummarySeparator": " — ",
  "access.allowedRooms": "Allowed: {rooms}",
  "access.restrictedNoUsableConditionsDescription":
    "Conditions apply. No usable join condition is configured. Only invited people can join.",
  "access.restrictedNoUsableConditionsCanRequestDescription":
    "Space / request. No usable join condition is configured, but you can ask to join.",
  "help.title": "Koushi Help",
  "help.askAi": "Copy this GitHub URL and ask ChatGPT or another AI assistant how to use Koushi. Include your Koushi version, operating system, and question.",
  "help.copyRepositoryUrl": "Copy GitHub URL",
  "help.urlCopied": "URL copied",
  "help.copyFailed": "Could not copy. Select and copy the URL above.",
  "settings.categories": "Settings categories",
  "settings.categoryAccount": "Account",
  "settings.categorySessions": "Sessions",
  "settings.categoryPreferences": "Preferences",
  "settings.categoryHelp": "Help & About",
  "settings.accountSettings": "Account Settings",
  "settings.appSettings": "App Settings",
  "accountTabs.addAccount": "Add account",
  "accountTabs.select": "{account}: {status}",
  "accountTabs.restoring": "Restoring",
  "accountTabs.authenticating": "Signing in",
  "accountTabs.needsVerification": "Needs verification",
  "accountTabs.ready": "Ready",
  "accountTabs.inviteCount": "{count} pending invitations",
  "accountTabs.signedOut": "Sign in again",
  "accountTabs.loggingOut": "Signing out",
  "accountTabs.identityMismatch": "This tab belongs to another account. Add the new one in a tab of its own.",
  "accountTabs.error": "Account error",
  "accountTabs.removeFromList": "Remove {account} from list",
  "accountTabs.cancelAddAccount": "Cancel adding account",
  "accountTabs.menuAccountSettings": "Account settings…",
  "accountTabs.menuSignOut": "Sign out…",
  "accountTabs.menuSignOutAndRemove": "Sign out and remove tab…",
  "accountTabs.menuSignInAgain": "Sign in again",
  "accountTabs.menuRemoveTab": "Remove tab",
  "accountTabs.deviceSummary": "{name} ({deviceId})",
  "accountTabs.deviceIdOnly": "Device {deviceId}",

  "action.add": "Add",
  "action.back": "Back",
  "action.create": "Create",
  "action.invite": "Invite",
  "action.cancel": "Cancel",
  "action.close": "Close {title}",
  "action.continue": "Continue",
  "action.createRoom": "Create room",
  "action.createSpace": "Create space",
  "action.done": "Done",
  "action.restartSync": "Restart sync",
  "action.recover": "Recover",
  "action.recovering": "Recovering",
  "action.report": "Report",
  "action.send": "Send",
  "action.sending": "Sending",
  "activity.highlightBadge": "Mention",
  "activity.loadMore": "Load more activity",
  "activity.loading": "Loading activity",
  "activity.resolvingUnread": "Loading recent history…",
  "activity.resolveFailed": "Recent history could not be loaded.",
  "activity.retryResolution": "Retry",
  "activity.markAllRead": "Mark all read",
  "activity.markReadFailed": "Mark read failed",
  "activity.markRoomRead": "Mark room read",
  "activity.noPreview": "No message preview",
  "activity.noRecent": "No recent activity",
  "activity.noUnread": "No unread activity",
  "activity.openItem": "Open activity item {room}",
  "activity.recent": "Recent",
  "activity.tabs": "Activity views",
  "activity.unread": "Unread conversations",
  "activity.unreadBadge": "Unread",
  "auth.checking": "Checking",
  "auth.checkLoginMethods": "Check login methods",
  "auth.connecting": "Connecting",
  "auth.continue": "Continue",
  "auth.createAccount": "Create account",
  "auth.createAccountHint": "New to Matrix? Start here. Koushi makes your recovery key right after.",
  "auth.deviceName": "Device name",
  "auth.encryptionRecovery": "Encryption Recovery",
  "app.about": "About Koushi",
  "app.title": "Koushi",
  "app.versionMismatch.title": "Koushi needs to restart",
  "app.versionMismatch.detail":
    "Koushi couldn't load this session because its components are out of sync. Please fully quit and reopen the app.",
  // Native menu bar. Title Case matches the platform menu convention, so these
  // are separate from the sentence-case shortcut sheet labels.
  "menu.aboutKoushi": "About Koushi",
  "menu.accountSettings": "Account Settings…",
  "menu.appSettings": "App Settings…",
  "action.importElementKeys": "Import Decryption Keys from Element…",
  "menu.signOut": "Sign Out",
  "accountMenu.signOutAccount": "Sign Out of {account}",
  "accountMenu.accountSettingsFor": "Account Settings for {account}…",
  "menu.toggleRightPanel": "Toggle Right Panel",
  "menu.koushiHelp": "Koushi Help",
  "menu.checkForUpdates": "Check for Updates…",
  "menu.zoomIn": "Zoom In",
  "menu.zoomOut": "Zoom Out",
  "menu.actualSize": "Actual Size",
  "menu.toggleFullscreen": "Toggle Fullscreen",
  "menu.file": "File",
  "menu.edit": "Edit",
  "menu.view": "View",
  "menu.help": "Help",
  "menu.undo": "Undo",
  "menu.redo": "Redo",
  "menu.cut": "Cut",
  "menu.copy": "Copy",
  "menu.paste": "Paste",
  "menu.selectAll": "Select All",
  "menu.closeWindow": "Close Window",
  "menu.quit": "Quit Koushi",
  "menu.recreateWebview": "Recreate WebView (Experimental)",
  "webviewRecreate.deferredAttachment": "Recreate WebView (Experimental) was not started: send or remove the staged attachments first.",
  "webviewRecreate.deferredDraft": "Recreate WebView (Experimental) was not started: your draft is still being saved. Try again in a moment.",
  "webviewRecreate.deferredNotReady": "Recreate WebView (Experimental) was not started: Koushi is not ready yet. Try again in a moment.",
  "webviewRecreate.deferredSend": "Recreate WebView (Experimental) was not started: a message is still sending. Try again when it finishes.",
  "webviewRecreate.quit": "Quit",
  "webviewRecreate.recoveryMessage": "Koushi could not create a new view for this window. Your account, rooms and drafts are saved. Retry, or quit and open Koushi again.",
  "webviewRecreate.recoveryTitle": "Recreate WebView (Experimental) failed",
  "webviewRecreate.retry": "Retry",
  "menu.showKoushi": "Show Koushi",
  "auth.failureForbidden": "Login methods are not available for this account",
  "auth.failureInvalidCredentials": "Incorrect Matrix ID or password",
  "auth.failureNetwork": "Could not reach the homeserver",
  "auth.failureRateLimited": "Too many sign-in attempts. Wait a moment and try again",
  "auth.failureSdk": "Could not check login methods",
  "auth.failureStore": "Could not open the local encryption store",
  "auth.failureTimeout": "Login method check timed out",
  "auth.failureUnsupported": "Unsupported homeserver",
  "auth.cancelBrowserSignIn": "Cancel browser sign-in",
  "auth.flowOidc": "OIDC",
  "auth.flowPassword": "Password",
  "auth.flowSso": "Single sign-on",
  "auth.flowToken": "Token",
  "auth.flowUnknown": "Unknown method",
  "auth.matrixAccount": "Matrix account",
  "auth.matrixDesktop": "Koushi",
  "auth.noLoginMethods": "No login methods",
  "auth.notChecked": "Not checked",
  "auth.password": "Password",
  "auth.recoveryKey": "Recovery key",
  "auth.recoverySecret": "Recovery key or security phrase",
  "auth.securityPhrase": "Security phrase",
  "auth.sessionLocked": "Session locked",
  "auth.ssoAuthorizationFailed": "Could not start single sign-on",
  "auth.ssoBrowserLaunchFailed": "Could not open the browser for single sign-on",
  "auth.ssoInvalidAuthorizationUrl": "The single sign-on address is invalid",
  "auth.signIn": "Sign in",
  "auth.supportedRecoveryMethods": "Supported recovery methods",
  "auth.usernameOrMatrixId": "Username or Matrix ID",
  "auth.changeServer": "Change server",
  "auth.continueWithMethod": "Continue with {method}",
  "auth.loginFailureMatrixIdHint":
    "Check your Matrix ID, for example @alice:matrix.org, and your password.",
  "auth.matrixId": "Matrix ID",
  "auth.matrixIdHelp":
    "Your server is found from your Matrix ID. A username alone signs in on the server shown below.",
  "auth.matrixIdPlaceholder": "@alice:matrix.org",
  "auth.orSignInWithPassword": "or sign in with a password",
  "auth.passwordSignInUnavailable": "This server does not offer password sign-in.",
  "auth.server": "Server",
  "auth.ssoHelp": "Opens your browser to sign in on your server's page.",
  "auth.useServerFromMatrixId": "Use the server from my Matrix ID",
  "auth.useOtherServer": "Use another server",
  "auth.useDefaultServer": "Use {server}",
  "composer.attachedFile": "Attached file",
  "composer.attachmentFallback": "Attachment",
  "composer.attachFile": "Attach file",
  "composer.attachFileInput": "Attach file input",
  "composer.bold": "Bold",
  "composer.code": "Code",
  "composer.dropFiles": "Drop files to attach",
  "composer.emoji": "Emoji",
  "composer.emojiClipped": "Shrunk to {drawn} to fit the window (your size: {saved})",
  "composer.emojiList": "Emoji list",
  "composer.emojiResize": "Resize emoji picker",
  "composer.emojiSizeSaveFailed": "Could not save picker size. Resize to retry.",
  "composer.emojiSearch": "Search emoji",
  "composer.emojiRecent": "Frequently used",
  "composer.italic": "Italic",
  "composer.link": "Link",
  "composer.list": "List",
  "composer.quote": "Quote",
  "composer.mathMode": "Math",
  "composer.mathModeOff": "Math formatting off",
  "composer.mathModeOn": "Math formatting on",
  "composer.preview": "Preview",
  "composer.previewEmpty": "Nothing to preview",
  "composer.previewNotAvailable": "Commands are not previewed",
  "composer.previewFailed": "The preview could not be shown",
  "composer.mention": "Mention",
  "composer.inlineMention": "Mention: {label}",
  "composer.mentionLoading": "Loading people…",
  "composer.mentionRoomNotification": "Room Notification",
  "composer.mentionRoomNotificationDescription": "Notify the whole room",
  "composer.mentionSuggestions": "Mention suggestions",
  "composer.mentionUsers": "Users",
  "composer.messageComposer": "Message composer",
  "composer.sendBlockedSecureBackup": "Sending is unavailable until Secure Backup is ready.",
  "composer.sendBlockedSecureBackupRecheck": "Re-check",
  "composer.sendBlockedSecureBackupSettings": "Encryption settings",
  "composer.imageCompressionCompressed": "Compressed",
  "composer.imageCompressionOriginal": "Original",
  "composer.imageCompressionPreviewAlt": "Compressed image preview",
  "composer.imageCompressionSaveDefault": "Use this choice by default",
  "composer.imageCompressionTitle": "Compress image",
  "composer.placeholder": "Message {roomName}",
  "composer.assistantDraftMarker": "Drafted by {client}. Review it before sending.",
  "composer.assistantDraftDismiss": "Hide assistant label",
  "composer.replying": "Replying",
  "composer.sendingAs": "Sending as {account}",
  "composer.slashCommandUnavailable": "This command is not available in this composer.",
  "composer.sendRefusedSecureBackup":
    "Secure Backup is not ready yet, so nothing was sent.",
  "composer.sendRefusedInvalidSendState":
    "That message is already being sent or has changed, so it cannot be changed right now.",
  "composer.removeAttachment": "Remove attachment",
  "composer.cancelReply": "Cancel reply",
  "upload.captionForFile": "Caption for {filename}",
  "upload.ask": "Ask",
  "upload.clear": "Clear upload staging",
  "upload.compressed": "Compressed",
  "upload.dialogTitle": "Upload attachments",
  "upload.original": "Original",
  "upload.preparing": "Preparing attachment…",
  "upload.fileTooLarge": "“{name}” is {size}. Each file may be at most {limit}.",
  "upload.tooManyFiles": "You can attach at most {count} files at once.",
  "upload.totalTooLarge": "Attachments may be at most {limit} in total.",
  "upload.preparationFailed": "Attachment preparation failed",
  "upload.preparationFailure.empty": "The attachment is empty",
  "upload.preparationFailure.unsupported": "The attachment format is not supported",
  "upload.preparationFailure.decode": "The image could not be decoded",
  "upload.preparationFailure.encode": "The image could not be encoded",
  "upload.preparationFailure.missingPreparedBytes": "The prepared attachment data is missing",
  "upload.retryPreparation": "Retry preparation",
  "upload.useOriginal": "Use original",
  "upload.previewAlt": "Prepared attachment preview",
  "upload.previewMode": "Preview size",
  "upload.previewFit": "Fit",
  "upload.previewActualSize": "100%",
  "upload.savings": "{percent}% smaller",
  "upload.sizeChoice": "Upload size",
  "upload.resizeChoice": "Resize",
  "upload.formatChoice": "Format",
  "upload.resizeOriginal": "Original",
  "upload.resizeHalf": "1/2",
  "upload.resizeQuarter": "1/4",
  "upload.resizeEighth": "1/8",
  "upload.formatKeep": "Keep",
  "upload.formatWebp": "WebP",
  "upload.formatJpeg": "JPEG",
  "upload.formatPng": "PNG",
  "upload.outputSummary": "Upload result",
  "upload.recompressing": "Recompressing…",
  "upload.outputReady": "Ready",
  "upload.sendAttachments": "Send attachments",
  "window.title": "Koushi",
  "navigation.failed": "Navigation failed. Please try again.",
  "navigation.failedDismiss": "Dismiss the navigation failure message",
  "navigation.opening": "Opening message…",
  "context.editMessage": "Edit",
  "context.addToFavourites": "Add to Favourites",
  "context.addToLowPriority": "Move to Low priority",
  "context.ignoreUser": "Ignore",
  "context.leaveSpace": "Leave Space…",
  "context.leaveRoom": "Leave room…",
  "context.leaveConversation": "Leave conversation…",
  "room.leaveConfirmTitle": "Leave {name}?",
  "room.leaveConfirmTitleDm": "Leave conversation with {name}?",
  "room.leaveConfirmCopy":
    "This removes {name} from your joined rooms. Messages already on the homeserver are not deleted. If the room is private you may need another invitation to return.",
  "room.leaveConfirmCopyDm":
    "This removes your conversation with {name} from your joined rooms. Messages already on the homeserver are not deleted. You may need a new invitation to return.",
  "room.leaveConfirmAction": "Leave room",
  "room.leaveConfirmActionDm": "Leave conversation",
  "space.leaveConfirmTitle": "Leave {name}?",
  "space.leaveConfirmCopy": "You can also leave rooms in this Space. Rooms you keep stay in your room list. Subspaces and rooms you have not joined are not affected.",
  "space.leaveConfirmCopyNoRooms": "You have not joined any rooms in {name}. Leaving removes the Space from your Space list.",
  "space.leaveRoomsChoice": "Rooms in this Space",
  "space.leaveSpaceOnly": "Leave only the Space",
  "space.leaveAllRooms": "Also leave all rooms ({count})",
  "space.leaveSelectedRooms": "Choose rooms to leave",
  "space.leaveRoomsList": "Rooms to leave",
  "space.leaveRoomInOtherSpace": "Also in another Space",
  "space.leaveConfirmAction": "Leave Space",
  "space.leaveConfirmActionWithRooms": "Leave Space and rooms ({count})",
  "context.openKeyboardSettings": "Keyboard shortcuts",
  "context.openRoomInfo": "Room info",
  "context.openSpaceInfo": "Space info",
  "context.openThread": "Reply in thread",
  "context.copySelectedText": "Copy selected text",
  "context.searchWebForSelectedText": "Search selected text on DuckDuckGo",
  "context.openUserInfo": "User info",
  "context.openUserSettings": "Account Settings",
  "context.redactMessage": "Redact",
  "context.removeFromFavourites": "Remove from Favourites",
  "context.removeFromLowPriority": "Remove from Low priority",
  "context.searchInRoom": "Search in room",
  "context.selectRoom": "Open",
  "context.switchAccount": "Switch account",
  "context.reportContent": "Report content",
  "context.reportRoom": "Report room",
  "context.reportUser": "Report user",
  "context.unignoreUser": "Unignore",
  "dialog.cancel": "Cancel",
  "dialog.cancelCreate": "Cancel create",
  "dialog.createRoomTitle": "Create room",
  "dialog.createSpaceTitle": "Create space",
  "dialog.encryptedRoom": "Encrypted room",
  "dialog.invitedOnlyRoomInSpace": "Invite-only room in {spaceName}: only explicitly invited people can join.",
  "dialog.inviteCandidates": "Invite candidates",
  "dialog.inviteHistory": "Earlier messages",
  "dialog.inviteHistoryChange": "Change in Room Info",
  "dialog.inviteHistoryEncryptedShared": "This room is encrypted, so some earlier messages may stay unreadable if their keys can't be shared.",
  "dialog.inviteHistoryInvited": "They can read messages from when they were invited.",
  "dialog.inviteHistoryJoined": "They can read messages from when they join.",
  "dialog.inviteHistoryShared": "They can read earlier messages in this room.",
  "dialog.inviteHistoryRecovery": "Recovery is incomplete; the invite can still proceed, but encrypted history sharing may be limited.",
  "dialog.inviteInvalidMatrixId": "Invalid Matrix ID",
  "dialog.invitePeopleTitle": "Invite people to {name}",
  "dialog.inviteScope": "Invite scope",
  "dialog.inviteSearch": "Name, alias, or Matrix ID",
  "dialog.inviteSearchHelp": "Search people already loaded from your DMs, rooms, and spaces, or enter a full Matrix ID. Select Invite next to a person to send an invitation to this space.",
  "dialog.inviteSearching": "Searching for people to invite…",
  "dialog.inviteSearchFailed": "Could not search for invite candidates. Please try again.",
  "dialog.invitePerson": "Invite {name}",
  "dialog.inviteNoResults": "No invite candidates found. Try another name or enter a full Matrix ID.",
  "dialog.inviteSelectedTargets": "Selected invite targets",
  "dialog.inviteAlreadyInSpace": "Already in the Space",
  "dialog.matrixUserId": "Matrix user ID",
  "dialog.newDmTitle": "New DM",
  "dialog.privateRoom": "Private room",
  "dialog.publicRoom": "Public room",
  "room.shareUrl": "Room URL",
  "room.shareLinkCopied": "Room link copied.",
  "room.shareLinkCopyFailed": "Could not copy the link. Select and copy the URL instead.",
  "dialog.roomAddress": "Room address",
  "dialog.roomAddressInUse": "The address {fullAddress} is already in use. Addresses are shared across all Spaces on {server}. You can keep the room name ‘{roomName}’; change only the room address, for example by adding a project name or number.",
  "dialog.roomAddressInUseUnnamed": "The address {fullAddress} is already in use. Addresses are shared across all Spaces on {server}. Change the room address, for example by adding a project name or number.",
  "dialog.roomAddressChecking": "Checking whether {address} is in use…",
  "dialog.roomAddressAvailable": "{address} was not in use when checked. This does not reserve it; the server confirms the address when you create the room.",
  "dialog.roomAddressTaken": "{address} is already in use on {server}. Keep the room name and change only the address.",
  "dialog.roomAddressCheckUnknown": "Couldn't check whether this address is in use. You can still create the room; the server confirms the address.",
  "dialog.roomAddressSuggestion": "Suggestion (not checked yet): {address}",
  "dialog.roomAddressUseSuggestion": "Use this address",
  "dialog.roomAddressScope": "The room name can repeat, but this address must be unique on {server}, across all Spaces. Starting it with the Space name makes a conflict less likely but does not reserve it.",
  "dialog.roomAddressAbout": "About room addresses ↗",
  "dialog.roomAddressHelp": "This address lets people find and share this room. Enter only the room-specific name, without # or a server name. Availability is confirmed when you create the room.",
  "dialog.roomAddressPreview": "Full address: {address}",
  "dialog.roomAddressEmpty": "Enter an address for this public room.",
  "dialog.roomAddressInvalid": "Use a room-specific name without spaces, # at the start, or a server suffix. Shorten it if needed.",
  "dialog.roomAddressPending": "Waiting for the address preview.",
  "dialog.roomAddressChange": "Change",
  "dialog.roomAddressChangeLabel": "Change room address",
  "dialog.roomAddressNameVsAddress": "The name is what people see in their room list. The address is the link that opens the room, for example in a message or on a web page.",
  "dialog.createWhoCanJoin": "Who can join",
  "dialog.createJoinSpaceMembers": "Members of {spaceName}",
  "dialog.createJoinInvite": "Only people you invite",
  "dialog.createJoinPublic": "Anyone",
  "dialog.createJoinPublicHint": "Anyone, including people outside your Spaces, can find this room in the public room directory and join it. A public room is not encrypted.",
  "dialog.createJoinKnock": "Ask to join",
  "dialog.createJoinKnockHint": "People can send a request to join. A room admin approves or declines each request.",
  "dialog.createJoinKnockRestricted": "{spaceName} members can join directly; others can ask to join",
  "dialog.createEarlierMessages": "Earlier messages",
  "dialog.createHistoryShared": "New members can read earlier messages",
  "dialog.createHistoryInvited": "New members read from when they were invited",
  "dialog.createHistoryWorldReadable": "Let people read without joining",
  "dialog.roomTopic": "Topic",
  "dialog.roomVisibility": "Room visibility",
  "dialog.sendInvite": "Send invite",
  "dialog.removeInviteTarget": "Remove invite target",
  "dialog.roomName": "Room name",
  "dialog.roomNameOptional": "Room name (optional)",
  "dialog.roomNameOptionalHelp": "Leave the name empty to show a name based on the room's address or members. You can set a name later.",
  "dialog.spaceName": "Space name",
  "dialog.startDm": "Start DM",
  "dialog.reportReasonLabel": "Reason",
  "dialog.reportReasonPlaceholder": "Why are you reporting this?",
  "dialog.reportReasonTitle": "Report",
  "dialog.submitCreateRoom": "Submit create room",
  "dialog.submitCreateSpace": "Submit create space",
  "diagnostics.collecting": "Collecting diagnostics…",
  "diagnostics.copied": "Diagnostics copied.",
  "diagnostics.copy": "Copy diagnostics",
  "diagnostics.copyFailed": "Could not copy diagnostics. Try again.",
  "diagnostics.copying": "Copying diagnostics…",
  "diagnostics.open": "Open diagnostics",
  "diagnostics.privacyNote": "Diagnostics contain no private data: no message text, room or member names, Matrix IDs, email addresses, or file paths. The report is long, so save it as a file and attach the file to your report.",
  "diagnostics.save": "Save to file…",
  "diagnostics.saveFailed": "Could not save diagnostics. Try again.",
  "diagnostics.saved": "Diagnostics saved.",
  "diagnostics.saving": "Saving diagnostics…",
  "diagnostics.title": "Diagnostics",
  "emoji.category.people": "Smileys & People",
  "emoji.category.nature": "Animals & Nature",
  "emoji.category.foods": "Food & Drink",
  "emoji.category.activity": "Activities",
  "emoji.category.places": "Travel & Places",
  "emoji.category.objects": "Objects",
  "emoji.category.symbols": "Symbols",
  "emoji.category.flags": "Flags",
  "emoji.noResults": "No emojis match your search",
  "files.empty": "No files",
  "files.error": "Could not load files",
  "files.filterKinds": "File kinds",
  "files.filterPlaceholder": "Filter by filename",
  "files.kind.audio": "Audio",
  "files.kind.file": "File",
  "files.kind.image": "Image",
  "files.kind.sticker": "Sticker",
  "files.kind.video": "Video",
  "files.loading": "Loading files…",
  "files.sort.filename": "Filename",
  "files.sort.newestFirst": "Newest first",
  "files.sort.oldestFirst": "Oldest first",
  "files.sort.sender": "Sender",
  "files.sortLabel": "Sort by",
  "files.title": "Files",
  "help.learnMore": "Learn more",
  "help.userTrust.deviceStateBody":
    "Device state describes whether the device is cross-signed by its owner. This is separate from whether you have verified that user.",
  "help.userTrust.deviceStateTitle": "Device state",
  "help.userTrust.effectiveTrustBody":
    "Effective trust is Koushi's send decision after combining user trust, device state, blocked devices, and identity-reset warnings.",
  "help.userTrust.effectiveTrustTitle": "Effective trust",
  "help.userTrust.explain": "Explain user trust",
  "help.userTrust.identityResetBody":
    "This user was verified before, but their current identity is different. Verify again, or forget the previous verification and treat them as unverified.",
  "help.userTrust.identityResetTitle": "Identity reset",
  "help.userTrust.title": "User trust model",
  "help.userTrust.unverifiedBody":
    "Unverified is the normal state for people you have not checked through another channel. Encrypted messages can still be sent.",
  "help.userTrust.unverifiedTitle": "Unverified",
  "help.userTrust.verifiedBody":
    "Verified means you checked this user's identity through QR, emoji, or SAS over another channel. Use it when stronger assurance matters.",
  "help.userTrust.verifiedTitle": "Verified",
  "directory.failureForbidden": "Forbidden",
  "directory.failureInvalid": "Invalid",
  "directory.failureNetwork": "Network",
  "directory.failureNotFound": "Not found",
  "directory.failureSdk": "SDK",
  "directory.failureTimeout": "Timeout",
  "directory.failureTooLarge": "Too large",
  "directory.guestCanJoin": "Guest access",
  "directory.join": "Join",
  "directory.joinFailed": "Join failed: {reason}",
  "directory.joining": "Joining",
  "directory.joinRoom": "Join {name}",
  "directory.memberCount": "{count} members",
  "directory.memberCountOne": "{count} member",
  "directory.noAlias": "No canonical alias",
  "directory.previewAlreadyJoined": "You are already in this room",
  "directory.previewCancel": "Cancel",
  "directory.previewFailed": "Could not load this room: {reason}",
  "directory.previewInviteOnly": "Invite only",
  "directory.previewLoading": "Loading room details",
  "directory.previewOpenRoom": "Open",
  "directory.previewRestricted": "Members of another room only",
  "directory.previewTitle": "Join this room?",
  "directory.previewUnknownJoinRule": "The server did not report who may join",
  "directory.noResults": "No public rooms found",
  "directory.results": "Public room results",
  "directory.search": "Search",
  "directory.joinSectionTitle": "Join a room or space",
  "directory.addressLabel": "Matrix address or link",
  "directory.addressPlaceholder": "#room:server or https://matrix.to/#/...",
  "directory.addressHelper": "Room aliases, room IDs, and matrix.to links are supported.",
  "directory.preview": "Preview",
  "directory.addressIsUser": "This is a user ID. Start a DM from New DM instead.",
  "directory.addressNotRecognized": "This does not look like a Matrix address or link.",
  "directory.searchSectionTitle": "Search public rooms and spaces",
  "directory.searchTermLabel": "Search term",
  "directory.searchServerHelper": "Searches only the public directory of the selected server.",
  "directory.roomBadge": "Room",
  "directory.searchFailed": "Search failed: {reason}",
  "directory.searching": "Searching",
  "directory.searchPlaceholder": "Room name, topic, or a room link",
  "directory.searchServer": "Search on server",
  "directory.searchServerPlaceholder": "Your server",
  "directory.spaceBadge": "Space",
  "directory.unnamedRoom": "Unnamed room",
  "directory.unnamedSpace": "Unnamed space",
  "directory.worldReadable": "World readable",
  "invite.accept": "Accept",
  "invite.acceptFailed": "Couldn't accept the invite. Try again.",
  "invite.decline": "Decline",
  "invite.declineFailed": "Couldn't decline the invite. Try again.",
  "invite.forbidden": "You don't have permission to join this room.",
  "invite.fromInviter": "From {inviter}",
  "invite.invalidInvite": "This room doesn't exist or the invite is invalid.",
  "invite.noPending": "No pending invites",
  "invite.noTopic": "No topic",
  "invite.pendingInvites": "Pending invites",
  "invite.preview": "Invite preview",
  "invite.summary": "Invite summary",
  "invite.tabs": "Invite views",
  "invite.topic": "Topic",
  "invite.unknownInviter": "Unknown inviter",
  "mediaGallery.close": "Close media viewer",
  "mediaGallery.encrypted": "Encrypted",
  "mediaGallery.empty": "No media in this room",
  "mediaGallery.loadingOlder": "Loading older media…",
  "mediaGallery.loadOlderFailed": "Couldn't load older media",
  "mediaGallery.retry": "Retry",
  "mediaGallery.next": "Next media",
  "mediaGallery.noPreview": "No preview",
  "mediaGallery.open": "Open media gallery",
  "mediaGallery.openItem": "Open {filename}",
  "mediaGallery.previous": "Previous media",
  "mediaGallery.position": "{index}/{total}",
  "mediaGallery.region": "Room media gallery",
  "mediaGallery.viewerTitle": "Media viewer",
  "mediaGallery.zoomIn": "Zoom in",
  "mediaGallery.zoomOut": "Zoom out",
  "panel.context": "Context panel",
  "panel.keyboard": "Keyboard",
  "panel.focusedContext": "Focused context",
  "panel.recovery": "Recovery",
  "panel.roomInfo": "Room info",
  "panel.search": "Search",
  "panel.spaceInfo": "Space info",
  "panel.thread": "Thread",
  "panel.userSettings": "Account Settings",
  "panel.people": "People",
  "panel.profile": "Profile",
  "people.membership": "Membership",
  "people.membershipJoined": "Joined",
  "people.membershipInvited": "Invited",
  "people.membershipKnocked": "Asked to join",
  "people.membershipUnknown": "Unknown",
  "people.knockRequests": "Join requests",
  "people.knockAccept": "Accept",
  "people.knockDecline": "Decline",
  "people.memberCount": "{count} members",
  "people.memberCountOne": "{count} member",
  "people.memberActions": "Member actions",
  "people.openProfile": "Open profile for {name}",
  "people.searchMembers": "Search room members",
  "people.noSearchResults": "No members match your search.",
  "people.you": "You",
  "people.sendMessage": "Send message",
  "people.setAlias": "Set alias",
  "people.unknownUser": "Unknown user",
  "people.security.title": "Security",
  "people.security.scope": "These details are about this person's keys. They don't show whether a conversation is encrypted.",
  "people.security.details": "Details",
  "people.security.detailsFor": "Details: {topic}",
  "people.security.retry": "Retry",
  "people.security.devicesLabel": "Their devices",
  "people.security.devicesChecking": "Checking…",
  "people.security.devicesUnavailable": "Status unavailable",
  "people.security.devicesAllConfirmed": "All confirmed by their owner",
  "people.security.devicesSomeUnconfirmed": "Some not yet confirmed",
  "people.security.devicesNone": "No devices found",
  "people.security.devicesNoIdentity": "Can't be confirmed yet",
  "people.security.devicesAllConfirmedExplain": "Every device Koushi retrieved for this person has been confirmed by them in their own app.",
  "people.security.devicesSomeUnconfirmedExplain": "Some of this person's devices have not been confirmed yet. If you are concerned, ask them to confirm their devices in their app.",
  "people.unverifiedDevices.badgeLabel": "{name} has devices they haven't confirmed",
  "people.unverifiedDevices.tooltipTitle": "Some devices aren't confirmed",
  "people.unverifiedDevices.tooltipBody": "{name} hasn't confirmed every device signed in to their account.",
  "people.unverifiedDevices.openUserInfo": "View in User info",
  "people.unverifiedDevices.sendAdvisory": "Let them know",
  "people.unverifiedDevices.advisoryLanguage": "Message language",
  "people.unverifiedDevices.advisoryPreview": "Message",
  "people.unverifiedDevices.createDmTitle": "Start a DM with {name}?",
  "people.unverifiedDevices.createDmBody": "You don't have a DM with {name} yet. Koushi will create one and add a draft you can edit before sending.",
  "people.unverifiedDevices.createDmConfirm": "Start DM",
  "people.unverifiedDevices.keptExistingDraft": "You already had a draft in this chat, so it was kept. The suggested message was not added.",
  "dm.unverifiedDeviceAdvisory": "Hi {name}, it looks like one or more devices signed in to your account haven't been verified yet.\n\nMatrix apps such as Element are starting to exclude unverified devices: they won't be able to send or read encrypted messages.\n\nYou can verify a device from one you've already verified, or with your recovery key. If you don't recognize a device, it's safer to sign it out.",
  "people.security.devicesNoneExplain": "No encryption devices were found for this person, so there is nothing to confirm.",
  "people.security.devicesNoIdentityExplain": "This person hasn't set up cross-signing, so they can't confirm their devices yet.",
  "people.security.devicesUnavailableExplain": "Koushi couldn't retrieve this person's devices. This is not a confirmation.",
  "people.security.devicesHowItWorks": "A person confirms a device by signing it with their own identity in their app. This is about whose keys these are; it doesn't change how messages are encrypted.",
  "people.security.devicesCount": "{confirmed} of {total} devices confirmed by their owner",
  "people.security.devicesInvalidCount": "Device signatures that don't match this person's current identity: {count}",
  "people.security.devicesDehydratedCount": "Offline recovery devices not counted: {count}",
  "people.security.deviceOrdinal": "Device {index}",
  "people.security.deviceOwnerSigned": "Confirmed by owner",
  "people.security.deviceNotOwnerSigned": "Not yet confirmed",
  "people.security.deviceSignatureInvalid": "Signature doesn't match",
  "people.security.deviceNoIdentity": "Can't be confirmed",
  "people.security.identityLabel": "Your verification",
  "people.security.identityVerified": "Verified by you",
  "people.security.identityNotVerified": "Not verified by you",
  "people.security.identityChanged": "Your verification no longer applies",
  "people.security.identityUnknown": "Unknown",
  "people.security.identityVerifiedExplain": "You verified that this account belongs to the person you know. This doesn't confirm devices they haven't confirmed themselves.",
  "people.security.identityNotVerifiedExplain": "You have not checked that this account belongs to the person you know. You can compare emoji with them in person or over another trusted channel. Verifying a person is optional.",
  "people.security.identityChangedExplain": "You verified this person before, but their identity or yours has been reset since then, so that verification no longer applies. Choose Verify again to compare emoji with them.",
  "people.security.identityUnknownExplain": "This person hasn't set up cross-signing, so there is no identity to verify yet.",
  "people.security.verifyUser": "Verify user",
  "people.security.verifyAgain": "Verify again",
  "people.security.verifyConfirmTitle": "Verify this person",
  "people.security.verifyChatExistingEncrypted": "Koushi sends the verification request in your encrypted direct chat with this person. If they have left that chat, Koushi invites them back and waits up to a minute for them to rejoin before sending the request.",
  "people.security.verifyChatExistingUnencrypted": "Koushi sends the verification request in your existing direct chat with this person. If they have left that chat, Koushi invites them back and waits up to a minute for them to rejoin before sending the request. That chat is not encrypted; the emoji comparison does not depend on it.",
  "people.security.verifyChatNew": "You don't have a direct chat with this person yet. Koushi creates a new encrypted direct chat with them and waits up to a minute for them to join before sending the request.",
  "people.security.verifyHow": "They accept the request in their app. Then you both compare emoji, in person or over another trusted channel. Verifying them doesn't confirm devices they haven't confirmed themselves.",
  "people.security.verifySend": "Send request",
  "people.security.verifyRequiresCrossSigning": "To verify other people, this session needs your own cross-signing keys. Verify this session or set up cross-signing in Account Settings → Encryption first.",
  "people.security.verifyBusy": "Another verification is in progress. You can verify this person after it finishes.",
  "people.security.verifyWaiting": "Waiting for them to accept the request in their app…",
  "people.security.verifyIncoming": "This person asked to verify you.",
  "people.security.verifyAccept": "Accept",
  "people.security.verifyStarting": "Starting emoji comparison…",
  "people.security.verifyCompare": "Compare these emoji with the ones on their screen. Do they match, in the same order?",
  "people.security.verifyEmojiList": "Emoji to compare",
  "people.security.verifyMatch": "They match",
  "people.security.verifyNoMatch": "They don't match",
  "people.security.verifyConfirming": "Waiting for them to confirm…",
  "people.security.verifyDone": "Verification complete.",
  "people.security.verifyFailedCancelled": "Verification was cancelled. Nothing was verified.",
  "people.security.verifyFailedMismatch": "The emoji didn't match. Nothing was verified.",
  "people.security.verifyFailedTimeout": "Verification timed out. Nothing was verified.",
  "people.security.verifyFailedOther": "Verification didn't complete. Nothing was verified.",
  "room.avatarUrl": "Room avatar URL",
  "room.avatar": "Avatar",
  "room.editAvatar": "Edit avatar",
  "room.ban": "Ban",
  "room.banMember": "Ban {name}",
  "room.copyShareLink": "Copy room link",
  "room.members": "Members",
  "room.directMessage": "Direct message",
  "room.accessAndHistory": "Access and history",
  "room.accessAndHistoryHint": "Join rules decide who may enter; history visibility decides what they can see. These settings are independent.",
  "room.accessChooseLabel": "Choose who can join",
  "room.accessChooseHistory": "Choose who can read history",
  "room.accessDetailsLabel": "What this means",
  "room.accessDetailsConfirmed": "These details describe the saved values.",
  "room.accessDetailsUnsaved": "These details describe unsaved changes.",
  "room.accessChoiceSpaceMembers": "Members of a Space",
  "room.accessChoiceSpaceMembersPinned": "Members of {space}",
  "room.accessChoicePublicSummary": "Anyone with the address can join.",
  "room.accessChoiceInviteSummary": "Only invited people can join.",
  "room.accessChoiceKnockSummary": "People can ask to join; a member must approve.",
  "room.accessChoiceSpaceMembersSummary": "Members of a Space you choose can join.",
  "room.accessChoiceConditionsSummary": "This room uses join conditions this app cannot edit as one rule.",
  "room.accessAllowTargets": "Spaces whose members can join",
  "room.accessAllowTargetsHint": "Choose the Spaces whose members may join. The attachment Space is independent.",
  "room.accessNoJoinedSpaces": "You are not in any Space yet.",
  "room.accessUnavailableUnsupported": "This room's current conditions include content this app does not model, so it cannot rewrite them safely.",
  "room.accessUnavailableNotInspected": "This room's current conditions could not be verified.",
  "room.accessUnavailableNotSettable": "This rule cannot be set from this app.",
  "room.accessRejectionPublicWithRestrictedAccess": "A public room cannot also be limited to members of a Space.",
  "room.accessRejectionExplicitPolicyWithInvitedOnly": "Turn off invite-only before choosing an explicit access rule.",
  "room.accessRejectionEmptyAccessTargets": "Choose at least one Space for this rule.",
  "room.accessRejectionPublicWithInvitedOnly": "A public room cannot be invite-only.",
  "room.accessRoomVersionPinned": "This rule creates the room with room version 9.",
  "room.accessOutcomeJoinNotVerified": "Join rule not verified",
  "room.accessOutcomeJoinPublic": "Anyone can join",
  "room.accessOutcomeJoinInvite": "Invite only",
  "room.accessOutcomeJoinPrivate": "Private",
  "room.accessOutcomeJoinKnock": "Anyone can request to join",
  "room.accessOutcomeJoinUnknown": "Join rule not recognised",
  "room.accessOutcomeJoinSpaceMembers": "Members of {space} can join",
  "room.accessOutcomeJoinMembershipRoute": "Members of the listed rooms or Spaces can join",
  "room.accessOutcomeJoinNoRoute": "No join route is defined",
  "room.accessOutcomeJoinConditionsUnverifiedContent": "Join conditions include content this app cannot verify",
  "room.accessOutcomeJoinUnsupportedContent": "Join conditions use content this app does not support",
  "room.accessOutcomeJoinCanRequest": "You can request to join",
  "room.accessOutcomeHistoryWorldReadable": "Anyone can read history, including before they joined",
  "room.accessOutcomeHistoryShared": "Members can read all history, including before they joined",
  "room.accessOutcomeHistoryInvited": "Members can read history from the point they were invited",
  "room.accessOutcomeHistoryJoined": "Members can read history from the point they joined",
  "room.accessOutcomeEncrypted": "Encrypted",
  "room.accessOutcomeNotEncrypted": "Not encrypted",
  "room.accessOutcomeDirectoryPublic": "Listed in the public directory",
  "room.accessOutcomeDirectoryPrivate": "Not listed in the directory",
  "room.accessOutcomeDirectoryUnavailable": "Directory listing unavailable",
  "room.accessOutcomeDirectoryFailed": "Could not check the directory listing",
  "room.accessOutcomeDirectoryLoading": "Checking the directory listing",
  "room.accessOutcomeDirectoryWillBePublic": "Will be listed in the public directory",
  "room.accessOutcomeDirectoryWillBePrivate": "Will not be listed in the directory",
  "room.dmList": "DM list",
  "room.editRoles": "Edit roles",
  "room.editSettings": "Edit settings",
  "room.exactVerifiedResults": "Exact verified results",
  "room.files": "Files",
  "room.globalDmList": "Global DM list",
  "room.historyInvited": "Since invite",
  "room.historyJoined": "Since join",
  "room.historyShared": "Shared history",
  "room.historyVisibility": "History visibility",
  "room.changeHistoryVisibility": "Change history visibility",
  "room.historyInvitedDescription": "People can see messages sent after they are invited.",
  "room.historyJoinedDescription": "People can see messages sent after they join.",
  "room.historySharedDescription": "People can see the room history that is shared with members.",
  "room.historySharedEncryptedHint": "Past room keys may be shared with an invitee automatically so they can read the shared history. The share needs verification on both sides and may be skipped, leaving some or all earlier messages unreadable.",
  "room.historyNonRetroactive": "Changing this does not rewrite the past or revoke events and keys already shared.",
  "room.historyRecoveryRequired": "Device recovery is incomplete. Inviting can continue, but encrypted history sharing may be limited.",
  "room.historyWorldReadableDescription": "Anyone who can discover the room may read its history, including people who are not members.",
  "room.historyWorldReadableWarning": "Advanced setting: non-members may read the room history.",
  "room.historyWorldReadable": "World readable",
  "room.invitePeople": "Invite people",
  "room.joinRule": "Join rule",
  "room.changeJoinRule": "Change join rule",
  "room.joinRuleInvite": "Invite only",
  "room.joinRuleKnock": "Knock",
  "room.joinRulePrivate": "Private",
  "room.joinRulePublic": "Public",
  "room.joinRuleRestricted": "Restricted",
  "room.joinRuleKnockRestricted": "Knock or restricted",
  "room.joinRuleUnknown": "Unrecognised rule",
  "room.kick": "Kick",
  "room.kickMember": "Kick {name}",
  "room.details": "Details",
  "room.messageMember": "Message {name}",
  "room.startDirectMessageConfirmTitle": "Start a direct message?",
  "room.startDirectMessageConfirmBody": "No chat with {name} ({userId}) exists yet. Starting one creates a new room and sends {name} an invite.",
  "room.startDirectMessageConfirmAction": "Start chat",
  "room.memberRole": "Member role",
  "room.memberRoleFor": "Member role for {name}",
  "room.aliasDialogTitle": "Alias for {name}",
  "room.aliasInput": "Alias",
  "room.clearAlias": "Clear alias",
  "room.clearAliasForMember": "Clear alias for {name}",
  "room.editAlias": "Edit alias",
  "room.editAliasForMember": "Edit alias for {name}",
  "room.memberOriginalName": "Original: {name}",
  "room.setAlias": "Set alias",
  "room.setAliasForMember": "Set alias for {name}",
  "room.noAvatar": "No avatar",
  "room.noMembers": "No members loaded",
  "room.noTopic": "No topic",
  "room.noRoomSelected": "No room selected",
  "room.namePlaceholderEmpty": "Empty room",
  "room.namePlaceholderEmptyWas": "Empty room (was {previousNames})",
  "room.noSpaces": "No Spaces",
  "room.notifications": "Notifications",
  "room.notifyModeAll": "All messages",
  "room.notifyModeMentions": "Mentions only",
  "room.notifyModeMute": "Mute",
  "room.operationFailed": "Operation failed",
  "room.settingForbidden": "You no longer have permission to change this setting.",
  "room.settingUnsupportedPolicyCondition": "This room's current conditions include content this app does not model, so it cannot rewrite them safely.",
  "room.settingPolicyNotVerified": "This room's current conditions could not be verified, so the change was not attempted.",
  "room.settingNoPermission": "Your role in this room cannot change this setting.",
  "room.people": "People",
  "room.roleAdministrator": "Administrator",
  "room.roleCreator": "Creator",
  "room.roleModerator": "Moderator",
  "room.rolePermissions": "Role permissions",
  "room.roleUser": "User",
  "room.roomInfo": "Room info",
  "room.roomScoped": "Room scoped",
  "room.roomSettings": "Room settings",
  "room.encryptionDebugging": "Encryption debugging",
  "room.forceEncryptionKeyRotation": "Force encryption key rotation",
  "room.forceEncryptionKeyRotationHint": "Discard the current outbound key. The next message uses the normal SDK path to create and share a fresh session.",
  "room.forceEncryptionKeyRotationConfirm": "Discard the current outbound key? This does not send or re-share a key by itself.",
  "room.confirmRotation": "Confirm rotation",
  "room.rotationDiscardCompleted": "Current outbound key discarded. The next message will rotate normally.",
  "room.rotationDiscardFailed": "Could not discard the current outbound key.",
  "room.repair": "Repair",
  "room.repairTimeline": "Repair room timeline",
  "room.repairTimelineHint": "Detect and repair missing timeline ranges without deleting existing messages.",
  "room.status": "Room status",
  "room.statusEncrypted": "Encrypted",
  "room.statusNotEncrypted": "Not encrypted",
  "room.encryptedDescription":
    "End-to-end encryption is on for this conversation. Decryption keys are required to read encrypted messages.",
  "room.notEncryptedDescription":
    "End-to-end encryption is not on for this conversation.",
  "room.statusHistoryLimited": "New members do not see history",
  "room.statusHistoryShared": "New members see history",
  "room.statusHistoryWorldReadable": "Anyone can see history",
  "room.statusHistoryLimitedDescription":
    "New members cannot read message history from before they joined.",
  "room.statusHistorySharedDescription":
    "New members can read message history from before they joined. Decryption keys are required to read encrypted messages.",
  "room.statusHistoryWorldReadableDescription":
    "Anyone who can reach this room can read its history, including people who are not members.",
  "room.statusShowSetting": "{status}: show setting",
  "room.saveAccess": "Save access",
  "room.saveHistoryVisibility": "Save history visibility",
  "room.saveJoinRule": "Save join rule",
  "room.saveAvatar": "Save avatar",
  "room.saveName": "Save room name",
  "room.saveTopic": "Save topic",
  "room.searchIndex": "Search index",
  "room.settingsLoading": "Room settings loading",
  "room.spaces": "Spaces",
  "room.subscribed": "Subscribed",
  "room.summary": "Room summary",
  "room.tabs": "Room tabs",
  "room.rightPanelToggle": "Toggle right panel",
  "room.returnToInvite": "Return to invite",
  "room.timeline": "Timeline",
  "room.topic": "Room topic",
  "room.topicLabel": "Topic",
  "room.editTopic": "Edit topic",
  "room.type": "Type",
  "room.unban": "Unban",
  "room.unbanMember": "Unban {name}",
  "room.unread": "Unread",
  "room.unreadCount": "{count} unread",
  "room.unreadBreakdown": "Room messages {main} · thread replies {threads}",
  "room.mutedUnreadBreakdown": "Muted, excluded from totals · room messages {main} · thread replies {threads}",
  "room.lowPriorityUnreadBreakdown": "Low priority, excluded from totals · room messages {main} · thread replies {threads}",
  "room.lowPriorityMutedUnreadBreakdown": "Low priority and muted, excluded from totals · room messages {main} · thread replies {threads}",
  "roomList.category": "Room list category",
  "roomList.categoryDms": "DMs",
  "roomList.categoryRooms": "Rooms",
  "roomList.categorySummary": "{category}, {unread} unread, {total} total",
  "roomList.categorySummaryWithHighlights":
    "{category}, {unread} unread, {total} total, {highlights} mentions",
  "roomList.filterRooms": "Rooms",
  "roomList.filterUnread": "Unread",
  "roomList.filterPeople": "Direct Messages",
  "roomList.filterFavourites": "Favourites",
  "roomList.filterInvites": "Invites",
  "roomList.filterDmsPlaceholder": "Filter direct messages",
  "roomList.filterRoomsPlaceholder": "Filter rooms",
  "roomList.filterConversationsPlaceholder": "Filter conversations",
  "roomList.clearFilter": "Clear room list filter",
  "roomList.noMatchingDms": "No matching direct messages",
  "roomList.noMatchingRooms": "No matching rooms",
  "roomList.noMatchingConversations": "No matching conversations",
  "roomList.sort": "Room list sort",
  "roomList.sortLabel": "Sort",
  "roomList.sortRecent": "Recent",
  "roomList.sortName": "Name",
  "roomList.sectionOptions": "Options for {section}",
  "roomList.showMore": "Show {count} more",
  "roomList.showMoreInSection": "Show {count} more in {section}",
  "roomList.showFewer": "Show fewer",
  "roomList.showFewerInSection": "Show fewer in {section}",
  "spaceAddRooms.action": "Add existing room",
  "spaceAddRooms.title": "Add existing rooms to {spaceName}",
  "spaceAddRooms.scope": "Rooms you have joined are listed. Adding a room lists it in this space for its members; it does not change who can join the room. You need permission to manage this space's rooms.",
  "spaceAddRooms.search": "Search rooms",
  "spaceAddRooms.listLabel": "Rooms you can add",
  "spaceAddRooms.empty": "You have no joined rooms to add.",
  "spaceAddRooms.noMatches": "No rooms match your search.",
  "spaceAddRooms.addAccessible": "Add {roomName} to {spaceName}",
  "spaceAddRooms.adding": "Adding…",
  "spaceAddRooms.added": "Added",
  "spaceAddRooms.retry": "Retry",
  "spaceAddRooms.retryAccessible": "Retry adding {roomName}",
  "spaceAddRooms.failed": "Couldn't add this room ({reason}). Try again.",
  "spaceAddRooms.failedForbidden": "You don't have permission to add rooms to this space.",
  "spaceAddRooms.createdLinkFailedTitle": "Room created",
  "spaceAddRooms.createdLinkFailed": "“{roomName}” was created, but it couldn't be added to {spaceName} ({reason}). You can add it again from Add existing room.",
  "spaceAddRooms.createdLinkFailedForbidden": "“{roomName}” was created, but you don't have permission to add rooms to {spaceName}.",
  "spaceAddRooms.createdLinkFailedUnnamed": "The new room was created, but it couldn't be added to {spaceName} ({reason}). You can add it again from Add existing room.",
  "spaceAddRooms.createdLinkFailedForbiddenUnnamed": "The new room was created, but you don't have permission to add rooms to {spaceName}.",
  "roomList.sectionUnreadAccessible": "{section} unread: {count}",
  "roomList.loading": "Loading rooms…",
  "roomList.failed": "Rooms could not be loaded",
  "roomList.provisionalCached": "Showing saved conversations. Rooms and messages may be missing or out of date, and unread counts are the last values saved on this device.",
  "room.markAsRead": "Mark room timeline as read",
  "room.markAllAsRead": "Mark all as read",
  "room.markAsUnread": "Mark as unread",
  "room.manuallyMarkedUnread": "Manually marked unread",
  "search.indexingPending": "Indexing message history. More matches may appear shortly.",
  "search.noExactMatches": "No exact matches",
  "search.matchAttachmentFileName": "attachment filename",
  "search.matchMessage": "message",
  "search.resultCountMany": "{count} results for \"{query}\"",
  "search.resultCountOne": "1 result for \"{query}\"",
  "search.failed": "Message search failed",
  "search.searching": "Searching...",
  "search.searchingFor": "Searching for \"{query}\"",
  "search.tooShort": "Search term is too short",
  "search.scopeAll": "All",
  "search.scopeRoom": "Room/DM",
  "search.scopeSpace": "Space",
  "sessionStatus.authentication": "Authentication",
  "sessionStatus.authOauth": "OAuth",
  "sessionStatus.authPassword": "Password",
  "sessionStatus.authSso": "SSO",
  "sessionStatus.authToken": "Access token",
  "sessionStatus.backupDisabled": "Disabled",
  "sessionStatus.backupReady": "Ready",
  "sessionStatus.backupNotReady": "Not ready",
  "sessionStatus.checking": "Checking",
  "sessionStatus.connectionUnavailable": "Connection unavailable",
  "sessionStatus.copyDeviceId": "Copy Device ID",
  "sessionStatus.crossSigned": "Cross-signed",
  "sessionStatus.deviceName": "Device name",
  "sessionStatus.failed": "Check failed",
  "sessionStatus.failureSdk": "Session check failed",
  "sessionStatus.failureTimedOut": "Could not check this session before the connection timed out",
  "sessionStatus.failureUnavailable": "Session status is unavailable",
  "sessionStatus.failureConnectivityUnavailable": "Could not check this session while the connection was unavailable",
  "sessionStatus.failureAuthentication": "Sign-in is required to check this session",
  "sessionStatus.failureNetwork": "Could not check this session because of a network problem",
  "sessionStatus.failureServer": "The server could not complete the session check",
  "sessionStatus.identity": "Own identity",
  "sessionStatus.identityMissing": "Identity missing",
  "sessionStatus.identityUnverified": "Identity unverified",
  "sessionStatus.identityVerified": "Identity verified",
  "sessionStatus.keyBackup": "Key backup",
  "sessionStatus.lastChecked": "Last checked",
  "sessionStatus.notChecked": "Not checked",
  "sessionStatus.notCrossSigned": "Not cross-signed",
  "sessionStatus.ownerCrossSigning": "Owner cross-signing",
  "sessionStatus.recheck": "Recheck",
  "sessionStatus.retry": "Retry",
  "sessionStatus.runtimeAlertSecureBackup": "Secure Backup unavailable",
  "sessionStatus.runtimeWarnings": "Runtime warnings",
  "sessionStatus.sync": "Sync",
  "sessionStatus.syncError": "Error",
  "sessionStatus.syncRunning": "Running",
  "sessionStatus.syncStarting": "Starting",
  "sessionStatus.syncStopped": "Stopped",
  "sessionStatus.title": "Current session",
  "sessionStatus.unavailable": "Unavailable",
  "sessionStatus.unverified": "Unverified",
  "sessionStatus.unknown": "Unknown",
  "sessionStatus.verification": "Verification",
  "sessionStatus.verified": "Verified",
  "settings.accounts": "Accounts",
  "settings.appearance": "Appearance",
  "settings.language": "Language",
  "settings.languageEnglish": "English",
  "settings.languageJapanese": "日本語",
  "settings.languageSimplifiedChinese": "简体中文",
  "settings.languageTraditionalChinese": "繁體中文",
  "settings.languageKorean": "한국어",
  "settings.accountSwitcher": "Account switcher",
  "settings.current": "Current",
  "settings.checkLocalEncryption": "Check local encryption",
  "settings.credentialStore": "Credential store",
  "settings.credentialStoreLinux": "Secret Service",
  "settings.credentialStoreMacos": "macOS Keychain",
  "settings.credentialStoreWindows": "Windows Credential Manager",
  "settings.device": "Device",
  "settings.emojiFont": "Emoji font",
  "settings.emojiPickerSize": "Emoji picker size",
  "settings.emojiPickerSizeDefault": "Default",
  "settings.emojiPickerSizeReset": "Reset to default",
  "settings.quickReactions": "Quick reactions",
  "settings.quickReactionsDescription": "Reactions shown when clicking React on a message. Defaults to your frequently used emoji until customized.",
  "settings.quickReactionsStatusDefault": "Using frequently used emoji",
  "settings.quickReactionsStatusCustom": "Custom list",
  "settings.quickReactionsReset": "Reset to default",
  "settings.quickReactionsEmpty": "No quick reactions — only the full picker button will appear.",
  "settings.quickReactionsAddInput": "Add quick reaction",
  "settings.quickReactionsPlaceholder": "Emoji or custom text (e.g. LGTM)",
  "settings.quickReactionsAdd": "Add",
  "settings.quickReactionsPickEmoji": "Pick emoji",
  "settings.quickReactionsMoveUp": "Move {reaction} up",
  "settings.quickReactionsMoveDown": "Move {reaction} down",
  "settings.quickReactionsRemove": "Remove {reaction}",
  "settings.quickReactionsDuplicate": "Already in the quick-reaction list.",
  "settings.quickReactionsLimitReached": "Up to {max} quick reactions are allowed.",
  "settings.quickReactionsSaveFailed": "Could not save quick reactions.",
  "settings.fontInter": "Inter",
  "settings.fontSystem": "System",
  "settings.general": "General",
  "settings.homeserver": "Homeserver",
  "settings.keyboard": "Keyboard",
  "settings.keyboardDescription": "Shortcuts compatible with common Matrix desktop clients for implemented actions.",
  "settings.timeline": "Timeline",
  "settings.display": "Display",
  "settings.displayDensity": "Display density",
  "settings.densityCompact": "Compact",
  "settings.densityDefault": "Default",
  "settings.densityComfortable": "Comfortable",
  "settings.codeBlockWrap": "Wrap long lines in code blocks",
  "settings.hideRedacted": "Hide deleted messages",
  "settings.showRoomAndMemberChanges": "Show room and member changes",
  "settings.showRoomAndMemberChangesDescription":
    "Profile and membership notices, such as a name change or someone joining. Encryption, room upgrades, bans, kicks (including a kick that bans), unbans and membership updates that change no membership always stay visible.",
  "settings.closeToTray": "Close button minimises to tray",
  "settings.closeToTrayDescription":
    "Keep Koushi running in the tray when the window is closed. Quit from the tray menu to exit.",
  "settings.clearWebKitMemoryCache": "Clear WebKit memory cache every 15 minutes",
  "settings.clearWebKitMemoryCacheDescription":
    "Clears WebKit's in-memory website cache every 15 minutes while Koushi is running. Keeps cookies, disk caches, website storage, sign-in sessions, and Matrix media.",
  "settings.roomHistory": "Recently opened rooms kept in memory",
  "settings.roomHistoryDescription":
    "Keep history for up to this many recently opened rooms so they reopen faster. Older rooms load from the local database. This setting applies across accounts.",
  "settings.roomHistoryInputLabel": "Rooms kept in memory",
  "settings.roomHistoryUnit": "rooms",
  "settings.roomHistoryEffective": "Effective room limit: {count}",
  "settings.roomHistoryDefault": "Default: {count} rooms",
  "settings.roomHistoryRange": "Enter a whole number from {min} to {max}.",
  "settings.roomHistoryZeroNote":
    "At 0, inactive room history is not kept in memory; the room you are viewing stays usable.",
  "settings.roomHistoryEffectsNote":
    "This setting does not delete saved messages, limit room membership or silence notifications.",
  "settings.roomHistorySaveFailed":
    "Could not save this limit. The effective limit is unchanged.",
  "settings.roomHistoryRetry": "Retry",
  "settings.autoUpdate": "Automatically check for updates",
  "settings.autoUpdateDescription":
    "Notify you when a newer Koushi release is available.",
  "settings.includePrereleases": "Include pre-release versions",
  "settings.includePrereleasesDescription":
    "Also check releases whose SemVer contains a pre-release identifier such as -beta.1 or -rc.1.",
  "settings.updateIdle": "Check for a new version of Koushi.",
  "settings.updateTitle": "Software update",
  "settings.updateUnsupported": "In-app updates are unavailable in this build.",
  "settings.updatePackageManaged": "Updates for this installation are provided by your package manager.",
  "settings.updateCommandFailed": "The update action could not be completed. Please try again.",
  "settings.updateCheck": "Check for updates",
  "settings.updateUpToDate": "Koushi is up to date (v{version}).",
  "settings.updateChecking": "Checking for updates…",
  "settings.updateAvailable": "Koushi {version} is available.",
  "settings.updateAvailableManual": "Koushi {version} is available. Download it from the Release page.",
  "settings.updateReleasePage": "Open Release page",
  "settings.updateAvailableTitle": "Update available",
  "settings.updateAvailableConfirm": "Download and install Koushi {version}?",
  "settings.updateDownload": "Download update",
  "settings.updateIgnore": "Ignore this version",
  "settings.categoryAssistants": "AI assistants",
  "settings.assistantsEnable": "Let AI assistants connect",
  "settings.assistantsEnableDescription": "Assistants on this computer, such as Claude Code or Codex, can ask for access. Koushi asks you before each account and each permission.",
  "settings.assistantsKeys": "Assistants talk to this running app, so they never hold your encryption keys. Nothing works while Koushi is closed.",
  "settings.agentAccounts": "Agent accounts",
  "settings.agentAccountsDescription": "An agent account raises no notifications and adds nothing to the badge count. Its messages and unread counts stay readable. The mark is kept for the account's user ID, so it is still there after you sign the account out and in again.",
  "settings.agentAccountSwitch": "{account} is an agent account",
  "settings.agentAccountHideTab": "Hide the tab of {account}",
  "settings.agentAccountHideTabDescription": "The tab stays visible while it is selected and in account settings. A tab that needs you (verification, an error) is never hidden.",
  "settings.agentAccountOpenSettings": "Open settings for {account}",
  "settings.agentAccountNotSignedIn": "(not signed in)",
  "settings.agentAccountForget": "Remove the agent mark for {user}",
  "settings.allowedSenders": "Who an agent answers",
  "settings.allowedSendersGuarantee": "This list keeps mentions from other senders out of wait_for_mentions. It does not stop those senders' messages from being readable by an assistant that has read access to the room.",
  "settings.allowedSendersDefault": "Your signed-in accounts are included by default, and so is any account you sign in later. Remove one to stop answering it, or add other users.",
  "settings.allowedSendersImplicit": "Signed-in account, included by default",
  "settings.allowedSendersExcluded": "Excluded",
  "settings.allowedSendersAdded": "Added by you",
  "settings.allowedSendersExclude": "Exclude {user}",
  "settings.allowedSendersRestore": "Include {user} again",
  "settings.allowedSendersRemove": "Remove {user}",
  "settings.allowedSendersAddLabel": "Add a sender",
  "settings.allowedSendersAdd": "Add sender",
  "settings.allowedSendersInvalid": "Enter a Matrix user ID such as @name:example.org.",
  "settings.assistantsBridgeFailed": "Koushi could not start the assistant connection. Restart Koushi to try again.",
  "settings.assistantsStoreUnreadable": "Koushi cannot read its assistant permissions file (connections.json), so no assistant has access. Fix or remove the file to approve assistants again.",
  "settings.assistantsStoreWriteFailed": "Koushi could not save the last change to assistant permissions.",
  "settings.assistantsConnected": "Connected assistants",
  "settings.assistantsNone": "No assistant has asked for access yet.",
  "settings.assistantsSelfDeclared": "Name the assistant gave itself",
  "settings.assistantsLastUsed": "Last used {time}",
  "settings.assistantsVersion": "Version {version}",
  "settings.assistantsAccount": "Account",
  "settings.assistantsRead": "Read",
  "settings.assistantsSend": "Send",
  "settings.assistantsAttachments": "Attachments",
  "settings.assistantsMessageActions": "Change messages",
  "settings.assistantsDraft": "Write drafts",
  "settings.assistantsDenied": "Denied",
  "settings.assistantsPermissionLabel": "{permission} for {account}",
  "settings.assistantsNotRequested": "Not requested yet. Koushi will ask when {client} first uses this account.",
  "settings.assistantsUnknownAccount": "Account not open in Koushi",
  "settings.assistantsRemove": "Remove access",
  "settings.assistantsRemoveLabel": "Remove access for {client}",
  "settings.assistantsConnect": "Connect an assistant",
  "settings.assistantsClients": "Assistant",
  "settings.assistantsClientOther": "Other",
  "settings.assistantsConnectCommand": "Run this in a terminal, then ask the assistant something. Koushi will ask you to approve it.",
  "settings.assistantsConnectYaml": "Add this entry to {file}, then ask the assistant something. Koushi will ask you to approve it.",
  "settings.assistantsConnectJson": "Add this to the assistant's MCP configuration, then ask it something. Koushi will ask you to approve it.",
  "settings.assistantsCopy": "Copy",
  "settings.assistantsCopied": "Copied",
  "settings.assistantsCopyFailed": "Could not copy",
  "settings.assistantsLauncherMissing": "This build of Koushi does not include the koushi-mcp launcher. The user guide explains how to build it.",
  "settings.assistantsLauncherTranslocated": "Move Koushi to the Applications folder and open it again. Assistants cannot use a launcher on a disk image or a temporary copy.",
  "settings.assistantsLauncherEphemeral": "Koushi could not copy its launcher to a permanent location, so assistants cannot use it. Check free disk space and restart Koushi.",
  "mcp.approveReadTitle": "Allow {client} to read your messages?",
  "mcp.approveSendTitle": "Allow {client} to send messages?",
  "mcp.approveAttachmentsTitle": "Allow {client} to send and download attachments?",
  "mcp.approveMessageActionsTitle": "Allow {client} to change your messages?",
  "mcp.approveDraftTitle": "Allow {client} to write drafts?",
  "mcp.requestedBy": "Requested by a program on this computer",
  "mcp.wantsRead": "wants to read {account}",
  "mcp.wantsSend": "wants to send as {account}",
  "mcp.wantsAttachments": "wants to send and download attachments in {account}",
  "mcp.wantsMessageActions": "wants to react to, edit, and delete your messages in {account}",
  "mcp.wantsDraft": "wants to put message drafts in your composers in {account}",
  "mcp.readCan": "If you allow, {client} can:",
  "mcp.readCanRooms": "List the rooms in {account}, with unread counts",
  "mcp.readCanMessages": "Read recent messages, including encrypted rooms",
  "mcp.readCanSearch": "Search your message history in {account}",
  "mcp.readCannot": "It cannot send messages or download attachments. Koushi will ask again if it tries. Other accounts stay hidden.",
  "mcp.messageActionsCan": "If you allow, {client} can:",
  "mcp.messageActionsCanReact": "Add and remove its own reactions on any message it can see",
  "mcp.messageActionsCanEdit": "Edit the text of messages you sent, keeping any image or file",
  "mcp.messageActionsCanDelete": "Delete messages you sent",
  "mcp.messageActionsCannot": "It cannot change anyone else's message, read message contents with this permission, or send new messages. Whatever it does looks like your own action in {account}. You can turn this off in App Settings → AI assistants.",
  "mcp.sendPreviewHeading": "The message it is waiting to send:",
  "mcp.sendPreviewHeadingRoom": "The message it is waiting to send, in {room}:",
  "mcp.sendNoLongerWaiting": "The assistant stopped waiting, so that message will not be sent. Your answer still applies to its future messages.",
  "mcp.sendExplain": "If you allow, {client} can send messages, replies, and thread replies from {account} without asking again. They look like messages you wrote. You can turn this off in App Settings → AI assistants.",
  "mcp.draftPreviewHeading": "The draft it is waiting to add:",
  "mcp.draftPreviewHeadingRoom": "The draft it is waiting to add, in {room}:",
  "mcp.draftNoLongerWaiting": "The assistant stopped waiting, so that draft will not be added. Your answer still applies to its future drafts.",
  "mcp.draftExplain": "If you allow, {client} can put drafts into composers in {account} without asking again. It cannot send them: you review, edit, and send each one yourself. It never replaces text you are writing. You can turn this off in App Settings → AI assistants.",
  "mcp.attachmentsExplain": "If you allow, {client} can send files from this computer as attachments from {account}, and download attachments from {account} into Koushi's media cache, without asking again.",
  "mcp.attachmentsRoom": "Requested for a file in {room}.",
  "mcp.selfDeclared": "“{client}” is the name the assistant gave itself. Allow it only if you just set up or asked that assistant.",
  "mcp.deny": "Deny",
  "mcp.allowRead": "Allow reading {account}",
  "mcp.allowSend": "Allow sending from {account}",
  "mcp.allowAttachments": "Allow attachments for {account}",
  "mcp.allowMessageActions": "Allow changing messages in {account}",
  "mcp.allowDraft": "Allow drafts in {account}",
  "mcp.moreWaiting": "More requests waiting: {count}",
  "mcp.saveFailed": "Koushi could not save this approval. See App Settings → AI assistants.",
  "mcp.moreMessagesWaiting": "Other calls from this assistant waiting for this answer: {count}",
  "settings.assistantsPending": "Waiting for your answer",
  "settings.assistantsRegister": "Register",
  "settings.assistantsRegisterTitle": "Register Koushi with {client}?",
  "settings.assistantsRegisterExplain": "Koushi will run this command. {client} saves the registration in its own settings; Koushi does not edit its files.",
  "settings.assistantsRegisterRun": "Run",
  "settings.assistantsRegisterRunning": "Registering…",
  "settings.assistantsRegistered": "Registered with {client}. Ask it something, and approve it in Koushi.",
  "settings.assistantsRegisterNotFound": "{program} was not found on this computer. Install {client}, or copy the command and run it in a terminal.",
  "settings.assistantsRegisterFailed": "{client} reported a problem (exit code {code}):",
  "settings.assistantsRegisterFailedNoCode": "{client} reported a problem:",
  "settings.assistantsRegisterTimedOut": "{client} did not finish within a minute. Copy the command and run it in a terminal instead.",
  "settings.assistantsRegisterInProgress": "Another registration is still running.",
  "settings.assistantsRegisterUnsafe": "Koushi cannot run this command safely on this computer. Copy it and run it in a terminal.",
  "settings.assistantsRegisterUnavailable": "The launcher is not available, so nothing can be registered.",
  "settings.assistantsCreateExtension": "Create Claude Desktop extension",
  "settings.assistantsExtensionExplain": "Koushi creates Koushi.mcpb and opens it, and Claude Desktop shows its own install review. Create it again after updating Koushi.",
  "settings.assistantsExtensionOpened": "Created {path}. Finish the installation in Claude Desktop.",
  "settings.assistantsExtensionSaved": "Created {path}. In Claude Desktop, open Settings → Extensions and install it, or drag it into the Claude window.",
  "settings.assistantsExtensionFailed": "Koushi could not create the extension. If Koushi.mcpb is open in another app, close it and try again.",
  "settings.assistantsOutdated": "{client} uses a launcher from an older Koushi. For Claude Desktop, create the extension again; for other assistants, remove their old koushi entry and register again.",
  "settings.updateIgnored":
    "Automatic reminders are off for this version until Koushi restarts. You can still download it.",
  "settings.updateDownloading": "Downloading and verifying Koushi {version}…",
  "settings.updateReady": "Koushi {version} is ready to install.",
  "settings.updateRestart": "Restart to install",
  "settings.updateInstalling": "Installing Koushi {version}…",
  "settings.updateCheckFailed":
    "Koushi could not check or download this update. You can keep using the app.",
  "settings.updateInstallFailed":
    "Koushi could not replace this installation. Move it to a writable Applications folder or download the latest release manually.",
  "settings.urlPreviews": "URL previews",
  "settings.urlPreviewsEnabled": "Show link previews",
  "settings.urlPreviewsDescription": "Load previews for links in messages",
  "settings.urlPreviewsUnencrypted": "URL previews in non-encrypted rooms",
  "settings.urlPreviewsUnencryptedDescription": "Load previews for links in non-encrypted rooms by default",
  "settings.urlPreviewsEncrypted": "URL previews in encrypted rooms",
  "settings.urlPreviewsEncryptedDescription": "Opt in to loading previews for links sent in encrypted rooms",
  "settings.urlPreviewsEncryptedNotice": "Encrypted-room previews can reveal URLs to the homeserver and destination site.",
  "settings.urlPreviewsEnabledForRoom": "Enable link previews for this room",
  "timeline.linkPreviewHide": "Hide preview",
  "timeline.linkPreviewFailed": "Could not load preview",
  "timeline.linkPreviewLoading": "Loading preview…",
  "settings.notificationDesktopDescription": "Only on this device. Email notifications are not affected.",
  "settings.notificationOsPermissionDenied": "macOS has not allowed notifications for Koushi, so banners will not appear. Allow them in System Settings.",
  "settings.notificationOsPermissionNotDetermined": "macOS has not confirmed notification permissions for Koushi yet.",
  "settings.notificationOsPermissionAllow": "Allow notifications",
  "settings.notificationOsPermissionOpenSettings": "Open System Settings",
  "settings.notificationOsBannerBlocked": "Notification banners will not appear.",
  "settings.notificationOsSoundBlocked": "Notification sounds will not play.",
  "settings.notificationOsBadgeBlocked": "The unread count will not appear on the Dock icon.",
  "settings.notificationOsNotNow": "Not now",
  "settings.notificationOsDontRemind": "Don't remind me",
  "settings.notificationRetry": "Retry",
  "settings.notificationLoading": "Loading notification settings…",
  "settings.notificationCategories": "What to notify about",
  "settings.notificationCategoriesDescription": "Shared by app notifications, email notifications, and your other Matrix apps. Mentions and replies in unencrypted rooms still notify when group messages are off. Mute a single room from that room's settings.",
  "settings.notificationCategoryDirectMessages": "Direct messages",
  "settings.notificationCategoryGroupMessages": "Group messages",
  "settings.notificationCategoryMentions": "Mentions and replies",
  "settings.notificationCategoryInvites": "Room invites",
  "settings.notificationCategoryMixed": "Set differently in another app. Turning this on applies it everywhere.",
  "settings.notificationAccountMuted": "Notifications for this account were turned off in another app, so no app or email notifications are sent.",
  "settings.notificationAccountUnmute": "Turn on",
  "settings.emailNotifications": "Email notifications",
  "settings.emailNotificationsDescription": "Your homeserver emails a summary of unread notifications after a delay. It is not instant, and it follows the rules below.",
  "settings.emailNotificationsToggle": "Email notifications",
  "settings.emailNotificationsSendingTo": "Sending to {address}",
  "settings.emailNotificationsUnverifiedTarget": "Sending to an address that is not registered with this account",
  "settings.emailNotificationsOff": "Off",
  "settings.emailNotificationsNeedsEmail": "Add and confirm an email address first",
  "settings.emailNotificationsUnverifiedPushers": "{count} email targets use addresses that are not registered with this account. Turning email notifications off removes them.",
  "settings.emailNotificationsTarget": "Send to",
  "settings.emailVerified": "Email confirmed",
  "settings.emailVerifiedActive": "Email confirmed · Notification target",
  "settings.emailNotificationsNeedsRegisteredEmail": "Needs a registered email address",
  "settings.emailRegisteredHeading": "Registered email addresses",
  "settings.emailRegisteredDescription": "Your homeserver lists these addresses as registered with your Matrix account. Having an address here does not by itself turn on email notifications.",
  "settings.emailRegisteredNone": "No email addresses are registered with this account.",
  "settings.emailWhyShown": "Why is this address shown?",
  "settings.emailWhyShownDetail": "Koushi does not create these addresses; it shows the list your homeserver keeps for this account. \"Email confirmed\" means the homeserver records that ownership of the address was confirmed by email. It is not related to device or contact verification, and it does not mean that mail to it is delivered today.",
  "settings.emailManagedByAccount": "Email addresses for this account are managed on your account page.",
  "settings.emailUnsupported": "This server does not allow adding email addresses here.",
  "settings.emailUnsupportedExisting": "The addresses listed above are already registered with your account, and you can still turn email notifications on or off for them.",
  "settings.emailPending": "We sent a confirmation email to {address}. Open the link in it, then press Continue.",
  "settings.emailResent": "Confirmation email sent again.",
  "settings.emailResend": "Resend",
  "settings.emailConfirm": "Continue",
  "settings.emailAdd": "Add email address",
  "settings.emailAddAnother": "Add another email address",
  "settings.emailAddressLabel": "Email address",
  "settings.emailAddHint": "The address is registered with your account after you confirm you own it. If email notifications are on, they then go to the new address instead of the current one.",
  "settings.emailSendVerification": "Send confirmation email",
  "settings.notificationFailureUnsupported": "This server does not support this.",
  "settings.notificationFailureEmailInUse": "This email address is already in use.",
  "settings.notificationFailureEmailDenied": "This server does not allow this email address.",
  "settings.notificationFailureInvalidEmail": "Enter a valid email address.",
  "settings.notificationFailureEmailNotVerified": "The address is not confirmed yet. Open the link in the email, then try again.",
  "settings.notificationFailureEmailNotRegistered": "This address is not registered with your account.",
  "settings.notificationFailureAuthRejected": "Your password was not accepted.",
  "settings.notificationFailureRateLimited": "Too many attempts. Wait a moment and try again.",
  "settings.notificationFailureNetwork": "Could not reach your homeserver.",
  "settings.notificationFailureServer": "Your homeserver could not complete this. The settings shown are the current server state.",
  "settings.notificationFailureForbidden": "Your homeserver does not allow this change.",
  "settings.notificationCategoryUnavailable": "Not available on this server.",
  "settings.notificationEncryptedMentionsCaveat": "In encrypted group rooms your server cannot see mentions, so with group messages off, mentions and replies there reach only this app, not email or your other devices.",
  "settings.notificationEncryptedEventPushCaveat": "Your server pushes every encrypted message to your devices, so turning group messages off may not silence encrypted rooms on other devices or in email.",
  "settings.emailNotificationsOn": "On",
  "settings.notificationBadges": "Badges",
  "settings.notificationDesktop": "Desktop notifications",
  "settings.notificationMessagePreviews": "Show message content in notifications",
  "settings.notificationMessagePreviewsDescription":
    "Off by default. When on, message text appears in banners, and your operating system may keep it in its notification history. Saved on this device only.",
  "settings.notificationSound": "Sound",
  "settings.notificationDelivery":
    "Sent from this device",
  "settings.notificationsTabList":
    "Notification sources",
  "settings.notificationsTabHomeserver":
    "Homeserver notifications",
  "settings.notificationDeliveryPickTitle":
    "Choose a service",
  "settings.notificationDeliveryPickResend":
    "Email through the Resend API. Notifying yourself needs only an API key.",
  "settings.notificationDeliveryPickSmtp":
    "Email through your mailbox's SMTP server, with presets for common providers.",
  "settings.notificationDeliveryPickServerChan":
    "Push to your WeChat with a ServerChan Turbo SendKey.",
  "settings.notificationDeliveryNewDestinationOf":
    "New destination: {service}",
  "settings.notificationDeliverySave":
    "Save",
  "settings.notificationDeliverySaving":
    "Saving…",
  "settings.notificationDeliverySaveFailed":
    "Could not save this destination. Check the fields and try again.",
  "settings.notificationDeliveryUnsaved":
    "Unsaved changes",
  "settings.notificationDeliveryFieldsRequired":
    "Fill in the required fields to save.",
  "settings.notificationDeliverySecretRequired":
    "Enter the {label} to save this destination.",
  "settings.notificationDeliverySecretReenter":
    "The server or account changed, so enter the {label} again.",
  "settings.notificationDeliveryConsentRequired":
    "Check the box above, or choose names only.",
  "settings.notificationDeliveryChipDirectMessages":
    "DMs",
  "settings.notificationDeliveryChipMentions":
    "Mentions",
  "settings.notificationDeliveryChipKeywords":
    "Keywords",
  "settings.notificationDeliveryChipWatched":
    "{count} watched",
  "settings.notificationDeliveryChipNoTargets":
    "No targets",
  "settings.notificationDeliveryChipNamesOnly":
    "Names only",
  "settings.notificationDeliveryChipPrefix":
    "First {count} characters",
  "settings.notificationDeliveryChipFull":
    "Message text",
  "settings.notificationDeliveryChipDwell":
    "After {minutes} min",
  "settings.notificationDeliveryChipsLabel":
    "Summary",
  "settings.notificationDeliveryDescription":
    "Koushi sends these itself, through a service you set up, so they work even when your homeserver cannot send email. Each destination has its own targets, content and timing.",
  "settings.notificationDeliveryTriggers": "Send for",
  "settings.notificationDeliveryDirectMessages": "Direct messages",
  "settings.notificationDeliveryMentions": "Mentions and replies",
  "settings.notificationDeliveryKeywords": "Your keywords",
  "settings.notificationDeliveryDwell":
    "Wait before sending (seconds)",
  "settings.notificationDeliveryDwellDescription":
    "A room is included only if it is still unread after this long, so a conversation you are reading is never sent.",
  "settings.notificationDeliveryInterval":
    "Shortest gap between sends (seconds)",
  "settings.notificationDeliveryIntervalDescription":
    "Further notifications wait this long, so a busy room cannot fill your mailbox.",
  "settings.notificationDeliveryOnlyUnfocused":
    "Only when Koushi is inactive",
  "settings.notificationDeliveryWatched":
    "Watched rooms and spaces",
  "settings.notificationDeliveryWatchedDescription":
    "A watched room is sent even when its category is off above, but a room you have read, muted, or are looking at with Koushi in the foreground is still skipped. Watching a space covers every room in it, including rooms added later.",
  "settings.notificationDeliveryWatchedAdd": "Add a room or space",
  "settings.notificationDeliveryWatchedEmpty": "No rooms or spaces chosen",
  // The watch list is capped in Rust; the form says so instead of letting a choice
  // disappear in canonicalization.
  "settings.notificationDeliveryWatchedLimit":
    "The watch list holds up to {count} rooms and spaces. Remove one to add another.",
  "settings.notificationDeliveryWatchedRemove": "Remove {room}",
  "settings.notificationDeliverySinks": "Send through",
  "settings.notificationDeliveryAddSink":
    "Add a destination",
  "settings.notificationDeliverySinkLimit":
    "Up to {count} sending services. Remove one to add another.",
  "settings.notificationDeliverySinkName": "Name",
  "settings.notificationDeliverySinkFrom": "From address",
  "settings.notificationDeliverySinkTo": "Recipient email address",
  "settings.notificationDeliverySinkHost": "Server",
  "settings.notificationDeliverySinkPort": "Port",
  "settings.notificationDeliverySinkUsername": "Username",
  "settings.notificationDeliverySinkSecret":
    "App password",
  "settings.notificationDeliverySinkSecretSet": "Saved. Enter a new value to replace it.",
  "settings.notificationDeliverySinkSecretMissing": "Not set",
  "settings.notificationDeliverySinkTest": "Send a test",
  "settings.notificationDeliverySinkTestSending": "Sending…",
  "settings.notificationDeliverySinkRemove": "Remove",
  "settings.notificationDeliverySinkDelete": "Delete destination",
  "settings.notificationDeliverySinkDeleteConfirm": "Delete this destination and the credential saved for it?",
  "settings.notificationDeliverySinkDeleteAction": "Delete",
  "settings.notificationDeliveryNeverSent": "Not sent yet",
  "settings.notificationDeliveryResultInvalidSecret":
    "The service rejected the key. Enter it again.",
  "settings.notificationDeliveryResultNotPermitted":
    "The service refused this sender or this account. Check the from address and the account status.",
  "settings.notificationDeliveryResultRejected": "The service refused the message.",
  "settings.notificationDeliveryResultRateLimited":
    "The service is limiting how often it accepts messages. Koushi will try again later.",
  "settings.notificationDeliveryResultTransport": "Could not reach the service.",
  // #1460: the three notification owners are three stacked sections; each says in one
  // line who sends it.
  "settings.notificationsOs": "OS notifications",
  "settings.notificationsOsDescription": "Alerts your operating system shows on this device.",
  "settings.notificationsOsUnsupported": "Banners, sounds and the badge are not available on this platform yet.",
  "settings.notificationsHomeserver": "Homeserver notifications",
  "settings.notificationHomeserverSource":
    "Your homeserver sends these, and they apply to every device on the account.",
  "settings.notificationDeliveryKeywordsHint":
    "Keywords are stored on your homeserver and shared with your other clients. A message that matches one arrives as a mention, so either this switch or Mentions and replies sends it.",
  "settings.notificationDeliveryWatchedPick": "Choose a room or space",
  "settings.notificationDeliveryWatchedRooms": "Rooms",
  "settings.notificationDeliveryWatchedSpaces": "Spaces",
  "settings.notificationDeliveryWatchedUnknown": "Not in the room list right now",
  "settings.notificationDeliverySinkKindResend": "Resend (email API)",
  "settings.notificationDeliverySinkKindSmtp": "SMTP relay",
  "settings.notificationDeliverySinkKindServerChan":
    "WeChat (ServerChan Turbo)",
  "settings.notificationDeliveryResultAccepted":
    "Accepted by the service.",
  "settings.notificationDeliveryAcceptedHint":
    "“Accepted” means the service took the request. It does not confirm that the message reached an inbox or a phone.",
  "settings.notificationDeliveryRunningNote":
    "Sending happens on this device, so nothing is sent while Koushi is not running. Keeping it in the tray is enough.",
  "settings.notificationDeliveryConfigured":
    "Configured",
  "settings.notificationDeliveryNotConfigured":
    "Not configured",
  "settings.notificationDeliveryStatusConfigured":
    "Setup is complete: the fields, the credential and at least one target.",
  "settings.notificationDeliveryStatusNeedsCredential":
    "Not configured: save the credential.",
  "settings.notificationDeliveryStatusNeedsTargets":
    "Not configured: choose at least one target.",
  "settings.notificationDeliveryStatusIncomplete":
    "Not configured: fill in the required fields.",
  "settings.notificationDeliverySinkToPlaceholder":
    "you@example.com",
  "settings.notificationDeliveryResendToHint":
    "Use the email address registered on your Resend account: it receives notifications without any domain setup.",
  "settings.notificationDeliveryCredentials":
    "Connection",
  "settings.notificationDeliveryResendHint":
    "With Resend's shared sender, onboarding@resend.dev, no domain setup is needed, but Resend delivers it only to the email address registered on your Resend account. To send to other addresses, verify your own domain at resend.com/domains and use an address on it here.",
  "settings.notificationDeliverySecretResend":
    "Resend API key",
  "settings.notificationDeliverySecretServerChan":
    "SendKey",
  "settings.notificationDeliveryAdvanced":
    "Advanced",
  "settings.notificationDeliveryServerChanIntro":
    "ServerChan Turbo forwards notifications to your WeChat. To get a SendKey:",
  "settings.notificationDeliveryServerChanStepLogin":
    "Open sct.ftqq.com and log in by scanning the QR code with WeChat.",
  "settings.notificationDeliveryServerChanStepSendKey":
    "Open the SendKey page and copy your SendKey (it starts with SCT). Paste it in the SendKey field below.",
  "settings.notificationDeliveryServerChanStepChannel":
    "Nothing else to set up: messages arrive through the default 方糖 service account (方糖服务号).",
  "settings.notificationDeliveryServerChanOpen":
    "Open sct.ftqq.com",
  "settings.notificationDeliveryServerChanLimits":
    "The free plan shows 5 messages a day; ServerChan may accept more without showing them. The WeChat card shows only the title, which names the rooms.",
  "settings.notificationDeliveryServerChanKeySctp":
    "This looks like a ServerChan³ key (it starts with sctp). Only ServerChan Turbo SendKeys, which start with SCT, are supported.",
  "settings.notificationDeliveryServerChanKeyMalformed":
    "A SendKey starts with SCT, followed by letters and digits.",
  "settings.notificationDeliveryContent":
    "Message content",
  "settings.notificationDeliveryContentNamesOnly":
    "Don't send message text",
  "settings.notificationDeliveryContentPrefix":
    "Send the beginning of each message",
  "settings.notificationDeliveryContentFull":
    "Send the full message text",
  "settings.notificationDeliveryContentPrefixCount":
    "Characters to include",
  "settings.notificationDeliveryContentNeedsKey":
    "Enter a SendKey to choose a mode that includes message text.",
  "settings.notificationDeliveryContentLimit":
    "{service} carries at most {count} characters per room; longer text is cut and marked as truncated.",
  "settings.notificationDeliveryContentFallback":
    "Images, files, messages that could not be decrypted, and deleted messages are sent as names only.",
  "settings.notificationDeliveryContentPlaintext":
    "{service} receives this text as plain text, outside end-to-end encryption.",
  "settings.notificationDeliveryContentIndependent":
    "This is separate from the message preview setting for OS notifications.",
  "settings.notificationDeliveryContentAlwaysSent":
    "Space names, room names, and unread counts are always sent.",
  "settings.notificationDeliveryPartnerAlias":
    "Use the alias you set for a contact, if there is one",
  "settings.notificationDeliveryPartnerAliasHint":
    "Direct message notifications name the other person. The alias is sent to {service}. Without an alias, the full Matrix ID (such as @user:server) is used.",
  "settings.notificationDeliveryPreview":
    "Preview",
  "settings.notificationDeliveryPreviewHint":
    "An example direct message notification with these settings.",
  "settings.notificationDeliveryPreviewSender":
    "From",
  "settings.notificationDeliveryPreviewSubject":
    "Subject",
  "settings.notificationDeliveryPreviewTitle":
    "Title",
  "settings.notificationDeliveryPreviewBody":
    "Body",
  "settings.notificationDeliveryPreviewSampleAlias":
    "Alex (design team)",
  "settings.notificationDeliveryPreviewSampleMessage":
    "Are you free for a quick call this afternoon?",
  "settings.notificationDeliveryConsentTitle":
    "Send message text unencrypted?",
  "settings.notificationDeliveryConsentBody":
    "Message text leaves this device as plain text and passes through {service} to {destination} without end-to-end encryption. Whether, and for how long, that service keeps it depends on that service's own terms, so read them first. Room names are sent either way.",
  "settings.notificationDeliveryConsentServerChanRecipient":
    "the WeChat account of the saved SendKey",
  "settings.notificationDeliveryConsentRebind":
    "This agreement covers this service, endpoint and recipient only. Changing any of them, or saving a new SendKey, returns this destination to names only.",
  "settings.notificationDeliveryConsentAcknowledge":
    "I understand that the text is sent unencrypted",
  "settings.notificationDeliveryTiming":
    "Timing",
  "settings.notificationDeliverySecondsAsMinutes":
    "({minutes} min)",
  "settings.notificationDeliveryOutcome":
    "Status",
  "settings.notificationDeliveryLastAttempt":
    "Last attempt {time}:",
  "settings.notificationDeliveryTestNeedsSecret":
    "Save the credential to send a test.",
  "settings.emailNotificationsServerSupport":
    "These emails are sent by your homeserver, so they arrive only if your homeserver supports email notifications.",
  "settings.emailNotificationsServerUnavailable":
    "matrix.org does not send notification emails. To be notified by email, add a destination under “Sent from this device”.",
  "settings.notificationDeliverySinkEndpoint": "Endpoint",
  // Rust fills `DEFAULT_RESEND_ENDPOINT` when this is left empty; the form says so
  // rather than repeating the URL, which Rust owns.
  "settings.notificationDeliverySinkEndpointDefault":
    "Change this only to test against a local stub. The default is the endpoint the service documents.",
  "settings.notificationDeliverySinkPreset": "Mailbox preset",
  "settings.notificationDeliverySinkPresetCustom": "Other server",
  "settings.notificationDeliverySinkPresetHint":
    "A preset fills in the relay the provider documents. Check it against the provider's own documentation; Koushi does not keep it up to date for you.",
  "settings.notificationDeliverySinkTls": "Connection security",
  "settings.notificationDeliverySinkTlsImplicit": "TLS from the first byte (usually port 465)",
  "settings.notificationDeliverySinkTlsStartTls": "STARTTLS after connecting (usually port 587)",
  "settings.notificationDeliverySinkUsernameFullAddress":
    "The mailbox's full address",
  // The credential is gone because the sink is no longer the server it was entered for;
  // saying so keeps the empty field from reading as data loss.
  "settings.notificationDeliverySinkSecretRetired":
    "The saved password was removed because the server or account changed. Enter it again.",
  "settings.notificationDeliverySinkEmpty":
    "No destination yet. Nothing leaves this device until you add one.",
  "settings.notificationDeliverySinkFailed":
    "The last attempt failed",
  "settings.notificationDeliveryResultRateLimitedAfter":
    "The service is limiting how often it accepts messages. The next attempt waits about {seconds} seconds.",
  "settings.notificationDeliverySecretHint.qqMail":
    "QQ Mail expects the authorization code from its own settings, not the account password.",
  "settings.notificationDeliverySecretHint.gmail":
    "Gmail expects a Google app password, which Google only issues while 2-Step Verification is on.",
  "settings.notificationDeliverySecretHint.icloud":
    "iCloud Mail expects an app-specific password created for this app in your Apple Account.",
  // #1427: the rules are the account's own push rules on the homeserver, while
  // the switch next to them is about what this device mails.
  "settings.notificationKeywordHeading": "Keywords on your homeserver",
  "settings.notificationKeywordEmpty": "No keywords yet.",
  "settings.notificationKeywordAdd": "Add a keyword",
  "settings.notificationKeywordRemove": "Remove {keyword}",
  "settings.notificationKeywordDisabled": "Off on your account",
  "settings.notificationKeywordHint":
    "Keywords are saved on your homeserver, so this app and your other devices highlight them too. The switch above decides what this device sends mail about. A keyword matches a whole word, ignoring case.",
  "settings.notificationKeywordErrorEmpty": "Enter a keyword.",
  "settings.notificationKeywordErrorTooLong": "That keyword is too long.",
  "settings.notificationKeywordErrorDuplicate": "That keyword is already in the list.",
  "settings.notificationKeywordErrorLimit":
    "Your keyword list is full. Remove one to add another.",
  "settings.notificationKeywordErrorUnknownRule":
    "That keyword is no longer on the server. Reopen this page and try again.",
  "settings.sendReadReceipts": "Send read receipts",
  "settings.sendTypingNotifications": "Send typing notifications",
  "settings.notifications": "Notifications",
  "settings.localData": "Local data",
  "settings.localDataResetAvailable": "Recovery or local reset available",
  "settings.localEncryption": "Local encryption",
  "settings.localEncryptionChecking": "Checking",
  "settings.localEncryptionHealthy": "Protected",
  "settings.localEncryptionLocked": "Credential store locked",
  "settings.localEncryptionMissing": "Credential missing",
  "settings.localEncryptionResetRequired": "Reset local data required",
  "settings.localEncryptionResetting": "Resetting local data",
  "settings.localEncryptionUnavailable": "Credential store unavailable",
  "settings.localEncryptionUnknown": "Not checked",
  "settings.localStore": "Separate encrypted namespace",
  "settings.localStoreLabel": "Local store",
  "settings.matrixAccount": "Matrix account",
  "settings.messagingPrivacy": "Messaging & privacy",
  "settings.notRestored": "Not restored",
  "settings.openRecovery": "Open recovery",
  "settings.propertyEdit": "Edit",
  "settings.propertyChange": "Change",
  "settings.propertySave": "Save",
  "settings.propertyClear": "Clear",
  "settings.propertySaving": "Saving…",
  "settings.propertySaved": "Saved",
  "settings.preferences": "Preferences",
  "settings.profile": "Profile",
  "settings.profileAvatar": "Avatar",
  "settings.profileDisplayName": "Display name",
  "settings.profileDisplayNamePlaceholder": "Display name",
  "settings.profileSavingAvatar": "Uploading",
  "settings.profileSavingDisplayName": "Saving",
  "settings.profileUpdate": "Update",
  "settings.profileUploadAvatar": "Upload",
  "settings.searchIndex": "Encrypted local index",
  "settings.security": "Security",
  "settings.securityPrivacy": "Security & Privacy",
  "settings.accountManagement": "Account management",
  "settings.manageAccount": "Manage account & devices",
  "ownSessions.title": "Unverified sessions on {account}",
  "ownSessions.account": "Account: {userId}\nHomeserver: {homeserver}",
  "ownSessions.counts": "Signed-in sessions: {total}. Not verified: {unverified}.",
  "ownSessions.explain": "If a session is yours, verify it from that session. If you don't recognize it, sign it out from Manage account & devices.",
  "ownSessions.unverifiedList": "Unverified sessions",
  "ownSessions.lastSeen": "Last active {time}",
  "ownSessions.review": "Review sessions",
  "ownSessions.later": "Later",
  "ownSessions.otherSessions": "Other sessions",
  "ownSessions.none": "No other sessions are signed in to this account.",
  "ownSessions.notChecked": "Koushi has not checked this account's sessions yet.",
  "ownSessions.signOutHint": "Koushi checks this list at sign-in and at most once every 24 hours. To sign out a session, use Manage account & devices.",
  "ownSessions.explainInKoushi": "If a session is yours, verify it from that session. If you don't recognize it, sign it out in Settings → Sessions.",
  "ownSessions.explainOtherClient": "If a session is yours, verify it from that session. If you don't recognize it, sign it out from another Matrix client.",
  "ownSessions.signOutHintInKoushi": "Koushi checks this list at sign-in, at most once every 24 hours, and right after you sign sessions out.",
  "ownSessions.signOutHintOtherClient": "Koushi checks this list at sign-in and at most once every 24 hours. To sign out a session, use another Matrix client.",
  "ownSessions.signOut": "Sign out",
  "ownSessions.signOutUnverified": "Sign out all unverified sessions ({count})",
  "ownSessions.signOutTitle": "Sign out sessions of {userId}?",
  "ownSessions.signOutIntro": "These sessions will be signed out ({count}):",
  "ownSessions.signOutList": "Sessions to sign out",
  "ownSessions.signOutConsequence": "Anything still using these sessions, such as another device or an agent or script, will need to sign in again. This session stays signed in.",
  "ownSessions.signOutPassword": "Enter your password to continue",
  "ownSessions.signOutNoPassword": "No password is needed for this session.",
  "ownSessions.signOutAction": "Sign out sessions",
  "ownSessions.signOutWorking": "Signing out sessions…",
  "ownSessions.signOutWrongPassword": "Incorrect password. No session was signed out.",
  "ownSessions.signOutPasswordRequired": "The server asks for your account password to sign these sessions out. Enter it and try again.",
  "ownSessions.signOutUnsupported": "These sessions can't be signed out here. The list may have changed, or the server needs a step Koushi can't complete. Reopen Sessions and try again, or use another Matrix client.",
  "ownSessions.signOutRateLimited": "The server is limiting requests. Wait a moment and try again.",
  "settings.manageAccountHint": "Opens this server's account and device management page in your browser.",
  "settings.changePassword": "Change password",
  "settings.changePasswordLabel": "New password",
  "settings.changePasswordConfirm": "Confirm new password",
  "settings.changePasswordMismatch": "Passwords do not match",
  "settings.passwordChanged": "Password changed",
  "settings.deactivateAccount": "Deactivate account",
  "settings.dangerZone": "Danger zone",
  "settings.deactivateAccountEntryHint": "Permanently disables {userId}. This is not the same as signing out.",
  "settings.deactivateAccountTarget": "Account to deactivate",
  "settings.deactivateAccountIntro": "Deactivating your account is irreversible. It will:",
  "settings.deactivateAccountConsequenceDisable": "Permanently disable your account. You can't sign in again, and your user ID can't be reused.",
  "settings.deactivateAccountConsequenceRooms": "Remove you from all rooms and chats.",
  "settings.deactivateAccountConsequenceIdentity": "Delete your account information from the identity server.",
  "settings.deactivateAccountConsequenceMessages": "Keep your messages visible to registered users, but hide them from new or unregistered users if you choose to delete them.",
  "settings.deactivateAccountDeleteMessages": "Delete all my messages",
  "settings.deactivateAccountDeleteMessagesNotice": "Future users may see incomplete conversations.",
  "settings.deactivateAccountPassword": "Enter your password to continue",
  "settings.deactivateAccountFinalConfirmTitle": "Deactivate {userId}?",
  "settings.deactivateAccountFinalConfirm": "Please confirm that you want to deactivate this account. This action cannot be undone.",
  "settings.deactivateAccountFinalAction": "Deactivate permanently",
  "settings.deactivateAccountWorking": "Deactivating account…",
  "settings.deactivateAccountWrongPassword": "Incorrect password. The account was not deactivated.",
  "settings.accountDeactivated": "Account deactivated",
  "settings.accountManagementFailed": "Account operation failed",
  "settings.signOut": "Sign out",
  "settings.signOutAccount": "Sign out of {account}",
  "settings.signOutAccountTitle": "Sign out of {account}?",
  "settings.signOutAndRemoveTitle": "Sign out of {account} and remove its tab?",
  "settings.signOutTarget": "Account: {userId}\nHomeserver: {homeserver}",
  "settings.signOutBody": "Koushi will sign this account out on this device. You can sign in again later.",
  "settings.signOutAndRemoveBody": "Koushi will sign this account out on this device and remove its tab.",
  "settings.signOutOthersStay": "Your other accounts stay signed in.",
  "settings.signOutConfirmAction": "Sign out",
  "settings.signOutAndRemoveAction": "Sign out and remove",
  "settings.keyManagement": "Key management",
  "settings.roomKeyExport": "Room key export",
  "settings.roomKeyExportDestination": "Key export destination",
  "settings.roomKeyExportIdle": "Not exported",
  "settings.roomKeyExporting": "Exporting",
  "settings.roomKeyExportedUnknown": "Exported",
  "settings.roomKeyExportedCount": "{count} sessions exported",
  "settings.roomKeyExportFailed": "Export failed: {reason}",
  "settings.exportRoomKeys": "Export room keys",
  "settings.chooseRoomKeyExportFile": "Choose export file",
  "settings.roomKeyImport": "Room key import",
  "settings.roomKeyImportSource": "Key import source",
  "settings.roomKeyImportIdle": "Not imported",
  "settings.roomKeyImporting": "Importing",
  "settings.roomKeyImportedCount": "{imported} of {total} imported",
  "settings.roomKeyImportFailed": "Import failed: {reason}",
  "settings.importRoomKeys": "Import room keys",
  "settings.chooseRoomKeyImportFile": "Choose import file",
  "settings.migrateToKoushi": "Migrate to Koushi",
  "settings.migrateIntro": "Bring your history over from Element or Element X. The first route needs no other device and no delivered request, so try it first.",
  "settings.migrateRecommended": "most reliable",
  "settings.migrateKeyFileTitle": "1. Import an exported key file",
  "settings.migrateKeyFileCopy": "In Element, export your room keys to a file (Settings → Security → Export E2E room keys, or the same menu in Element Web), then import it here. It needs the passphrase you gave that file, and nothing from the other app.",
  "settings.migrateRecoveryTitle": "2. Restore with your recovery key",
  "settings.migrateRecoveryCopy": "If you recorded a recovery key or security phrase, enter it here. This restores the account's secure backup as it stands, with no other device involved. The result appears in the secure backup status below.",
  "settings.migrateRecoverySecret": "Recovery key or security phrase",
  "settings.migrateRecoveryAction": "Restore keys",
  "settings.migrateRequestFailed": "Koushi could not start that request. Try again, or use the other routes.",
  "settings.migrateElementTitle": "3. Import from Element Desktop on this computer",
  "settings.migrateElementCopy": "Koushi asks Element for its own room-key export and imports it. For that it quits Element and reopens it on a debugging port on this computer only, reads the keys in memory, and deletes the temporary file that carries them whether the import works or not. If Element was closed, Koushi starts it only for the export and closes it again afterwards.",
  "settings.migrateElementCopyRunning": "Koushi quits the running Element and reopens it afterwards. It reads its room-key export on a debugging port on this computer only, then deletes the temporary file that carries the keys whether the import works or not.",
  "settings.migrateElementAction": "Import from Element Desktop",
  "settings.migrateElementConfirm": "Import keys from Element Desktop?",
  "settings.migrateElementConfirmBody": "Approve this only if Element is signed in with the same account as Koushi. Element will be quit and reopened; anything unsent in it is lost.",
  "settings.migrateElementStaged": "Element Desktop handed over {keys} keys covering {rooms} rooms. The import itself runs in the background; the key management status shows the result.",
  "settings.migrateElementFailed": "The import from Element Desktop did not finish. Element may still be open; quit it and try again.",
  "settings.migrateVerifyTitle": "4. Verify with another device",
  "settings.migrateVerifyCopy": "Last resort. The old device stays signed in and approves this session, which then receives its keys. This route is known to stall: the request sometimes never reaches the other app, and nothing can be delivered to it in that state.",
  "settings.migrateVerifyAction": "Verify with another device",
  "settings.migrateVerifyFallback": "If no request appears in the other app after a minute, use route 1 or 2 instead. Both need nothing to be delivered.",
  "settings.migrateVerifyFallbackKeyFile": "Go to route 1",
  "settings.migrateVerifyFallbackRecovery": "Go to route 2",
    "settings.migrateNothingTitle": "If nothing can be recovered",
  "settings.migrateNothingCopy": "Encrypted history you received before now stays unreadable when no route above finds its keys; nothing in Koushi can reconstruct them. A new secure backup protects future messages only. For an account you also use in a browser, Element Web shows the backup and can reset its key.",
  "settings.migrateNothingAction": "Create a new secure backup",
  "settings.migrateNothingElementWeb": "Open Element Web security settings",
  "settings.migrateDetectInstalled": "Element Desktop is installed on this computer.",
  "settings.migrateDetectRunning": "Element Desktop is running on this computer.",
  "settings.migrateDetectAbsent": "No Element Desktop on this computer.",
  "settings.migrateDetectImportDisabled": "Importing from it is turned off in this build.",
  "settings.migrateDetectPlatformUnsupported": "Importing from it works on macOS only.",
  "settings.migrateDetectElementX": "Element X data is here too, but its keys are encrypted with a key Koushi cannot read.",
  "settings.migrateDetectUnknown": "Element sources on this computer could not be checked.",
  "settings.roomKeyPassphrasePromptExport": "Enter a passphrase for the room key export.",
  "settings.roomKeyPassphrasePromptImport": "Enter the passphrase for this room key file.",
  "settings.roomKeyPassphrase": "Room key passphrase",
  "settings.secureBackup": "Secure backup",
  "settings.secureBackupPassphrase": "Secure backup passphrase",
  "settings.recoveryKeyDestination": "Recovery key destination",
  "settings.setupSecureBackup": "Set up secure backup",
  "settings.secureBackupIdle": "Not set up",
  "settings.secureBackupSettingUp": "Setting up",
  "settings.secureBackupEnabled": "Enabled",
  "settings.secureBackupFailed": "Setup failed: {reason}",
  "settings.recoveryKeyReady": "Recovery key ready",
  "settings.recoveryKeySaved": "Recovery key saved",
  "settings.createNewRecoveryKey": "Create new…",
  "settings.recoveryKey": "Recovery key",
  "settings.recoveryKeyShowHint": "An existing recovery key cannot be shown again here. If you have lost it, create a new one: the new key is shown by the Secure Backup prompt, which stays in the way until you confirm you saved it.",
  "settings.recoveryKeyGateBlocks": "Secure backup needs to be ready before you can create a new recovery key.",
  "settings.changeSecureBackupPassphrase": "Change secure backup passphrase",
  "settings.oldSecureBackupSecret": "Current recovery secret",
  "settings.newSecureBackupPassphrase": "New secure backup passphrase",
  "settings.updateSecureBackupPassphrase": "Update secure backup passphrase",
  "settings.passphraseChangeIdle": "No passphrase change",
  "settings.passphraseChangeChanging": "Changing",
  "settings.passphraseChangeChanged": "Changed",
  "settings.passphraseChangeRecoveryKeySaved": "Changed; recovery key saved",
  "settings.passphraseChangeFailed": "Change failed: {reason}",
  "settings.resetLocalData": "Reset local data",
  "settings.resetLocalDataConfirm": "Reset local data for this session? This removes the local Matrix store, cached history, and saved credentials on this device. This cannot be undone.",
  "settings.session": "Session",
  "settings.sessionSecretLabel": "Session secret",
  "settings.sessionSecret": "OS credential store",
  "settings.saving": "Saving",
  "settings.switch": "Switch",
  "settings.userId": "User ID",
  "settings.theme": "Theme",
  "settings.themeDark": "Dark",
  "settings.themeLight": "Light",
  "settings.themeSystem": "System",
  "settings.twemojiColr": "Twemoji COLR",
  "settings.typography": "Typography",
  "settings.uiFont": "UI font",
  "scheduled.cancel": "Cancel scheduled send",
  "scheduled.attachmentsUnsupported": "Attachments cannot be added to a scheduled message.",
  "scheduled.bodyInput": "Scheduled message",
  "scheduled.edit": "Edit scheduled send",
  "scheduled.localFallback": "Local fallback",
  "scheduled.persistenceFailed":
    "Local scheduled-send changes could not be saved; they may not survive restarting the app.",
  "scheduled.localFallbackNotice": "Local fallback: sends only while this app is running.",
  "scheduled.panelEmpty": "No scheduled messages",
  "savedMessages.title": "Saved messages",
  "savedMessages.saveAction": "Save message",
  "savedMessages.unsaveAction": "Remove from saved",
  "savedMessages.jumpToMessage": "Jump to message",
  "savedMessages.refresh": "Refresh saved messages",
  "savedMessages.retry": "Retry",
  "savedMessages.loading": "Loading saved messages...",
  "savedMessages.refreshing": "Refreshing saved messages...",
  "savedMessages.empty": "No saved messages yet.",
  "savedMessages.emptyHint": "Use the message actions menu to save a message for quick access later.",
  "savedMessages.savedAt": "Saved {time}",
  "savedMessages.saving": "Saving message...",
  "savedMessages.unsaving": "Removing saved message...",
  "savedMessages.loadFailed": "Could not load saved messages.",
  "savedMessages.operationFailed": "Could not update saved messages.",
  "savedMessages.errorNotSaved": "That message is no longer saved.",
  "savedMessages.errorForbidden": "Your homeserver did not allow updating saved messages.",
  "savedMessages.errorNetwork": "Network error while updating saved messages.",
  "composer.sticker": "Send sticker",
  "composer.stickerPicker": "Sticker picker",
  "composer.stickerSearch": "Search stickers",
  "composer.stickerEmpty": "No sticker packs yet. Create or import a pack in Settings.",
  "composer.stickerNoResults": "No matching stickers found.",
  "settings.gifPicker": "GIF picker",
  "settings.gifPickerDescription": "Search and insert GIFs from an external provider using your own API key. Sending a GIF posts the provider's link without uploading the file to your homeserver.",
  "settings.gifPickerEnabled": "Enable GIF picker",
  "settings.gifPickerEnabledHint": "Off by default. Enabling allows Koushi to query the selected provider and render GIFs hosted on that provider's domain.",
  "settings.gifPickerProvider": "Provider",
  "settings.gifPickerProviderGiphy": "Giphy",
  "settings.gifPickerRating": "Content rating",
  "settings.gifPickerRatingG": "G (Everyone)",
  "settings.gifPickerRatingPg": "PG",
  "settings.gifPickerRatingPg13": "PG-13",
  "settings.gifPickerRatingR": "R",
  "settings.gifPickerApiKey": "Giphy API key",
  "settings.gifPickerApiKeyHint": "Stored in your system credential store. Koushi never ships or logs a provider key.",
  "settings.gifPickerApiKeySet": "Saved. Enter a new key to replace it.",
  "settings.gifPickerApiKeyMissing": "Not set. Enter your own Giphy API key to search GIFs.",
  "settings.gifPickerApiKeySave": "Save key",
  "settings.gifPickerApiKeyRemove": "Remove key",
  "settings.gifPickerApiKeySaving": "Saving key…",
  "settings.gifPickerApiKeyClearing": "Removing key…",
  "settings.gifPickerErrorInvalidSecret": "Enter a valid API key without control characters.",
  "settings.gifPickerErrorStoreUnavailable": "Could not access the system credential store.",
  "composer.gifPicker": "GIF picker",
  "composer.gifButton": "Insert GIF",
  "composer.gifSearch": "Search Giphy…",
  "composer.gifTrending": "Trending",
  "composer.gifLoading": "Loading GIFs…",
  "composer.gifNoResults": "No GIFs found.",
  "composer.gifLoadMore": "Load more",
  "composer.gifRetry": "Retry",
  "composer.gifPoweredByGiphy": "Powered by GIPHY",
  "composer.gifErrorMissingKey": "Add your Giphy API key in App Settings to browse GIFs.",
  "composer.gifErrorOpenSettings": "Open App Settings",
  "composer.gifErrorInvalidKey": "Your Giphy API key was rejected. Check it in App Settings.",
  "composer.gifErrorRateLimited": "Giphy rate limit reached. Try again shortly.",
  "composer.gifErrorOffline": "Could not reach Giphy. Check your connection and try again.",
  "composer.gifErrorGeneric": "Could not load GIFs right now.",
  "composer.gifSelect": "Select GIF {title}",
  "composer.gifPendingLabel": "GIF ready to send",
  "composer.gifPendingRemove": "Remove GIF",
  "timeline.gifRemoteLabel": "GIF",
  "timeline.gifRemoteLoading": "Loading GIF…",
  "timeline.gifRemoteOpenLink": "Open GIF link",
  "timeline.gifPausedBadge": "GIF",
  "upload.gifAnimationPreserved": "Animation preserved (original GIF)",
  "composer.stickerSend": "Send sticker {name}",
  "composer.customEmojiResolved": "Custom emoji in draft",
  "emoji.customPacks": "Custom emoji",
  "emoji.customPackPersonal": "Personal pack",
  "emoji.customPackRoom": "Room pack",
  "imagePacks.title": "Custom emoji & sticker packs",
  "imagePacks.description": "Manage your personal pack (im.ponies.user_emotes) and room image packs (m.image_pack).",
  "imagePacks.refresh": "Refresh packs",
  "imagePacks.loading": "Loading image packs...",
  "imagePacks.scopeLabel": "Pack scope",
  "imagePacks.scopeAccount": "Personal account pack",
  "imagePacks.scopeRoom": "Room pack",
  "imagePacks.roomSelectLabel": "Room",
  "imagePacks.stateKeyLabel": "Pack state key",
  "imagePacks.stateKeyPlaceholder": "Optional state key (default empty)",
  "imagePacks.createTitle": "Create pack",
  "imagePacks.displayNameLabel": "Pack name",
  "imagePacks.displayNamePlaceholder": "My stickers & emoji",
  "imagePacks.usageEmoticon": "Emoji",
  "imagePacks.usageSticker": "Sticker",
  "imagePacks.createButton": "Create pack",
  "imagePacks.deletePack": "Delete pack",
  "imagePacks.exportPack": "Export JSON",
  "imagePacks.exportedTitle": "Exported MSC2545 JSON",
  "imagePacks.copyExported": "Copy JSON",
  "imagePacks.importTitle": "Import MSC2545 JSON",
  "imagePacks.importJsonLabel": "Pack JSON",
  "imagePacks.importJsonPlaceholder": "{\"pack\":{\"display_name\":\"...\"},\"images\":{...}}",
  "imagePacks.importReplace": "Replace existing pack entries",
  "imagePacks.importButton": "Import pack",
  "imagePacks.addImageTitle": "Add image",
  "imagePacks.shortcodeLabel": "Shortcode",
  "imagePacks.shortcodePlaceholder": "wave",
  "imagePacks.bodyLabel": "Description",
  "imagePacks.bodyPlaceholder": "Optional description",
  "imagePacks.imageFileLabel": "Image file",
  "imagePacks.imageMxcLabel": "Or MXC URI",
  "imagePacks.imageMxcPlaceholder": "mxc://server/media-id",
  "imagePacks.addImageButton": "Add image",
  "imagePacks.renameShortcodeLabel": "New shortcode",
  "imagePacks.renameShortcodeButton": "Rename",
  "imagePacks.removeImage": "Remove image",
  "imagePacks.empty": "No custom emoji or sticker packs configured yet.",
  "imagePacks.packEmpty": "This pack has no images yet.",
  "imagePacks.working": "Updating image pack...",
  "imagePacks.saved": "Image pack updated.",
  "imagePacks.loadFailed": "Could not load image packs.",
  "imagePacks.errorInvalidShortcode": "Shortcode must be 1–64 characters without colons or whitespace.",
  "imagePacks.errorDuplicateShortcode": "That shortcode already exists in this pack.",
  "imagePacks.errorInvalidMxc": "Image URI must be a valid mxc:// URI.",
  "imagePacks.errorInvalidJson": "Invalid MSC2545 pack JSON.",
  "imagePacks.errorInvalidImage": "Unsupported or invalid image data.",
  "imagePacks.errorPackAlreadyExists": "An image pack already exists for this scope.",
  "imagePacks.errorNotFound": "Pack or image not found.",
  "imagePacks.errorForbidden": "You do not have permission to edit this pack.",
  "imagePacks.errorNetwork": "Network error while updating image pack.",
  "imagePacks.errorGeneric": "Could not update image pack.",
  "composer.moreActions": "More actions",
  "poll.createAction": "Create poll",
  "poll.dialogTitle": "Create poll",
  "poll.questionLabel": "Question",
  "poll.questionPlaceholder": "Ask a question",
  "poll.kindLabel": "Poll type",
  "poll.kindDisclosed": "Open poll (live results)",
  "poll.kindUndisclosed": "Closed poll (results hidden until ended)",
  "poll.optionsLabel": "Options",
  "poll.maxSelectionsLabel": "Selections allowed",
  "poll.optionPlaceholder": "Option {index}",
  "poll.addOption": "Add option",
  "poll.removeOption": "Remove option {index}",
  "poll.createSubmit": "Create",
  "poll.endAction": "End poll",
  "poll.endedBadge": "Poll ended",
  "poll.undisclosedBadge": "Hidden results",
  "poll.undisclosedNotice": "Results will be shown after the poll ends.",
  "poll.voteCountOne": "{count} vote",
  "poll.voteCountMany": "{count} votes",
  "poll.totalVotesOne": "{count} vote",
  "poll.totalVotesMany": "{count} votes",
  "poll.finalResultsWithVotesOne": "Final results · {count} vote",
  "poll.finalResultsWithVotesMany": "Final results · {count} votes",
  "poll.winnerLabel": "Leading choice",
  "scheduled.save": "Save scheduled send",
  "scheduled.schedule": "Schedule send",
  "scheduled.sendLater": "Send later",
  "scheduled.sendLaterWithCount": "Send later ({count} scheduled)",
  "scheduled.serverDelayedEvents": "Server scheduled",
  "scheduled.threadReply": "Thread reply",
  "scheduled.timeInput": "Scheduled send time",
  // #1124: mouse-driven adjustments for the native scheduled-send time field.
  "scheduled.timeEarlierHour": "1 hour earlier",
  "scheduled.timeEarlierTenMinutes": "10 minutes earlier",
  "scheduled.timeLaterTenMinutes": "10 minutes later",
  "scheduled.timeLaterHour": "1 hour later",
  "scheduled.title": "Scheduled messages",
  "scheduled.mixedDelivery": "Mixed delivery",
  "trust.acceptVerification": "Accept",
  "trust.closeVerification": "Close",
  "trust.confirmSas": "Confirm",
  "trust.cancelIdentityReset": "Cancel identity reset",
  "trust.continueIdentityReset": "Continue",
  "trust.crossSigning": "Cross-signing",
  "trust.declineVerification": "Decline",
  "trust.deviceBlocked": "Blocked",
  "trust.deviceCount": "{count} devices",
  "trust.deviceOrdinal": "Device {index}",
  "trust.deviceUnknown": "Unknown",
  "trust.deviceUnverified": "Unverified",
  "trust.deviceVerified": "Verified",
  "trust.deviceCrossSigned": "Cross-signed",
  "trust.deviceNotCrossSigned": "Not cross-signed",
  "trust.devices": "Devices",
  "trust.enableKeyBackup": "Enable",
  "trust.encryption": "Encryption",
  "trust.failureCancelled": "Cancelled",
  "trust.failureForbidden": "Forbidden",
  "trust.failureInvalidPassphrase": "Invalid passphrase",
  "trust.failureMismatch": "Mismatch",
  "trust.failureNetwork": "Network",
  "trust.failureSdk": "SDK",
  "trust.failureTimeout": "Timeout",
  "trust.identityReset": "Identity reset",
  "trust.identityResetAuthUnknown": "Authorization unavailable",
  "trust.identityResetPassword": "Password",
  "trust.keyBackup": "Key backup",
  "trust.noDevices": "No devices",
  "trust.resetIdentity": "Reset",
  "trust.resetIdentityConfirmTitle": "Reset the identity of {account}?",
  "trust.resetIdentityConfirmBody": "Only this account's cryptographic identity is reset. Your other sessions of this account will need to be verified again, and your contacts may see that your identity changed.",
  "trust.resetIdentityConfirmAction": "Reset identity",
  "trust.sasEmoji": "SAS emoji {index}",
  "trust.sasEmojiList": "SAS emoji",
  "trust.setupCrossSigning": "Set up",
  "trust.statusAwaitingAuth": "Awaiting authorization",
  "trust.statusBootstrapping": "Setting up",
  "trust.statusConfirming": "Confirming",
  "trust.statusDisabled": "Disabled",
  "trust.statusEnabled": "Enabled",
  "trust.statusEnabling": "Enabling",
  "trust.statusFailed": "Failed",
  "trust.statusFailedReason": "Failed: {reason}",
  "trust.statusIdle": "Idle",
  "trust.statusInProgress": "In progress",
  "trust.statusMissing": "Missing",
  "trust.statusNeedsAttention": "Needs attention",
  "trust.statusNotTrusted": "Not trusted",
  "trust.statusResetting": "Resetting",
  "trust.statusRestoringBackup": "Restoring {restored}/{total}",
  "trust.statusRestoringBackupOpen": "Restoring {restored}",
  "trust.statusSasPresented": "Compare emoji",
  "trust.statusTrusted": "Trusted",
  "trust.statusUnknown": "Unknown",
  "trust.statusVerificationAccepted": "Accepted",
  "trust.statusVerificationRequested": "Request pending",
  "trust.statusVerificationWaiting": "Waiting for the other side to accept",
  "trust.statusVerified": "Verified",
  "trust.userIdentityReset": "Identity reset",
  "trust.userUnverified": "Unverified",
  "trust.userVerified": "Verified",
  "trust.verification": "Device verification",
  "gate.title": "Verify this session",
  "gate.sessionExpired": "Session expired",
  "gate.sessionExpiredCopy": "This session has expired or was revoked. Sign in again to continue.",
  "gate.verifying": "Verifying this session…",
  "gate.finishing": "Finishing sign-in…",
  "gate.preparing": "Preparing your rooms…",
  "gate.checking": "Checking device trust…",
  "gate.discovering": "Discovering verification methods…",
  "gate.rejecting": "Rejecting unverified session…",
  "gate.locked": "This session must be verified again.",
  "gate.otherDevice": "Verify with another device",
  "gate.verifyRecoveryKey": "Verify with recovery key",
  "gate.noRecoveryKeyTitle": "No recovery key available",
  "gate.noRecoveryKeyCopy":
    "Koushi cannot verify this session without recovery material. Use a Matrix client that is already verified to set up recovery, or reset your cryptographic identity if recovery is genuinely unavailable. This device stays signed in and may appear unverified to other clients until then.",
  "gate.deviceVerificationDialogTitle": "Try device verification?",
  "gate.deviceVerificationDialogPrepare": "First open another app or session where this account is already verified, and keep it open. The request appears there; it may not arrive as a notification.",
  "gate.deviceVerificationDialogCopy": "Device-to-device verification can be unreliable if the other device is offline, slow to sync, or missing keys. We recommend verifying with your recovery key when possible.",
  "gate.useRecoveryKey": "Use recovery key",
  "gate.tryDeviceVerificationAnyway": "Try device verification anyway",
  "gate.deviceVerificationWaiting": "Keep the already verified app or session open and accept the request there if you have not already.",
  "gate.deviceVerificationTimeoutNextSteps": "No other session answered. Open an already verified app or session for this account, keep it open, and try again. If it still does not arrive, verify another way: with your recovery key or security phrase when offered, by restoring Secure Backup, or by importing a room-key export file in Account settings, Encryption.",
  "gate.duplicateOneTimeKeyTitle": "This session cannot upload new encryption keys",
  "gate.duplicateOneTimeKeyCopy": "The server already holds a one-time key with the same identifier as one this session tried to upload, so a verification request another session sends to this one may never arrive. Sign in again on this device to start a new session, then restore Secure Backup to get your history back. Verifying with your recovery key still works.",
  "gate.match": "They match",
  "gate.mismatch": "They do not match",
  "gate.recoverySecret": "Recovery secret",
  "gate.recover": "Recover",
  "gate.passphrase": "Backup passphrase",
  "gate.bootstrap": "Create secure backup",
  "gate.saved": "I saved the recovery key",
  "gate.retry": "Retry",
  "gate.cleanupOffer": "Cancel sign-in and remove this device…",
  "gate.cleanupDialogTitle": "Cancel sign-in and remove this device",
  "gate.cleanupDialogCopy": "Koushi will remove this device from your Matrix account first, then erase local messages, encryption keys, caches, and saved credentials on this computer. Messages on your homeserver are preserved. The next sign-in creates a new Device ID. This cannot be undone.",
  "gate.cleanupConfirm": "Remove device and erase local data",
  "gate.cleanupResolving": "Checking how this device must be removed…",
  "gate.cleanupRemoving": "Removing this device from your Matrix account…",
  "gate.cleanupAccountPassword": "Account password",
  "gate.cleanupContinue": "Continue device removal",
  "gate.cleanupRemoteFailed": "The device could not be removed from your Matrix account. Your credentials and local data are still preserved.",
  "gate.cleanupRetryRemote": "Retry removing device",
  "gate.cleanupEraseAnywayOffer": "Erase local data anyway…",
  "gate.cleanupEraseAnywayTitle": "Erase local data anyway",
  "gate.cleanupEraseAnywayCopy": "The device may remain active on your Matrix account. Erasing now removes local messages, encryption keys, and saved credentials from this computer and cannot be undone.",
  "gate.cleanupEraseAnywayConfirm": "Erase local data anyway",
  "gate.cleanupResettingLocal": "Device removed. Erasing local data…",
  "gate.cleanupErasingLocal": "Erasing local data while the remote device may remain…",
  "gate.cleanupLocalFailed": "The local data could not be erased. The cleanup can be retried safely.",
  "gate.cleanupRetryLocal": "Retry erasing local data",
  "gate.cleanupCommandFailed": "Device cleanup failed. Please try again.",
  "gate.resetForNewDevice": "Reset local data and sign in as a new device",
  "gate.resetForNewDeviceConfirm": "Reset this session's local data and sign in again with a new device ID? This removes the local encrypted store, cached history, and saved credentials on this computer. It does not remove messages from the homeserver. This cannot be undone.",
  "gate.signOut": "Sign out",
  "gate.migrateOffer": "Migrate from Element instead",
  "gate.migrateOfferCopy": "Already have history in Element or Element X? Bring it over before you create a new backup.",
  "gate.secureBackupTitle": "Secure backup required",
  "gate.secureBackupChecking": "Checking the backup of your decryption keys on the homeserver…",
  "gate.secureBackupInactive": "Secure backup status is unavailable. Encrypted messaging stays locked until it can be checked.",
  "gate.secureBackupNeedsRecovery": "Recover your existing secure backup to continue.",
  "gate.secureBackupRecoveryKey": "Secure backup recovery key",
  "gate.secureBackupRecover": "Recover secure backup",
  "gate.secureBackupSetupTitle": "Set up secure backup",
  "gate.secureBackupSetupCopy": "Create and protect a Secure Backup before encrypted messaging is available. Your recovery key will be shown on screen so you can copy it or save it to a file.",
  "gate.secureBackupPassphrase": "Secure backup passphrase",
  "gate.secureBackupRecoveryKeyDestination": "Recovery key destination",
  "gate.secureBackupRecoveryKeyTitle": "Your recovery key",
  "gate.secureBackupRecoveryKeyCopy": "Store this recovery key somewhere safe, such as a password manager. You need it to read encrypted messages on a new device or after signing out.",
  "gate.secureBackupCopyRecoveryKey": "Copy",
  "gate.secureBackupRecoveryKeyCopied": "Copied",
  "gate.recoveryKeyKeepFirst": "You will need this key when you change computers or reinstall Koushi. Without it, your past encrypted messages may become unreadable. Save it now: it cannot be shown again.",
  "gate.recoveryKeySaveGuide": "Copy this recovery key, save it in your password manager, and also write a copy on paper. If you lose it, the Koushi project cannot recover it for you.",
  "gate.recoveryKeySaveGuideMacos": "Copy this recovery key, save it in the macOS Passwords app, and also write a copy on paper. If you lose it, the Koushi project cannot recover it for you.",
  "gate.recoveryKeySaveGuideWindows": "Copy this recovery key, save it in Windows Credential Manager or your password manager, and also write a copy on paper. If you lose it, the Koushi project cannot recover it for you.",
  "gate.recoveryKeySaveGuideLinux": "Copy this recovery key, save it in your system's password manager (such as Passwords and Keys or KWallet), and also write a copy on paper. If you lose it, the Koushi project cannot recover it for you.",
  "gate.recoveryKeyPasteNow": "Copied, but not saved yet: paste it into your password manager and write a copy on paper now.",
  "gate.recoveryKeyPasteNowMacos": "Copied, but not saved yet: paste it into the macOS Passwords app and write a copy on paper now.",
  "gate.recoveryKeyPasteNowWindows": "Copied, but not saved yet: paste it into Windows Credential Manager or your password manager and write a copy on paper now.",
  "gate.recoveryKeyPasteNowLinux": "Copied, but not saved yet: paste it into your system's password manager and write a copy on paper now.",
  "gate.newKeyTitle": "Create your recovery key",
  "gate.newKeyCopy": "Your messages are encrypted, and only you hold the key. Koushi makes it now; save it, and you can read your messages on another computer too.",
  "gate.createRecoveryKey": "Create recovery key",
  "gate.addPassphrase": "Also set a passphrase (optional)",
  "gate.enterKeyTitle": "Enter your recovery key",
  "gate.enterKeyCopy": "This account has been used in another app or on another computer. Its recovery key unlocks your encrypted messages here.",
  "gate.noKeyOnAccount": "This account has no recovery key yet. Koushi can make one for you.",
  "gate.noKeyButton": "I'm just starting, or I don't have a key",
  "gate.keepQuestion": "Do you want to keep your past encrypted messages?",
  "gate.keepNothing": "I'm just starting: nothing to keep",
  "gate.keepMessages": "I want to keep them",
  "gate.otherAppQuestion": "Can you still use this account on another device or in another app?",
  "gate.otherAppCopy": "If so, make a new recovery key there, and nothing is lost: open the settings of Koushi, Element or the app you use and look for Encryption. Then enter that key here.",
  "gate.otherAppHaveKey": "I have the new key",
  "gate.otherAppNone": "I can't use any other app",
  "gate.elementTitle": "Element is on this computer",
  "gate.elementCopy": "Koushi can take the keys to your past messages from Element first, and then make a new recovery key. Element must be signed in with this account. It is quit and may be reopened, so anything unsent in it is lost.",
  "gate.elementTake": "Take the keys from Element",
  "gate.elementSkip": "Continue without Element",
  "gate.elementTaking": "Taking the keys from Element…",
  "gate.elementTakingCopy": "This can take a minute or two. Do not use Element until it is done.",
  "gate.elementOtherAccount": "Element is signed in with another account, so no keys were taken.",
  "gate.elementNotStored": "Koushi could not store the keys from Element. Nothing else was changed.",
  "gate.elementTaken": "Keys to past messages taken from Element: {count}",
  "gate.startOverKeysAfterElement": "Keys saved on the server: {count}. They will be deleted. Messages whose keys Element did not have become unreadable.",
  "gate.openKeyFile": "Open a saved key file…",
  "gate.keyFileUnusable": "This file does not contain a recovery key.",
  "gate.keepKeyHere": "Also keep it on this computer",
  "gate.keepKeyHereHint": "You can then sign in here again without typing it. Turn this off on a computer you share. If the computer is lost, so is this copy.",
  "gate.useKeptKey": "Use the key kept on this computer",
  "gate.copyAndOpenPasswords": "Copy and open Passwords",
  "settings.recoveryKeyOnlyOnce": "A recovery key is shown only when it is made. If you no longer have yours, make a new one; the old one then stops working.",
  "settings.keptKey": "Your recovery key is kept on this computer.",
  "settings.keptKeyNone": "Your recovery key is not kept on this computer.",
  "settings.keptKeyFailed": "Koushi could not use this computer's secure storage for the recovery key.",
  "settings.keptKeyRemove": "Remove from this computer",
  "settings.keptKeyRemoveTitle": "Remove the recovery key from this computer?",
  "settings.keptKeyRemoveBody": "The key itself keeps working. Make sure that you have it somewhere else: Koushi cannot show it again.",
  "settings.signOutKeepKey": "Leave the recovery key on this computer",
  "keyQuestion.title": "Do you still know where your recovery key is?",
  "keyQuestion.copy": "You need it to read past messages if this computer breaks or is lost. A copy kept only on this computer does not help then.",
  "keyQuestion.yes": "Yes, I have it",
  "keyQuestion.no": "No, make a new one…",
  "keyQuestion.later": "Later",
  "keyQuestion.count": "Asked once a week, {number} of {total}",
  "timeline.jumpToDate": "Jump to date and time",
  "timeline.jumpToDateCopy": "Shows the message nearest to this time.",
  "timeline.jumpToDateGo": "Show",
  "gate.startOverTitle": "Set up encryption from the beginning",
  "gate.startOverCopy": "Koushi makes a new recovery key for this account. Past encrypted messages may become unreadable, and your other devices must be verified again. Your rooms and people stay.",
  "gate.startOverKeys": "Keys to past messages saved on the server: {count}. They will be deleted. Do you really want to start over?",
  "gate.startOverKeysUnknown": "Koushi could not check whether the server holds keys to past messages of this account. If it does, they will be deleted.",
  "gate.startOver": "Make a new recovery key",
  "gate.startOverAnyway": "Delete them and make a new key",
  "gate.startOverPassword": "Enter your account password to confirm that it is you.",
  "gate.startOverConfirm": "Continue",
  "gate.startOverBrowserTitle": "Approve in your browser",
  "gate.startOverBrowserCopy": "Open your account's page and approve the reset there. You may have to sign in once more. Koushi goes on by itself after that.",
  "gate.startOverOpenPage": "Open the page",
  "gate.startOverNoPage": "This server did not say where to approve the reset. Open the server's account page in your browser and approve it there, then continue.",
  "gate.startOverWaiting": "Waiting for your approval in the browser…",
  "gate.startOverWorking": "Setting up encryption…",
  "gate.startOverRefused": "The server did not accept the confirmation. Nothing was changed.",
  "gate.startOverTimedOut": "The approval did not arrive in time. Nothing was changed.",
  "gate.startOverFailed": "Encryption could not be set up. Check your connection and try again.",
  "gate.startOverNotTrusted": "The server reported success, but this device is still not verified. Try again.",
  "gate.deviceWaitTitle": "Confirm on your other device",
  "gate.deviceFailed": "The other device could not confirm this one. Enter your recovery key instead.",
  "gate.deviceMismatchTitle": "The emoji did not match",
  "gate.deviceMismatchCopy": "The devices may have been answering different requests, or someone may be interfering. This device was not verified.",
  "gate.deviceRetry": "Try the other device again",
  "gate.secureBackupRecoveryKeyCopyFailed": "Could not copy the recovery key. Select it and copy it manually.",
  "gate.secureBackupSaveRecoveryKeyToFile": "Save to file…",
  "gate.secureBackupRecoveryKeySavedToFile": "Recovery key saved to file.",
  "gate.secureBackupRecoveryKeySaveFailed": "Could not save the recovery key to a file. Choose a new file name and try again.",
  "gate.secureBackupRecoveryKeyLost": "Your recovery key was not confirmed as saved, and for security it cannot be shown again. Create a new recovery key to continue.",
  "gate.secureBackupResetRecoveryKey": "Create new recovery key",
  "gate.secureBackupResetRecoveryKeyTitle": "Create a new recovery key?",
  "gate.secureBackupResetRecoveryKeyWarning": "This creates a NEW recovery key for your account. Your previous recovery key and security phrase will stop working, including in other Matrix clients. Save the new key when it is shown.",
  "gate.secureBackupResetRecoveryKeyConfirm": "Yes, create a new recovery key",
  "gate.secureBackupSetup": "Set up secure backup",
  "gate.secureBackupExplicitDisabledTitle": "Secure backup was disabled",
  "gate.secureBackupExplicitDisabledCopy": "Koushi requires Secure Backup on this account. Re-enabling creates the account's backup, and the other Matrix clients signed in to this account need its recovery key before they can read encrypted history.",
  "gate.secureBackupReenable": "Re-enable secure backup",
  "gate.secureBackupReenableConfirm": "Confirm re-enable",
  "gate.secureBackupCreating": "Creating secure backup…",
  "gate.secureBackupDeliveryTitle": "Save your recovery key",
  "gate.secureBackupDeliveryRequired": "Save the recovery key — copy it or save it to a file — before continuing.",
  "gate.secureBackupRecoveryKeyConfirmFailed": "Your confirmation could not be saved. The key is still valid; choose \"I saved the recovery key\" again.",
  "gate.secureBackupUploading": "Uploading existing encrypted keys…",
  "gate.secureBackupPendingZero": "No encrypted keys remain to upload.",
  "gate.secureBackupPendingOne": "Uploading existing encrypted keys: 1 remaining.",
  "gate.secureBackupPendingTwoToTen": "Uploading existing encrypted keys: 2–10 remaining.",
  "gate.secureBackupPendingElevenToOneHundred": "Uploading existing encrypted keys: 11–100 remaining.",
  "gate.secureBackupPendingOverOneHundred": "Uploading existing encrypted keys: more than 100 remaining.",
  "gate.secureBackupPendingUnknown": "Uploading existing encrypted keys: remaining count unavailable.",
  "gate.secureBackupRetrying": "Retrying secure backup…",
  "gate.secureBackupFailureNetwork": "Secure backup could not reach the server.",
  "gate.secureBackupFailureRateLimited": "Secure backup requests are being limited. Try again later.",
  "gate.secureBackupFailureInvalidRecoveryKey": "That recovery key could not unlock the existing secure backup.",
  "gate.secureBackupFailureBackupKeyMismatch": "The local backup key does not match the existing secure backup.",
  "gate.secureBackupFailureSecretStorageIncomplete": "This device's secure storage is incomplete.",
  "gate.secureBackupFailureArtifactDelivery": "The recovery key could not be delivered to the selected destination.",
  "gate.secureBackupFailureForbidden": "This account is not allowed to use secure backup.",
  "gate.secureBackupFailureTimeout": "Secure backup took too long to respond.",
  "gate.secureBackupFailureSdk": "Secure backup failed.",
  "gate.secureBackupFailureServerResponse": "The homeserver reported a problem with secure backup.",
  "gate.secureBackupFailureUnauthorized": "The homeserver rejected the sign-in for secure backup.",
  "gate.secureBackupDetailNoResponse": "The homeserver could not be reached, so this secure backup request never received a response.",
  "gate.secureBackupDetailTimeout": "The homeserver did not answer this secure backup request in time.",
  "gate.secureBackupDetailFirstSync": "Koushi is still waiting for its first sync response. No Secure Backup request has been attempted.",
  "gate.secureBackupDetailHttpStatus": "The homeserver answered this secure backup request with an error (HTTP {status}).",
  "gate.secureBackupDetailHttpResponse": "The homeserver answered this secure backup request with an error.",
  "gate.secureBackupDetailLocal": "Secure backup could not be prepared on this device.",
  "gate.secureBackupActionRetry": "Check your connection, then retry.",
  "gate.secureBackupActionWaitAndRetry": "Wait a few minutes, then retry.",
  "gate.secureBackupActionRetryLater": "Try again in a few minutes.",
  "gate.secureBackupActionSignInAgain": "Sign out and sign in again.",
  "gate.secureBackupActionContactAdmin": "Ask your homeserver administrator to check secure backup.",
  "gate.secureBackupActionLocalRetry": "Retry; if it keeps failing, sign out and sign in again.",
  "gate.secureBackupRetry": "Retry secure backup",
  "gate.secureBackupDiagnostics": "Open secure backup diagnostics",
  "gate.secureBackupCommandFailed": "Secure backup action failed. Try again.",
  "gate.secureBackupRuntimeDegraded": "Secure Backup is temporarily degraded. Drafts, receiving, and local decryption remain available while Koushi retries; the notice beside the message box says whether sending is available.",
  "gate.secureBackupRuntimeBlocked": "Secure Backup is unavailable and Koushi cannot reach it on its own. Drafts, receiving, and local decryption remain available; sending resumes only after a re-check confirms the backup is ready.",
  "slidingSync.blockedTitle": "Simplified Sliding Sync is required",
  "slidingSync.unsupported": "This homeserver does not support Simplified Sliding Sync.",
  "slidingSync.unreachable": "Koushi could not reach this homeserver to verify Simplified Sliding Sync support.",
  "slidingSync.invalidResponse": "This homeserver returned an invalid Simplified Sliding Sync capability response.",
  "slidingSync.changeHomeserver": "Change homeserver",
  "gate.failureCancelled": "Verification was cancelled.",
  "gate.failureForbidden": "Verification was not permitted.",
  "gate.failureNoProof": "No proof method is available.",
  "gate.failureSdk": "Verification failed.",
  "gate.verificationCommandFailed": "Verification command failed. Please try again.",
  "gate.rejectNoProof": "This existing identity has no acceptable proof method.",
  "gate.rejectUser": "This session was rejected.",
  "space.allRooms": "All rooms",
  "space.canonicalName": "Matrix name",
  "space.canonicalNameHint": "Shared on Matrix with everyone in the Space.",
  "space.childRooms": "Child rooms",
  "space.names": "Names",
  "space.nameUnset": "Not set",
  "space.directMessages": "Direct Messages",
  "space.invite": "Invite",
  "space.localIcon": "Local icon",
  "space.localIconHint": "Shown only on this device, in the Space list when the Space has no picture.",
  "space.editLocalIcon": "Edit local icon",
  "space.saveLocalIcon": "Save local icon",
  "space.clearLocalIcon": "Clear local icon",
  "space.localPresentationFailed": "Could not save this on this device. Try again.",
  "space.localIconPlaceholder": "Emoji or short text",
  "space.localName": "Local name",
  "space.localNameHint": "Shown only on this device. Clear it to show the Matrix name again; the local icon is kept.",
  "space.editLocalName": "Edit local name",
  "space.saveLocalName": "Save local name",
  "space.clearLocalName": "Clear local name",
  "space.localNamePlaceholder": "Space label on this device",
  "space.noUnread": "No unread",
  "space.roomMembership": "Room membership",
  "space.spacePreferences": "Space preferences",
  "space.moveUp": "Move up",
  "space.moveDown": "Move down",
  "space.description": "Description",
  "space.noDescription": "No description",
  "space.descriptionShowMore": "Show more",
  "space.descriptionShowLess": "Show less",
  "space.editDescription": "Edit description",
  "space.saveDescription": "Save description",
  "space.clearDescription": "Clear description",
  "space.descriptionShared": "Shared with everyone in this Space.",
  "space.descriptionLoading": "Loading description…",
  "space.descriptionNoPermission": "Your role in this Space does not let you change the description.",
  "space.access": "Access",
  "space.accessScope": "Access decides who can join this Space. It does not change the rooms inside it, their history or encryption, or whether the Space is listed in the server's room directory.",
  "space.accessCurrent": "Current access",
  "space.accessLoading": "Checking who can join…",
  "space.accessPublic": "Public — anyone can join",
  "space.accessInvite": "Private — invitation required",
  "space.accessKnock": "Ask to join — a member must accept each request",
  "space.accessRestricted": "Members of specific Spaces can join; everyone else needs an invitation",
  "space.accessKnockRestricted": "Members of specific Spaces can join; everyone else can ask to join",
  "space.accessPrivate": "Uses the reserved “private” join rule",
  "space.accessUnknown": "Uses a join rule this app does not recognise",
  "space.accessCheckingPermission": "Checking whether you can change who can join…",
  "space.accessNoPermission": "You can see who can join, but your role in this Space does not let you change it.",
  "space.accessMakePublic": "Make public",
  "space.accessMakePrivate": "Make private",
  "space.accessConfirmPublic": "Anyone with the Space's address or link will be able to join without an invitation. Its rooms keep their own access settings, and the Space is not added to the room directory.",
  "space.accessConfirmPrivate": "New members will need an invitation. People already in the Space stay members, and its rooms keep their own access settings.",
  "space.accessReplacesRule": "This replaces the current rule: {rule}.",
  "space.accessSaving": "Saving who can join…",
  "space.accessSaved": "Who can join has been updated.",
  "space.accessFailed": "Couldn't change who can join. Try again.",
  "space.accessForbidden": "You no longer have permission to change who can join.",
  "space.summary": "Space summary",
  "sync.failed": "Failed",
  "sync.failedWithReason": "Sync failed: {reason}",
  "sync.reasonAuth": "Sign-in required",
  "sync.reasonHttp": "Network issue",
  "sync.reasonInternal": "Internal error",
  "sync.reasonNetworkError": "Network issue",
  "sync.reasonNetworkOffline": "Network offline",
  "sync.reasonStalled": "Sync keeps failing; retrying less often",
  "sync.reasonStore": "Local store issue",
  "sync.reconnecting": "Reconnecting",
  "sync.reconnectingWithReason": "Sync reconnecting: {reason}",
  "sync.running": "Running",
  "sync.starting": "Starting",
  "sync.stopped": "Stopped",
  "shortcut.activateButton": "Activate focused control",
  "shortcut.cancelAutocomplete": "Cancel autocomplete",
  "shortcut.cancelReplyOrEdit": "Cancel reply or edit",
  "shortcut.categoryAccessibility": "Accessibility",
  "shortcut.categoryAutocomplete": "Autocomplete",
  "shortcut.categoryComposer": "Composer",
  "shortcut.categoryNavigation": "Navigation",
  "shortcut.categoryRoom": "Room",
  "shortcut.categoryRoomList": "Room List",
  "shortcut.closeDialogOrMenu": "Close dialog or menu",
  "shortcut.collapseRoomListSection": "Collapse section",
  "shortcut.composerSendShortcut": "Composer send shortcut",
  "shortcut.enterSends": "Enter sends",
  "shortcut.expandRoomListSection": "Expand section",
  "shortcut.filterRooms": "Find rooms",
  "shortcut.formatBold": "Bold",
  "shortcut.formatCode": "Code",
  "shortcut.formatItalics": "Italics",
  "shortcut.formatLink": "Insert link",
  "shortcut.formatQuote": "Quote",
  "shortcut.togglePreview": "Switch between writing and preview",
  "shortcut.noteTogglePreviewAdapted": "Element has no Markdown preview; the key follows GitHub's Write/Preview toggle.",
  "shortcut.goHome": "Go home",
  "shortcut.jumpToFirstMessage": "Jump to first message",
  "shortcut.jumpToLatestMessage": "Jump to latest message",
  "shortcut.jumpToOldestUnread": "Jump to oldest unread",
  "shortcut.modEnterSends": "{shortcut} sends",
  "shortcut.newLine": "New line",
  "shortcut.nextAutocompleteSelection": "Next autocomplete option",
  "shortcut.nextLandmark": "Next landmark",
  "shortcut.nextRoomInList": "Next room in list",
  "shortcut.nextVisitedRoomOrSpace": "Forward",
  "shortcut.noteCallsDeferred": "Calls are out of scope for this milestone.",
  "shortcut.noteGoHomeAdapted": "macOS uses Ctrl+Shift+H in some Matrix clients; this prototype keeps one cross-platform row.",
  "shortcut.noteUploadUiDeferred": "Upload UI is not implemented yet.",
  "shortcut.openAppSettings": "App Settings",
  "shortcut.parityAdapted": "adapted",
  "shortcut.parityDeferred": "deferred",
  "shortcut.parityNotApplicable": "not applicable",
  "shortcut.paritySame": "same",
  "shortcut.previousAutocompleteSelection": "Previous autocomplete option",
  "shortcut.previousLandmark": "Previous landmark",
  "shortcut.previousRoomInList": "Previous room in list",
  "shortcut.previousVisitedRoomOrSpace": "Back",
  "shortcut.searchInRoom": "Search in room",
  "shortcut.selectNextRoom": "Next room",
  "shortcut.selectNextUnreadRoom": "Next unread room",
  "shortcut.selectPreviousRoom": "Previous room",
  "shortcut.selectPreviousUnreadRoom": "Previous unread room",
  "shortcut.selectRoomInRoomList": "Select room",
  "shortcut.sendMessage": "Send message",
  "shortcut.shortcutKeys": "{label} shortcut",
  "shortcut.showKeyboardSettings": "Keyboard settings",
  "shortcut.scrollTimelineDown": "Scroll timeline down",
  "shortcut.scrollTimelineUp": "Scroll timeline up",
  "shortcut.toggleFullscreen": "Toggle fullscreen",
  "shortcut.zoomIn": "Zoom in",
  "shortcut.zoomOut": "Zoom out",
  "shortcut.resetZoom": "Reset zoom",
  "shortcut.toggleMicrophone": "Toggle microphone in call",
  "shortcut.toggleRightPanel": "Toggle right panel",
  "shortcut.toggleSpacePanel": "Toggle space panel",
  "shortcut.uploadFile": "Upload file",
  "timeline.conversation": "Conversation timeline",
  "timeline.conversationStart": "Start of conversation",
  "timeline.openReplacementRoom": "Open replacement room",
  "timeline.notice.roomCreate": "created the room",
  "timeline.notice.roomTopicSet": "set the room topic to {value}",
  "timeline.notice.roomTopicChanged": "changed the room topic to {value}",
  "timeline.notice.roomTopicRemoved": "removed the room topic",
  "timeline.notice.roomAvatarChanged": "changed the room avatar",
  "timeline.notice.roomAvatarRemoved": "removed the room avatar",
  "timeline.notice.roomThirdPartyInvite": "invited {value}",
  "timeline.notice.roomUpgraded": "replaced this room",
  "timeline.notice.malformedEvent": "This event could not be read.",
  "timeline.notice.unsupportedMessage": "This message cannot be displayed yet.",
  "timeline.notice.unableToDecrypt": "Unable to decrypt message",
  "timeline.notice.poll": "Poll (viewing and voting are not available yet)",
  "timeline.notice.liveLocation": "Live location (not available yet)",
  "timeline.notice.call": "Call (not available in Koushi)",
  "timeline.notice.roomPowerLevels": "updated room permissions",
  "timeline.notice.roomGuestAccess": "updated guest access",
  "timeline.notice.roomEncryption": "enabled room encryption",
  "timeline.notice.spaceParent": "updated the parent space",
  "timeline.notice.roomJoinRules": "updated join rules",
  "timeline.notice.roomHistoryVisibility": "updated history visibility",
  "timeline.notice.roomPinnedEvents": "updated pinned messages",
  "timeline.notice.roomPinnedEventPinned": "pinned a message",
  "timeline.notice.roomPinnedEventUnpinned": "unpinned a message",
  "timeline.notice.profileDisplayNameChanged": "{sender} changed their display name",
  "timeline.notice.profileAvatarChanged": "{sender} changed their profile picture",
  "timeline.notice.profileDisplayNameAndAvatarChanged": "{sender} changed their display name and profile picture",
  "timeline.notice.profileUpdated": "{sender} updated their room profile",
  "timeline.noticeGroupToggle": "{count} similar notices",
  "timeline.notice.roomNameSet": "set the room name to {newName}",
  "timeline.notice.roomNameChanged": "changed the room name from {oldName} to {newName}",
  "timeline.notice.roomNameRemoved": "removed the room name",
  "timeline.notice.roomNameChangedGeneric": "changed the room name",
  "timeline.editedMessage": "Edited",
  "timeline.latestReplyAt": "Latest reply",
  "timeline.timestampToday": "Today",
  "timeline.timestampYesterday": "Yesterday",
  "accessToken.title": "Access token",
  "accessToken.explanation": "Use the current session token with Matrix tools. This does not create a device. Authentication may rotate or expire. The token does not include encryption keys or message history.",
  "accessToken.clipboardWarning": "Copied tokens stay on the clipboard until overwritten.",
  "accessToken.reveal": "Reveal",
  "accessToken.hide": "Hide",
  "accessToken.copy": "Copy",
  "accessToken.loading": "Loading…",
  "accessToken.copied": "Copied",
  "accessToken.failed": "Could not retrieve the access token.",
  "accessToken.copyFailed": "Could not copy the access token.",
  "accessToken.unavailable": "Unlock the current session to access its token.",
  "timeline.editMessage": "Edit message",
  "timeline.editBody": "Edit message body",
  "timeline.loading": "Loading",
  "timeline.gapRepairing": "Repairing missing messages…",
  "timeline.gapRepairFailed": "Some messages are still missing.",
  "timeline.threadRootNotVisible":
    "The original thread message isn't visible to you. It may have been sent before you joined.",
  "timeline.messagesTab": "Messages",
  "timeline.openingThread": "Opening thread",
  "timeline.threadLoadFailed": "Couldn't load this thread.",
  "timeline.threadRetry": "Retry",
  "timeline.presenceAway": "Away",
  "timeline.presenceOffline": "Offline",
  "timeline.presenceOnline": "Online",
  "timeline.addReaction": "Add reaction",
  "timeline.quickReactions": "Quick reactions",
  "timeline.quickReactWith": "React with {reaction}",
  "timeline.moreReactions": "More reactions",
  "timeline.reactionSummary": "Reaction {key}, count {count}",
  "timeline.reactionPicker": "Choose reaction",
  "timeline.reactionOption": "React with {emoji}",
  // #2111: the dialog that lists everyone who reacted with one key.
  "timeline.reactionSenders": "Reacted with {key}",
  "timeline.reactionSenderOverflow": "{count} more",
  "timeline.reactionSenderUnknown": "{count} people",
  "timeline.readBy": "Read by {count}",
  "timeline.readReceiptOverflow": "{count} more",
  "timeline.readReceiptFailed": "Could not load the reader list. Please try again.",
  "timeline.readMarker": "Read up to here",
  "timeline.readStateSyncing": "Syncing read state",
  "timeline.readStateNotSynced": "Read state not synced",
  "timeline.readStateReasonAuthentication": "authentication required",
  "timeline.readStateReasonRateLimited": "rate limited",
  "timeline.readStateReasonTimeout": "timed out",
  "timeline.readStateReasonTransport": "connection failed",
  "timeline.readStateReasonServer": "server failed",
  "timeline.readStateReasonCapacity": "too many pending read updates",
  "timeline.readStateReasonSdk": "local client error",
  "timeline.unreadMarker": "Unread messages",
  "timeline.jumpToFirstUnread": "Jump to first unread, {count} unread",
  "timeline.jumpToBottom": "Jump to bottom, {count} new messages",
  "timeline.olderMessages": "Older messages",
  "timeline.latest": "Latest",
  "timeline.navigation": "Timeline navigation",
  "timeline.saveEdit": "Save edit",
  "timeline.cancelEdit": "Cancel edit",
  "timeline.redactMessage": "Redact message",
  "timeline.redactMessageConfirm": "Delete this message for everyone in this room? This cannot be undone.",
  "timeline.redactedMessage": "Message deleted",
  "timeline.revealSpoiler": "Reveal spoiler",
  "timeline.pinMessage": "Pin message",
  "timeline.spoiler": "Spoiler",
  "timeline.unpinMessage": "Unpin message",
  "timeline.pinnedMessages": "Pinned messages",
  "timeline.pinnedMessagesCount": "Pinned · {count}",
  "timeline.pinnedMessage": "Pinned message",
  "timeline.pinnedMessagesEmpty": "No pinned messages",
  "timeline.pinnedEventUnableToDecrypt": "Unable to decrypt this message",
  "timeline.pinnedEventUnavailable": "Pinned message unavailable",
  "timeline.replyQuoteFailed": "Couldn't load the original message",
  "timeline.replyQuoteKindAudio": "Audio",
  "timeline.replyQuoteKindFile": "File",
  "timeline.replyQuoteKindImage": "Image",
  "timeline.replyQuoteKindSticker": "Sticker",
  "timeline.replyQuoteKindVideo": "Video",
  "timeline.replyQuoteLoading": "Loading original message…",
  "timeline.replyQuoteMissing": "Original message unavailable",
  "timeline.replyQuoteUnavailable": "Original message unavailable",
  "timeline.replyQuoteUnknownSender": "Unknown sender",
  "timeline.replyQuoteUnsupported": "Unsupported message",
  "timeline.replyQuoteThumbnailOpen": "Open image from {sender}",
  "timeline.openOriginalMessage": "Open original message",
  "timeline.replyToMessage": "Reply to message",
  "timeline.replyInThread": "Reply in thread",
  "timeline.messageActions": "Message actions",
  "timeline.copyMessage": "Copy message",
  "timeline.copyCode": "Copy code",
  "timeline.copyPermalink": "Copy permalink",
  "timeline.viewSource": "View source",
  "timeline.removeMessage": "Remove",
  "timeline.requestRoomKey": "Request keys and retry",
  "timeline.importElementKeys": "Import keys from Element…",
  "historyKeys.request": "Request decryption keys for past messages",
  "historyKeys.requestAll": "Request keys from everyone",
  "historyKeys.requested": "Requested",
  "historyKeys.sending": "Requesting…",
  "historyKeys.retry": "Retry",
  "historyKeys.explanation": "Keys are shared when a responding member’s Koushi comes online. Manual user verification is not required. Element X does not respond to this request.",
  "historyKeys.troubleshooting": "Troubleshooting",
  "historyKeys.warning": "This requests available shared-history keys from every eligible member, including in large rooms. Keys already shared cannot be revoked.",
  "historyKeys.verify": "Device security checks failed. Check that each device is signed by its owner, is not blocked, and has no previously verified identity change.",
  "historyKeys.network": "The request could not be sent. Check the connection and retry.",
  "historyKeys.limit": "The recovery limit was reached. Some keys may still be missing.",
  "historyKeys.membership": "Room membership changed. Join the room and retry.",
  "historyKeys.visibility": "This room does not currently allow sharing past history.",
  "historyKeys.noRecipients": "No eligible recipients were found.",
  "historyKeys.rateLimit": "Wait a minute before retrying.",
  "historyKeys.storage": "The encrypted store could not be used.",
  "historyKeys.invalid": "The response could not be validated.",
  "timeline.keyRequestToast": "Decryption key requested",
  "timeline.keyRequestAwaiting": "Waiting for the decryption key…",
  "timeline.keyRequestStillWaiting": "No response yet. Another device may be offline; it may decrypt later.",
  "timeline.keyRequestWithheld": "The decryption key could not be obtained.",
  "timeline.keyRequestUnavailable": "The requested device does not have this decryption key.",
  "timeline.keyRequestUnauthorised": "Sharing the decryption key was not permitted.",
  "timeline.keyRequestUnverified": "This device is unverified, so the key was not shared.",
  "timeline.keyRequestBlacklisted": "This device is excluded from key sharing.",
  "timeline.keyRequestRecovered": "Decryption key received",
  "timeline.recoveryCheckingLocal": "Checking this device for the key…",
  "timeline.recoveryCheckingBackup": "Checking your Secure Backup…",
  "timeline.recoveryRequestingDevices": "Requesting the key from your verified devices…",
  "timeline.recoveryRepairingOlm": "Repairing encryption sessions…",
  "timeline.recoveryWaitingForKey": "Waiting for the key…",
  "timeline.recoveryRetrying": "Retrying decryption…",
  "timeline.recoveryRecovered": "Recovered",
  "timeline.recoveryTemporarilyFailed": "Recovery will retry automatically.",
  "timeline.recoveryExhausted": "Automatic recovery could not get this key.",
  "timeline.recoveryUnrecoverable": "This key cannot be recovered.",
  "timeline.recoveryGuidanceAnotherDevice": "Open another verified device and retry.",
  "timeline.recoveryGuidanceBackup": "Secure Backup is unavailable or incomplete. Check your backup status and retry.",
  "timeline.recoveryGuidanceSenderMessage": "Ask the sender to send a new message in this room, then retry.",
  "timeline.recoveryGuidanceRepost": "Ask the sender to repost the unreadable content; the original message cannot be restored without its key.",
  "timeline.forwardMessage": "Forward",
  "timeline.messageSource": "Message source",
  "timeline.closeMessageSource": "Close message source",
  "timeline.sourceEventId": "Event ID:",
  "timeline.copyEventId": "Copy event ID",
  "timeline.encryptionDetails": "Encryption details",
  "timeline.megolmSessionFingerprint": "Megolm session fingerprint",
  "timeline.megolmMessageIndex": "Megolm message index",
  "timeline.copyMegolmSessionFingerprint": "Copy Megolm session fingerprint",
  "timeline.megolmRotationReason": "Session change reason",
  "timeline.megolmReasonInitial": "Initial session",
  "timeline.megolmReasonExpiredTime": "Time limit reached",
  "timeline.megolmReasonExpiredMessageCount": "Message limit reached",
  "timeline.megolmReasonMembershipOrDeviceChange": "Membership or device change",
  "timeline.megolmReasonEncryptionSettingsChanged": "Encryption settings changed",
  "timeline.megolmReasonExplicitDiscard": "Manually discarded",
  "timeline.megolmReasonFullMemberListReload": "Member list reloaded",
  "timeline.megolmReasonRoomSubscription": "Room subscription changed",
  "timeline.megolmReasonLimitedSyncResponse": "Limited sync response",
  "timeline.megolmReasonKeyShareFailure": "Key sharing failed before retry",
  "timeline.megolmReasonStoreMissing": "Session record unavailable",
  "timeline.megolmReasonInvalidated": "Session invalidated",
  "timeline.megolmReasonUnknown": "Unknown reason",
  "timeline.megolmReasonNotRetained": "Reason unavailable",
  "timeline.originalEventSource": "Original event source",
  "timeline.copyOriginalEventSource": "Copy original event source",
  "timeline.sourceSender": "Sender",
  "timeline.sourceBody": "Body",
  "timeline.sourceMetadata": "State",
  "timeline.sourceNoBody": "No body",
  "timeline.sourceHasMedia": "Media",
  "timeline.threadComposer": "Thread composer",
  "timeline.threadPlaceholder": "Reply",
  "timeline.unsent": "Unsent",
  "timeline.sending": "Sending",
  "timeline.openFailed": "That message could not be opened",
  "timeline.notSentTextKept": "The message was not sent. Your text is back in the box.",
  "timeline.emptyRoom": "No messages yet",
  "timeline.emptyThread": "Write the first reply to start this thread",
  "timeline.notSent": "Not sent",
  "timeline.sendWaiting": "Waiting to send",
  "timeline.cancelledSend": "Cancelled",
  "timeline.sent": "Sent",
  "timeline.resendSend": "Resend",
  "timeline.deleteSend": "Delete",
  "timeline.cancelSend": "Cancel send",
  "timeline.unsentBar": "Some messages haven't been sent",
  "timeline.resendAll": "Resend all",
  "timeline.cancelAll": "Cancel all",
  "timeline.downloadMedia": "Download {filename}",
  // #1135: prefix of a generated save name for an image whose own name is a
  // generic upload default. Deliberately identical in every locale: it is part
  // of a locale-independent filename, not prose.
  "timeline.downloadDefaultImageName": "Koushi_Image",
  "timeline.encryptedMedia": "Encrypted",
  "timeline.mediaUploadProgress": "{percent}%",
  "timeline.mediaDownloadPending": "Downloading…",
  "timeline.mediaDownloadFailed": "Download failed",
  "timeline.mediaDownloadTooLarge": "Too large to download",
  "timeline.mediaDownloadRetry": "Retry",
  "timeline.mediaOpenFile": "Open file",
  "timeline.mediaTextPreviewOpen": "Preview {filename}",
  "timeline.mediaTextPreviewFailed": "This file cannot be previewed as text.",
  "timeline.mediaDocumentOpen": "Open {filename} as a document",
  "timeline.mediaDocumentContents": "Contents",
  "timeline.mediaDocumentReply": "Reply",
  "timeline.mediaDocumentReplyBlock": "Reply quoting selected section",
  "timeline.mediaDocumentVersion": "v{version}",
  "timeline.mediaDocumentDiffWithPrevious": "Diff with v{version}",
  "timeline.mediaDocumentDiffRegion": "Document diff",
  "timeline.mediaDocumentDiffVersions": "Changes from v{previousVersion} to v{currentVersion}",
  "timeline.mediaDocumentDiffStats": "{added} added, {removed} removed",
  "timeline.mediaDocumentDiffLoading": "Loading diff…",
  "timeline.mediaDocumentDiffEmpty": "No differences between these versions.",
  "timeline.mediaDocumentDiffFailed": "Could not compare these versions.",
  "timeline.mediaPdfPreviewOpen": "Open {filename}",
  "timeline.mediaPdfTooLarge": "Too large to preview",
  "timeline.mediaPlayerTooLarge": "Too large to play here. Save the file to open it.",
  "timeline.mediaPlayerUnsupportedFormat": "This format cannot be played here. Save the file to open it.",
  "timeline.mediaPlayerPlay": "Play",
  "timeline.mediaPlayerPause": "Pause",
  "timeline.mediaPlayerMute": "Mute",
  "timeline.mediaPlayerUnmute": "Unmute",
  "timeline.mediaPlayerSeek": "Playback position",
  "timeline.mediaPlayerVolume": "Volume",
  "timeline.mediaPdfPreviewFailed": "This PDF cannot be previewed.",
  "timeline.pdfViewerPage": "Page {page} of {count}",
  "timeline.pdfViewerPrevious": "Previous page",
  "timeline.pdfViewerNext": "Next page",
  "timeline.pdfViewerZoomIn": "Zoom in",
  "timeline.pdfViewerZoomOut": "Zoom out",
  "timeline.pdfViewerZoomLevel": "Zoom {percent}%",
  "timeline.pdfViewerFitWidth": "Fit to width",
  "timeline.pdfViewerLoading": "Loading PDF…",
  "timeline.pdfViewerThumbnail": "First page of {filename}",
  "timeline.pdfContentPartial": "Some content could not be displayed.",
  "timeline.mediaAudioPlayer": "Audio player for {filename}",
  "timeline.mediaVideoPlayer": "Video player for {filename}",
  "timeline.mediaDetails": "Show media details for {filename}",
  "timeline.mediaDetailsTitle": "Media details",
  "timeline.closeMediaDetails": "Close media details",
  "timeline.threadReplyCountOne": "1 reply",
  "timeline.threadReplyCountMany": "{count} replies",
  "timeline.threadRoot": "Thread root {eventId}",
  "timeline.threadSummaryWithBody": "{count} · {preview}",
  "timeline.threadSummaryWithPreview": "{count} · {sender}: {preview}",
  "timeline.threadSummaryWithSender": "{count} · {sender}",
  "timeline.threadNotificationCount": "Thread unread · {count}",
  "timeline.typingMany": "{count} people are typing",
  "timeline.typingOne": "{user} is typing",
  "timeline.threadReply": "Thread reply",
  "timeline.replyToThreadAuthor": "Reply to {sender}’s post",
  "timeline.openThreadSummary": "Open thread, {summary}",
  "timeline.viewReplies": "View new replies · {count}",
  "workspace.activity": "Activity",
  "workspace.createSpace": "Create space",
  "workspace.explore": "Explore",
  "workspace.homeAttention": "{name}, {unread} unread messages, {invites} invites",
  "workspace.railActivityAbove": "{count} unread messages in Spaces above",
  "workspace.railActivityBelow": "{count} unread messages in Spaces below",
  "workspace.railMentionsAbove": "{count} unread messages in Spaces above, including mentions",
  "workspace.railMentionsBelow": "{count} unread messages in Spaces below, including mentions",
  "workspace.filters": "Filters",
  "workspace.home": "Home",
  "workspace.invites": "Invites",
  "workspace.favourites": "Favourites",
  "workspace.lowPriority": "Low priority",
  "workspace.newDm": "New DM",
  "workspace.notJoined": "Not joined",
  "roomList.membershipInvited": "Invited",
  "roomList.membershipKnocked": "Knock requested",
  "roomList.membershipNotJoined": "Not joined",
  "roomList.membershipUnknown": "Unavailable",
  "roomList.suggested": "Suggested",
  "roomList.suggestedDescription": "Suggested by this Space",
  "space.suggestToMembers": "Suggest to {space} members",
  "space.suggestToMembersFor": "Suggest {room} to {space} members",
  "space.suggestSaving": "Saving…",
  "space.suggestFailed": "Could not update the suggestion: {reason}",
  "suggestedRooms.offerTitle": "Join the suggested rooms in {space}?",
  "suggestedRooms.offerCopy": "The Space suggests these rooms. Nothing is joined unless you choose Join all.",
  "suggestedRooms.listLabel": "Suggested rooms",
  "suggestedRooms.joinAll": "Join all",
  "suggestedRooms.skip": "Skip",
  "suggestedRooms.joining": "Joining…",
  "suggestedRooms.resultTitle": "Some suggested rooms could not be joined",
  "suggestedRooms.resultCopy": "The other suggested rooms were joined.",
  "suggestedRooms.joined": "Joined",
  "suggestedRooms.failed": "Not joined: {reason}",
  "suggestedRooms.done": "Close",
  "workspace.people": "Direct Messages",
  "workspace.rooms": "Rooms",
  "workspace.resizeRoomList": "Resize room list",
  "workspace.resizeRightPanel": "Resize right panel",
  "workspace.scheduledMessages": "Scheduled messages",
  "workspace.search": "Search",
  "workspace.searchEverywhere": "Search everywhere",
  "workspace.searchInRoom": "Search in {roomName}",
  "workspace.searchPlaceholder": "Search in {spaceName}",
  "workspace.searchScope": "Search scope",
  "workspace.spaceInfoSettings": "Space info and settings",
  "workspace.threads": "Threads",
  "workspace.userSettings": "Account Settings",
  "workspace.workspaces": "Workspaces",
  "spaceMembers.title": "Space members",
  "spaceMembers.search": "Search space members",
  "spaceMembers.navLabel": "Members",
  "spaceMembers.navAccessible": "Members, {joined} joined, {childOnly} only in child rooms",
  "spaceMembers.joinedCount": "{count} joined members",
  "spaceMembers.joinedCountOne": "{count} joined member",
  "spaceMembers.sectionJoined": "Space members",
  "spaceMembers.sectionInvited": "Invitation pending",
  "spaceMembers.sectionChildOnly": "Not in Space",
  "spaceMembers.childRoomContext": "In child rooms: {rooms}",
  "spaceMembers.childRoomCountOne": "In {count} child room",
  "spaceMembers.childRoomCount": "In {count} child rooms",
  "spaceMembers.invite": "Invite to Space",
  "spaceMembers.inviting": "Inviting…",
  "spaceMembers.invited": "Invited",
  "spaceMembers.joined": "Joined",
  "spaceMembers.invitePending": "Invitation pending",
  "spaceMembers.inviteFailed": "Invite failed. Try again.",
  "spaceMembers.cancelInvite": "Cancel invitation",
  "spaceMembers.cancelInvitePending": "Cancelling…",
  "spaceMembers.cancelInviteFailed": "Could not cancel the invitation. Try again.",
  "spaceMembers.loadFailed": "Member load failed. Try again.",
  "spaceMembers.inviteSettingsUnavailable": "Invitations are unavailable until space settings load",
  "spaceMembers.inviteOperationPending": "Wait for the current member update to finish",
  "spaceMembers.noResults": "No space members found",
  "spaceMembers.roleSelect": "Role for {name}",
  "spaceMembers.roleUpdateFailed": "Could not update this member's role. Try again.",
  "spaceMembers.roleReload": "Reload roles",
  "spaceMembers.roleConfirmTitle": "Confirm role change",
  "spaceMembers.roleConfirmCopy": "Change {name}'s role to {role}?",
  "spaceMembers.roleConfirmAction": "Confirm role change",
  "threads.empty": "No threads",
  "threads.error": "Could not load threads",
  "threads.loading": "Loading threads…",
  "threads.open": "Open thread",
  "threads.replyCount": "{count} replies",
  "threads.replyCountOne": "{count} reply",
  "threads.openUnreadRoot": "Open unread thread",
  "threads.title": "Threads",
  "settings.searchHistory": "Search history",
  "settings.searchHistoryCrawler": "Crawler",
  "settings.searchHistoryPause": "Pause background work",
  "settings.searchHistoryResume": "Resume background work",
  "settings.searchHistoryRebuild": "Rebuild search database",
  "settings.searchHistoryRebuildConfirm": "Rebuild the search database? This clears the local search index and re-crawls room history.",
  "settings.searchHistoryBudget": "Background work",
  "settings.searchHistoryBudgetDescription": "Search crawling and media prefetch share this budget across all accounts; Off pauses both.",
  "settings.searchHistorySpeed": "Background work speed",
  "settings.searchHistorySpeedStandard": "Standard",
  "settings.searchHistorySpeedFast": "Fast",
  "settings.searchHistorySpeedSlow": "Slow",
  "settings.searchHistorySpeedPaused": "Off",
  "settings.searchHistorySpeedCurrent": "Current",
  "settings.searchHistoryIncludeCaptions": "Index media captions",
  "settings.searchHistoryIncludeFilenames": "Index file names",
  "settings.searchHistoryActivity": "Search crawler activity",
  "settings.searchHistoryIndexingProgress": "Indexing message history... {completed} of {total} rooms",
  "settings.searchHistoryPausedProgress": "Message history indexing is paused. {completed} of {total} rooms indexed",
  "settings.searchHistoryActivitySummary": "{running} running, {waiting} waiting, {queued} queued, {completed} complete, {failed} failed",
  "settings.searchHistoryActivityIdle": "No room is indexing right now.",
  "settings.searchHistoryActivityLastIndexed": "Last indexed {room} {age}.",
  "settings.searchHistoryActivityJustNow": "just now",
  "settings.searchHistoryActivityMinutesAgo": "{count} min ago",
  "settings.searchHistoryActivityHoursAgo": "{count} hr ago",
  "settings.searchHistoryActivityDaysAgo": "{count} d ago",
  "settings.searchHistoryActivityHint": "Processed means timeline events scanned. Indexed means searchable messages written to the local database.",
  "settings.searchHistoryRoomStatus": "Room index status",
  "settings.searchHistoryRoomIdle": "Not started",
  "settings.searchHistoryRoomQueued": "Queued",
  "settings.searchHistoryRoomRunning": "Indexing ({processed} processed, {indexed} indexed)",
  "settings.searchHistoryRoomWaitingForLiveSearch": "Waiting for live search ({processed} processed)",
  "settings.searchHistoryRoomCompleted": "Complete ({indexed} indexed)",
  "settings.searchHistoryRoomFailed": "Failed",
  "settings.searchHistoryStartRoom": "Start",
  "settings.searchHistoryReindexRoom": "Index again",
  "settings.searchHistoryStopRoom": "Stop",
  "settings.searchHistoryRoomUnknown": "Room",
  "historyExport.section": "Download history",
  "historyExport.spaceSection": "Download Space history",
  "historyExport.open": "Download",
  "historyExport.hint": "Save this room's messages and attachments into a folder, with a page you can read in a browser.",
  "historyExport.spaceHint": "Save every room of this Space you have joined, except direct messages, into one folder.",
  "historyExport.title": "Download history",
  "historyExport.spaceTitle": "Download Space history",
  "historyExport.range": "Range",
  "historyExport.rangeAll": "All available history",
  "historyExport.rangePeriod": "Period",
  "historyExport.startDate": "Start date",
  "historyExport.endDate": "End date",
  "historyExport.timeZone": "Dates use the {timeZone} time zone. The end date is included.",
  "historyExport.invalidPeriod": "Choose an end date on or after the start date.",
  "historyExport.availability": "What can be saved depends on your permission to read the history, what the server keeps, and what this device can decrypt.",
  "historyExport.plaintextWarning": "Encrypted messages and attachments are saved unencrypted. Anyone who can open the folder can read them.",
  "historyExport.attachments": "Every attachment is downloaded, one file at a time. A large room can take a long time and use a lot of disk space.",
  "historyExport.resumeHint": "To continue an earlier download, choose its folder.",
  "historyExport.save": "Choose folder and download",
  "historyExport.folderDialogTitle": "Choose where to save the history",
  "historyExport.preparing": "Preparing…",
  "historyExport.roomsProgress": "{done} of {total} rooms done",
  "historyExport.phasePending": "Waiting",
  "historyExport.phaseFetching": "Reading messages: {fetched}",
  "historyExport.phaseAttachments": "Downloading attachments: {done} of {total}",
  "historyExport.phaseRendering": "Writing the page",
  "historyExport.phaseCompleted": "Done: {exported} events, {attachments} attachments",
  "historyExport.phaseSkipped": "Skipped: not joined",
  "historyExport.phaseFailed": "Failed",
  "historyExport.roomFailedNetwork": "The history could not be fetched from the server.",
  "historyExport.roomFailedSdk": "An unexpected error occurred.",
  "historyExport.roomFailedWrite": "The folder could not be written.",
  "historyExport.attachmentsFailed": "{count} attachments could not be downloaded.",
  "historyExport.undecryptable": "{count} events could not be decrypted and were saved without their content.",
  "historyExport.stopping": "Stopping…",
  "historyExport.stop": "Stop",
  "historyExport.continuesInBackground": "Closing this dialog does not stop the download.",
  "historyExport.completed": "Download finished.",
  "historyExport.completedWithFailures": "Download finished. {count} rooms failed.",
  "historyExport.stopped": "Stopped. Finished rooms are kept; choose the same folder to continue.",
  "historyExport.failed": "The download stopped because of an error. Finished rooms are kept.",
  "historyExport.failedInvalidRange": "The period is not valid.",
  "historyExport.failedRoomNotFound": "This room is no longer available.",
  "historyExport.failedSpaceNotFound": "This Space is no longer available.",
  "historyExport.failedDestination": "The folder could not be used.",
  "historyExport.failedManifestMismatch": "This folder holds a different download. Choose another folder.",
  "historyExport.failedWrite": "The folder could not be written.",
  "historyExport.failedNoSpace": "The disk is full. Free some space, then retry.",
  "historyExport.failedNetwork": "The history could not be fetched from the server.",
  "historyExport.failedSdk": "An unexpected error occurred.",
  "historyExport.notStarted": "The download could not start. Try again.",
  "historyExport.busy": "Another download is in progress.",
  "historyExport.retryFailed": "Retry failed rooms",
  "historyExport.resume": "Continue",
  "historyExport.again": "Start a new download",
  "historyExport.periodTooEarly": "Choose dates from 1970 onward.",
  "historyExport.summaryRunning": "Downloading: {done} of {total} rooms done",
  "historyExport.page.edited": "(edited)",
  "historyExport.page.inReplyTo": "In reply to {name}",
  "historyExport.page.replyUnavailable": "In reply to a message outside this download",
  "historyExport.page.threadReply": "Thread reply",
  "historyExport.page.threadRootLink": "Thread start",
  "historyExport.page.redacted": "Message deleted",
  "historyExport.page.undecryptable": "Unable to decrypt this message",
  "historyExport.page.notRetrieved": "not downloaded",
  "historyExport.page.tooLarge": "not downloaded (too large)",
  "historyExport.page.reactions": "Reactions",
  "historyExport.page.timesInZone": "Times are in {timeZone}.",
  "historyExport.page.exportedAt": "Downloaded {date}",
  "historyExport.page.rangeAll": "All available history",
  "historyExport.page.rangePeriod": "{start} to {end}",
  "historyExport.page.roomsHeading": "Rooms",
  "historyExport.page.statusCompleted": "Done",
  "historyExport.page.statusSkipped": "Skipped (not joined)",
  "historyExport.page.statusFailed": "Failed",
  "historyExport.page.statusPending": "Not downloaded yet",
  "historyExport.page.eventsCount": "{count} events",
  "historyExport.page.attachmentsCount": "{count} attachments",
  "historyExport.page.failedAttachmentsCount": "{count} not downloaded",
  "historyExport.page.stateJoined": "{name} joined",
  "historyExport.page.stateLeft": "{name} left",
  "historyExport.page.stateInvited": "{name} invited {target}",
  "historyExport.page.stateRemoved": "{name} removed {target}",
  "historyExport.page.stateBanned": "{name} banned {target}",
  "historyExport.page.stateRenamed": "{name} changed the room name to {value}",
  "historyExport.page.stateTopic": "{name} changed the topic to {value}",
  "historyExport.page.stateAvatar": "{name} changed the room picture",
  "historyExport.page.stateOther": "{name} changed {type}",
};

const ja: Catalog = {
  ...en,
  // #1327: 参加条件の表示語彙。錠前は暗号化だけを意味するため、参加条件は
  // 専用のアイコンとラベルで示す。
  "access.public": "公開",
  "access.inviteOnly": "招待制",
  "access.conditionsApply": "参加条件有",
  "access.spaceMembersCanJoin": "Space参加可",
  "access.canRequest": "参加申請",
  "access.knockRestrictedLabel": "Space/申請",
  "access.privateReserved": "非公開",
  "access.unknown": "不明",
  "access.checking": "確認中",
  "access.publicDescription":
    "公開。誰でも参加できます。メッセージ履歴の閲覧範囲は別の設定です。",
  "access.inviteOnlyDescription":
    "招待制。招待された人のみ参加できます。Space のメンバーでも招待が必要です。",
  "access.inviteOnlyDmDescription": "招待制。招待された人のみ参加できます。",
  "access.conditionsDescription":
    "参加条件有。このルームが定めた参加条件を満たす人、または招待された人が参加できます。",
  "access.spaceMembersCanJoinDescription":
    "Space 参加可。指定 Space のメンバー、または招待された人が参加できます。Space への参加だけではルームに自動参加しません。",
  "access.requestDescription":
    "参加申請。参加を申請でき、メンバーが承認すると参加できます。",
  "access.knockRestrictedDescription":
    "Space/申請。このルームが定めた参加条件を満たす人、または参加申請が承認された人が参加できます。",
  "access.knockRestrictedSpaceDescription":
    "Space/申請。指定 Space のメンバー、または参加申請が承認された人が参加できます。Space への参加だけではルームに自動参加しません。",
  "access.privateReservedDescription":
    "非公開。通常の方法では参加できません。招待があっても参加できない場合があります。",
  "access.unknownDescription": "不明。この参加条件はこのアプリでは認識できません。",
  "access.checkingDescription": "確認中。参加条件をまだ取得できていません。",
  "access.labelSeparator": "、",
  "access.conditionSummarySeparator": " — ",
  "access.allowedRooms": "指定: {rooms}",
  "access.restrictedNoUsableConditionsDescription":
    "参加条件有。有効な参加条件が設定されていません。招待された人のみ参加できます。",
  "access.restrictedNoUsableConditionsCanRequestDescription":
    "Space/申請。有効な参加条件は設定されていませんが、参加申請はできます。",
  "help.title": "Koushiのヘルプ",
  "help.askAi": "このGitHub URLをコピーして、ChatGPTなどのAIにKoushiの使い方を質問してください。利用バージョン、OS、知りたいことを添えてください。",
  "help.copyRepositoryUrl": "GitHub URLをコピー",
  "help.urlCopied": "URLをコピーしました",
  "help.copyFailed": "コピーできませんでした。上のURLを選択してコピーしてください。",
  "settings.categories": "設定カテゴリ",
  "settings.categoryAccount": "アカウント",
  "settings.categorySessions": "セッション",
  "settings.categoryPreferences": "環境設定",
  "settings.categoryHelp": "ヘルプと情報",
  "settings.accountSettings": "アカウント設定",
  "settings.appSettings": "アプリ設定",
  "accountTabs.addAccount": "アカウントを追加",
  "accountTabs.select": "{account}：{status}",
  "accountTabs.restoring": "復元中",
  "accountTabs.authenticating": "サインイン中",
  "accountTabs.needsVerification": "本人確認が必要",
  "accountTabs.ready": "利用可能",
  "accountTabs.inviteCount": "保留中の招待 {count} 件",
  "accountTabs.signedOut": "再サインイン",
  "accountTabs.loggingOut": "サインアウト中",
  "accountTabs.identityMismatch": "このタブは別のアカウントのものです。新しいアカウントは別のタブで追加してください。",
  "accountTabs.error": "アカウントエラー",
  "accountTabs.removeFromList": "{account}を一覧から削除",
  "accountTabs.cancelAddAccount": "アカウントの追加をキャンセル",
  "accountTabs.menuAccountSettings": "アカウント設定…",
  "accountTabs.menuSignOut": "サインアウト…",
  "accountTabs.menuSignOutAndRemove": "サインアウトしてタブを削除…",
  "accountTabs.menuSignInAgain": "再度サインイン",
  "accountTabs.menuRemoveTab": "タブを削除",
  "accountTabs.deviceSummary": "{name}（{deviceId}）",
  "accountTabs.deviceIdOnly": "デバイス {deviceId}",

  "action.add": "追加",
  "action.back": "戻る",
  "action.create": "作成",
  "action.invite": "招待",
  "action.cancel": "キャンセル",
  "action.close": "{title}を閉じる",
  "action.continue": "続行",
  "action.createRoom": "ルームを作成",
  "action.createSpace": "スペースを作成",
  "action.done": "完了",
  "action.restartSync": "同期を再開",
  "action.recover": "復旧",
  "action.recovering": "復旧中",
  "action.report": "報告",
  "action.send": "送信",
  "action.sending": "送信中",
  "activity.highlightBadge": "メンション",
  "activity.loadMore": "アクティビティをさらに読み込む",
  "activity.loading": "アクティビティを読み込み中",
  "activity.resolvingUnread": "最近の履歴を読み込み中…",
  "activity.resolveFailed": "最近の履歴を読み込めませんでした。",
  "activity.retryResolution": "再試行",
  "activity.markAllRead": "すべて既読",
  "activity.markReadFailed": "既読化に失敗しました",
  "activity.markRoomRead": "ルームを既読",
  "activity.noPreview": "メッセージプレビューなし",
  "activity.noRecent": "最近のアクティビティはありません",
  "activity.noUnread": "未読アクティビティはありません",
  "activity.openItem": "{room}のアクティビティを開く",
  "activity.recent": "最近",
  "activity.tabs": "アクティビティ表示",
  "activity.unread": "未読の会話",
  "activity.unreadBadge": "未読",
  "auth.checking": "確認中",
  "auth.checkLoginMethods": "ログイン方法を確認",
  "auth.connecting": "接続中",
  "auth.continue": "続行",
  "auth.createAccount": "アカウントを作成",
  "auth.createAccountHint": "Matrix が初めての方はこちら。リカバリーキーも続けて作成します。",
  "auth.deviceName": "デバイス名",
  "auth.encryptionRecovery": "暗号化リカバリ",
  "auth.failureForbidden": "このアカウントではログイン方法を利用できません",
  "auth.failureInvalidCredentials": "Matrix ID またはパスワードが正しくありません",
  "auth.failureNetwork": "ホームサーバーに接続できませんでした",
  "auth.failureRateLimited": "サインインの試行が多すぎます。しばらく待って再試行してください",
  "auth.failureSdk": "ログイン方法を確認できませんでした",
  "auth.failureStore": "ローカルの暗号化ストアを開けませんでした",
  "auth.failureTimeout": "ログイン方法の確認がタイムアウトしました",
  "auth.failureUnsupported": "対応していないホームサーバーです",
  "auth.cancelBrowserSignIn": "ブラウザーでのサインインを中止",
  "auth.flowPassword": "パスワード",
  "auth.flowSso": "シングルサインオン",
  "auth.flowUnknown": "不明な方法",
  "app.about": "Koushi（光子・格子）について",
  "app.title": "Koushi（光子・格子）",
  "app.versionMismatch.title": "Koushi の再起動が必要です",
  "app.versionMismatch.detail":
    "コンポーネントの同期が取れていないため、このセッションを読み込めませんでした。Koushi を完全に終了してから、もう一度開いてください。",
  "menu.aboutKoushi": "Koushi について",
  "menu.accountSettings": "アカウント設定…",
  "menu.appSettings": "アプリ設定…",
  "action.importElementKeys": "Element から復号鍵を取り込む…",
  "menu.signOut": "サインアウト",
  "accountMenu.signOutAccount": "{account} からサインアウト",
  "accountMenu.accountSettingsFor": "{account} のアカウント設定…",
  "menu.toggleRightPanel": "右パネルを切り替え",
  "menu.koushiHelp": "Koushi ヘルプ",
  "menu.checkForUpdates": "更新を確認…",
  "menu.zoomIn": "拡大",
  "menu.zoomOut": "縮小",
  "menu.actualSize": "実際のサイズ",
  "menu.toggleFullscreen": "全画面を切り替え",
  "menu.file": "ファイル",
  "menu.edit": "編集",
  "menu.view": "表示",
  "menu.help": "ヘルプ",
  "menu.undo": "取り消す",
  "menu.redo": "やり直す",
  "menu.cut": "カット",
  "menu.copy": "コピー",
  "menu.paste": "ペースト",
  "menu.selectAll": "すべてを選択",
  "menu.closeWindow": "ウインドウを閉じる",
  "menu.quit": "Koushi を終了",
  "menu.recreateWebview": "WebView を作り直す（実験機能）",
  "webviewRecreate.deferredAttachment": "WebView の作り直し（実験機能）は行いませんでした。先に添付待ちのファイルを送信するか取り除いてください。",
  "webviewRecreate.deferredDraft": "WebView の作り直し（実験機能）は行いませんでした。下書きを保存中です。少し待ってからもう一度お試しください。",
  "webviewRecreate.deferredNotReady": "WebView の作り直し（実験機能）は行いませんでした。Koushi の準備がまだできていません。少し待ってからもう一度お試しください。",
  "webviewRecreate.deferredSend": "WebView の作り直し（実験機能）は行いませんでした。メッセージを送信中です。送信が終わってからもう一度お試しください。",
  "webviewRecreate.quit": "終了",
  "webviewRecreate.recoveryMessage": "このウィンドウの新しい表示を作れませんでした。アカウント、ルーム、下書きは保存されています。再試行するか、終了して Koushi を開き直してください。",
  "webviewRecreate.recoveryTitle": "WebView の作り直し（実験機能）に失敗しました",
  "webviewRecreate.retry": "再試行",
  "menu.showKoushi": "Koushi を表示",
  "auth.matrixAccount": "Matrixアカウント",
  "auth.matrixDesktop": "Koushi（光子・格子）",
  "auth.noLoginMethods": "ログイン方法がありません",
  "auth.notChecked": "未確認",
  "auth.password": "パスワード",
  "auth.recoveryKey": "リカバリキー",
  "auth.recoverySecret": "リカバリキーまたはセキュリティフレーズ",
  "auth.securityPhrase": "セキュリティフレーズ",
  "auth.sessionLocked": "セッションはロック中",
  "auth.ssoAuthorizationFailed": "シングルサインオンを開始できませんでした",
  "auth.ssoBrowserLaunchFailed": "シングルサインオン用のブラウザーを開けませんでした",
  "auth.ssoInvalidAuthorizationUrl": "シングルサインオンのアドレスが無効です",
  "auth.signIn": "サインイン",
  "auth.supportedRecoveryMethods": "対応している復旧方法",
  "auth.usernameOrMatrixId": "ユーザー名またはMatrix ID",
  "auth.changeServer": "サーバーを変更",
  "auth.continueWithMethod": "{method}で続行",
  "auth.loginFailureMatrixIdHint":
    "Matrix ID（例: @alice:matrix.org）とパスワードを確認してください。",
  "auth.matrixId": "Matrix ID",
  "auth.matrixIdHelp":
    "Matrix IDからサーバーを自動で見つけます。ユーザー名だけの場合は下に表示されたサーバーでサインインします。",
  "auth.matrixIdPlaceholder": "例: @alice:matrix.org",
  "auth.orSignInWithPassword": "またはパスワードでサインイン",
  "auth.passwordSignInUnavailable": "このサーバーはパスワードでのサインインに対応していません。",
  "auth.server": "サーバー",
  "auth.ssoHelp": "ブラウザーが開き、サーバーのページでサインインします。",
  "auth.useServerFromMatrixId": "Matrix IDのサーバーを使う",
  "auth.useOtherServer": "他のサーバーを使う",
  "auth.useDefaultServer": "{server} を使う",
  "composer.attachedFile": "添付ファイル",
  "composer.attachmentFallback": "添付",
  "composer.attachFile": "ファイルを添付",
  "composer.attachFileInput": "ファイル添付入力",
  "composer.bold": "太字",
  "composer.code": "コード",
  "composer.dropFiles": "ファイルをドロップして添付",
  "composer.emoji": "絵文字",
  "composer.emojiClipped": "ウィンドウに合わせて {drawn} に縮小しています（設定したサイズ: {saved}）",
  "composer.emojiList": "絵文字一覧",
  "composer.emojiResize": "絵文字ピッカーのサイズを変更",
  "composer.emojiSizeSaveFailed": "サイズを保存できませんでした。再度サイズを変更してください。",
  "composer.emojiSearch": "絵文字を検索",
  "composer.emojiRecent": "よく使う",
  "composer.italic": "斜体",
  "composer.link": "リンク",
  "composer.list": "リスト",
  "composer.quote": "引用",
  "composer.mathMode": "数式",
  "composer.mathModeOff": "数式モード: OFF",
  "composer.mathModeOn": "数式モード: ON",
  "composer.preview": "プレビュー",
  "composer.previewEmpty": "プレビューする内容がありません",
  "composer.previewNotAvailable": "コマンドはプレビューできません",
  "composer.previewFailed": "プレビューを表示できませんでした",
  "composer.mention": "メンション",
  "composer.inlineMention": "メンション: {label}",
  "composer.mentionLoading": "メンバーを読み込み中…",
  "composer.mentionRoomNotification": "ルーム通知",
  "composer.mentionRoomNotificationDescription": "ルーム全体に通知",
  "composer.mentionSuggestions": "メンション候補",
  "composer.mentionUsers": "ユーザー",
  "composer.messageComposer": "メッセージ入力欄",
  "composer.sendBlockedSecureBackup": "安全なバックアップの準備ができるまで送信できません。",
  "composer.sendBlockedSecureBackupRecheck": "再チェック",
  "composer.sendBlockedSecureBackupSettings": "暗号化の設定",
  "composer.placeholder": "{roomName}にメッセージ",
  "composer.assistantDraftMarker": "{client} が作成した下書きです。送信前に確認してください。",
  "composer.assistantDraftDismiss": "アシスタント表示を消す",
  "composer.replying": "返信中",
  "composer.sendingAs": "{account}として送信",
  "composer.slashCommandUnavailable": "このコマンドはこの入力欄では実行できません。",
  "composer.sendRefusedSecureBackup":
    "Secure Backup の準備ができていないため、送信していません。",
  "composer.sendRefusedInvalidSendState":
    "そのメッセージは送信中か、すでに変更されているため、今は変更できません。",
  "composer.removeAttachment": "添付を削除",
  "composer.cancelReply": "返信をキャンセル",
  "composer.imageCompressionCompressed": "圧縮済み",
  "composer.imageCompressionOriginal": "元の画像",
  "composer.imageCompressionPreviewAlt": "圧縮後の画像プレビュー",
  "composer.imageCompressionSaveDefault": "この選択をデフォルトにする",
  "composer.imageCompressionTitle": "画像を圧縮",
  "upload.captionForFile": "{filename}のキャプション",
  "upload.ask": "確認",
  "upload.clear": "アップロード準備をクリア",
  "upload.compressed": "圧縮",
  "upload.dialogTitle": "添付をアップロード",
  "upload.original": "オリジナル",
  "upload.preparing": "添付を準備中…",
  "upload.fileTooLarge": "「{name}」は {size} あります。1 ファイルの上限は {limit} です。",
  "upload.tooManyFiles": "一度に添付できるのは {count} 件までです。",
  "upload.totalTooLarge": "添付ファイルの合計の上限は {limit} です。",
  "upload.preparationFailed": "添付の準備に失敗しました",
  "upload.preparationFailure.empty": "添付ファイルが空です",
  "upload.preparationFailure.unsupported": "添付ファイルの形式に対応していません",
  "upload.preparationFailure.decode": "画像をデコードできませんでした",
  "upload.preparationFailure.encode": "画像をエンコードできませんでした",
  "upload.preparationFailure.missingPreparedBytes": "準備済みの添付データが見つかりません",
  "upload.retryPreparation": "準備を再試行",
  "upload.useOriginal": "オリジナルを使用",
  "upload.previewAlt": "準備済み添付のプレビュー",
  "upload.previewMode": "プレビュー倍率",
  "upload.previewFit": "全体",
  "upload.previewActualSize": "100%",
  "upload.savings": "{percent}% 削減",
  "upload.sizeChoice": "アップロードサイズ",
  "upload.resizeChoice": "リサイズ",
  "upload.formatChoice": "形式",
  "upload.resizeOriginal": "元のまま",
  "upload.resizeHalf": "1/2",
  "upload.resizeQuarter": "1/4",
  "upload.resizeEighth": "1/8",
  "upload.formatKeep": "そのまま",
  "upload.formatWebp": "WebP",
  "upload.formatJpeg": "JPEG",
  "upload.formatPng": "PNG",
  "upload.outputSummary": "出力結果",
  "upload.recompressing": "再圧縮中…",
  "upload.outputReady": "準備完了",
  "upload.sendAttachments": "添付を送信",
  "window.title": "Koushi（光子・格子）",
  "navigation.failed": "移動に失敗しました。もう一度お試しください。",
  "navigation.failedDismiss": "移動失敗のメッセージを閉じる",
  "navigation.opening": "メッセージを開いています…",
  "context.editMessage": "編集",
  "context.addToFavourites": "お気に入りに追加",
  "context.addToLowPriority": "低優先度に移動",
  "context.ignoreUser": "無視",
  "context.leaveSpace": "スペースから退出…",
  "context.leaveRoom": "ルームから退出…",
  "context.leaveConversation": "会話から退出…",
  "room.leaveConfirmTitle": "{name} から退出しますか？",
  "room.leaveConfirmTitleDm": "{name} との会話から退出しますか？",
  "room.leaveConfirmCopy":
    "{name} が参加中のルーム一覧から削除されます。ホームサーバー上のメッセージは削除されません。非公開ルームの場合、再参加には招待が必要になることがあります。",
  "room.leaveConfirmCopyDm":
    "{name} との会話が参加中のルーム一覧から削除されます。ホームサーバー上のメッセージは削除されません。再開には新しい招待が必要になることがあります。",
  "room.leaveConfirmAction": "ルームから退出",
  "room.leaveConfirmActionDm": "会話から退出",
  "space.leaveConfirmTitle": "{name} から退出しますか？",
  "space.leaveConfirmCopy": "このスペースのルームからも一緒に退出できます。残したルームは参加中のルーム一覧に残ります。サブスペースや未参加のルームは対象外です。",
  "space.leaveConfirmCopyNoRooms": "{name} で参加中のルームはありません。退出するとスペース一覧から削除されます。",
  "space.leaveRoomsChoice": "このスペースのルーム",
  "space.leaveSpaceOnly": "スペースのみ退出",
  "space.leaveAllRooms": "ルーム {count} 件すべてからも退出",
  "space.leaveSelectedRooms": "退出するルームを選ぶ",
  "space.leaveRoomsList": "退出するルーム",
  "space.leaveRoomInOtherSpace": "他のスペースにも含まれています",
  "space.leaveConfirmAction": "スペースから退出",
  "space.leaveConfirmActionWithRooms": "スペースとルーム {count} 件から退出",
  "context.openKeyboardSettings": "キーボードショートカット",
  "context.openRoomInfo": "ルーム情報",
  "context.openSpaceInfo": "スペース情報",
  "context.openThread": "スレッドで返信",
  "context.copySelectedText": "選択したテキストをコピー",
  "context.searchWebForSelectedText": "選択したテキストをDuckDuckGoで検索",
  "context.openUserInfo": "ユーザー情報",
  "context.openUserSettings": "アカウント設定",
  "context.redactMessage": "削除",
  "context.removeFromFavourites": "お気に入りから削除",
  "context.removeFromLowPriority": "低優先度から削除",
  "context.searchInRoom": "ルーム内を検索",
  "context.selectRoom": "開く",
  "context.switchAccount": "アカウントを切り替え",
  "context.reportContent": "コンテンツを報告",
  "context.reportRoom": "ルームを報告",
  "context.reportUser": "ユーザーを報告",
  "context.unignoreUser": "無視解除",
  "dialog.cancel": "キャンセル",
  "dialog.cancelCreate": "作成をキャンセル",
  "dialog.createRoomTitle": "ルームを作成",
  "dialog.createSpaceTitle": "スペースを作成",
  "dialog.encryptedRoom": "暗号化ルーム",
  "dialog.invitedOnlyRoomInSpace": "{spaceName}内の招待専用ルーム：明示的に招待された人だけが参加できます",
  "dialog.inviteCandidates": "招待候補",
  "dialog.inviteHistory": "過去のメッセージ",
  "dialog.inviteHistoryChange": "Room Infoで変更",
  "dialog.inviteHistoryEncryptedShared": "暗号化ルームのため、鍵を共有できなかった過去のメッセージは読めない場合があります。",
  "dialog.inviteHistoryInvited": "招待された時点以降のメッセージを読めます。",
  "dialog.inviteHistoryJoined": "参加した時点以降のメッセージを読めます。",
  "dialog.inviteHistoryShared": "このルームの過去のメッセージも読めます。",
  "dialog.inviteHistoryRecovery": "復旧が完了していません。招待は続行できますが、暗号化履歴の共有が制限される場合があります。",
  "dialog.inviteInvalidMatrixId": "Matrix IDが正しくありません",
  "dialog.invitePeopleTitle": "{name}に招待",
  "dialog.inviteScope": "招待範囲",
  "dialog.inviteSearch": "名前、別名、Matrix ID",
  "dialog.inviteSearchHelp": "DM・ルーム・スペースから読み込み済みのユーザーを検索するか、完全なMatrix IDを入力してください。候補の「招待」を押すと、このスペースへの招待を送信します。",
  "dialog.inviteSearching": "招待候補を検索中…",
  "dialog.inviteSearchFailed": "招待候補の検索に失敗しました。もう一度お試しください。",
  "dialog.invitePerson": "{name}を招待",
  "dialog.inviteNoResults": "招待候補が見つかりません。別の名前か、完全なMatrix IDで検索してください。",
  "dialog.inviteSelectedTargets": "選択中の招待先",
  "dialog.inviteAlreadyInSpace": "既にスペースにいます",
  "dialog.matrixUserId": "MatrixユーザーID",
  "dialog.newDmTitle": "新しいDM",
  "dialog.privateRoom": "非公開ルーム",
  "dialog.publicRoom": "公開ルーム",
  "room.shareUrl": "ルームURL",
  "room.shareLinkCopied": "ルームのリンクをコピーしました。",
  "room.shareLinkCopyFailed": "リンクをコピーできませんでした。URLを選択してコピーしてください。",
  "dialog.roomAddress": "ルームアドレス",
  "dialog.roomAddressInUse": "アドレス {fullAddress} はすでに使われています。アドレスは {server} 上のすべての Space で共通です。ルーム名『{roomName}』はそのままで、ルームアドレスにプロジェクト名や数字などを追加してください。",
  "dialog.roomAddressInUseUnnamed": "アドレス {fullAddress} はすでに使われています。アドレスは {server} 上のすべての Space で共通です。ルームアドレスにプロジェクト名や数字などを追加してください。",
  "dialog.roomAddressChecking": "{address} が使われているか確認しています…",
  "dialog.roomAddressAvailable": "{address} は確認時点では使われていません。予約ではありません。アドレスはルーム作成時にサーバーで確定します。",
  "dialog.roomAddressTaken": "{address} は {server} ですでに使われています。ルーム名はそのままで、アドレスだけを変更してください。",
  "dialog.roomAddressCheckUnknown": "このアドレスが使われているか確認できませんでした。ルームは作成でき、アドレスは作成時にサーバーで確定します。",
  "dialog.roomAddressSuggestion": "候補（未確認）: {address}",
  "dialog.roomAddressUseSuggestion": "このアドレスを使う",
  "dialog.roomAddressScope": "ルーム名は重複してもかまいませんが、このアドレスは {server} 上のすべてのスペースを通じて一意である必要があります。スペース名で始めると重複しにくくなりますが、予約されるわけではありません。",
  "dialog.roomAddressAbout": "ルームアドレスについて ↗",
  "dialog.roomAddressHelp": "このアドレスでルームを見つけたり共有したりできます。# やサーバー名を付けず、ルーム固有の名前だけ入力してください。使用可能かどうかは作成時に確認されます。",
  "dialog.roomAddressPreview": "完全なアドレス: {address}",
  "dialog.roomAddressEmpty": "公開ルームのアドレスを入力してください。",
  "dialog.roomAddressInvalid": "空白、先頭の #、サーバー名を除いたルーム固有の名前を入力してください。長すぎる場合は短くしてください。",
  "dialog.roomAddressPending": "アドレスのプレビューを待っています。",
  "dialog.roomAddressChange": "変更",
  "dialog.roomAddressChangeLabel": "ルームアドレスを変更",
  "dialog.roomAddressNameVsAddress": "名前はルーム一覧に表示されるものです。アドレスは、メッセージやウェブページなどからルームを開くためのリンクです。",
  "dialog.createWhoCanJoin": "参加できる人",
  "dialog.createJoinSpaceMembers": "{spaceName} のメンバー",
  "dialog.createJoinInvite": "招待した人だけ",
  "dialog.createJoinPublic": "誰でも",
  "dialog.createJoinPublicHint": "スペース外の人も含め、誰でも公開ルームディレクトリからこのルームを見つけて参加できます。公開ルームは暗号化されません。",
  "dialog.createJoinKnock": "参加リクエストを送る",
  "dialog.createJoinKnockHint": "誰でも参加リクエストを送れます。ルーム管理者が承認または拒否します。",
  "dialog.createJoinKnockRestricted": "{spaceName} のメンバーはそのまま参加できます。それ以外の人は参加リクエストを送れます",
  "dialog.createEarlierMessages": "過去のメッセージ",
  "dialog.createHistoryShared": "新しいメンバーも過去のメッセージを読める",
  "dialog.createHistoryInvited": "新しいメンバーは招待された時点から読める",
  "dialog.createHistoryWorldReadable": "参加しなくても読めるようにする",
  "dialog.roomTopic": "トピック",
  "dialog.roomVisibility": "ルーム公開範囲",
  "dialog.sendInvite": "招待を送信",
  "dialog.removeInviteTarget": "招待先を削除",
  "dialog.roomName": "ルーム名",
  "dialog.roomNameOptional": "ルーム名（任意）",
  "dialog.roomNameOptionalHelp": "名前を空欄にすると、ルームのアドレスやメンバーに基づく名前が表示されます。名前は後から設定できます。",
  "dialog.spaceName": "スペース名",
  "dialog.startDm": "DMを開始",
  "dialog.reportReasonLabel": "理由",
  "dialog.reportReasonPlaceholder": "報告理由を入力してください",
  "dialog.reportReasonTitle": "報告",
  "dialog.submitCreateRoom": "ルーム作成を実行",
  "dialog.submitCreateSpace": "スペース作成を実行",
  "diagnostics.collecting": "診断情報を収集中…",
  "diagnostics.copied": "診断情報をコピーしました。",
  "diagnostics.copy": "診断情報をコピー",
  "diagnostics.copyFailed": "診断情報をコピーできませんでした。もう一度お試しください。",
  "diagnostics.copying": "診断情報をコピー中…",
  "diagnostics.open": "診断情報を開く",
  "diagnostics.privacyNote": "診断情報には、メッセージ本文、ルーム名やメンバー名、Matrix ID、メールアドレス、ファイルパスなどの個人情報が含まれないように設計されています。内容が長いため、ファイルとして保存し、不具合報告に添付してください。",
  "diagnostics.save": "ファイルに保存…",
  "diagnostics.saveFailed": "診断情報を保存できませんでした。もう一度お試しください。",
  "diagnostics.saved": "診断情報を保存しました。",
  "diagnostics.saving": "診断情報を保存中…",
  "diagnostics.title": "診断情報",
  "emoji.category.people": "顔と人",
  "emoji.category.nature": "動物と自然",
  "emoji.category.foods": "食べ物と飲み物",
  "emoji.category.activity": "アクティビティ",
  "emoji.category.places": "旅行と場所",
  "emoji.category.objects": "物",
  "emoji.category.symbols": "記号",
  "emoji.category.flags": "旗",
  "emoji.noResults": "一致する絵文字がありません",
  "files.empty": "ファイルがありません",
  "files.error": "ファイルを読み込めませんでした",
  "files.filterKinds": "ファイルの種類",
  "files.filterPlaceholder": "ファイル名で絞り込み",
  "files.kind.audio": "音声",
  "files.kind.file": "ファイル",
  "files.kind.image": "画像",
  "files.kind.sticker": "ステッカー",
  "files.kind.video": "動画",
  "files.loading": "ファイルを読み込み中…",
  "files.sort.filename": "ファイル名",
  "files.sort.newestFirst": "新しい順",
  "files.sort.oldestFirst": "古い順",
  "files.sort.sender": "送信者",
  "files.sortLabel": "並び順",
  "files.title": "ファイル",
  "help.learnMore": "詳しく見る",
  "help.userTrust.deviceStateBody":
    "デバイス状態は、そのデバイスが所有者のIDからクロス署名されているかを表します。あなたがそのユーザーを検証済みかどうかとは別です。",
  "help.userTrust.deviceStateTitle": "デバイス状態",
  "help.userTrust.effectiveTrustBody":
    "実効信頼は、ユーザー信頼、デバイス状態、ブロック、IDリセット警告を合わせたKoushiの送信判断です。",
  "help.userTrust.effectiveTrustTitle": "実効信頼",
  "help.userTrust.explain": "ユーザー信頼を説明",
  "help.userTrust.identityResetBody":
    "以前検証済みだったユーザーの現在のIDが変わっています。再検証するか、以前の検証を忘れて未検証として扱ってください。",
  "help.userTrust.identityResetTitle": "IDリセット",
  "help.userTrust.title": "ユーザー信頼モデル",
  "help.userTrust.unverifiedBody":
    "未検証は、別経路で本人確認していない相手の通常状態です。暗号化メッセージは送信できます。",
  "help.userTrust.unverifiedTitle": "未検証",
  "help.userTrust.verifiedBody":
    "検証済みは、QR、絵文字、SASなどを別経路で確認した状態です。高い信頼性が必要な相手に使います。",
  "help.userTrust.verifiedTitle": "検証済み",
  "directory.failureForbidden": "禁止",
  "directory.failureInvalid": "不正",
  "directory.failureNetwork": "ネットワーク",
  "directory.failureNotFound": "見つかりません",
  "directory.failureSdk": "SDKエラー",
  "directory.failureTimeout": "タイムアウト",
  "directory.failureTooLarge": "サイズ超過",
  "directory.guestCanJoin": "ゲスト参加可",
  "directory.join": "参加",
  "directory.joinFailed": "参加に失敗: {reason}",
  "directory.joining": "参加中",
  "directory.joinRoom": "{name}に参加",
  "directory.memberCount": "メンバー {count} 人",
  "directory.memberCountOne": "メンバー {count} 人",
  "directory.noAlias": "正規エイリアスなし",
  "directory.previewAlreadyJoined": "すでに参加しています",
  "directory.previewCancel": "キャンセル",
  "directory.previewFailed": "ルーム情報を取得できません: {reason}",
  "directory.previewInviteOnly": "招待制",
  "directory.previewLoading": "ルーム情報を読み込み中",
  "directory.previewOpenRoom": "開く",
  "directory.previewRestricted": "別のルームのメンバーのみ",
  "directory.previewTitle": "このルームに参加しますか？",
  "directory.previewUnknownJoinRule": "参加条件がサーバから返されませんでした",
  "directory.noResults": "公開ルームが見つかりません",
  "directory.results": "公開ルームの結果",
  "directory.search": "検索",
  "directory.joinSectionTitle": "ルームまたはスペースに参加",
  "directory.addressLabel": "Matrix アドレスまたはリンク",
  "directory.addressPlaceholder": "#room:server または https://matrix.to/#/...",
  "directory.addressHelper": "ルームエイリアス、ルーム ID、matrix.to リンクに対応しています。",
  "directory.preview": "プレビュー",
  "directory.addressIsUser": "これはユーザー ID です。新規 DM から DM を開始してください。",
  "directory.addressNotRecognized": "Matrix アドレスまたはリンクとして認識できません。",
  "directory.searchSectionTitle": "公開ルーム・スペースを検索",
  "directory.searchTermLabel": "検索語",
  "directory.searchServerHelper": "選択したサーバーの公開ディレクトリのみを検索します。",
  "directory.roomBadge": "ルーム",
  "directory.searchFailed": "検索に失敗: {reason}",
  "directory.searching": "検索中",
  "directory.searchPlaceholder": "ルーム名・トピック・ルームのリンク",
  "directory.searchServer": "検索するサーバ",
  "directory.searchServerPlaceholder": "自分のサーバ",
  "directory.spaceBadge": "スペース",
  "directory.unnamedRoom": "名前のないルーム",
  "directory.unnamedSpace": "名前のないスペース",
  "directory.worldReadable": "誰でも閲覧可",
  "invite.accept": "承認",
  "invite.acceptFailed": "招待を承認できませんでした。もう一度お試しください。",
  "invite.decline": "辞退",
  "invite.declineFailed": "招待を辞退できませんでした。もう一度お試しください。",
  "invite.forbidden": "このルームに参加する権限がありません。",
  "invite.fromInviter": "{inviter}から",
  "invite.invalidInvite": "このルームは存在しないか、招待が無効です。",
  "invite.noPending": "保留中の招待はありません",
  "invite.noTopic": "トピックなし",
  "invite.pendingInvites": "保留中の招待",
  "invite.preview": "招待プレビュー",
  "invite.summary": "招待の概要",
  "invite.tabs": "招待ビュー",
  "invite.topic": "トピック",
  "invite.unknownInviter": "不明な招待者",
  "mediaGallery.close": "メディアビューアを閉じる",
  "mediaGallery.encrypted": "暗号化済み",
  "mediaGallery.empty": "このルームにはメディアがありません",
  "mediaGallery.loadingOlder": "以前のメディアを読み込み中…",
  "mediaGallery.loadOlderFailed": "以前のメディアを読み込めませんでした",
  "mediaGallery.retry": "再試行",
  "mediaGallery.next": "次のメディア",
  "mediaGallery.noPreview": "プレビューなし",
  "mediaGallery.open": "メディアギャラリーを開く",
  "mediaGallery.openItem": "{filename}を開く",
  "mediaGallery.previous": "前のメディア",
  "mediaGallery.position": "{index}／{total}",
  "mediaGallery.region": "ルームメディアギャラリー",
  "mediaGallery.viewerTitle": "メディアビューア",
  "mediaGallery.zoomIn": "拡大",
  "mediaGallery.zoomOut": "縮小",
  "panel.context": "コンテキストパネル",
  "panel.keyboard": "キーボード",
  "panel.focusedContext": "フォーカス中のコンテキスト",
  "panel.recovery": "復旧",
  "panel.roomInfo": "ルーム情報",
  "panel.search": "検索",
  "panel.spaceInfo": "スペース情報",
  "panel.thread": "スレッド",
  "panel.userSettings": "アカウント設定",
  "panel.people": "メンバー",
  "panel.profile": "プロフィール",
  "people.membership": "参加状態",
  "people.membershipJoined": "参加済み",
  "people.membershipInvited": "招待中",
  "people.membershipKnocked": "参加リクエスト中",
  "people.membershipUnknown": "不明",
  "people.knockRequests": "参加リクエスト",
  "people.knockAccept": "承認",
  "people.knockDecline": "拒否",
  "people.memberCount": "{count} 人",
  "people.memberCountOne": "{count} 人",
  "people.memberActions": "メンバー操作",
  "people.openProfile": "{name}のプロフィールを開く",
  "people.searchMembers": "メンバーを検索",
  "people.noSearchResults": "該当するメンバーが見つかりません。",
  "people.you": "あなた",
  "people.sendMessage": "メッセージを送信",
  "people.setAlias": "エイリアスを設定",
  "people.unknownUser": "不明なユーザー",
  "people.security.title": "セキュリティ",
  "people.security.scope": "ここに表示されるのはこの人の鍵に関する情報です。会話が暗号化されているかどうかは示しません。",
  "people.security.details": "詳細",
  "people.security.detailsFor": "詳細: {topic}",
  "people.security.retry": "再試行",
  "people.security.devicesLabel": "相手のデバイス",
  "people.security.devicesChecking": "確認中…",
  "people.security.devicesUnavailable": "状態を取得できません",
  "people.security.devicesAllConfirmed": "すべて本人が確認済み",
  "people.security.devicesSomeUnconfirmed": "一部は未確認",
  "people.security.devicesNone": "デバイスが見つかりません",
  "people.security.devicesNoIdentity": "まだ確認できません",
  "people.security.devicesAllConfirmedExplain": "Koushiが取得したこの人のデバイスは、すべて本人が自分のアプリで確認しています。",
  "people.security.devicesSomeUnconfirmedExplain": "この人のデバイスの一部はまだ確認されていません。気になる場合は、本人のアプリでデバイスを確認するよう依頼してください。",
  "people.unverifiedDevices.badgeLabel": "{name}さんに未確認のデバイスがあります",
  "people.unverifiedDevices.tooltipTitle": "確認されていないデバイスがあります",
  "people.unverifiedDevices.tooltipBody": "{name}さんは、アカウントにログインしているすべてのデバイスを確認していません。",
  "people.unverifiedDevices.openUserInfo": "ユーザー情報で見る",
  "people.unverifiedDevices.sendAdvisory": "知らせる",
  "people.unverifiedDevices.advisoryLanguage": "メッセージの言語",
  "people.unverifiedDevices.advisoryPreview": "メッセージ",
  "people.unverifiedDevices.createDmTitle": "{name}さんとのDMを作成しますか？",
  "people.unverifiedDevices.createDmBody": "{name}さんとのDMはまだありません。作成して、送信前に編集できる下書きを入力します。",
  "people.unverifiedDevices.createDmConfirm": "DMを開始",
  "people.unverifiedDevices.keptExistingDraft": "このチャットには既に下書きがあったため、そのまま残しました。提案したメッセージは追加していません。",
  "dm.unverifiedDeviceAdvisory": "{name}さん、こんにちは。{name}さんのアカウントで、まだ確認されていないデバイスがログインしているようです。\n\nElementなど、Matrixのアプリでは今後、確認されていないデバイスでは暗号化されたメッセージを送ることも読むこともできなくなります。\n\n確認済みの別のデバイス、またはリカバリーキーを使って確認できます。心当たりのないデバイスであれば、ログアウトさせておくと安全です。",
  "people.security.devicesNoneExplain": "この人の暗号化デバイスが見つからないため、確認できるものがありません。",
  "people.security.devicesNoIdentityExplain": "この人はクロス署名を設定していないため、まだ自分のデバイスを確認できません。",
  "people.security.devicesUnavailableExplain": "Koushiはこの人のデバイスを取得できませんでした。確認済みという意味ではありません。",
  "people.security.devicesHowItWorks": "デバイスの確認は、本人が自分のアプリで自分のIDを使って署名することで行われます。これは鍵が誰のものかに関する情報で、メッセージの暗号化方式は変わりません。",
  "people.security.devicesCount": "{total}台中{confirmed}台のデバイスを本人が確認済み",
  "people.security.devicesInvalidCount": "この人の現在のIDと一致しないデバイス署名: {count}件",
  "people.security.devicesDehydratedCount": "集計に含めていないオフライン復旧用デバイス: {count}台",
  "people.security.deviceOrdinal": "デバイス{index}",
  "people.security.deviceOwnerSigned": "本人が確認済み",
  "people.security.deviceNotOwnerSigned": "未確認",
  "people.security.deviceSignatureInvalid": "署名が一致しません",
  "people.security.deviceNoIdentity": "確認できません",
  "people.security.identityLabel": "あなたによる検証",
  "people.security.identityVerified": "あなたが検証済み",
  "people.security.identityNotVerified": "あなたは未検証",
  "people.security.identityChanged": "以前の検証は無効になりました",
  "people.security.identityUnknown": "不明",
  "people.security.identityVerifiedExplain": "このアカウントが知っている本人のものであることを、あなたは検証済みです。本人が確認していないデバイスまで確認されるわけではありません。",
  "people.security.identityNotVerifiedExplain": "このアカウントが知っている本人のものかどうかを、あなたはまだ確認していません。対面または別の信頼できる経路で、相手と絵文字を比較できます。検証は任意です。",
  "people.security.identityChangedExplain": "以前この人を検証しましたが、その後この人またはあなたのIDがリセットされたため、その検証はもう有効ではありません。「もう一度検証」を選んで、相手と絵文字を比較してください。",
  "people.security.identityUnknownExplain": "この人はクロス署名を設定していないため、まだ検証できるIDがありません。",
  "people.security.verifyUser": "ユーザーを検証",
  "people.security.verifyAgain": "もう一度検証",
  "people.security.verifyConfirmTitle": "この人を検証",
  "people.security.verifyChatExistingEncrypted": "Koushiは、この人との暗号化されたダイレクトチャットで検証リクエストを送信します。相手がそのチャットから退出している場合は、再招待し、再参加するまで最大1分待ってからリクエストを送信します。",
  "people.security.verifyChatExistingUnencrypted": "Koushiは、この人との既存のダイレクトチャットで検証リクエストを送信します。相手がそのチャットから退出している場合は、再招待し、再参加するまで最大1分待ってからリクエストを送信します。このチャットは暗号化されていませんが、絵文字の比較はチャットの暗号化に依存しません。",
  "people.security.verifyChatNew": "この人とのダイレクトチャットはまだありません。Koushiが新しい暗号化ダイレクトチャットを作成し、相手の参加を最大1分待ってからリクエストを送信します。",
  "people.security.verifyHow": "相手が自分のアプリでリクエストを承認した後、対面または別の信頼できる経路で、お互いに絵文字を比較します。検証しても、相手が確認していないデバイスが確認されるわけではありません。",
  "people.security.verifySend": "リクエストを送信",
  "people.security.verifyRequiresCrossSigning": "他の人を検証するには、このセッションにあなた自身のクロス署名鍵が必要です。先にこのセッションを検証するか、アカウント設定 → 暗号化でクロス署名を設定してください。",
  "people.security.verifyBusy": "別の検証が進行中です。完了した後にこの人を検証できます。",
  "people.security.verifyWaiting": "相手が自分のアプリでリクエストを承認するのを待っています…",
  "people.security.verifyIncoming": "この人があなたの検証を求めています。",
  "people.security.verifyAccept": "承認",
  "people.security.verifyStarting": "絵文字の比較を開始しています…",
  "people.security.verifyCompare": "相手の画面に表示された絵文字と比べてください。同じ順番で一致していますか？",
  "people.security.verifyEmojiList": "比較する絵文字",
  "people.security.verifyMatch": "一致する",
  "people.security.verifyNoMatch": "一致しない",
  "people.security.verifyConfirming": "相手の確認を待っています…",
  "people.security.verifyDone": "検証が完了しました。",
  "people.security.verifyFailedCancelled": "検証はキャンセルされました。何も検証されていません。",
  "people.security.verifyFailedMismatch": "絵文字が一致しませんでした。何も検証されていません。",
  "people.security.verifyFailedTimeout": "検証がタイムアウトしました。何も検証されていません。",
  "people.security.verifyFailedOther": "検証は完了しませんでした。何も検証されていません。",
  "room.avatarUrl": "ルームアバターURL",
  "room.avatar": "アバター",
  "room.editAvatar": "アバターを編集",
  "room.ban": "BAN",
  "room.banMember": "{name}をBAN",
  "room.copyShareLink": "ルームリンクをコピー",
  "room.members": "メンバー",
  "room.directMessage": "ダイレクトメッセージ",
  "room.accessAndHistory": "アクセスと履歴",
  "room.accessAndHistoryHint": "参加ルールは入室できる人を、履歴の表示範囲は見える内容を決めます。両者は独立しています。",
  "room.accessChooseLabel": "参加できる人を選ぶ",
  "room.accessChooseHistory": "履歴を読める人を選ぶ",
  "room.accessDetailsLabel": "この設定の意味",
  "room.accessDetailsConfirmed": "この内容は保存済みの値を示しています。",
  "room.accessDetailsUnsaved": "この内容は未保存の変更を示しています。",
  "room.accessChoiceSpaceMembers": "スペースのメンバー",
  "room.accessChoiceSpaceMembersPinned": "{space} のメンバー",
  "room.accessChoicePublicSummary": "アドレスを知っている人は誰でも参加できます。",
  "room.accessChoiceInviteSummary": "招待された人だけが参加できます。",
  "room.accessChoiceKnockSummary": "参加をリクエストでき、メンバーが承認します。",
  "room.accessChoiceSpaceMembersSummary": "選んだスペースのメンバーが参加できます。",
  "room.accessChoiceConditionsSummary": "このルームは、このアプリでは一つのルールとして編集できない参加条件を使っています。",
  "room.accessAllowTargets": "メンバーの参加を許可するスペース",
  "room.accessAllowTargetsHint": "参加を許可するスペースを選びます。添付先のスペースとは独立しています。",
  "room.accessNoJoinedSpaces": "まだどのスペースにも参加していません。",
  "room.accessUnavailableUnsupported": "現在の参加条件にこのアプリが扱えない内容が含まれるため、安全に書き換えられません。",
  "room.accessUnavailableNotInspected": "現在の参加条件を確認できませんでした。",
  "room.accessUnavailableNotSettable": "このルールはこのアプリから設定できません。",
  "room.accessRejectionPublicWithRestrictedAccess": "公開ルームをスペースのメンバー限定にすることはできません。",
  "room.accessRejectionExplicitPolicyWithInvitedOnly": "明示的な参加ルールを選ぶ前に、招待制をオフにしてください。",
  "room.accessRejectionEmptyAccessTargets": "このルールには少なくとも一つのスペースを選んでください。",
  "room.accessRejectionPublicWithInvitedOnly": "公開ルームを招待制にすることはできません。",
  "room.accessRoomVersionPinned": "このルールではルームバージョン 9 でルームが作成されます。",
  "room.accessOutcomeJoinNotVerified": "参加ルールは未確認",
  "room.accessOutcomeJoinPublic": "誰でも参加できます",
  "room.accessOutcomeJoinInvite": "招待制",
  "room.accessOutcomeJoinPrivate": "プライベート",
  "room.accessOutcomeJoinKnock": "誰でも参加をリクエストできます",
  "room.accessOutcomeJoinUnknown": "参加ルールを認識できません",
  "room.accessOutcomeJoinSpaceMembers": "{space} のメンバーが参加できます",
  "room.accessOutcomeJoinMembershipRoute": "一覧のルームまたはスペースのメンバーが参加できます",
  "room.accessOutcomeJoinNoRoute": "参加ルートが定義されていません",
  "room.accessOutcomeJoinConditionsUnverifiedContent": "参加条件にこのアプリでは確認できない内容が含まれます",
  "room.accessOutcomeJoinUnsupportedContent": "参加条件にこのアプリが対応していない内容が使われています",
  "room.accessOutcomeJoinCanRequest": "参加をリクエストできます",
  "room.accessOutcomeHistoryWorldReadable": "参加前を含め、誰でも履歴を読めます",
  "room.accessOutcomeHistoryShared": "参加前を含め、メンバーはすべての履歴を読めます",
  "room.accessOutcomeHistoryInvited": "メンバーは招待された時点以降の履歴を読めます",
  "room.accessOutcomeHistoryJoined": "メンバーは参加した時点以降の履歴を読めます",
  "room.accessOutcomeEncrypted": "暗号化",
  "room.accessOutcomeNotEncrypted": "暗号化なし",
  "room.accessOutcomeDirectoryPublic": "公開ディレクトリに掲載",
  "room.accessOutcomeDirectoryPrivate": "ディレクトリに未掲載",
  "room.accessOutcomeDirectoryUnavailable": "ディレクトリ掲載状況は不明",
  "room.accessOutcomeDirectoryFailed": "ディレクトリ掲載状況を確認できませんでした",
  "room.accessOutcomeDirectoryLoading": "ディレクトリ掲載状況を確認中",
  "room.accessOutcomeDirectoryWillBePublic": "公開ディレクトリに掲載予定",
  "room.accessOutcomeDirectoryWillBePrivate": "ディレクトリに未掲載予定",
  "room.dmList": "DM一覧",
  "room.editRoles": "ロールを編集",
  "room.editSettings": "設定を編集",
  "room.exactVerifiedResults": "検証済み完全一致結果",
  "room.files": "ファイル",
  "room.globalDmList": "全体DM一覧",
  "room.historyInvited": "招待以降",
  "room.historyJoined": "参加以降",
  "room.historyShared": "共有履歴",
  "room.historyVisibility": "履歴の表示範囲",
  "room.changeHistoryVisibility": "履歴の表示範囲を変更",
  "room.historyInvitedDescription": "招待された後に送信されたメッセージを閲覧できます。",
  "room.historyJoinedDescription": "参加した後に送信されたメッセージを閲覧できます。",
  "room.historySharedDescription": "メンバーに共有されたルーム履歴を閲覧できます。",
  "room.historySharedEncryptedHint": "過去のルーム鍵は、共有履歴を読めるよう招待者へ自動的に共有される場合があります。共有には双方の検証が必要で、共有されないこともあり、それ以前のメッセージが読めないままになる場合があります。",
  "room.historyNonRetroactive": "この設定を変更しても過去は書き換わらず、すでに共有されたイベントや鍵を取り消すこともできません。",
  "room.historyRecoveryRequired": "デバイスの復旧が完了していません。招待は続行できますが、暗号化履歴の共有が制限される場合があります。",
  "room.historyWorldReadableDescription": "ルームを発見できる人は、メンバーでなくても履歴を閲覧できます。",
  "room.historyWorldReadableWarning": "高度な設定: メンバーでない人もルーム履歴を閲覧できます。",
  "room.historyWorldReadable": "誰でも閲覧可",
  "room.invitePeople": "メンバーを招待",
  "room.joinRule": "参加ルール",
  "room.changeJoinRule": "参加ルールを変更",
  "room.joinRuleInvite": "招待のみ",
  "room.joinRuleKnock": "ノック",
  "room.joinRulePrivate": "非公開",
  "room.joinRulePublic": "公開",
  "room.joinRuleRestricted": "制限付き",
  "room.joinRuleKnockRestricted": "ノックまたは制限付き",
  "room.joinRuleUnknown": "認識できないルール",
  "room.kick": "キック",
  "room.kickMember": "{name}をキック",
  "room.details": "詳細",
  "room.messageMember": "{name}にメッセージ",
  "room.startDirectMessageConfirmTitle": "DMを開始しますか？",
  "room.startDirectMessageConfirmBody": "{name}（{userId}）とのチャットはまだありません。開始すると新しいルームが作成され、{name}に招待が送信されます。",
  "room.startDirectMessageConfirmAction": "チャットを開始",
  "room.memberRole": "メンバーロール",
  "room.memberRoleFor": "{name}のメンバーロール",
  "room.aliasDialogTitle": "{name}のエイリアス",
  "room.aliasInput": "エイリアス",
  "room.clearAlias": "エイリアスを解除",
  "room.clearAliasForMember": "{name}のエイリアスを解除",
  "room.editAlias": "エイリアスを編集",
  "room.editAliasForMember": "{name}のエイリアスを編集",
  "room.memberOriginalName": "元の名前: {name}",
  "room.setAlias": "エイリアスを設定",
  "room.setAliasForMember": "{name}のエイリアスを設定",
  "room.noAvatar": "アバターなし",
  "room.noMembers": "読み込まれたメンバーはありません",
  "room.noTopic": "トピックなし",
  "room.noRoomSelected": "ルームが選択されていません",
  "room.namePlaceholderEmpty": "空のルーム",
  "room.namePlaceholderEmptyWas": "空のルーム（以前: {previousNames}）",
  "room.noSpaces": "スペースがありません",
  "room.notifications": "通知",
  "room.notifyModeAll": "すべてのメッセージ",
  "room.notifyModeMentions": "メンションのみ",
  "room.notifyModeMute": "ミュート",
  "room.operationFailed": "操作に失敗しました",
  "room.settingForbidden": "この設定を変更する権限がありません。",
  "room.settingUnsupportedPolicyCondition": "現在の参加条件にこのアプリが扱えない内容が含まれるため、安全に書き換えられません。",
  "room.settingPolicyNotVerified": "現在の参加条件を確認できなかったため、変更は行われませんでした。",
  "room.settingNoPermission": "このルームでのあなたの役割では、この設定を変更できません。",
  "room.people": "ユーザー",
  "room.roleAdministrator": "管理者",
  "room.roleCreator": "作成者",
  "room.roleModerator": "モデレーター",
  "room.rolePermissions": "ロール権限",
  "room.roleUser": "ユーザー",
  "room.roomInfo": "ルーム情報",
  "room.roomScoped": "ルーム内",
  "room.roomSettings": "ルーム設定",
  "room.encryptionDebugging": "暗号化デバッグ",
  "room.forceEncryptionKeyRotation": "暗号化鍵を強制ローテーション",
  "room.forceEncryptionKeyRotationHint": "現在の送信鍵を破棄します。次のメッセージ送信時に通常の SDK 経路で新しいセッションを作成・共有します。",
  "room.forceEncryptionKeyRotationConfirm": "現在の送信鍵を破棄しますか？この操作だけでは鍵の送信や再共有は行いません。",
  "room.confirmRotation": "ローテーションを確定",
  "room.rotationDiscardCompleted": "現在の送信鍵を破棄しました。次のメッセージ送信時に通常どおりローテーションします。",
  "room.rotationDiscardFailed": "現在の送信鍵を破棄できませんでした。",
  "room.repair": "修復",
  "room.repairTimeline": "ルームのタイムラインを修復",
  "room.repairTimelineHint": "既存のメッセージを削除せず、欠けている範囲を検出して修復します。",
  "room.status": "ルーム状態",
  "room.statusEncrypted": "暗号化",
  "room.statusNotEncrypted": "未暗号化",
  "room.encryptedDescription":
    "この会話ではエンドツーエンド暗号化が有効です。暗号化されたメッセージを読むには復号鍵が必要です。",
  "room.notEncryptedDescription":
    "この会話ではエンドツーエンド暗号化が有効ではありません。",
  "room.statusHistoryLimited": "新規メンバーは履歴を閲覧不可",
  "room.statusHistoryShared": "新規メンバーも履歴を閲覧可",
  "room.statusHistoryWorldReadable": "誰でも履歴を閲覧可",
  "room.statusHistoryLimitedDescription":
    "新規メンバーは、参加前のメッセージ履歴を閲覧できません。",
  "room.statusHistorySharedDescription":
    "新規メンバーも参加前のメッセージ履歴を閲覧できます。暗号化されたメッセージを読むには復号鍵が必要です。",
  "room.statusHistoryWorldReadableDescription":
    "このルームに到達できる人は、メンバーでなくても履歴を閲覧できます。",
  "room.statusShowSetting": "{status}：設定を表示",
  "room.saveAccess": "アクセス設定を保存",
  "room.saveHistoryVisibility": "履歴の表示範囲を保存",
  "room.saveJoinRule": "参加ルールを保存",
  "room.saveAvatar": "アバターを保存",
  "room.saveName": "ルーム名を保存",
  "room.saveTopic": "トピックを保存",
  "room.searchIndex": "検索インデックス",
  "room.settingsLoading": "ルーム設定を読み込み中",
  "room.spaces": "スペース",
  "room.subscribed": "購読中",
  "room.summary": "ルーム概要",
  "room.tabs": "ルームタブ",
  "room.rightPanelToggle": "右パネルを切り替え",
  "room.returnToInvite": "招待に戻る",
  "room.timeline": "タイムライン",
  "room.topic": "ルームトピック",
  "room.topicLabel": "トピック",
  "room.editTopic": "トピックを編集",
  "room.type": "種類",
  "room.unban": "BAN解除",
  "room.unbanMember": "{name}のBANを解除",
  "room.unread": "未読",
  "room.unreadCount": "未読 {count} 件",
  "room.unreadBreakdown": "ルーム本文 {main} 件・スレッド返信 {threads} 件",
  "room.mutedUnreadBreakdown": "ミュート中（合計の対象外）・ルーム本文 {main} 件・スレッド返信 {threads} 件",
  "room.lowPriorityUnreadBreakdown": "低優先（合計の対象外）・ルーム本文 {main} 件・スレッド返信 {threads} 件",
  "room.lowPriorityMutedUnreadBreakdown": "低優先かつミュート中（合計の対象外）・ルーム本文 {main} 件・スレッド返信 {threads} 件",
  "roomList.category": "ルームリストのカテゴリ",
  "roomList.categoryDms": "DM",
  "roomList.categoryRooms": "ルーム",
  "roomList.categorySummary": "{category}、未読 {unread} 件、合計 {total} 件",
  "roomList.categorySummaryWithHighlights":
    "{category}、未読 {unread} 件、合計 {total} 件、メンション {highlights} 件",
  "roomList.filterRooms": "ルーム",
  "roomList.filterUnread": "未読",
  "roomList.filterPeople": "Direct Messages",
  "roomList.filterFavourites": "お気に入り",
  "roomList.filterInvites": "招待",
  "roomList.filterDmsPlaceholder": "DMを絞り込む",
  "roomList.filterRoomsPlaceholder": "ルームを絞り込む",
  "roomList.filterConversationsPlaceholder": "会話を絞り込む",
  "roomList.clearFilter": "ルームリストの絞り込みをクリア",
  "roomList.noMatchingDms": "一致するDMがありません",
  "roomList.noMatchingRooms": "一致するルームがありません",
  "roomList.noMatchingConversations": "一致する会話がありません",
  "roomList.sort": "ルームリストの並び順",
  "roomList.sortLabel": "並び順",
  "roomList.sortRecent": "新着順",
  "roomList.sortName": "名前",
  "roomList.sectionOptions": "{section}のオプション",
  "roomList.showMore": "残り {count} 件を表示",
  "roomList.showMoreInSection": "{section}の残り {count} 件を表示",
  "roomList.showFewer": "表示を減らす",
  "roomList.showFewerInSection": "{section}の表示を減らす",
  "spaceAddRooms.action": "既存のルームを追加",
  "spaceAddRooms.title": "{spaceName}に既存のルームを追加",
  "spaceAddRooms.scope": "参加中のルームが表示されます。追加すると、このスペースのメンバーに表示されます。ルームに参加できる人は変わりません。このスペースのルームを管理する権限が必要です。",
  "spaceAddRooms.search": "ルームを検索",
  "spaceAddRooms.listLabel": "追加できるルーム",
  "spaceAddRooms.empty": "追加できる参加中のルームはありません。",
  "spaceAddRooms.noMatches": "検索に一致するルームはありません。",
  "spaceAddRooms.addAccessible": "{roomName}を{spaceName}に追加",
  "spaceAddRooms.adding": "追加中…",
  "spaceAddRooms.added": "追加済み",
  "spaceAddRooms.retry": "再試行",
  "spaceAddRooms.retryAccessible": "{roomName}の追加を再試行",
  "spaceAddRooms.failed": "このルームを追加できませんでした（{reason}）。もう一度お試しください。",
  "spaceAddRooms.failedForbidden": "このスペースにルームを追加する権限がありません。",
  "spaceAddRooms.createdLinkFailedTitle": "ルームを作成しました",
  "spaceAddRooms.createdLinkFailed": "「{roomName}」は作成されましたが、{spaceName}に追加できませんでした（{reason}）。「既存のルームを追加」からもう一度追加できます。",
  "spaceAddRooms.createdLinkFailedForbidden": "「{roomName}」は作成されましたが、{spaceName}にルームを追加する権限がありません。",
  "spaceAddRooms.createdLinkFailedUnnamed": "新しいルームは作成されましたが、{spaceName}に追加できませんでした（{reason}）。「既存のルームを追加」からもう一度追加できます。",
  "spaceAddRooms.createdLinkFailedForbiddenUnnamed": "新しいルームは作成されましたが、{spaceName}にルームを追加する権限がありません。",
  "roomList.sectionUnreadAccessible": "{section}の未読 {count} 件",
  "roomList.loading": "ルームを読み込み中…",
  "roomList.failed": "ルームを読み込めませんでした",
  "roomList.provisionalCached": "保存済みの会話を表示しています。同期が完了していないため、ルームやメッセージが欠けていたり古い可能性があります。未読数は端末に保存されている最後の値です。",
  "room.markAsRead": "ルーム本文を既読にする",
  "room.markAllAsRead": "すべて既読にする",
  "room.markAsUnread": "未読にする",
  "room.manuallyMarkedUnread": "手動で未読に設定",
  "search.indexingPending": "メッセージ履歴をインデックス中です。まもなく追加の一致が表示される場合があります。",
  "search.noExactMatches": "完全一致はありません",
  "search.matchAttachmentFileName": "添付ファイル名",
  "search.matchMessage": "メッセージ",
  "search.resultCountMany": "\"{query}\" の結果 {count} 件",
  "search.resultCountOne": "\"{query}\" の結果 1 件",
  "search.failed": "メッセージを検索できませんでした",
  "search.searching": "検索中...",
  "search.searchingFor": "\"{query}\" を検索中",
  "search.tooShort": "検索語が短すぎます",
  "search.scopeAll": "すべて",
  "search.scopeRoom": "ルーム/DM",
  "search.scopeSpace": "スペース",
  "sessionStatus.authentication": "認証方法",
  "sessionStatus.authOauth": "OAuth 認証",
  "sessionStatus.authPassword": "パスワード",
  "sessionStatus.authSso": "SSO 認証",
  "sessionStatus.authToken": "アクセストークン",
  "sessionStatus.backupDisabled": "無効",
  "sessionStatus.backupReady": "準備完了",
  "sessionStatus.backupNotReady": "未準備",
  "sessionStatus.checking": "確認中",
  "sessionStatus.connectionUnavailable": "接続を利用できません",
  "sessionStatus.copyDeviceId": "デバイス ID をコピー",
  "sessionStatus.crossSigned": "クロス署名済み",
  "sessionStatus.deviceName": "デバイス名",
  "sessionStatus.failed": "確認失敗",
  "sessionStatus.failureSdk": "セッションの確認に失敗しました",
  "sessionStatus.failureTimedOut": "接続がタイムアウトする前にこのセッションを確認できませんでした",
  "sessionStatus.failureUnavailable": "セッション状態を確認できません",
  "sessionStatus.failureConnectivityUnavailable": "接続を利用できない間はこのセッションを確認できません",
  "sessionStatus.failureAuthentication": "このセッションを確認するにはサインインが必要です",
  "sessionStatus.failureNetwork": "ネットワークの問題によりこのセッションを確認できませんでした",
  "sessionStatus.failureServer": "サーバーがセッションの確認を完了できませんでした",
  "sessionStatus.identity": "自分の ID",
  "sessionStatus.identityMissing": "ID がありません",
  "sessionStatus.identityUnverified": "ID は未検証です",
  "sessionStatus.identityVerified": "ID を検証済み",
  "sessionStatus.keyBackup": "鍵バックアップ",
  "sessionStatus.lastChecked": "最終確認",
  "sessionStatus.notChecked": "未確認",
  "sessionStatus.notCrossSigned": "クロス署名なし",
  "sessionStatus.ownerCrossSigning": "所有者のクロス署名",
  "sessionStatus.recheck": "再確認",
  "sessionStatus.retry": "再試行",
  "sessionStatus.runtimeAlertSecureBackup": "安全なバックアップを利用できません",
  "sessionStatus.runtimeWarnings": "実行時の警告",
  "sessionStatus.sync": "同期",
  "sessionStatus.syncError": "エラー",
  "sessionStatus.syncRunning": "実行中",
  "sessionStatus.syncStarting": "開始中",
  "sessionStatus.syncStopped": "停止中",
  "sessionStatus.title": "現在のセッション",
  "sessionStatus.unavailable": "利用不可",
  "sessionStatus.unverified": "未検証",
  "sessionStatus.unknown": "不明",
  "sessionStatus.verification": "検証",
  "sessionStatus.verified": "検証済み",
  "settings.accounts": "アカウント",
  "settings.appearance": "外観",
  "settings.language": "言語",
  "settings.languageEnglish": "English",
  "settings.languageJapanese": "日本語",
  "settings.languageSimplifiedChinese": "简体中文",
  "settings.languageTraditionalChinese": "繁體中文",
  "settings.languageKorean": "한국어",
  "settings.accountSwitcher": "アカウント切り替え",
  "settings.current": "現在",
  "settings.checkLocalEncryption": "ローカル暗号化を確認",
  "settings.credentialStore": "資格情報ストア",
  "settings.credentialStoreLinux": "Linux Secret Service",
  "settings.credentialStoreMacos": "macOSキーチェーン",
  "settings.credentialStoreWindows": "Windows資格情報マネージャー",
  "settings.device": "デバイス",
  "settings.emojiFont": "絵文字フォント",
  "settings.emojiPickerSize": "絵文字ピッカーのサイズ",
  "settings.emojiPickerSizeDefault": "既定",
  "settings.emojiPickerSizeReset": "既定に戻す",
  "settings.quickReactions": "クイックリアクション",
  "settings.quickReactionsDescription": "メッセージのリアクションをクリックしたときに表示されます。カスタマイズするまではよく使う絵文字が使われます。",
  "settings.quickReactionsStatusDefault": "よく使う絵文字を使用中",
  "settings.quickReactionsStatusCustom": "カスタムリスト",
  "settings.quickReactionsReset": "既定に戻す",
  "settings.quickReactionsEmpty": "クイックリアクションはありません。絵文字ピッカーボタンのみ表示されます。",
  "settings.quickReactionsAddInput": "クイックリアクションを追加",
  "settings.quickReactionsPlaceholder": "絵文字またはカスタムテキスト（例: LGTM）",
  "settings.quickReactionsAdd": "追加",
  "settings.quickReactionsPickEmoji": "絵文字を選択",
  "settings.quickReactionsMoveUp": "{reaction}を上に移動",
  "settings.quickReactionsMoveDown": "{reaction}を下に移動",
  "settings.quickReactionsRemove": "{reaction}を削除",
  "settings.quickReactionsDuplicate": "すでにクイックリアクションリストに含まれています。",
  "settings.quickReactionsLimitReached": "クイックリアクションは最大{max}個まで登録できます。",
  "settings.quickReactionsSaveFailed": "クイックリアクションを保存できませんでした。",
  "settings.fontSystem": "システム",
  "settings.general": "一般",
  "settings.homeserver": "ホームサーバー",
  "settings.keyboard": "キーボード",
  "settings.keyboardDescription": "実装済み操作の一般的なMatrixデスクトップクライアント互換ショートカットです。",
  "settings.timeline": "タイムライン",
  "settings.display": "表示",
  "settings.displayDensity": "表示密度",
  "settings.densityCompact": "コンパクト",
  "settings.densityDefault": "標準",
  "settings.densityComfortable": "ゆったり",
  "settings.codeBlockWrap": "コードブロックの長い行を折り返す",
  "settings.hideRedacted": "削除されたメッセージを非表示",
  "settings.showRoomAndMemberChanges": "ルームとメンバーの変更を表示",
  "settings.showRoomAndMemberChangesDescription":
    "プロフィールやメンバーシップの通知（表示名の変更、メンバーの参加など）。暗号化、ルームのアップグレード、BAN、キック（BANを伴うキックを含む）、BANの解除、メンバーシップが変わらないイベントは常に表示されます。",
  "settings.closeToTray": "閉じるボタンでトレイに最小化",
  "settings.closeToTrayDescription":
    "ウィンドウを閉じても Koushi をトレイで実行し続けます。終了するにはトレイメニューの終了を使います。",
  "settings.clearWebKitMemoryCache": "WebKit のメモリキャッシュを 15 分ごとに消去",
  "settings.clearWebKitMemoryCacheDescription":
    "Koushi の実行中、WebKit のメモリ内ウェブサイトキャッシュを 15 分ごとに消去します。Cookie、ディスクキャッシュ、ウェブサイトストレージ、ログインセッション、Matrix メディアは保持されます。",
  "settings.roomHistory": "最近開いたルームをメモリに保持",
  "settings.roomHistoryDescription":
    "最近開いたルームをこの数まで履歴ごとメモリに保持し、開き直すときの読み込みを速くします。古いルームはローカルデータベースから読み込みます。この設定はすべてのアカウントに適用されます。",
  "settings.roomHistoryInputLabel": "メモリに保持するルーム数",
  "settings.roomHistoryUnit": "ルーム",
  "settings.roomHistoryEffective": "現在の上限: {count} ルーム",
  "settings.roomHistoryDefault": "既定: {count} ルーム",
  "settings.roomHistoryRange": "{min}〜{max} の整数を入力してください。",
  "settings.roomHistoryZeroNote":
    "0 にすると、非アクティブなルームの履歴はメモリに保持されません。表示中のルームはそのまま使用できます。",
  "settings.roomHistoryEffectsNote":
    "この設定は保存済みメッセージを削除したり、ルームのメンバーシップを制限したり、通知を消したりしません。",
  "settings.roomHistorySaveFailed":
    "この上限を保存できませんでした。現在の上限は変わっていません。",
  "settings.roomHistoryRetry": "再試行",
  "settings.autoUpdate": "アップデートを自動確認",
  "settings.autoUpdateDescription":
    "Koushiの新しいリリースを通知します。",
  "settings.includePrereleases": "プレリリース版を含める",
  "settings.includePrereleasesDescription":
    "-beta.1 や -rc.1 など、SemVerのプレリリース識別子を含むリリースも確認します。",
  "settings.updateIdle": "Koushiの新しいバージョンを確認できます。",
  "settings.updateTitle": "ソフトウェアアップデート",
  "settings.updateUnsupported": "このビルドではアプリ内アップデートを利用できません。",
  "settings.updatePackageManaged": "このインストールのアップデートはパッケージマネージャーから提供されます。",
  "settings.updateCommandFailed": "アップデートの操作を完了できませんでした。もう一度お試しください。",
  "settings.updateCheck": "アップデートを確認",
  "settings.updateUpToDate": "Koushiは最新です（v{version}）。",
  "settings.updateChecking": "アップデートを確認しています…",
  "settings.updateAvailable": "Koushi {version}が利用可能です。",
  "settings.updateAvailableManual": "Koushi {version}を利用できます。Releaseページからダウンロードしてください。",
  "settings.updateReleasePage": "Releaseページを開く",
  "settings.updateAvailableTitle": "アップデートがあります",
  "settings.updateAvailableConfirm": "Koushi {version}をダウンロードしてインストールしますか？",
  "settings.updateDownload": "アップデートをダウンロード",
  "settings.updateIgnore": "このバージョンを無視",
  "settings.categoryAssistants": "AI アシスタント",
  "settings.assistantsEnable": "AI アシスタントの接続を許可",
  "settings.assistantsEnableDescription": "Claude Code や Codex など、このコンピューター上のアシスタントがアクセスを求められます。Koushi はアカウントごと、権限ごとに確認します。",
  "settings.assistantsKeys": "アシスタントは起動中のこのアプリとやり取りするため、暗号鍵を持つことはありません。Koushi を閉じている間は何も動きません。",
  "settings.agentAccounts": "エージェントアカウント",
  "settings.agentAccountsDescription": "エージェントアカウントは通知を出さず、バッジの件数にも加わりません。メッセージと未読数は引き続き読めます。この設定はアカウントのユーザー ID に対して保存されるため、サインアウトして同じユーザーで再びサインインしても残ります。",
  "settings.agentAccountSwitch": "{account} をエージェントアカウントにする",
  "settings.agentAccountHideTab": "{account} のタブを隠す",
  "settings.agentAccountHideTabDescription": "選択中とアカウント設定の画面ではタブが表示されたままになります。対応が必要なタブ（認証待ち、エラーなど）は隠れません。",
  "settings.agentAccountOpenSettings": "{account} の設定を開く",
  "settings.agentAccountNotSignedIn": "（サインインしていません）",
  "settings.agentAccountForget": "{user} のエージェント設定を削除",
  "settings.allowedSenders": "エージェントが応答する相手",
  "settings.allowedSendersGuarantee": "この一覧は、他の送信者からのメンションを wait_for_mentions に入れないためのものです。それらの送信者のメッセージを、ルームの読み取り権限を持つアシスタントが読めなくなるわけではありません。",
  "settings.allowedSendersDefault": "サインイン中のアカウントは既定で含まれ、あとからサインインしたアカウントも含まれます。応答したくないものは除外し、他のユーザーは追加できます。",
  "settings.allowedSendersImplicit": "サインイン中のアカウント（既定で含まれます）",
  "settings.allowedSendersExcluded": "除外中",
  "settings.allowedSendersAdded": "追加したユーザー",
  "settings.allowedSendersExclude": "{user} を除外",
  "settings.allowedSendersRestore": "{user} を再び含める",
  "settings.allowedSendersRemove": "{user} を削除",
  "settings.allowedSendersAddLabel": "送信者を追加",
  "settings.allowedSendersAdd": "送信者を追加",
  "settings.allowedSendersInvalid": "@name:example.org のような Matrix ユーザー ID を入力してください。",
  "settings.assistantsBridgeFailed": "Koushi はアシスタント接続を開始できませんでした。Koushi を再起動してもう一度お試しください。",
  "settings.assistantsStoreUnreadable": "Koushi はアシスタントの権限ファイル（connections.json）を読み取れないため、どのアシスタントにもアクセス権がありません。ファイルを修正するか削除すると、再び承認できるようになります。",
  "settings.assistantsStoreWriteFailed": "アシスタントの権限に対する直前の変更を保存できませんでした。",
  "settings.assistantsConnected": "接続したアシスタント",
  "settings.assistantsNone": "まだアクセスを求めたアシスタントはありません。",
  "settings.assistantsSelfDeclared": "アシスタントの自己申告名",
  "settings.assistantsLastUsed": "最終使用 {time}",
  "settings.assistantsVersion": "バージョン {version}",
  "settings.assistantsAccount": "アカウント",
  "settings.assistantsRead": "読み取り",
  "settings.assistantsSend": "送信",
  "settings.assistantsAttachments": "添付ファイル",
  "settings.assistantsMessageActions": "メッセージ変更",
  "settings.assistantsDraft": "下書き作成",
  "settings.assistantsDenied": "拒否済み",
  "settings.assistantsPermissionLabel": "{account} の{permission}",
  "settings.assistantsNotRequested": "まだ求められていません。{client} がこのアカウントを初めて使うときに確認します。",
  "settings.assistantsUnknownAccount": "Koushi で開いていないアカウント",
  "settings.assistantsRemove": "アクセスを取り消す",
  "settings.assistantsRemoveLabel": "{client} のアクセスを取り消す",
  "settings.assistantsConnect": "アシスタントを接続",
  "settings.assistantsClients": "アシスタント",
  "settings.assistantsClientOther": "その他",
  "settings.assistantsConnectCommand": "ターミナルでこれを実行してから、アシスタントに何か頼んでください。Koushi が承認を求めます。",
  "settings.assistantsConnectYaml": "この項目を {file} に追加してから、アシスタントに何か頼んでください。Koushi が承認を求めます。",
  "settings.assistantsConnectJson": "これをアシスタントの MCP 設定に追加してから、何か頼んでください。Koushi が承認を求めます。",
  "settings.assistantsCopy": "コピー",
  "settings.assistantsCopied": "コピーしました",
  "settings.assistantsCopyFailed": "コピーできませんでした",
  "settings.assistantsLauncherMissing": "このビルドの Koushi には koushi-mcp ランチャーが含まれていません。ビルド方法はユーザーガイドを参照してください。",
  "settings.assistantsLauncherTranslocated": "Koushi を「アプリケーション」フォルダーに移動してから開き直してください。ディスクイメージ上や一時的なコピーのランチャーはアシスタントが使えません。",
  "settings.assistantsLauncherEphemeral": "Koushi はランチャーを固定の場所にコピーできなかったため、アシスタントが使えません。空き容量を確認して Koushi を再起動してください。",
  "mcp.approveReadTitle": "{client} にメッセージの読み取りを許可しますか？",
  "mcp.approveSendTitle": "{client} にメッセージの送信を許可しますか？",
  "mcp.approveAttachmentsTitle": "{client} に添付ファイルの送信とダウンロードを許可しますか？",
  "mcp.approveMessageActionsTitle": "{client} にメッセージの変更を許可しますか？",
  "mcp.approveDraftTitle": "{client} に下書きの作成を許可しますか？",
  "mcp.requestedBy": "このコンピューター上のプログラムからの要求です",
  "mcp.wantsRead": "{account} の読み取りを求めています",
  "mcp.wantsSend": "{account} として送信しようとしています",
  "mcp.wantsAttachments": "{account} での添付ファイルの送信とダウンロードを求めています",
  "mcp.wantsMessageActions": "{account} のメッセージへのリアクション、編集、削除を求めています",
  "mcp.wantsDraft": "{account} の入力欄にメッセージの下書きを入れようとしています",
  "mcp.readCan": "許可すると、{client} は次のことができます。",
  "mcp.readCanRooms": "{account} のルームを未読数つきで一覧する",
  "mcp.readCanMessages": "暗号化ルームを含む最近のメッセージを読む",
  "mcp.readCanSearch": "{account} のメッセージ履歴を検索する",
  "mcp.readCannot": "メッセージの送信や添付ファイルのダウンロードはできません。試みた場合は改めて確認します。ほかのアカウントは見えません。",
  "mcp.messageActionsCan": "許可すると、{client} は次のことができます。",
  "mcp.messageActionsCanReact": "見られるメッセージに自分のリアクションを付け外しする",
  "mcp.messageActionsCanEdit": "あなたが送ったメッセージの本文を、画像やファイルを保ったまま編集する",
  "mcp.messageActionsCanDelete": "あなたが送ったメッセージを削除する",
  "mcp.messageActionsCannot": "ほかの人のメッセージは変更できません。この権限でメッセージの内容を読むことも、新しいメッセージを送ることもできません。この機能の操作は {account} であなた自身が行った操作として表示されます。アプリ設定 → AI アシスタントでオフにできます。",
  "mcp.sendPreviewHeading": "送信を待っているメッセージ：",
  "mcp.sendPreviewHeadingRoom": "{room} への送信を待っているメッセージ：",
  "mcp.sendNoLongerWaiting": "アシスタントが待つのをやめたため、そのメッセージは送信されません。ここでの回答は今後のメッセージに適用されます。",
  "mcp.sendExplain": "許可すると、{client} は今後確認なしで {account} からメッセージや返信、スレッド返信を送れます。あなたが書いたメッセージと同じように見えます。アプリ設定 → AI アシスタントでいつでもオフにできます。",
  "mcp.draftPreviewHeading": "追加を待っている下書き：",
  "mcp.draftPreviewHeadingRoom": "{room} に追加を待っている下書き：",
  "mcp.draftNoLongerWaiting": "アシスタントが待機をやめたため、この下書きは追加されません。この回答は今後の下書きにも適用されます。",
  "mcp.draftExplain": "許可すると、{client} は確認なしで {account} の入力欄に下書きを入れられるようになります。送信はできません。下書きはそれぞれ自分で確認・編集して送信します。入力中のテキストを置き換えることはありません。アプリ設定 → AI アシスタントでオフにできます。",
  "mcp.attachmentsExplain": "許可すると、{client} は今後確認なしで、このコンピューター上のファイルを {account} から添付ファイルとして送信し、{account} の添付ファイルを Koushi のメディアキャッシュにダウンロードできます。",
  "mcp.attachmentsRoom": "{room} のファイルについての要求です。",
  "mcp.selfDeclared": "「{client}」はアシスタントの自己申告による名前です。そのアシスタントを設定した直後や、頼みごとをした場合にだけ許可してください。",
  "mcp.deny": "拒否",
  "mcp.allowRead": "{account} の読み取りを許可",
  "mcp.allowSend": "{account} からの送信を許可",
  "mcp.allowAttachments": "{account} の添付ファイルを許可",
  "mcp.allowMessageActions": "{account} のメッセージ変更を許可",
  "mcp.allowDraft": "{account} での下書きを許可",
  "mcp.moreWaiting": "ほかに待っている要求：{count} 件",
  "mcp.saveFailed": "この承認を保存できませんでした。アプリ設定 → AI アシスタントを確認してください。",
  "mcp.moreMessagesWaiting": "この回答を待っている、このアシスタントのほかの呼び出し：{count} 件",
  "settings.assistantsPending": "回答待ち",
  "settings.assistantsRegister": "登録",
  "settings.assistantsRegisterTitle": "Koushi を {client} に登録しますか？",
  "settings.assistantsRegisterExplain": "Koushi がこのコマンドを実行します。登録内容は {client} が自分の設定に保存し、Koushi がそのファイルを書き換えることはありません。",
  "settings.assistantsRegisterRun": "実行",
  "settings.assistantsRegisterRunning": "登録しています…",
  "settings.assistantsRegistered": "{client} に登録しました。何か頼んでから、Koushi で承認してください。",
  "settings.assistantsRegisterNotFound": "このコンピューターで {program} が見つかりませんでした。{client} をインストールするか、コマンドをコピーしてターミナルで実行してください。",
  "settings.assistantsRegisterFailed": "{client} が問題を報告しました（終了コード {code}）：",
  "settings.assistantsRegisterFailedNoCode": "{client} が問題を報告しました：",
  "settings.assistantsRegisterTimedOut": "{client} が1分以内に終わりませんでした。代わりにコマンドをコピーしてターミナルで実行してください。",
  "settings.assistantsRegisterInProgress": "別の登録がまだ実行中です。",
  "settings.assistantsRegisterUnsafe": "このコンピューターでは Koushi からこのコマンドを安全に実行できません。コピーしてターミナルで実行してください。",
  "settings.assistantsRegisterUnavailable": "ランチャーが使えないため、登録できません。",
  "settings.assistantsCreateExtension": "Claude Desktop 拡張を作成",
  "settings.assistantsExtensionExplain": "Koushi が Koushi.mcpb を作成して開くと、Claude Desktop がインストールの確認画面を表示します。Koushi を更新したら作り直してください。",
  "settings.assistantsExtensionOpened": "{path} を作成しました。Claude Desktop でインストールを完了してください。",
  "settings.assistantsExtensionSaved": "{path} を作成しました。Claude Desktop の「設定 → 拡張機能」からインストールするか、Claude のウィンドウにドラッグしてください。",
  "settings.assistantsExtensionFailed": "拡張を作成できませんでした。Koushi.mcpb をほかのアプリで開いている場合は、閉じてからもう一度お試しください。",
  "settings.assistantsOutdated": "{client} は古い Koushi のランチャーを使っています。Claude Desktop なら拡張を作り直してください。ほかのアシスタントなら、古い koushi の登録を削除してから登録し直してください。",
  "settings.updateIgnored":
    "Koushiを再起動するまで、このバージョンの自動通知はオフになります。ダウンロードは引き続き可能です。",
  "settings.updateDownloading": "Koushi {version}をダウンロードして検証しています…",
  "settings.updateReady": "Koushi {version}をインストールできます。",
  "settings.updateRestart": "再起動してインストール",
  "settings.updateInstalling": "Koushi {version}をインストールしています…",
  "settings.updateCheckFailed":
    "アップデートを確認またはダウンロードできませんでした。アプリはそのまま利用できます。",
  "settings.updateInstallFailed":
    "この場所のKoushiを更新できませんでした。書き込み可能なアプリケーションフォルダへ移動するか、最新版を手動でダウンロードしてください。",
  "settings.urlPreviews": "URLプレビュー",
  "settings.urlPreviewsEnabled": "リンクプレビューを表示",
  "settings.urlPreviewsDescription": "メッセージ内のリンクのプレビューを読み込む",
  "settings.urlPreviewsUnencrypted": "非暗号化ルームのURLプレビュー",
  "settings.urlPreviewsUnencryptedDescription": "非暗号化ルームではリンクのプレビューをデフォルトで読み込む",
  "settings.urlPreviewsEncrypted": "暗号化ルームのURLプレビュー",
  "settings.urlPreviewsEncryptedDescription": "暗号化ルームで送信されたリンクのプレビュー読み込みを有効にする",
  "settings.urlPreviewsEncryptedNotice": "暗号化ルームのプレビューはURLをホームサーバーやアクセス先サイトに知らせる可能性があります。",
  "settings.urlPreviewsEnabledForRoom": "このルームでリンクプレビューを有効にする",
  "timeline.linkPreviewHide": "プレビューを非表示",
  "timeline.linkPreviewFailed": "プレビューを読み込めませんでした",
  "timeline.linkPreviewLoading": "プレビューを読み込み中…",
  "settings.notificationDesktopDescription": "この端末だけの設定です。メール通知には影響しません。",
  "settings.notificationOsPermissionDenied": "macOS で Koushi の通知が許可されていないため、通知は表示されません。システム設定で許可すると届くようになります。",
  "settings.notificationOsPermissionNotDetermined": "macOS で Koushi の通知の許可がまだ確認されていません。許可すると通知が届くようになります。",
  "settings.notificationOsPermissionAllow": "通知を許可する",
  "settings.notificationOsPermissionOpenSettings": "システム設定を開く",
  "settings.notificationOsBannerBlocked": "通知バナーは表示されません。",
  "settings.notificationOsSoundBlocked": "通知音は鳴りません。",
  "settings.notificationOsBadgeBlocked": "Dock アイコンに未読件数は表示されません。",
  "settings.notificationOsNotNow": "今はしない",
  "settings.notificationOsDontRemind": "この案内を今後表示しない",
  "settings.notificationRetry": "再試行",
  "settings.notificationLoading": "通知設定を読み込み中…",
  "settings.notificationCategories": "通知する内容",
  "settings.notificationCategoriesDescription": "アプリ通知・メール通知・他のMatrixアプリで共通です。グループのメッセージがオフでも、暗号化されていないルームのメンション・返信は通知されます。個別のルームはルーム設定でミュートできます。",
  "settings.notificationCategoryDirectMessages": "ダイレクトメッセージ",
  "settings.notificationCategoryGroupMessages": "グループのメッセージ",
  "settings.notificationCategoryMentions": "メンション・返信",
  "settings.notificationCategoryInvites": "ルームへの招待",
  "settings.notificationCategoryMixed": "他のアプリで個別に設定されています。オンにするとすべてに適用されます。",
  "settings.notificationAccountMuted": "他のアプリでこのアカウントの通知がオフにされているため、アプリ通知もメール通知も届きません。",
  "settings.notificationAccountUnmute": "オンにする",
  "settings.emailNotifications": "メール通知",
  "settings.emailNotificationsDescription": "未読の通知をホームサーバーが時間をおいてメールでまとめて送ります。即時には届きません。下の通知ルールに従います。",
  "settings.emailNotificationsToggle": "メール通知",
  "settings.emailNotificationsSendingTo": "{address} に送信",
  "settings.emailNotificationsUnverifiedTarget": "このアカウントに登録されていないアドレスに送信しています",
  "settings.emailNotificationsOff": "オフ",
  "settings.emailNotificationsNeedsEmail": "先にメールアドレスを追加して所有を確認してください",
  "settings.emailNotificationsUnverifiedPushers": "このアカウントに登録されていないアドレス宛ての送信先が{count}件あります。メール通知をオフにすると削除されます。",
  "settings.emailNotificationsTarget": "送信先",
  "settings.emailVerified": "メールアドレス確認済み",
  "settings.emailVerifiedActive": "メールアドレス確認済み・通知の送信先",
  "settings.emailNotificationsNeedsRegisteredEmail": "登録済みのメールアドレスが必要です",
  "settings.emailRegisteredHeading": "登録済みのメールアドレス",
  "settings.emailRegisteredDescription": "ホームサーバーがこの Matrix アカウントに登録済みとして返しているアドレスです。ここにアドレスがあるだけではメール通知はオンになりません。",
  "settings.emailRegisteredNone": "このアカウントに登録済みのメールアドレスはありません。",
  "settings.emailWhyShown": "このアドレスが表示される理由",
  "settings.emailWhyShownDetail": "Koushi はこれらのアドレスを作成しません。ホームサーバーがこのアカウントについて保持している一覧を表示しています。「メールアドレス確認済み」は、メールによる所有確認が済んでいるとホームサーバーが記録していることを表します。デバイスや相手の検証とは関係なく、現在メールが届くことを保証するものでもありません。",
  "settings.emailManagedByAccount": "このアカウントのメールアドレスはアカウントページで管理します。",
  "settings.emailUnsupported": "このサーバーでは、ここからメールアドレスを追加できません。",
  "settings.emailUnsupportedExisting": "上に表示されているアドレスはすでにアカウントに登録済みです。これらのアドレスへのメール通知は引き続きオン/オフできます。",
  "settings.emailPending": "{address} に確認メールを送りました。メール内のリンクを開いてから「続行」を押してください。",
  "settings.emailResent": "確認メールを再送しました。",
  "settings.emailResend": "再送",
  "settings.emailConfirm": "続行",
  "settings.emailAdd": "メールアドレスを追加",
  "settings.emailAddAnother": "別のメールアドレスを追加",
  "settings.emailAddressLabel": "メールアドレス",
  "settings.emailAddHint": "所有を確認すると、このアドレスがアカウントに登録されます。メール通知がオンの場合は、送信先が新しいアドレスに切り替わります。",
  "settings.emailSendVerification": "確認メールを送信",
  "settings.notificationFailureUnsupported": "このサーバーは対応していません。",
  "settings.notificationFailureEmailInUse": "このメールアドレスは既に使われています。",
  "settings.notificationFailureEmailDenied": "このサーバーではこのメールアドレスを使えません。",
  "settings.notificationFailureInvalidEmail": "正しいメールアドレスを入力してください。",
  "settings.notificationFailureEmailNotVerified": "まだ確認されていません。メール内のリンクを開いてから、もう一度お試しください。",
  "settings.notificationFailureEmailNotRegistered": "このアドレスはアカウントに登録されていません。",
  "settings.notificationFailureAuthRejected": "パスワードが受け付けられませんでした。",
  "settings.notificationFailureRateLimited": "試行回数が多すぎます。少し待ってからお試しください。",
  "settings.notificationFailureNetwork": "ホームサーバーに接続できませんでした。",
  "settings.notificationFailureServer": "ホームサーバーで処理できませんでした。表示中の設定がサーバーの現在の状態です。",
  "settings.notificationFailureForbidden": "ホームサーバーがこの変更を許可していません。",
  "settings.notificationCategoryUnavailable": "このサーバーでは利用できません。",
  "settings.notificationEncryptedMentionsCaveat": "暗号化されたグループではサーバーがメンションを読めないため、グループのメッセージがオフの間、そこでのメンション・返信はこのアプリにだけ届き、メールや他の端末には届きません。",
  "settings.notificationEncryptedEventPushCaveat": "このサーバーは暗号化されたメッセージをすべて端末へ送るため、グループのメッセージをオフにしても、他の端末やメールでは暗号化ルームの通知が止まらない場合があります。",
  "settings.emailNotificationsOn": "オン",
  "settings.notificationBadges": "バッジ",
  "settings.notificationDesktop": "デスクトップ通知",
  "settings.notificationMessagePreviews": "通知にメッセージ本文を表示",
  "settings.notificationMessagePreviewsDescription":
    "既定ではオフです。オンにするとバナーにメッセージ本文が表示され、OSの通知履歴に残ることがあります。この設定はこの端末だけに保存されます。",
  "settings.notificationSound": "サウンド",
  "settings.notificationDelivery":
    "この端末から送信",
  "settings.notificationsTabList":
    "通知の種類",
  "settings.notificationsTabHomeserver":
    "ホームサーバー通知",
  "settings.notificationDeliveryPickTitle":
    "送信サービスを選択",
  "settings.notificationDeliveryPickResend":
    "Resend APIでメールを送信します。自分宛てならAPIキーだけで使えます。",
  "settings.notificationDeliveryPickSmtp":
    "メールボックスのSMTPサーバーでメールを送信します。主なサービスのプリセットがあります。",
  "settings.notificationDeliveryPickServerChan":
    "ServerChan TurboのSendKeyでWeChatに通知します。",
  "settings.notificationDeliveryNewDestinationOf":
    "新しい送信先: {service}",
  "settings.notificationDeliverySave":
    "保存",
  "settings.notificationDeliverySaving":
    "保存中…",
  "settings.notificationDeliverySaveFailed":
    "この送信先を保存できませんでした。入力内容を確認して、もう一度お試しください。",
  "settings.notificationDeliveryUnsaved":
    "未保存の変更があります",
  "settings.notificationDeliveryFieldsRequired":
    "保存するには必須項目を入力してください。",
  "settings.notificationDeliverySecretRequired":
    "この送信先を保存するには{label}を入力してください。",
  "settings.notificationDeliverySecretReenter":
    "サーバーまたはアカウントが変わったため、{label}をもう一度入力してください。",
  "settings.notificationDeliveryConsentRequired":
    "上のチェックボックスをオンにするか、名前のみを選んでください。",
  "settings.notificationDeliveryChipDirectMessages":
    "DM",
  "settings.notificationDeliveryChipMentions":
    "メンション",
  "settings.notificationDeliveryChipKeywords":
    "キーワード",
  "settings.notificationDeliveryChipWatched":
    "見守り{count}件",
  "settings.notificationDeliveryChipNoTargets":
    "対象なし",
  "settings.notificationDeliveryChipNamesOnly":
    "名前のみ",
  "settings.notificationDeliveryChipPrefix":
    "冒頭{count}文字",
  "settings.notificationDeliveryChipFull":
    "本文",
  "settings.notificationDeliveryChipDwell":
    "{minutes}分後",
  "settings.notificationDeliveryChipsLabel":
    "概要",
  "settings.notificationDeliveryDescription":
    "設定したサービスを通じてKoushi自身が送信するので、ホームサーバーがメールを送れなくても使えます。送信先ごとに対象・内容・タイミングを設定できます。",
  "settings.notificationDeliveryTriggers": "送信する対象",
  "settings.notificationDeliveryDirectMessages": "ダイレクトメッセージ",
  "settings.notificationDeliveryMentions": "メンション・返信",
  "settings.notificationDeliveryKeywords": "設定したキーワード",
  "settings.notificationDeliveryDwell":
    "送信までの待ち時間（秒）",
  "settings.notificationDeliveryDwellDescription":
    "この時間が過ぎても未読のままのルームだけを送信します。読んでいる途中の会話は送信されません。",
  "settings.notificationDeliveryInterval":
    "送信の最短間隔（秒）",
  "settings.notificationDeliveryIntervalDescription":
    "続けて通知があるときは、この間隔が過ぎるまでまとめて待ちます。にぎやかなルームでメールボックスがあふれるのを防ぎます。",
  "settings.notificationDeliveryOnlyUnfocused":
    "Koushiが非アクティブのときだけ",
  "settings.notificationDeliveryWatched":
    "見守るルーム・スペース",
  "settings.notificationDeliveryWatchedDescription":
    "見守るルームは、上の種類がオフでも送信します。ただし、既読・ミュート・Koushiが前面にある状態で開いているルームは送信しません。スペースを選ぶと、その中のすべてのルーム（後から追加されたルームも）が対象になります。",
  "settings.notificationDeliveryWatchedAdd": "ルーム・スペースを追加",
  "settings.notificationDeliveryWatchedEmpty": "選択されたルーム・スペースはありません",
  "settings.notificationDeliveryWatchedLimit":
    "ウォッチリストに登録できるルーム・スペースは{count}件までです。追加するには1件削除してください。",
  "settings.notificationDeliveryWatchedRemove": "{room}を削除",
  "settings.notificationDeliverySinks": "送信方法",
  "settings.notificationDeliveryAddSink":
    "送信先を追加",
  "settings.notificationDeliverySinkLimit":
    "送信方法は{count}件までです。追加するには1件削除してください。",
  "settings.notificationDeliverySinkName": "名前",
  "settings.notificationDeliverySinkFrom": "差出人アドレス",
  "settings.notificationDeliverySinkTo": "宛先メールアドレス",
  "settings.notificationDeliverySinkHost": "サーバー",
  "settings.notificationDeliverySinkPort": "ポート",
  "settings.notificationDeliverySinkUsername": "ユーザー名",
  "settings.notificationDeliverySinkSecret":
    "アプリパスワード",
  "settings.notificationDeliverySinkSecretSet":
    "保存済みです。変更するには新しい値を入力してください。",
  "settings.notificationDeliverySinkSecretMissing": "未設定",
  "settings.notificationDeliverySinkTest": "テスト送信",
  "settings.notificationDeliverySinkTestSending": "送信中…",
  "settings.notificationDeliverySinkRemove": "削除",
  "settings.notificationDeliverySinkDelete": "送信先を削除",
  "settings.notificationDeliverySinkDeleteConfirm": "この送信先と、保存した認証情報を削除しますか？",
  "settings.notificationDeliverySinkDeleteAction": "削除する",
  "settings.notificationDeliveryNeverSent": "まだ送信していません",
  "settings.notificationDeliveryResultInvalidSecret":
    "サービスがキーを受け付けませんでした。もう一度入力してください。",
  "settings.notificationDeliveryResultNotPermitted":
    "サービスがこの差出人またはアカウントを受け付けませんでした。差出人アドレスとアカウントの状態を確認してください。",
  "settings.notificationDeliveryResultRejected": "サービスがメッセージを拒否しました。",
  "settings.notificationDeliveryResultRateLimited":
    "送信回数が制限されています。しばらくしてから再試行します。",
  "settings.notificationDeliveryResultTransport": "サービスに接続できませんでした。",
  "settings.notificationsOs": "OS通知",
  "settings.notificationsOsDescription": "この端末でOSが表示する通知です。",
  "settings.notificationsOsUnsupported": "バナー、サウンド、バッジはこのプラットフォームではまだ利用できません。",
  "settings.notificationsHomeserver": "ホームサーバーの通知",
  "settings.notificationHomeserverSource":
    "これらはホームサーバーが送信し、アカウントのすべての端末に適用されます。",
  "settings.notificationDeliveryKeywordsHint":
    "キーワードはホームサーバーに保存され、ほかのクライアントと共有されます。キーワードに一致したメッセージはメンションとして届くため、このスイッチか「メンションと返信」のどちらかがオンなら送信します。",
  "settings.notificationDeliveryWatchedPick": "ルームまたはスペースを選択",
  "settings.notificationDeliveryWatchedRooms": "ルーム",
  "settings.notificationDeliveryWatchedSpaces": "スペース",
  "settings.notificationDeliveryWatchedUnknown": "現在のルーム一覧にありません",
  "settings.notificationDeliverySinkKindResend": "Resend（メールAPI）",
  "settings.notificationDeliverySinkKindSmtp": "SMTPリレー",
  "settings.notificationDeliverySinkKindServerChan":
    "WeChat（ServerChan Turbo）",
  "settings.notificationDeliveryResultAccepted":
    "サービスが受け付けました。",
  "settings.notificationDeliveryAcceptedHint":
    "「受け付けました」はサービスが要求を受け取ったという意味です。受信箱や端末に届いたことまでは確認できません。",
  "settings.notificationDeliveryRunningNote":
    "送信はこの端末で行うため、Koushiが起動していない間は何も送信されません。トレイに常駐していれば送信されます。",
  "settings.notificationDeliveryConfigured":
    "設定済み",
  "settings.notificationDeliveryNotConfigured":
    "未設定",
  "settings.notificationDeliveryStatusConfigured":
    "設定は完了しています（必須項目・認証情報・1つ以上の対象）。",
  "settings.notificationDeliveryStatusNeedsCredential":
    "未設定：認証情報を保存してください。",
  "settings.notificationDeliveryStatusNeedsTargets":
    "未設定：送信する対象を1つ以上選んでください。",
  "settings.notificationDeliveryStatusIncomplete":
    "未設定：必須項目を入力してください。",
  "settings.notificationDeliverySinkToPlaceholder":
    "you@example.com",
  "settings.notificationDeliveryResendToHint":
    "Resendアカウントに登録したメールアドレスを入力してください。このアドレスならドメインの設定なしで届きます。",
  "settings.notificationDeliveryCredentials":
    "接続",
  "settings.notificationDeliveryResendHint":
    "Resendの共有差出人 onboarding@resend.dev ならドメインの設定は不要ですが、Resendはそのアドレスからのメールを、Resendアカウントに登録したメールアドレスにしか届けません。ほかのアドレスに送るには、resend.com/domainsで自分のドメインを認証し、そのドメインのアドレスをここに入力してください。",
  "settings.notificationDeliverySecretResend":
    "Resend APIキー",
  "settings.notificationDeliverySecretServerChan":
    "SendKey",
  "settings.notificationDeliveryAdvanced":
    "詳細設定",
  "settings.notificationDeliveryServerChanIntro":
    "ServerChan TurboはWeChatへ通知を転送します。SendKeyの取得手順：",
  "settings.notificationDeliveryServerChanStepLogin":
    "sct.ftqq.comを開き、WeChatでQRコードを読み取ってログインします。",
  "settings.notificationDeliveryServerChanStepSendKey":
    "SendKeyページを開き、SendKey（SCTで始まる文字列）をコピーして、下のSendKey欄に貼り付けます。",
  "settings.notificationDeliveryServerChanStepChannel":
    "ほかに設定は不要です。既定の方糖サービスアカウント（方糖服务号）から届きます。",
  "settings.notificationDeliveryServerChanOpen":
    "sct.ftqq.comを開く",
  "settings.notificationDeliveryServerChanLimits":
    "無料プランで表示されるのは1日5件までです。それを超えると、サービスが受け付けても表示されないことがあります。WeChatのカードにはルーム名を示すタイトルだけが表示されます。",
  "settings.notificationDeliveryServerChanKeySctp":
    "ServerChan³のキー（sctpで始まる）のようです。対応しているのは、SCTで始まるServerChan TurboのSendKeyだけです。",
  "settings.notificationDeliveryServerChanKeyMalformed":
    "SendKeyは、SCTに英数字が続く形式です。",
  "settings.notificationDeliveryContent":
    "送信内容",
  "settings.notificationDeliveryContentNamesOnly":
    "本文は送らない",
  "settings.notificationDeliveryContentPrefix":
    "本文の冒頭を送る",
  "settings.notificationDeliveryContentFull":
    "本文をすべて送る",
  "settings.notificationDeliveryContentPrefixCount":
    "含める文字数",
  "settings.notificationDeliveryContentNeedsKey":
    "本文を含むモードを選ぶには、SendKeyを入力してください。",
  "settings.notificationDeliveryContentLimit":
    "{service}で送れるのはルームごとに最大{count}文字です。超える部分は切り詰め、切り詰めたことを明記します。",
  "settings.notificationDeliveryContentFallback":
    "画像、ファイル、復号できなかったメッセージ、削除されたメッセージは名前のみで送信します。",
  "settings.notificationDeliveryContentPlaintext":
    "{service}は、この本文をエンドツーエンド暗号化の外で平文として受け取ります。",
  "settings.notificationDeliveryContentIndependent":
    "OS通知のメッセージプレビュー設定とは別の設定です。",
  "settings.notificationDeliveryContentAlwaysSent":
    "スペース名・ルーム名・未読数は常に送ります。",
  "settings.notificationDeliveryPartnerAlias":
    "相手にエイリアスを設定していれば、その名前を使う",
  "settings.notificationDeliveryPartnerAliasHint":
    "ダイレクトメッセージの通知には相手の名前が入ります。エイリアスは{service}に送られます。エイリアスがない場合は、完全なMatrix ID（@user:server など）を使います。",
  "settings.notificationDeliveryPreview":
    "プレビュー",
  "settings.notificationDeliveryPreviewHint":
    "この設定で届くダイレクトメッセージ通知の例です。",
  "settings.notificationDeliveryPreviewSender":
    "差出人",
  "settings.notificationDeliveryPreviewSubject":
    "件名",
  "settings.notificationDeliveryPreviewTitle":
    "タイトル",
  "settings.notificationDeliveryPreviewBody":
    "本文",
  "settings.notificationDeliveryPreviewSampleAlias":
    "田中さん（デザイン班）",
  "settings.notificationDeliveryPreviewSampleMessage":
    "今日の午後、少し電話できますか？",
  "settings.notificationDeliveryConsentTitle":
    "メッセージ本文を暗号化せずに送信しますか？",
  "settings.notificationDeliveryConsentBody":
    "メッセージ本文は平文でこの端末を離れ、エンドツーエンド暗号化なしで{service}から{destination}へ送られます。そのサービスが本文を保持するかどうか、また保持期間は、そのサービスの規約によります。先に規約を確認してください。ルーム名はどちらでも送信されます。",
  "settings.notificationDeliveryConsentServerChanRecipient":
    "保存したSendKeyのWeChatアカウント",
  "settings.notificationDeliveryConsentRebind":
    "この同意は、このサービス・エンドポイント・受信者に限って有効です。いずれかを変更するか、新しいSendKeyを保存すると、名前のみに戻ります。",
  "settings.notificationDeliveryConsentAcknowledge":
    "本文が暗号化されずに送信されることを理解しました",
  "settings.notificationDeliveryTiming":
    "タイミング",
  "settings.notificationDeliverySecondsAsMinutes":
    "（{minutes}分）",
  "settings.notificationDeliveryOutcome":
    "状態",
  "settings.notificationDeliveryLastAttempt":
    "最終試行 {time}：",
  "settings.notificationDeliveryTestNeedsSecret":
    "テスト送信には、認証情報の保存が必要です。",
  "settings.emailNotificationsServerSupport":
    "このメールはホームサーバーが送信するため、ホームサーバーがメール通知に対応している場合だけ届きます。",
  "settings.emailNotificationsServerUnavailable":
    "matrix.orgは通知メールを送信しません。メールで通知を受け取るには、「この端末から送信」で送信先を追加してください。",
  "settings.notificationDeliverySinkEndpoint": "エンドポイント",
  "settings.notificationDeliverySinkEndpointDefault":
    "ローカルのスタブで試すとき以外は変更しないでください。既定値はサービスが公開しているエンドポイントです。",
  "settings.notificationDeliverySinkPreset": "メールボックスのプリセット",
  "settings.notificationDeliverySinkPresetCustom": "その他のサーバー",
  "settings.notificationDeliverySinkPresetHint":
    "プリセットは、提供元が公開しているリレー情報を入力します。最新かどうかは提供元の資料で確認してください。Koushiが代わりに更新することはありません。",
  "settings.notificationDeliverySinkTls": "接続の保護",
  "settings.notificationDeliverySinkTlsImplicit": "最初からTLSで接続（通常はポート465）",
  "settings.notificationDeliverySinkTlsStartTls": "接続後にSTARTTLS（通常はポート587）",
  "settings.notificationDeliverySinkUsernameFullAddress": "メールアドレス全体",
  "settings.notificationDeliverySinkSecretRetired":
    "サーバーまたはアカウントが変更されたため、保存されていたパスワードは削除されました。もう一度入力してください。",
  "settings.notificationDeliverySinkEmpty":
    "送信先はまだありません。追加するまで、この端末から何も送信されません。",
  "settings.notificationDeliverySinkFailed":
    "前回の送信に失敗しました",
  "settings.notificationDeliveryResultRateLimitedAfter":
    "送信回数が制限されています。次は約{seconds}秒後に試します。",
  "settings.notificationDeliverySecretHint.qqMail":
    "QQ Mail では、アカウントのパスワードではなく、メール設定で発行する認証コードを入力します。",
  "settings.notificationDeliverySecretHint.gmail":
    "Gmail では Google のアプリパスワードを使用します。2段階認証を有効にしている場合のみ発行できます。",
  "settings.notificationDeliverySecretHint.icloud":
    "iCloud Mail では、Apple Account でこのアプリ用に発行したアプリ用パスワードを使用します。",
  "settings.notificationKeywordHeading": "ホームサーバー上のキーワード",
  "settings.notificationKeywordEmpty": "キーワードはまだありません。",
  "settings.notificationKeywordAdd": "キーワードを追加",
  "settings.notificationKeywordRemove": "{keyword}を削除",
  "settings.notificationKeywordDisabled": "アカウントではオフ",
  "settings.notificationKeywordHint":
    "キーワードはホームサーバーに保存されるため、このアプリでも他の端末でも強調表示されます。上のスイッチは、この端末がメールで通知する対象を決めます。キーワードは大文字小文字を区別せず、単語単位で一致します。",
  "settings.notificationKeywordErrorEmpty": "キーワードを入力してください。",
  "settings.notificationKeywordErrorTooLong": "キーワードが長すぎます。",
  "settings.notificationKeywordErrorDuplicate": "そのキーワードはすでに一覧にあります。",
  "settings.notificationKeywordErrorLimit":
    "キーワードの一覧がいっぱいです。追加するには1件削除してください。",
  "settings.notificationKeywordErrorUnknownRule":
    "そのキーワードはサーバー上にありません。このページを開き直してからお試しください。",
  "settings.sendReadReceipts": "既読を送信",
  "settings.sendTypingNotifications": "入力通知を送信",
  "settings.notifications": "通知",
  "settings.localData": "ローカルデータ",
  "settings.localDataResetAvailable": "リカバリーまたはローカルリセットを利用できます",
  "settings.localEncryption": "ローカル暗号化",
  "settings.localEncryptionChecking": "確認中",
  "settings.localEncryptionHealthy": "保護されています",
  "settings.localEncryptionLocked": "資格情報ストアがロックされています",
  "settings.localEncryptionMissing": "資格情報が見つかりません",
  "settings.localEncryptionResetRequired": "ローカルデータのリセットが必要です",
  "settings.localEncryptionResetting": "ローカルデータをリセット中",
  "settings.localEncryptionUnavailable": "資格情報ストアを利用できません",
  "settings.localEncryptionUnknown": "未確認",
  "settings.localStore": "分離された暗号化名前空間",
  "settings.localStoreLabel": "ローカルストア",
  "settings.matrixAccount": "Matrixアカウント",
  "settings.messagingPrivacy": "メッセージとプライバシー",
  "settings.notRestored": "未復元",
  "settings.openRecovery": "リカバリーを開く",
  "settings.propertyEdit": "編集",
  "settings.propertyChange": "変更",
  "settings.propertySave": "保存",
  "settings.propertyClear": "クリア",
  "settings.propertySaving": "保存中…",
  "settings.propertySaved": "保存しました",
  "settings.preferences": "環境設定",
  "settings.profile": "プロフィール",
  "settings.profileAvatar": "アバター",
  "settings.profileDisplayName": "表示名",
  "settings.profileDisplayNamePlaceholder": "表示名",
  "settings.profileSavingAvatar": "アップロード中",
  "settings.profileSavingDisplayName": "保存中",
  "settings.profileUpdate": "更新",
  "settings.profileUploadAvatar": "アップロード",
  "settings.searchIndex": "暗号化ローカルインデックス",
  "settings.security": "セキュリティ",
  "settings.securityPrivacy": "セキュリティとプライバシー",
  "settings.accountManagement": "アカウント管理",
  "settings.manageAccount": "アカウントとデバイスを管理",
  "ownSessions.title": "{account} に未検証のセッションがあります",
  "ownSessions.account": "アカウント: {userId}\nホームサーバー: {homeserver}",
  "ownSessions.counts": "サインイン中のセッション: {total} 件。未検証: {unverified} 件。",
  "ownSessions.explain": "自分のセッションであれば、そのセッションから検証してください。心当たりがない場合は「アカウントとデバイスを管理」からサインアウトしてください。",
  "ownSessions.unverifiedList": "未検証のセッション",
  "ownSessions.lastSeen": "最終アクティブ: {time}",
  "ownSessions.review": "セッションを確認",
  "ownSessions.later": "後で",
  "ownSessions.otherSessions": "その他のセッション",
  "ownSessions.none": "このアカウントにサインインしている他のセッションはありません。",
  "ownSessions.notChecked": "Koushi はまだこのアカウントのセッションを確認していません。",
  "ownSessions.signOutHint": "Koushi はこの一覧をサインイン時と、最大 24 時間に 1 回確認します。セッションをサインアウトするには「アカウントとデバイスを管理」を使ってください。",
  "ownSessions.explainInKoushi": "自分のセッションであれば、そのセッションから検証してください。心当たりがない場合は「設定 → セッション」からサインアウトしてください。",
  "ownSessions.explainOtherClient": "自分のセッションであれば、そのセッションから検証してください。心当たりがない場合は、別の Matrix クライアントからサインアウトしてください。",
  "ownSessions.signOutHintInKoushi": "Koushi はこの一覧をサインイン時、最大 24 時間に 1 回、およびセッションをサインアウトした直後に確認します。",
  "ownSessions.signOutHintOtherClient": "Koushi はこの一覧をサインイン時と、最大 24 時間に 1 回確認します。セッションをサインアウトするには、別の Matrix クライアントを使ってください。",
  "ownSessions.signOut": "サインアウト",
  "ownSessions.signOutUnverified": "未検証のセッションをすべてサインアウト（{count} 件）",
  "ownSessions.signOutTitle": "{userId} のセッションをサインアウトしますか？",
  "ownSessions.signOutIntro": "次のセッションをサインアウトします（{count} 件）:",
  "ownSessions.signOutList": "サインアウトするセッション",
  "ownSessions.signOutConsequence": "これらのセッションを使っている他の端末やエージェント、スクリプトは、再度サインインが必要になります。このセッションはサインインしたままです。",
  "ownSessions.signOutPassword": "続行するにはパスワードを入力してください",
  "ownSessions.signOutNoPassword": "このセッションではパスワードの入力は不要です。",
  "ownSessions.signOutAction": "サインアウトする",
  "ownSessions.signOutWorking": "セッションをサインアウトしています…",
  "ownSessions.signOutWrongPassword": "パスワードが正しくありません。セッションはサインアウトされていません。",
  "ownSessions.signOutPasswordRequired": "これらのセッションをサインアウトするには、サーバーがアカウントのパスワードを求めています。入力してもう一度お試しください。",
  "ownSessions.signOutUnsupported": "これらのセッションはここではサインアウトできません。一覧が変わったか、Koushi では完了できない手順をサーバーが求めています。「セッション」を開き直して再度お試しいただくか、別の Matrix クライアントを使ってください。",
  "ownSessions.signOutRateLimited": "サーバーがリクエストを制限しています。しばらく待ってから再度お試しください。",
  "settings.manageAccountHint": "このサーバーのアカウントとデバイスの管理ページをブラウザで開きます。",
  "settings.changePassword": "パスワードを変更",
  "settings.changePasswordLabel": "新しいパスワード",
  "settings.changePasswordConfirm": "新しいパスワード（確認）",
  "settings.changePasswordMismatch": "パスワードが一致しません",
  "settings.passwordChanged": "パスワードを変更しました",
  "settings.deactivateAccount": "アカウントを無効化",
  "settings.dangerZone": "危険な操作",
  "settings.deactivateAccountEntryHint": "{userId} を永久に使えなくします。サインアウトとは異なります。",
  "settings.deactivateAccountTarget": "無効化するアカウント",
  "settings.deactivateAccountIntro": "アカウントの無効化は元に戻せません。次のようになります:",
  "settings.deactivateAccountConsequenceDisable": "アカウントが永久に無効になります。再びサインインすることはできず、ユーザー ID も再利用できません。",
  "settings.deactivateAccountConsequenceRooms": "すべてのルームとチャットから退出します。",
  "settings.deactivateAccountConsequenceIdentity": "ID サーバーからアカウント情報が削除されます。",
  "settings.deactivateAccountConsequenceMessages": "メッセージは登録済みユーザーには引き続き表示されますが、削除を選んだ場合は新規ユーザーや未登録ユーザーには表示されなくなります。",
  "settings.deactivateAccountDeleteMessages": "自分のメッセージをすべて削除",
  "settings.deactivateAccountDeleteMessagesNotice": "今後参加するユーザーには会話が不完全に見える場合があります。",
  "settings.deactivateAccountPassword": "続行するにはパスワードを入力してください",
  "settings.deactivateAccountFinalConfirmTitle": "{userId} を無効化しますか？",
  "settings.deactivateAccountFinalConfirm": "このアカウントを無効化することを確認してください。この操作は元に戻せません。",
  "settings.deactivateAccountFinalAction": "完全に無効化する",
  "settings.deactivateAccountWorking": "アカウントを無効化しています…",
  "settings.deactivateAccountWrongPassword": "パスワードが正しくありません。アカウントは無効化されていません。",
  "settings.accountDeactivated": "アカウントを無効化しました",
  "settings.accountManagementFailed": "アカウント操作に失敗しました",
  "settings.signOut": "サインアウト",
  "settings.signOutAccount": "{account} からサインアウト",
  "settings.signOutAccountTitle": "{account} からサインアウトしますか？",
  "settings.signOutAndRemoveTitle": "{account} からサインアウトしてタブを削除しますか？",
  "settings.signOutTarget": "アカウント: {userId}\nホームサーバー: {homeserver}",
  "settings.signOutBody": "このデバイスの Koushi でこのアカウントからサインアウトします。後で再度サインインできます。",
  "settings.signOutAndRemoveBody": "このデバイスの Koushi でこのアカウントからサインアウトし、タブを削除します。",
  "settings.signOutOthersStay": "他のアカウントはサインインしたままです。",
  "settings.signOutConfirmAction": "サインアウト",
  "settings.signOutAndRemoveAction": "サインアウトして削除",
  "settings.keyManagement": "鍵管理",
  "settings.roomKeyExport": "ルーム鍵エクスポート",
  "settings.roomKeyExportDestination": "鍵エクスポート先",
  "settings.roomKeyExportIdle": "未エクスポート",
  "settings.roomKeyExporting": "エクスポート中",
  "settings.roomKeyExportedUnknown": "エクスポート済み",
  "settings.roomKeyExportedCount": "{count} セッションをエクスポート済み",
  "settings.roomKeyExportFailed": "エクスポート失敗: {reason}",
  "settings.exportRoomKeys": "ルーム鍵をエクスポート",
  "settings.chooseRoomKeyExportFile": "エクスポート先ファイルを選択",
  "settings.roomKeyImport": "ルーム鍵インポート",
  "settings.roomKeyImportSource": "鍵インポート元",
  "settings.roomKeyImportIdle": "未インポート",
  "settings.roomKeyImporting": "インポート中",
  "settings.roomKeyImportedCount": "{imported}/{total} をインポート済み",
  "settings.roomKeyImportFailed": "インポート失敗: {reason}",
  "settings.importRoomKeys": "ルーム鍵をインポート",
  "settings.chooseRoomKeyImportFile": "インポート元ファイルを選択",
  "settings.migrateToKoushi": "Koushi へ移行",
  "settings.migrateIntro": "Element または Element X から履歴を移します。最初の経路は他の端末も、届くはずのリクエストも必要としないので、まずこれを試してください。",
  "settings.migrateRecommended": "最も確実",
  "settings.migrateKeyFileTitle": "1. エクスポートした鍵ファイルを取り込む",
  "settings.migrateKeyFileCopy": "Element でルーム鍵をファイルにエクスポートし（設定 → セキュリティ → E2E ルーム鍵をエクスポート、Element Web も同じメニューです）、ここで取り込みます。必要なのはそのファイルに付けたパスフレーズだけで、もう一方のアプリからは何も要りません。",
  "settings.migrateRecoveryTitle": "2. リカバリーキーで復元する",
  "settings.migrateRecoveryCopy": "リカバリーキーまたはセキュリティフレーズを控えてある場合は、ここに入力してください。他の端末を使わず、アカウントのセキュアバックアップをそのまま復元します。結果は下のセキュアバックアップの状態に表示されます。",
  "settings.migrateRecoverySecret": "リカバリーキーまたはセキュリティフレーズ",
  "settings.migrateRecoveryAction": "鍵を復元",
  "settings.migrateRequestFailed": "リクエストを開始できませんでした。もう一度試すか、他の経路を使ってください。",
  "settings.migrateElementTitle": "3. この PC の Element Desktop から取り込む",
  "settings.migrateElementCopy": "Koushi は Element 自身にルーム鍵のエクスポートを要求して取り込みます。そのために Element を終了し、この PC の中だけで使うデバッグポート付きで起動し直し、鍵をメモリ上で受け取ります。鍵を運ぶ一時ファイルは、取り込みの成否にかかわらず削除します。Element が閉じていた場合は、取り込みのためだけに起動し、そのあと終了します。",
  "settings.migrateElementCopyRunning": "Koushi は起動中の Element を終了し、後で起動し直します。この PC の中だけで使うデバッグポートからルーム鍵のエクスポートを受け取り、鍵を運ぶ一時ファイルは取り込みの成否にかかわらず削除します。",
  "settings.migrateElementAction": "Element Desktop から取り込む",
  "settings.migrateElementConfirm": "Element Desktop から鍵を取り込みますか？",
  "settings.migrateElementConfirmBody": "Element が Koushi と同じアカウントでサインインしている場合のみ承認してください。Element は終了して起動し直すため、未送信の内容は失われます。",
  "settings.migrateElementStaged": "Element Desktop から {keys} 個の鍵（{rooms} ルーム分）を受け取りました。取り込み自体はバックグラウンドで進み、結果は鍵管理の状態に表示されます。",
  "settings.migrateElementFailed": "Element Desktop からの取り込みが完了しませんでした。Element が起動したままの可能性があります。終了してから再試行してください。",
  "settings.migrateVerifyTitle": "4. 別のデバイスで検証する",
  "settings.migrateVerifyCopy": "最終手段です。古い端末にサインインしたままにし、その端末からこのセッションを承認すると鍵が届きます。この経路は止まりやすいことが分かっています。リクエストが相手のアプリに届かないと、その状態では何も送れません。",
  "settings.migrateVerifyAction": "別のデバイスで検証",
  "settings.migrateVerifyFallback": "1 分待っても相手のアプリにリクエストが出ない場合は、経路 1 か 2 を使ってください。どちらも何かが届く必要はありません。",
  "settings.migrateVerifyFallbackKeyFile": "経路 1 へ",
  "settings.migrateVerifyFallbackRecovery": "経路 2 へ",
  "settings.migrateNothingTitle": "何も復元できない場合",
  "settings.migrateNothingCopy": "以前に受信した暗号化された履歴は、上のどの経路でも鍵が見つからなければ読めないままです。Koushi 側で復元することはできません。新しいセキュアバックアップは今後のメッセージだけを守ります。ブラウザでも使っているアカウントは、Element Web でバックアップを確認し、キーをリセットできます。",
  "settings.migrateNothingAction": "新しいセキュアバックアップを作成",
  "settings.migrateNothingElementWeb": "Element Web のセキュリティ設定を開く",
  "settings.migrateDetectInstalled": "この PC に Element Desktop がインストールされています。",
  "settings.migrateDetectRunning": "この PC で Element Desktop が起動しています。",
  "settings.migrateDetectAbsent": "この PC に Element Desktop はありません。",
  "settings.migrateDetectImportDisabled": "このビルドでは取り込みが無効です。",
  "settings.migrateDetectPlatformUnsupported": "取り込みは macOS でのみ動作します。",
  "settings.migrateDetectElementX": "Element X のデータもありますが、鍵は Koushi が読めないキーで暗号化されています。",
  "settings.migrateDetectUnknown": "この PC の Element 関連のデータを確認できませんでした。",
  "settings.roomKeyPassphrasePromptExport":
    "ルーム鍵エクスポート用のパスフレーズを入力します。",
  "settings.roomKeyPassphrasePromptImport":
    "このルーム鍵ファイルのパスフレーズを入力します。",
  "settings.roomKeyPassphrase": "ルーム鍵パスフレーズ",
  "settings.secureBackup": "セキュアバックアップ",
  "settings.secureBackupPassphrase": "セキュアバックアップのパスフレーズ",
  "settings.recoveryKeyDestination": "リカバリーキー保存先",
  "settings.setupSecureBackup": "セキュアバックアップをセットアップ",
  "settings.secureBackupIdle": "未セットアップ",
  "settings.secureBackupSettingUp": "セットアップ中",
  "settings.secureBackupEnabled": "有効",
  "settings.secureBackupFailed": "セットアップ失敗: {reason}",
  "settings.recoveryKeyReady": "リカバリーキー準備済み",
  "settings.recoveryKeySaved": "リカバリーキー保存済み",
  "settings.createNewRecoveryKey": "新規作成…",
  "settings.recoveryKey": "リカバリーキー",
  "settings.recoveryKeyShowHint": "すでにあるリカバリーキーをここで再表示することはできません。紛失した場合は新しいキーを作成してください。新しいキーはセキュアバックアップの画面に表示され、保存したことを確認するまでその画面が表示されたままになります。",
  "settings.recoveryKeyGateBlocks": "セキュアバックアップが有効になるまで、新しいリカバリーキーは作成できません。",
  "settings.changeSecureBackupPassphrase": "セキュアバックアップのパスフレーズを変更",
  "settings.oldSecureBackupSecret": "現在のリカバリーシークレット",
  "settings.newSecureBackupPassphrase": "新しいセキュアバックアップのパスフレーズ",
  "settings.updateSecureBackupPassphrase": "セキュアバックアップのパスフレーズを更新",
  "settings.passphraseChangeIdle": "パスフレーズ変更なし",
  "settings.passphraseChangeChanging": "変更中",
  "settings.passphraseChangeChanged": "変更済み",
  "settings.passphraseChangeRecoveryKeySaved": "変更済み、リカバリーキー保存済み",
  "settings.passphraseChangeFailed": "変更失敗: {reason}",
  "settings.resetLocalData": "ローカルデータをリセット",
  "settings.resetLocalDataConfirm": "このセッションのローカルデータをリセットしますか？このデバイス上の Matrix ストア、キャッシュ済み履歴、保存済み資格情報が削除されます。この操作は元に戻せません。",
  "gate.resetForNewDevice": "ローカルデータを削除して新しいデバイスとしてログイン",
  "gate.resetForNewDeviceConfirm": "このセッションのローカルデータを削除し、新しいデバイス ID でログインし直しますか？この端末上の暗号化ストア、キャッシュ済み履歴、保存済み資格情報が削除されます。ホームサーバー上のメッセージは削除されません。この操作は元に戻せません。",
  "settings.session": "セッション",
  "settings.sessionSecretLabel": "セッションシークレット",
  "settings.sessionSecret": "OS資格情報ストア",
  "settings.saving": "保存中",
  "settings.switch": "切り替え",
  "settings.userId": "ユーザーID",
  "settings.theme": "テーマ",
  "settings.themeDark": "ダーク",
  "settings.themeLight": "ライト",
  "settings.themeSystem": "システム",
  "settings.typography": "タイポグラフィ",
  "settings.uiFont": "UIフォント",
  "scheduled.cancel": "予約送信をキャンセル",
  "scheduled.attachmentsUnsupported": "予約メッセージには添付ファイルを追加できません。",
  "scheduled.bodyInput": "予約メッセージ",
  "scheduled.edit": "予約送信を編集",
  "scheduled.localFallback": "ローカルフォールバック",
  "scheduled.localFallbackNotice": "ローカルフォールバック：このアプリが起動中のときだけ送信されます。",
  "scheduled.panelEmpty": "予約メッセージはありません",
  "savedMessages.title": "保存済みメッセージ",
  "savedMessages.saveAction": "メッセージを保存",
  "savedMessages.unsaveAction": "保存を解除",
  "savedMessages.jumpToMessage": "メッセージへ移動",
  "savedMessages.refresh": "保存済みメッセージを更新",
  "savedMessages.retry": "再試行",
  "savedMessages.loading": "保存済みメッセージを読み込み中...",
  "savedMessages.refreshing": "保存済みメッセージを更新中...",
  "savedMessages.empty": "保存されたメッセージはまだありません。",
  "savedMessages.emptyHint": "メッセージ操作メニューからメッセージを保存すると、後からすぐに開けます。",
  "savedMessages.savedAt": "{time} に保存",
  "savedMessages.saving": "メッセージを保存中...",
  "savedMessages.unsaving": "保存を解除中...",
  "savedMessages.loadFailed": "保存済みメッセージを読み込めませんでした。",
  "savedMessages.operationFailed": "保存済みメッセージを更新できませんでした。",
  "savedMessages.errorNotSaved": "このメッセージはすでに保存されていません。",
  "savedMessages.errorForbidden": "ホームサーバーで保存済みメッセージの更新が許可されませんでした。",
  "savedMessages.errorNetwork": "保存済みメッセージの更新中にネットワークエラーが発生しました。",
  "composer.sticker": "スタンプを送信",
  "composer.stickerPicker": "スタンプピッカー",
  "composer.stickerSearch": "スタンプを検索",
  "composer.stickerEmpty": "スタンプパックがまだありません。設定から作成またはインポートできます。",
  "composer.stickerNoResults": "一致するスタンプが見つかりません。",
  "settings.gifPicker": "GIF ピッカー",
  "settings.gifPickerDescription": "ご自身の API キーを使って外部プロバイダーから GIF を検索・挿入します。送信時はホームサーバーへアップロードせず、プロバイダーの URL を投稿します。",
  "settings.gifPickerEnabled": "GIF ピッカーを有効にする",
  "settings.gifPickerEnabledHint": "既定ではオフです。有効にすると、選択したプロバイダーへの検索と、そのプロバイダーのドメイン上の GIF のインライン表示を許可します。",
  "settings.gifPickerProvider": "プロバイダー",
  "settings.gifPickerProviderGiphy": "Giphy",
  "settings.gifPickerRating": "コンテンツレーティング",
  "settings.gifPickerRatingG": "G（全年齢）",
  "settings.gifPickerRatingPg": "PG",
  "settings.gifPickerRatingPg13": "PG-13",
  "settings.gifPickerRatingR": "R",
  "settings.gifPickerApiKey": "Giphy API キー",
  "settings.gifPickerApiKeyHint": "OS の資格情報ストアに保存されます。Koushi がプロバイダーキーを同梱したりログに記録したりすることはありません。",
  "settings.gifPickerApiKeySet": "保存済みです。新しいキーを入力すると置き換わります。",
  "settings.gifPickerApiKeyMissing": "未設定です。GIF を検索するにはご自身の Giphy API キーを入力してください。",
  "settings.gifPickerApiKeySave": "キーを保存",
  "settings.gifPickerApiKeyRemove": "キーを削除",
  "settings.gifPickerApiKeySaving": "キーを保存しています…",
  "settings.gifPickerApiKeyClearing": "キーを削除しています…",
  "settings.gifPickerErrorInvalidSecret": "制御文字を含まない有効な API キーを入力してください。",
  "settings.gifPickerErrorStoreUnavailable": "システムの資格情報ストアにアクセスできませんでした。",
  "composer.gifPicker": "GIF ピッカー",
  "composer.gifButton": "GIF を挿入",
  "composer.gifSearch": "Giphy を検索…",
  "composer.gifTrending": "トレンド",
  "composer.gifLoading": "GIF を読み込み中…",
  "composer.gifNoResults": "GIF が見つかりませんでした。",
  "composer.gifLoadMore": "さらに読み込む",
  "composer.gifRetry": "再試行",
  "composer.gifPoweredByGiphy": "Powered by GIPHY",
  "composer.gifErrorMissingKey": "GIF を閲覧するにはアプリ設定で Giphy API キーを追加してください。",
  "composer.gifErrorOpenSettings": "アプリ設定を開く",
  "composer.gifErrorInvalidKey": "Giphy API キーが拒否されました。アプリ設定で確認してください。",
  "composer.gifErrorRateLimited": "Giphy のレート制限に達しました。しばらくしてから再試行してください。",
  "composer.gifErrorOffline": "Giphy に接続できませんでした。ネットワーク接続を確認して再試行してください。",
  "composer.gifErrorGeneric": "現在 GIF を読み込めませんでした。",
  "composer.gifSelect": "GIF「{title}」を選択",
  "composer.gifPendingLabel": "送信準備完了の GIF",
  "composer.gifPendingRemove": "GIF を取り消す",
  "timeline.gifRemoteLabel": "GIF",
  "timeline.gifRemoteLoading": "GIF を読み込み中…",
  "timeline.gifRemoteOpenLink": "GIF のリンクを開く",
  "timeline.gifPausedBadge": "GIF",
  "upload.gifAnimationPreserved": "アニメーションを維持（元の GIF）",
  "composer.stickerSend": "スタンプ {name} を送信",
  "composer.customEmojiResolved": "下書き内のカスタム絵文字",
  "emoji.customPacks": "カスタム絵文字",
  "emoji.customPackPersonal": "個人パック",
  "emoji.customPackRoom": "ルームパック",
  "imagePacks.title": "カスタム絵文字・スタンプパック",
  "imagePacks.description": "個人パック（im.ponies.user_emotes）とルーム画像パック（m.image_pack）を管理します。",
  "imagePacks.refresh": "パックを更新",
  "imagePacks.loading": "画像パックを読み込み中...",
  "imagePacks.scopeLabel": "パックの保存先",
  "imagePacks.scopeAccount": "個人アカウントパック",
  "imagePacks.scopeRoom": "ルームパック",
  "imagePacks.roomSelectLabel": "ルーム",
  "imagePacks.stateKeyLabel": "ステートキー",
  "imagePacks.stateKeyPlaceholder": "任意（既定は空）",
  "imagePacks.createTitle": "パックを作成",
  "imagePacks.displayNameLabel": "パック名",
  "imagePacks.displayNamePlaceholder": "マイスタンプ・絵文字",
  "imagePacks.usageEmoticon": "絵文字",
  "imagePacks.usageSticker": "スタンプ",
  "imagePacks.createButton": "パックを作成",
  "imagePacks.deletePack": "パックを削除",
  "imagePacks.exportPack": "JSONをエクスポート",
  "imagePacks.exportedTitle": "エクスポートされたMSC2545 JSON",
  "imagePacks.copyExported": "JSONをコピー",
  "imagePacks.importTitle": "MSC2545 JSONをインポート",
  "imagePacks.importJsonLabel": "パックJSON",
  "imagePacks.importJsonPlaceholder": "例: {\"pack\":{\"display_name\":\"...\"},\"images\":{...}}",
  "imagePacks.importReplace": "既存のパック内容を置き換える",
  "imagePacks.importButton": "パックをインポート",
  "imagePacks.addImageTitle": "画像を追加",
  "imagePacks.shortcodeLabel": "ショートコード",
  "imagePacks.shortcodePlaceholder": "例: wave",
  "imagePacks.bodyLabel": "説明",
  "imagePacks.bodyPlaceholder": "任意の説明",
  "imagePacks.imageFileLabel": "画像ファイル",
  "imagePacks.imageMxcLabel": "またはMXC URI",
  "imagePacks.imageMxcPlaceholder": "例: mxc://server/media-id",
  "imagePacks.addImageButton": "画像を追加",
  "imagePacks.renameShortcodeLabel": "新しいショートコード",
  "imagePacks.renameShortcodeButton": "変更",
  "imagePacks.removeImage": "画像を削除",
  "imagePacks.empty": "カスタム絵文字・スタンプパックはまだありません。",
  "imagePacks.packEmpty": "このパックにはまだ画像がありません。",
  "imagePacks.working": "画像パックを更新中...",
  "imagePacks.saved": "画像パックを更新しました。",
  "imagePacks.loadFailed": "画像パックを読み込めませんでした。",
  "imagePacks.errorInvalidShortcode": "ショートコードはコロンや空白を含まない1〜64文字で指定してください。",
  "imagePacks.errorDuplicateShortcode": "そのショートコードはこのパックに既に存在します。",
  "imagePacks.errorInvalidMxc": "有効な mxc:// URI を指定してください。",
  "imagePacks.errorInvalidJson": "MSC2545パックJSONの形式が正しくありません。",
  "imagePacks.errorInvalidImage": "未対応または不正な画像データです。",
  "imagePacks.errorPackAlreadyExists": "このスコープには既に画像パックが存在します。",
  "imagePacks.errorNotFound": "パックまたは画像が見つかりません。",
  "imagePacks.errorForbidden": "このパックを編集する権限がありません。",
  "imagePacks.errorNetwork": "画像パックの更新中にネットワークエラーが発生しました。",
  "imagePacks.errorGeneric": "画像パックを更新できませんでした。",
  "composer.moreActions": "その他の操作",
  "poll.createAction": "投票を作成",
  "poll.dialogTitle": "投票を作成",
  "poll.questionLabel": "質問",
  "poll.questionPlaceholder": "質問を入力",
  "poll.kindLabel": "投票の種類",
  "poll.kindDisclosed": "公開投票（リアルタイム集計）",
  "poll.kindUndisclosed": "非公開投票（終了後に結果を表示）",
  "poll.optionsLabel": "選択肢",
  "poll.maxSelectionsLabel": "選択できる数",
  "poll.optionPlaceholder": "選択肢 {index}",
  "poll.addOption": "選択肢を追加",
  "poll.removeOption": "選択肢 {index} を削除",
  "poll.createSubmit": "作成",
  "poll.endAction": "投票を終了",
  "poll.endedBadge": "投票終了",
  "poll.undisclosedBadge": "結果非公開",
  "poll.undisclosedNotice": "結果は投票終了後に表示されます。",
  "poll.voteCountOne": "{count} 票",
  "poll.voteCountMany": "{count} 票",
  "poll.totalVotesOne": "合計 {count} 票",
  "poll.totalVotesMany": "合計 {count} 票",
  "poll.finalResultsWithVotesOne": "最終結果 · {count} 票",
  "poll.finalResultsWithVotesMany": "最終結果 · {count} 票",
  "poll.winnerLabel": "最多得票",
  "scheduled.persistenceFailed":
    "予約送信の変更をこの端末に保存できませんでした。アプリを再起動すると失われる可能性があります。",
  "scheduled.save": "予約送信を保存",
  "scheduled.schedule": "予約送信",
  "scheduled.sendLater": "あとで送信",
  "scheduled.sendLaterWithCount": "あとで送信（予約 {count} 件）",
  "scheduled.serverDelayedEvents": "サーバー予約",
  "scheduled.threadReply": "スレッド返信",
  "scheduled.timeInput": "予約送信日時",
  "scheduled.timeEarlierHour": "1 時間前",
  "scheduled.timeEarlierTenMinutes": "10 分前",
  "scheduled.timeLaterTenMinutes": "10 分後",
  "scheduled.timeLaterHour": "1 時間後",
  "scheduled.title": "予約メッセージ",
  "scheduled.mixedDelivery": "配送方法が混在",
  "trust.acceptVerification": "承認",
  "trust.closeVerification": "閉じる",
  "trust.confirmSas": "確認",
  "trust.cancelIdentityReset": "IDリセットをキャンセル",
  "trust.continueIdentityReset": "続行",
  "trust.crossSigning": "クロス署名",
  "trust.declineVerification": "拒否",
  "trust.deviceBlocked": "ブロック済み",
  "trust.deviceCount": "デバイス {count} 台",
  "trust.deviceOrdinal": "デバイス {index}",
  "trust.deviceUnknown": "不明",
  "trust.deviceUnverified": "未検証",
  "trust.deviceVerified": "検証済み",
  "trust.deviceCrossSigned": "クロス署名済み",
  "trust.deviceNotCrossSigned": "未クロス署名",
  "trust.devices": "デバイス",
  "trust.enableKeyBackup": "有効化",
  "trust.encryption": "暗号化",
  "trust.failureCancelled": "キャンセル済み",
  "trust.failureForbidden": "禁止",
  "trust.failureInvalidPassphrase": "パスフレーズが無効",
  "trust.failureMismatch": "不一致",
  "trust.failureNetwork": "ネットワーク",
  "trust.failureSdk": "SDKエラー",
  "trust.failureTimeout": "タイムアウト",
  "trust.identityReset": "IDリセット",
  "trust.identityResetAuthUnknown": "認証を利用できません",
  "trust.identityResetPassword": "パスワード",
  "trust.keyBackup": "鍵バックアップ",
  "trust.noDevices": "デバイスなし",
  "trust.resetIdentity": "リセット",
  "trust.resetIdentityConfirmTitle": "{account} の ID をリセットしますか？",
  "trust.resetIdentityConfirmBody": "このアカウントの暗号 ID だけがリセットされます。このアカウントの他のセッションは再度検証が必要になり、連絡先には ID が変更されたことが表示される場合があります。",
  "trust.resetIdentityConfirmAction": "ID をリセット",
  "trust.sasEmoji": "SAS絵文字 {index}",
  "trust.sasEmojiList": "SAS絵文字",
  "trust.setupCrossSigning": "セットアップ",
  "trust.statusAwaitingAuth": "認証待ち",
  "trust.statusBootstrapping": "セットアップ中",
  "trust.statusConfirming": "確認中",
  "trust.statusDisabled": "無効",
  "trust.statusEnabled": "有効",
  "trust.statusEnabling": "有効化中",
  "trust.statusFailed": "失敗",
  "trust.statusFailedReason": "失敗: {reason}",
  "trust.statusIdle": "待機中",
  "trust.statusInProgress": "進行中",
  "trust.statusMissing": "不足",
  "trust.statusNeedsAttention": "確認が必要",
  "trust.statusNotTrusted": "信頼されていません",
  "trust.statusResetting": "リセット中",
  "trust.statusRestoringBackup": "{restored}/{total} を復元中",
  "trust.statusRestoringBackupOpen": "{restored} を復元中",
  "trust.statusSasPresented": "絵文字を比較",
  "trust.statusTrusted": "信頼済み",
  "trust.statusUnknown": "不明",
  "trust.statusVerificationAccepted": "承認済み",
  "trust.statusVerificationRequested": "リクエスト待ち",
  "trust.statusVerificationWaiting": "相手の承認を待っています",
  "trust.statusVerified": "検証済み",
  "trust.userIdentityReset": "IDリセット",
  "trust.userUnverified": "未検証",
  "trust.userVerified": "検証済み",
  "trust.verification": "デバイス検証",
  "gate.title": "このセッションを検証",
  "gate.sessionExpired": "セッションの有効期限が切れました",
  "gate.sessionExpiredCopy": "このセッションは期限切れになったか、取り消されました。続行するには再度サインインしてください。",
  "gate.verifying": "このセッションを検証中…",
  "gate.finishing": "サインインを完了しています…",
  "gate.preparing": "ルームを準備しています…",
  "gate.checking": "デバイスの信頼状態を確認中…",
  "gate.discovering": "認証方法を確認中…",
  "gate.rejecting": "未検証セッションを拒否中…",
  "gate.locked": "このセッションは再検証が必要です。",
  "gate.otherDevice": "別のデバイスで検証",
  "gate.verifyRecoveryKey": "リカバリーキーで検証",
  "gate.noRecoveryKeyTitle": "リカバリーキーがありません",
  "gate.noRecoveryKeyCopy":
    "リカバリー情報がないため、Koushi はこのセッションを検証できません。すでに検証済みの Matrix クライアントでリカバリーを設定するか、リカバリーが本当に利用できない場合は暗号 ID をリセットしてください。それまでこの端末はサインインしたままで、他のクライアントには未検証として表示される場合があります。",
  "gate.deviceVerificationDialogTitle": "デバイス検証を試しますか？",
  "gate.deviceVerificationDialogPrepare": "先に、このアカウントで既に検証済みのアプリまたはセッションを開いて、そのままにしておいてください。リクエストはそこに表示され、通知としては届かない場合があります。",
  "gate.deviceVerificationDialogCopy": "デバイス間検証は、相手のデバイスがオフライン、同期が遅い、または鍵が不足している場合に不安定になることがあります。可能な場合はリカバリーキーでの検証をおすすめします。",
  "gate.useRecoveryKey": "リカバリーキーを使う",
  "gate.tryDeviceVerificationAnyway": "それでもデバイス検証を試す",
  "gate.deviceVerificationWaiting": "既に検証済みのアプリまたはセッションを開いたまま、まだ承認していない場合はそちらで承認してください。",
  "gate.deviceVerificationTimeoutNextSteps": "他のセッションが応答しませんでした。このアカウントで既に検証済みのアプリまたはセッションを開いたまま、もう一度お試しください。それでも届かない場合は別の方法で検証してください。表示されている場合はリカバリーキーまたはセキュリティフレーズ、Secure Backup の復元、またはアカウント設定の「暗号化」でのルームキーのエクスポートファイルの取り込みです。",
  "gate.duplicateOneTimeKeyTitle": "このセッションは新しい暗号化キーをアップロードできません",
  "gate.duplicateOneTimeKeyCopy": "このセッションがアップロードしようとしたワンタイムキーと同じ識別子のキーをサーバーが既に保持しているため、他のセッションがここへ検証リクエストを届けられない可能性があります。この端末でサインインし直して新しいセッションを作成し、Secure Backup を復元して履歴を戻してください。リカバリーキーでの検証はそのまま使えます。",
  "gate.match": "一致しています",
  "gate.mismatch": "一致していません",
  "gate.recoverySecret": "リカバリーシークレット",
  "gate.recover": "復旧",
  "gate.passphrase": "バックアップ用パスフレーズ",
  "gate.bootstrap": "安全なバックアップを作成",
  "gate.saved": "リカバリーキーを保存しました",
  "gate.retry": "再試行",
  "gate.cleanupOffer": "サインインを中止してこのデバイスを削除…",
  "gate.cleanupDialogTitle": "サインインを中止してこのデバイスを削除",
  "gate.cleanupDialogCopy": "最初に Matrix アカウントからこのデバイスを削除し、その後このコンピューター上のローカルメッセージ、暗号化キー、キャッシュ、保存済み資格情報を消去します。ホームサーバー上のメッセージは保持されます。次回のサインインでは新しい Device ID が作成されます。この操作は元に戻せません。",
  "gate.cleanupConfirm": "デバイスを削除してローカルデータを消去",
  "gate.cleanupResolving": "このデバイスの削除方法を確認しています…",
  "gate.cleanupRemoving": "Matrix アカウントからこのデバイスを削除しています…",
  "gate.cleanupAccountPassword": "アカウントのパスワード",
  "gate.cleanupContinue": "デバイスの削除を続行",
  "gate.cleanupRemoteFailed": "Matrix アカウントからデバイスを削除できませんでした。資格情報とローカルデータは保持されています。",
  "gate.cleanupRetryRemote": "デバイスの削除を再試行",
  "gate.cleanupEraseAnywayOffer": "それでもローカルデータを消去…",
  "gate.cleanupEraseAnywayTitle": "それでもローカルデータを消去",
  "gate.cleanupEraseAnywayCopy": "このデバイスが Matrix アカウント上で有効なまま残る可能性があります。続行すると、このコンピューター上のローカルメッセージ、暗号化キー、保存済み資格情報が消去されます。この操作は元に戻せません。",
  "gate.cleanupEraseAnywayConfirm": "それでもローカルデータを消去",
  "gate.cleanupResettingLocal": "デバイスを削除しました。ローカルデータを消去しています…",
  "gate.cleanupErasingLocal": "リモートデバイスが残る可能性がある状態でローカルデータを消去しています…",
  "gate.cleanupLocalFailed": "ローカルデータを消去できませんでした。安全に再試行できます。",
  "gate.cleanupRetryLocal": "ローカルデータの消去を再試行",
  "gate.cleanupCommandFailed": "デバイスのクリーンアップに失敗しました。もう一度お試しください。",
  "gate.signOut": "サインアウト",
  "gate.migrateOffer": "Element から移行する",
  "gate.migrateOfferCopy": "Element や Element X に履歴がある場合は、新しいバックアップを作る前に取り込めます。",
  "gate.secureBackupTitle": "安全なバックアップが必要です",
  "gate.secureBackupChecking": "ホームサーバー上の復号鍵のバックアップを確認中…",
  "gate.secureBackupInactive": "安全なバックアップの状態を確認できません。確認が完了するまで暗号化メッセージはロックされます。",
  "gate.secureBackupNeedsRecovery": "続行するには既存の安全なバックアップを復旧してください。",
  "gate.secureBackupRecoveryKey": "安全なバックアップのリカバリーキー",
  "gate.secureBackupRecover": "安全なバックアップを復旧",
  "gate.secureBackupSetupTitle": "安全なバックアップを設定",
  "gate.secureBackupSetupCopy": "暗号化メッセージを利用する前に、安全なバックアップを作成して保護してください。リカバリーキーは画面に表示されるので、コピーするかファイルに保存できます。",
  "gate.secureBackupPassphrase": "安全なバックアップのパスフレーズ",
  "gate.secureBackupRecoveryKeyDestination": "リカバリーキーの保存先",
  "gate.secureBackupRecoveryKeyTitle": "リカバリーキー",
  "gate.secureBackupRecoveryKeyCopy": "このリカバリーキーはパスワードマネージャーなどの安全な場所に保管してください。新しいデバイスやサインアウト後に暗号化メッセージを読むために必要です。",
  "gate.secureBackupCopyRecoveryKey": "コピー",
  "gate.secureBackupRecoveryKeyCopied": "コピーしました",
  "gate.recoveryKeyKeepFirst": "パソコンの買い替えや Koushi の入れ直しのときに必要です。なくすと、過去の暗号化メッセージを読めなくなることがあります。もう一度表示することはできないので、今すぐ保存してください。",
  "gate.recoveryKeySaveGuide": "このリカバリーキーをコピーしてパスワードマネージャーに保存し、紙にも書き留めて保管してください。紛失した場合、Koushi プロジェクトでは復旧できません。",
  "gate.recoveryKeySaveGuideMacos": "このリカバリーキーをコピーして macOS の「パスワード」アプリに保存し、紙にも書き留めて保管してください。紛失した場合、Koushi プロジェクトでは復旧できません。",
  "gate.recoveryKeySaveGuideWindows": "このリカバリーキーをコピーして Windows 資格情報マネージャーなどのパスワードマネージャーに保存し、紙にも書き留めて保管してください。紛失した場合、Koushi プロジェクトでは復旧できません。",
  "gate.recoveryKeySaveGuideLinux": "このリカバリーキーをコピーしてシステムのパスワードマネージャー（Passwords and Keys や KWallet など）に保存し、紙にも書き留めて保管してください。紛失した場合、Koushi プロジェクトでは復旧できません。",
  "gate.recoveryKeyPasteNow": "コピーしただけでは保存されません。今すぐパスワードマネージャーに貼り付けて保存し、紙にも書き留めてください。",
  "gate.recoveryKeyPasteNowMacos": "コピーしただけでは保存されません。今すぐ macOS の「パスワード」アプリに貼り付けて保存し、紙にも書き留めてください。",
  "gate.recoveryKeyPasteNowWindows": "コピーしただけでは保存されません。今すぐ Windows 資格情報マネージャーなどのパスワードマネージャーに貼り付けて保存し、紙にも書き留めてください。",
  "gate.recoveryKeyPasteNowLinux": "コピーしただけでは保存されません。今すぐシステムのパスワードマネージャーに貼り付けて保存し、紙にも書き留めてください。",
  "gate.newKeyTitle": "リカバリーキーを作りましょう",
  "gate.newKeyCopy": "メッセージは暗号化され、開く鍵を持つのはあなただけです。今ここでキーを作って保存しておけば、別のパソコンでもメッセージを読めます。",
  "gate.createRecoveryKey": "リカバリーキーを作成",
  "gate.addPassphrase": "パスフレーズも設定する（任意）",
  "gate.enterKeyTitle": "リカバリーキーを入力",
  "gate.enterKeyCopy": "このアカウントは、別のアプリや別のパソコンで使われています。リカバリーキーを入力すると、暗号化されたメッセージをここでも読めます。",
  "gate.noKeyOnAccount": "このアカウントには、まだリカバリーキーがありません。Koushi で作成できます。",
  "gate.noKeyButton": "使い始めたばかり・キーを持っていない",
  "gate.keepQuestion": "過去の暗号化メッセージを残したいですか？",
  "gate.keepNothing": "使い始めたばかり・残したいメッセージはない",
  "gate.keepMessages": "残したい",
  "gate.otherAppQuestion": "ほかの端末やアプリで、このアカウントを今も使えますか？",
  "gate.otherAppCopy": "使える場合は、そちらで新しいリカバリーキーを作れば、何も失いません。Koushi や Element などの設定を開き、「暗号化」の項目を探します。できたキーをここに入力してください。",
  "gate.otherAppHaveKey": "新しいキーを用意できた",
  "gate.otherAppNone": "ほかのアプリは使えない",
  "gate.elementTitle": "この PC に Element があります",
  "gate.elementCopy": "過去のメッセージの鍵を Element から取り込んでから、新しいリカバリーキーを作れます。Element で同じアカウントにサインインしている必要があります。Element は一度終了するため、未送信の内容は失われます。",
  "gate.elementTake": "Element から鍵を取り込む",
  "gate.elementSkip": "取り込まずに進む",
  "gate.elementTaking": "Element から鍵を取り込んでいます…",
  "gate.elementTakingCopy": "1、2 分かかることがあります。終わるまで Element を操作しないでください。",
  "gate.elementOtherAccount": "Element は別のアカウントでサインインしているため、鍵を取り込みませんでした。",
  "gate.elementNotStored": "Element の鍵を Koushi に保存できませんでした。ほかには何も変更されていません。",
  "gate.elementTaken": "Element から取り込んだ過去のメッセージの鍵: {count} 件",
  "gate.startOverKeysAfterElement": "サーバーに保存されている鍵: {count} 件。続けると削除されます。Element になかった鍵のメッセージは読めなくなります。",
  "gate.openKeyFile": "保存したキーのファイルを開く…",
  "gate.keyFileUnusable": "このファイルにはリカバリーキーが見つかりません。",
  "gate.keepKeyHere": "このパソコンにも保存する",
  "gate.keepKeyHereHint": "次にここでサインインするとき、入力せずに使えます。共用のパソコンではオフにしてください。パソコンが壊れると、この保存分も失われます。",
  "gate.useKeptKey": "このパソコンに保存したキーを使う",
  "gate.copyAndOpenPasswords": "コピーして「パスワード」を開く",
  "settings.recoveryKeyOnlyOnce": "リカバリーキーが表示されるのは、作ったときだけです。手元にない場合は新しく作ってください。古いキーは使えなくなります。",
  "settings.keptKey": "リカバリーキーは、このパソコンに保存されています。",
  "settings.keptKeyNone": "リカバリーキーは、このパソコンに保存されていません。",
  "settings.keptKeyFailed": "このパソコンの安全な保管場所を使えなかったため、リカバリーキーの保存状況を確認できません。",
  "settings.keptKeyRemove": "このパソコンから削除",
  "settings.keptKeyRemoveTitle": "このパソコンからリカバリーキーを削除しますか？",
  "settings.keptKeyRemoveBody": "キーそのものは引き続き使えます。ほかの場所に保存してあることを確認してください。Koushi でもう一度表示することはできません。",
  "settings.signOutKeepKey": "リカバリーキーをこのパソコンに残す",
  "keyQuestion.title": "リカバリーキーの場所は分かりますか？",
  "keyQuestion.copy": "このパソコンが壊れたりなくなったりしたとき、過去のメッセージを読むために必要です。このパソコンだけに保存していると、そのとき使えません。",
  "keyQuestion.yes": "はい、分かります",
  "keyQuestion.no": "分からないので新しく作る…",
  "keyQuestion.later": "あとで",
  "keyQuestion.count": "週に 1 回の確認（{number}/{total}）",
  "timeline.jumpToDate": "日時へ移動",
  "timeline.jumpToDateCopy": "この日時に一番近いメッセージを表示します。",
  "timeline.jumpToDateGo": "表示",
  "gate.startOverTitle": "暗号化を最初から設定し直す",
  "gate.startOverCopy": "このアカウントの新しいリカバリーキーを Koushi で作ります。過去の暗号化メッセージは読めなくなることがあり、ほかの端末は確認し直しになります。ルームや連絡先はそのまま残ります。",
  "gate.startOverKeys": "このアカウントには、過去のメッセージの鍵が {count} 件保存されています。続けると削除されます。本当に作り直しますか？",
  "gate.startOverKeysUnknown": "過去のメッセージの鍵がサーバーに保存されているか、確認できませんでした。保存されている場合は削除されます。",
  "gate.startOver": "新しいリカバリーキーを作る",
  "gate.startOverAnyway": "削除して新しいキーを作る",
  "gate.startOverPassword": "ご本人の確認のため、アカウントのパスワードを入力してください。",
  "gate.startOverConfirm": "続ける",
  "gate.startOverBrowserTitle": "ブラウザで承認",
  "gate.startOverBrowserCopy": "アカウントのページを開き、リセットを承認してください。もう一度サインインが必要なことがあります。承認すると、Koushi は自動で先に進みます。",
  "gate.startOverOpenPage": "ページを開く",
  "gate.startOverNoPage": "承認するページの場所がサーバーから届きませんでした。ブラウザでサーバーのアカウントページを開いて承認し、続けてください。",
  "gate.startOverWaiting": "ブラウザでの承認を待っています…",
  "gate.startOverWorking": "暗号化を設定しています…",
  "gate.startOverRefused": "サーバーが確認を受け付けませんでした。何も変更されていません。",
  "gate.startOverTimedOut": "時間内に承認が届きませんでした。何も変更されていません。",
  "gate.startOverFailed": "暗号化を設定できませんでした。接続を確認して、もう一度お試しください。",
  "gate.startOverNotTrusted": "サーバーは完了と答えましたが、この端末はまだ確認されていません。もう一度お試しください。",
  "gate.deviceWaitTitle": "別の端末で確認",
  "gate.deviceFailed": "別の端末で確認できませんでした。代わりにリカバリーキーを入力してください。",
  "gate.deviceMismatchTitle": "絵文字が一致しませんでした",
  "gate.deviceMismatchCopy": "別々のリクエストに応答していたか、第三者が割り込んでいる可能性があります。この端末は確認されていません。",
  "gate.deviceRetry": "別の端末でもう一度試す",
  "gate.secureBackupRecoveryKeyCopyFailed": "リカバリーキーをコピーできませんでした。選択して手動でコピーしてください。",
  "gate.secureBackupSaveRecoveryKeyToFile": "ファイルに保存…",
  "gate.secureBackupRecoveryKeySavedToFile": "リカバリーキーをファイルに保存しました。",
  "gate.secureBackupRecoveryKeySaveFailed": "リカバリーキーをファイルに保存できませんでした。新しいファイル名を選んで、もう一度お試しください。",
  "gate.secureBackupRecoveryKeyLost": "リカバリーキーの保存が確認されていません。安全のため、同じキーを再表示することはできません。続行するには新しいリカバリーキーを作成してください。",
  "gate.secureBackupResetRecoveryKey": "新しいリカバリーキーを作成",
  "gate.secureBackupResetRecoveryKeyTitle": "新しいリカバリーキーを作成しますか？",
  "gate.secureBackupResetRecoveryKeyWarning": "アカウントの新しいリカバリーキーを作成します。以前のリカバリーキーとセキュリティフレーズは、他の Matrix クライアントも含めて使えなくなります。新しいキーが表示されたら保存してください。",
  "gate.secureBackupResetRecoveryKeyConfirm": "新しいリカバリーキーを作成する",
  "gate.secureBackupSetup": "安全なバックアップを設定",
  "gate.secureBackupExplicitDisabledTitle": "安全なバックアップが無効になっています",
  "gate.secureBackupExplicitDisabledCopy": "このアカウントで Koushi を使うには安全なバックアップが必要です。安全なバックアップを再度有効にするとこのアカウントのバックアップが作成され、このアカウントでサインインしている他の Matrix クライアントは、暗号化された履歴を読むためにそのリカバリーキーが必要になります。",
  "gate.secureBackupReenable": "安全なバックアップを再有効化",
  "gate.secureBackupReenableConfirm": "再有効化を確認",
  "gate.secureBackupCreating": "安全なバックアップを作成中…",
  "gate.secureBackupDeliveryTitle": "リカバリーキーを保存してください",
  "gate.secureBackupDeliveryRequired": "続行する前に、リカバリーキーをコピーするかファイルに保存してください。",
  "gate.secureBackupRecoveryKeyConfirmFailed": "保存の確認を記録できませんでした。このキーは引き続き有効です。もう一度「リカバリーキーを保存しました」を選んでください。",
  "gate.secureBackupUploading": "既存の暗号化キーをアップロード中…",
  "gate.secureBackupPendingZero": "アップロードする暗号化キーは残っていません。",
  "gate.secureBackupPendingOne": "既存の暗号化キーをアップロード中: 残り 1 件。",
  "gate.secureBackupPendingTwoToTen": "既存の暗号化キーをアップロード中: 残り 2～10 件。",
  "gate.secureBackupPendingElevenToOneHundred": "既存の暗号化キーをアップロード中: 残り 11～100 件。",
  "gate.secureBackupPendingOverOneHundred": "既存の暗号化キーをアップロード中: 残り 100 件超。",
  "gate.secureBackupPendingUnknown": "既存の暗号化キーをアップロード中: 残り件数は不明です。",
  "gate.secureBackupRetrying": "安全なバックアップを再試行中…",
  "gate.secureBackupFailureNetwork": "安全なバックアップのサーバーに接続できませんでした。",
  "gate.secureBackupFailureRateLimited": "安全なバックアップのリクエストが制限されています。後でもう一度お試しください。",
  "gate.secureBackupFailureInvalidRecoveryKey": "そのリカバリーキーでは既存の安全なバックアップを解除できませんでした。",
  "gate.secureBackupFailureBackupKeyMismatch": "ローカルのバックアップキーが既存の安全なバックアップと一致しません。",
  "gate.secureBackupFailureSecretStorageIncomplete": "この端末の安全な保存領域が不完全です。",
  "gate.secureBackupFailureArtifactDelivery": "選択した保存先にリカバリーキーを保存できませんでした。",
  "gate.secureBackupFailureForbidden": "このアカウントでは安全なバックアップを使用できません。",
  "gate.secureBackupFailureTimeout": "安全なバックアップの応答がタイムアウトしました。",
  "gate.secureBackupFailureSdk": "安全なバックアップに失敗しました。",
  "gate.secureBackupFailureServerResponse": "ホームサーバーが安全なバックアップの問題を報告しました。",
  "gate.secureBackupFailureUnauthorized": "ホームサーバーが安全なバックアップのサインインを拒否しました。",
  "gate.secureBackupDetailNoResponse": "ホームサーバーに到達できなかったため、この安全なバックアップの要求は応答を受け取りませんでした。",
  "gate.secureBackupDetailTimeout": "ホームサーバーがこの安全なバックアップの要求に時間内に応答しませんでした。",
  "gate.secureBackupDetailFirstSync": "Koushi は最初の同期応答を待っています。安全なバックアップの要求はまだ送信していません。",
  "gate.secureBackupDetailHttpStatus": "ホームサーバーがこの安全なバックアップの要求にエラーで応答しました（HTTP {status}）。",
  "gate.secureBackupDetailHttpResponse": "ホームサーバーがこの安全なバックアップの要求にエラーで応答しました。",
  "gate.secureBackupDetailLocal": "この端末で安全なバックアップを準備できませんでした。",
  "gate.secureBackupActionRetry": "接続を確認してから再試行してください。",
  "gate.secureBackupActionWaitAndRetry": "数分待ってから再試行してください。",
  "gate.secureBackupActionRetryLater": "数分後に再試行してください。",
  "gate.secureBackupActionSignInAgain": "サインアウトして、もう一度サインインしてください。",
  "gate.secureBackupActionContactAdmin": "ホームサーバーの管理者に安全なバックアップの確認を依頼してください。",
  "gate.secureBackupActionLocalRetry": "再試行してください。失敗が続く場合は、サインアウトして再度サインインしてください。",
  "gate.secureBackupRetry": "安全なバックアップを再試行",
  "gate.secureBackupDiagnostics": "安全なバックアップの診断を開く",
  "gate.secureBackupCommandFailed": "安全なバックアップの操作に失敗しました。もう一度お試しください。",
  "gate.secureBackupRuntimeDegraded": "安全なバックアップが一時的に低下しています。Koushi が再試行している間も、下書き、受信、端末上の復号は利用できます。送信できるかどうかはメッセージ入力欄の横の表示で確認できます。",
  "gate.secureBackupRuntimeBlocked": "安全なバックアップを利用できず、Koushi だけでは回復できません。下書き、受信、端末上の復号は引き続き利用できます。再チェックでバックアップの準備完了を確認できたときにだけ送信できます。",
  "slidingSync.blockedTitle": "Simplified Sliding Sync が必要です",
  "slidingSync.unsupported": "このホームサーバーは Simplified Sliding Sync に対応していません。",
  "slidingSync.unreachable": "このホームサーバーに接続できず、Simplified Sliding Sync 対応を確認できませんでした。",
  "slidingSync.invalidResponse": "このホームサーバーから Simplified Sliding Sync の無効な対応情報が返されました。",
  "slidingSync.changeHomeserver": "ホームサーバーを変更",
  "gate.failureCancelled": "検証がキャンセルされました。",
  "gate.failureForbidden": "検証は許可されませんでした。",
  "gate.failureNoProof": "利用可能な証明方法がありません。",
  "gate.failureSdk": "検証に失敗しました。",
  "gate.verificationCommandFailed": "検証コマンドに失敗しました。もう一度お試しください。",
  "gate.rejectNoProof": "既存の識別情報に利用可能な証明方法がありません。",
  "gate.rejectUser": "このセッションは拒否されました。",
  "space.allRooms": "すべてのルーム",
  "space.canonicalName": "Matrix上の名前",
  "space.canonicalNameHint": "Matrix上でスペースの全員に共有される名前です。",
  "space.childRooms": "子ルーム",
  "space.names": "名前",
  "space.nameUnset": "未設定",
  "space.directMessages": "Direct Messages",
  "space.invite": "招待",
  "space.localIcon": "ローカルアイコン",
  "space.localIconHint": "この端末でのみ、画像のないスペースの一覧表示に使われます。",
  "space.editLocalIcon": "ローカルアイコンを編集",
  "space.saveLocalIcon": "ローカルアイコンを保存",
  "space.clearLocalIcon": "ローカルアイコンをクリア",
  "space.localPresentationFailed": "この端末に保存できませんでした。もう一度お試しください。",
  "space.localIconPlaceholder": "絵文字または短い文字",
  "space.localName": "ローカル名",
  "space.localNameHint": "この端末でのみ表示されます。クリアするとMatrix上の名前の表示に戻ります。ローカルアイコンはそのまま残ります。",
  "space.editLocalName": "ローカル名を編集",
  "space.saveLocalName": "ローカル名を保存",
  "space.clearLocalName": "ローカル名をクリア",
  "space.localNamePlaceholder": "この端末でのスペース名",
  "space.noUnread": "未読なし",
  "space.roomMembership": "ルーム参加状態",
  "space.spacePreferences": "スペース環境設定",
  "space.moveUp": "上へ移動",
  "space.moveDown": "下へ移動",
  "space.description": "説明",
  "space.noDescription": "説明なし",
  "space.descriptionShowMore": "すべて表示",
  "space.descriptionShowLess": "折りたたむ",
  "space.editDescription": "説明を編集",
  "space.saveDescription": "説明を保存",
  "space.clearDescription": "説明をクリア",
  "space.descriptionShared": "このスペースの全員に共有される説明です。",
  "space.descriptionLoading": "説明を読み込んでいます…",
  "space.descriptionNoPermission": "このスペースでのあなたのロールでは説明を変更できません。",
  "space.access": "アクセス",
  "space.accessScope": "アクセスは、このスペースに誰が参加できるかを決めます。スペース内のルーム、その履歴や暗号化、サーバーのルームディレクトリへの掲載には影響しません。",
  "space.accessCurrent": "現在のアクセス",
  "space.accessLoading": "参加できる人を確認しています…",
  "space.accessPublic": "公開 — 誰でも参加できます",
  "space.accessInvite": "非公開 — 招待が必要です",
  "space.accessKnock": "参加リクエスト制 — メンバーが各リクエストを承認します",
  "space.accessRestricted": "特定のスペースのメンバーは参加でき、それ以外の人は招待が必要です",
  "space.accessKnockRestricted": "特定のスペースのメンバーは参加でき、それ以外の人は参加をリクエストできます",
  "space.accessPrivate": "予約済みの「private」参加ルールを使用しています",
  "space.accessUnknown": "このアプリが認識しない参加ルールを使用しています",
  "space.accessCheckingPermission": "参加できる人を変更できるか確認しています…",
  "space.accessNoPermission": "参加できる人は確認できますが、このスペースでのあなたのロールでは変更できません。",
  "space.accessMakePublic": "公開にする",
  "space.accessMakePrivate": "非公開にする",
  "space.accessConfirmPublic": "スペースのアドレスやリンクを知っている人は、招待なしで参加できるようになります。スペース内のルームはそれぞれのアクセス設定を保ち、スペースはルームディレクトリに追加されません。",
  "space.accessConfirmPrivate": "新しいメンバーには招待が必要になります。すでに参加している人はメンバーのままで、スペース内のルームはそれぞれのアクセス設定を保ちます。",
  "space.accessReplacesRule": "現在のルール（{rule}）は置き換えられます。",
  "space.accessSaving": "参加できる人を保存しています…",
  "space.accessSaved": "参加できる人を更新しました。",
  "space.accessFailed": "参加できる人を変更できませんでした。もう一度お試しください。",
  "space.accessForbidden": "参加できる人を変更する権限がなくなりました。",
  "space.summary": "スペース概要",
  "sync.failed": "失敗",
  "sync.failedWithReason": "同期失敗: {reason}",
  "sync.reasonAuth": "再ログインが必要",
  "sync.reasonHttp": "ネットワーク問題",
  "sync.reasonInternal": "内部エラー",
  "sync.reasonNetworkError": "ネットワーク問題",
  "sync.reasonNetworkOffline": "ネットワーク未接続",
  "sync.reasonStalled": "同期の失敗が続いているため、間隔を空けて再試行しています",
  "sync.reasonStore": "ローカル保存に問題",
  "sync.reconnecting": "再接続中",
  "sync.reconnectingWithReason": "同期を再接続中: {reason}",
  "sync.running": "実行中",
  "sync.starting": "開始中",
  "sync.stopped": "停止中",
  "shortcut.activateButton": "フォーカス中のコントロールを実行",
  "shortcut.cancelAutocomplete": "オートコンプリートをキャンセル",
  "shortcut.cancelReplyOrEdit": "返信または編集をキャンセル",
  "shortcut.categoryAccessibility": "アクセシビリティ",
  "shortcut.categoryAutocomplete": "オートコンプリート",
  "shortcut.categoryComposer": "入力欄",
  "shortcut.categoryNavigation": "ナビゲーション",
  "shortcut.categoryRoom": "ルーム",
  "shortcut.categoryRoomList": "ルーム一覧",
  "shortcut.closeDialogOrMenu": "ダイアログまたはメニューを閉じる",
  "shortcut.collapseRoomListSection": "セクションを折りたたむ",
  "shortcut.composerSendShortcut": "入力欄の送信ショートカット",
  "shortcut.enterSends": "Enterで送信",
  "shortcut.expandRoomListSection": "セクションを展開",
  "shortcut.filterRooms": "ルームを検索",
  "shortcut.formatBold": "太字",
  "shortcut.formatCode": "コード",
  "shortcut.formatItalics": "斜体",
  "shortcut.formatLink": "リンクを挿入",
  "shortcut.formatQuote": "引用",
  "shortcut.togglePreview": "編集とプレビューの切り替え",
  "shortcut.noteTogglePreviewAdapted": "Elementには Markdown プレビューがないため、GitHub の Write/Preview 切り替えと同じキーにしています。",
  "shortcut.goHome": "ホームへ移動",
  "shortcut.jumpToFirstMessage": "最初のメッセージへ移動",
  "shortcut.jumpToLatestMessage": "最新メッセージへ移動",
  "shortcut.jumpToOldestUnread": "最古の未読へ移動",
  "shortcut.modEnterSends": "{shortcut}で送信",
  "shortcut.newLine": "改行",
  "shortcut.nextAutocompleteSelection": "次のオートコンプリート候補",
  "shortcut.nextLandmark": "次のランドマーク",
  "shortcut.nextRoomInList": "一覧内の次のルーム",
  "shortcut.nextVisitedRoomOrSpace": "進む",
  "shortcut.noteCallsDeferred": "通話はこのマイルストーンの範囲外です。",
  "shortcut.noteGoHomeAdapted": "一部のMatrixクライアントのmacOS版ではCtrl+Shift+Hですが、この試作ではクロスプラットフォームの1行に統一しています。",
  "shortcut.noteUploadUiDeferred": "アップロードUIはまだ実装されていません。",
  "shortcut.openAppSettings": "アプリ設定",
  "shortcut.parityAdapted": "調整済み",
  "shortcut.parityDeferred": "延期",
  "shortcut.parityNotApplicable": "対象外",
  "shortcut.paritySame": "同一",
  "shortcut.previousAutocompleteSelection": "前のオートコンプリート候補",
  "shortcut.previousLandmark": "前のランドマーク",
  "shortcut.previousRoomInList": "一覧内の前のルーム",
  "shortcut.previousVisitedRoomOrSpace": "戻る",
  "shortcut.searchInRoom": "ルーム内を検索",
  "shortcut.selectNextRoom": "次のルーム",
  "shortcut.selectNextUnreadRoom": "次の未読ルーム",
  "shortcut.selectPreviousRoom": "前のルーム",
  "shortcut.selectPreviousUnreadRoom": "前の未読ルーム",
  "shortcut.selectRoomInRoomList": "ルームを選択",
  "shortcut.sendMessage": "メッセージを送信",
  "shortcut.shortcutKeys": "{label} のショートカット",
  "shortcut.showKeyboardSettings": "キーボード設定",
  "shortcut.scrollTimelineDown": "タイムラインを下へスクロール",
  "shortcut.scrollTimelineUp": "タイムラインを上へスクロール",
  "shortcut.toggleFullscreen": "全画面を切り替え",
  "shortcut.zoomIn": "拡大",
  "shortcut.zoomOut": "縮小",
  "shortcut.resetZoom": "拡大率をリセット",
  "shortcut.toggleMicrophone": "通話中のマイクを切り替え",
  "shortcut.toggleRightPanel": "右パネルを切り替え",
  "shortcut.toggleSpacePanel": "スペースパネルを切り替え",
  "shortcut.uploadFile": "ファイルをアップロード",
  "timeline.conversation": "会話タイムライン",
  "timeline.conversationStart": "会話の開始",
  "timeline.openReplacementRoom": "新しいルームを開く",
  "timeline.notice.roomCreate": "ルームを作成しました",
  "timeline.notice.roomTopicSet": "トピックを「{value}」に設定しました",
  "timeline.notice.roomTopicChanged": "トピックを「{value}」に変更しました",
  "timeline.notice.roomTopicRemoved": "トピックを削除しました",
  "timeline.notice.roomAvatarChanged": "ルームの画像を変更しました",
  "timeline.notice.roomAvatarRemoved": "ルームの画像を削除しました",
  "timeline.notice.roomThirdPartyInvite": "{value} を招待しました",
  "timeline.notice.roomUpgraded": "このルームは新しいルームに置き換えられました",
  "timeline.notice.malformedEvent": "このイベントを読み取れませんでした。",
  "timeline.notice.unsupportedMessage": "このメッセージはまだ表示できません。",
  "timeline.notice.unableToDecrypt": "メッセージを復号できません",
  "timeline.notice.poll": "投票（表示・回答にはまだ対応していません）",
  "timeline.notice.liveLocation": "リアルタイムの位置情報（まだ対応していません）",
  "timeline.notice.call": "通話（Koushi では対応していません）",
  "timeline.notice.roomPowerLevels": "ルーム権限を更新しました",
  "timeline.notice.roomGuestAccess": "ゲストアクセスを更新しました",
  "timeline.notice.roomEncryption": "ルームの暗号化を有効にしました",
  "timeline.notice.spaceParent": "親スペースを更新しました",
  "timeline.notice.roomJoinRules": "参加ルールを更新しました",
  "timeline.notice.roomHistoryVisibility": "履歴の表示範囲を更新しました",
  "timeline.notice.roomPinnedEvents": "ピン留めメッセージを更新しました",
  "timeline.notice.roomPinnedEventPinned": "メッセージをピン留めしました",
  "timeline.notice.roomPinnedEventUnpinned": "メッセージのピン留めを解除しました",
  "timeline.notice.profileDisplayNameChanged": "{sender}が表示名を変更しました",
  "timeline.notice.profileAvatarChanged": "{sender}がプロフィール画像を変更しました",
  "timeline.notice.profileDisplayNameAndAvatarChanged": "{sender}が表示名とプロフィール画像を変更しました",
  "timeline.notice.profileUpdated": "{sender}がルーム内のプロフィールを更新しました",
  "timeline.noticeGroupToggle": "同じ通知{count}件",
  "timeline.notice.roomNameSet": "ルーム名を「{newName}」に設定しました",
  "timeline.notice.roomNameChanged": "ルーム名を「{oldName}」から「{newName}」に変更しました",
  "timeline.notice.roomNameRemoved": "ルーム名を削除しました",
  "timeline.notice.roomNameChangedGeneric": "ルーム名が変更されました",
  "timeline.editedMessage": "編集済み",
  "timeline.latestReplyAt": "最終返信",
  "timeline.timestampToday": "今日",
  "timeline.timestampYesterday": "昨日",
  "accessToken.title": "アクセストークン",
  "accessToken.explanation": "現在のセッションのトークンをMatrixツールで利用できます。新しいデバイスは作成されません。認証情報は更新・失効することがあります。暗号鍵やメッセージ履歴は含まれません。",
  "accessToken.clipboardWarning": "コピーしたトークンは上書きされるまでクリップボードに残ります。",
  "accessToken.reveal": "表示",
  "accessToken.hide": "隠す",
  "accessToken.copy": "コピー",
  "accessToken.loading": "読み込み中…",
  "accessToken.copied": "コピーしました",
  "accessToken.failed": "アクセストークンを取得できませんでした。",
  "accessToken.copyFailed": "アクセストークンをコピーできませんでした。",
  "accessToken.unavailable": "トークンを表示するには現在のセッションのロックを解除してください。",
  "timeline.editMessage": "メッセージを編集",
  "timeline.editBody": "メッセージ本文を編集",
  "timeline.loading": "読み込み中",
  "timeline.gapRepairing": "欠けているメッセージを修復中…",
  "timeline.gapRepairFailed": "一部のメッセージを取得できませんでした。",
  "timeline.threadRootNotVisible":
    "スレッドの元のメッセージは表示できません。参加する前に送信された可能性があります。",
  "timeline.messagesTab": "メッセージ",
  "timeline.openingThread": "スレッドを開いています",
  "timeline.threadLoadFailed": "スレッドを読み込めませんでした。",
  "timeline.threadRetry": "再試行",
  "timeline.presenceAway": "離席中",
  "timeline.presenceOffline": "オフライン",
  "timeline.presenceOnline": "オンライン",
  "timeline.addReaction": "リアクションを追加",
  "timeline.quickReactions": "クイックリアクション",
  "timeline.quickReactWith": "{reaction}でリアクション",
  "timeline.moreReactions": "その他のリアクション",
  "timeline.reactionSummary": "リアクション {key}、{count} 件",
  "timeline.reactionPicker": "リアクションを選択",
  "timeline.reactionOption": "{emoji}でリアクション",
  "timeline.reactionSenders": "{key} でリアクションした人",
  "timeline.reactionSenderOverflow": "他 {count} 人",
  "timeline.reactionSenderUnknown": "{count} 人",
  "timeline.readBy": "{count} 人が既読",
  "timeline.readReceiptOverflow": "他 {count} 人",
  "timeline.readReceiptFailed": "既読者の一覧を読み込めませんでした。もう一度お試しください。",
  "timeline.readMarker": "ここまで既読",
  "timeline.readStateSyncing": "既読状態を同期中",
  "timeline.readStateNotSynced": "既読状態を同期できません",
  "timeline.readStateReasonAuthentication": "認証が必要です",
  "timeline.readStateReasonRateLimited": "送信制限中です",
  "timeline.readStateReasonTimeout": "時間切れです",
  "timeline.readStateReasonTransport": "接続に失敗しました",
  "timeline.readStateReasonServer": "サーバーエラーです",
  "timeline.readStateReasonCapacity": "未送信の既読更新が多すぎます",
  "timeline.readStateReasonSdk": "クライアントエラーです",
  "timeline.unreadMarker": "未読メッセージ",
  "timeline.jumpToFirstUnread": "最初の未読へ移動、未読 {count} 件",
  "timeline.jumpToBottom": "最新へ移動、新着 {count} 件",
  "timeline.olderMessages": "古いメッセージ",
  "timeline.latest": "最新",
  "timeline.navigation": "タイムライン操作",
  "timeline.saveEdit": "編集を保存",
  "timeline.cancelEdit": "編集をキャンセル",
  "timeline.redactMessage": "メッセージを削除",
  "timeline.redactMessageConfirm": "このルームの全員からこのメッセージを削除しますか？この操作は元に戻せません。",
  "timeline.redactedMessage": "メッセージは削除されました",
  "timeline.revealSpoiler": "スポイラーを表示",
  "timeline.pinMessage": "メッセージをピン留め",
  "timeline.spoiler": "スポイラー",
  "timeline.unpinMessage": "メッセージのピン留めを解除",
  "timeline.pinnedMessages": "ピン留めメッセージ",
  "timeline.pinnedMessagesCount": "ピン留め · {count}",
  "timeline.pinnedMessage": "ピン留めメッセージ",
  "timeline.pinnedMessagesEmpty": "ピン留めメッセージはありません",
  "timeline.pinnedEventUnableToDecrypt": "このメッセージを復号できません",
  "timeline.pinnedEventUnavailable": "ピン留めメッセージを利用できません",
  "timeline.replyQuoteFailed": "元のメッセージを読み込めませんでした",
  "timeline.replyQuoteKindAudio": "音声",
  "timeline.replyQuoteKindFile": "ファイル",
  "timeline.replyQuoteKindImage": "画像",
  "timeline.replyQuoteKindSticker": "スタンプ",
  "timeline.replyQuoteKindVideo": "動画",
  "timeline.replyQuoteLoading": "元のメッセージを読み込み中…",
  "timeline.replyQuoteMissing": "元のメッセージを利用できません",
  "timeline.replyQuoteUnavailable": "元のメッセージを利用できません",
  "timeline.replyQuoteUnknownSender": "不明な送信者",
  "timeline.replyQuoteUnsupported": "未対応のメッセージ",
  "timeline.replyQuoteThumbnailOpen": "{sender} の画像を開く",
  "timeline.openOriginalMessage": "元のメッセージを開く",
  "timeline.replyToMessage": "メッセージに返信",
  "timeline.replyInThread": "スレッドで返信",
  "timeline.messageActions": "メッセージ操作",
  "timeline.copyMessage": "メッセージをコピー",
  "timeline.copyCode": "コードをコピー",
  "timeline.copyPermalink": "パーマリンクをコピー",
  "timeline.viewSource": "ソースを表示",
  "timeline.removeMessage": "削除",
  "timeline.requestRoomKey": "鍵を要求して再試行",
  "timeline.importElementKeys": "Element から鍵を取り込む…",
  "historyKeys.request": "過去のメッセージの復号鍵を要求",
  "historyKeys.requestAll": "全員に鍵を要求",
  "historyKeys.requested": "要求済みです",
  "historyKeys.sending": "要求中…",
  "historyKeys.retry": "再試行",
  "historyKeys.explanation": "要求先のKoushiがオンラインになり、応答すると鍵が共有されます。相手との手動の本人確認は不要です。Element Xはこの要求に応答しません。",
  "historyKeys.troubleshooting": "トラブルシューティング",
  "historyKeys.warning": "大きな部屋でも、対象となる全メンバーに共有可能な過去の鍵を要求します。一度共有された鍵は取り消せません。",
  "historyKeys.verify": "端末の安全性を確認できませんでした。端末が所有者に承認されているか、ブロックや確認済みIDの変更がないか確認してください。",
  "historyKeys.network": "要求を送れませんでした。接続を確認して再試行してください。",
  "historyKeys.limit": "復旧の上限に達しました。取得できていない鍵がある可能性があります。",
  "historyKeys.membership": "部屋の参加状態が変わりました。参加してから再試行してください。",
  "historyKeys.visibility": "現在、この部屋では過去の履歴の共有が許可されていません。",
  "historyKeys.noRecipients": "要求先となるメンバーが見つかりません。",
  "historyKeys.rateLimit": "1分ほど待ってから再試行してください。",
  "historyKeys.storage": "暗号化ストアを利用できませんでした。",
  "historyKeys.invalid": "応答の安全性を確認できませんでした。",
  "timeline.keyRequestToast": "復号鍵をリクエストしました",
  "timeline.keyRequestAwaiting": "復号鍵を待っています…",
  "timeline.keyRequestStillWaiting": "まだ応答がありません。別の端末がオフラインの場合、後で復号されることがあります。",
  "timeline.keyRequestWithheld": "復号鍵を取得できませんでした。",
  "timeline.keyRequestUnavailable": "要求先の端末はこの復号鍵を保持していません。",
  "timeline.keyRequestUnauthorised": "復号鍵の共有が許可されませんでした。",
  "timeline.keyRequestUnverified": "この端末が未検証のため、復号鍵の共有が拒否されました。",
  "timeline.keyRequestBlacklisted": "この端末は共有対象から除外されています。",
  "timeline.keyRequestRecovered": "復号鍵を受信しました",
  "timeline.recoveryCheckingLocal": "この端末の鍵を確認中…",
  "timeline.recoveryCheckingBackup": "Secure Backup を確認中…",
  "timeline.recoveryRequestingDevices": "認証済み端末に鍵をリクエスト中…",
  "timeline.recoveryRepairingOlm": "暗号化セッションを修復中…",
  "timeline.recoveryWaitingForKey": "鍵を待機中…",
  "timeline.recoveryRetrying": "復号を再試行中…",
  "timeline.recoveryRecovered": "復旧しました",
  "timeline.recoveryTemporarilyFailed": "自動復旧を再試行します。",
  "timeline.recoveryExhausted": "自動復旧ではこの鍵を取得できませんでした。",
  "timeline.recoveryUnrecoverable": "この鍵は復旧できません。",
  "timeline.recoveryGuidanceAnotherDevice": "別の認証済み端末を開いて再試行してください。",
  "timeline.recoveryGuidanceBackup": "Secure Backup が利用できないか不完全です。バックアップの状態を確認して再試行してください。",
  "timeline.recoveryGuidanceSenderMessage": "送信者にこのルームで新しいメッセージを送ってもらい、再試行してください。",
  "timeline.recoveryGuidanceRepost": "送信者に未読の内容を再投稿してもらってください。鍵がなければ元のメッセージは復元できません。",
  "timeline.forwardMessage": "転送",
  "timeline.messageSource": "メッセージソース",
  "timeline.closeMessageSource": "メッセージソースを閉じる",
  "timeline.sourceEventId": "イベントID:",
  "timeline.copyEventId": "イベントIDをコピー",
  "timeline.encryptionDetails": "暗号化情報",
  "timeline.megolmSessionFingerprint": "Megolmセッション識別子",
  "timeline.megolmMessageIndex": "Megolmメッセージインデックス",
  "timeline.copyMegolmSessionFingerprint": "Megolmセッション識別子をコピー",
  "timeline.megolmRotationReason": "セッション変更理由",
  "timeline.megolmReasonInitial": "最初のセッション",
  "timeline.megolmReasonExpiredTime": "有効時間の上限に到達",
  "timeline.megolmReasonExpiredMessageCount": "メッセージ数の上限に到達",
  "timeline.megolmReasonMembershipOrDeviceChange": "メンバーまたは端末の変更",
  "timeline.megolmReasonEncryptionSettingsChanged": "暗号化設定の変更",
  "timeline.megolmReasonExplicitDiscard": "手動で破棄",
  "timeline.megolmReasonFullMemberListReload": "メンバー一覧の再読み込み",
  "timeline.megolmReasonRoomSubscription": "ルーム購読の変更",
  "timeline.megolmReasonLimitedSyncResponse": "制限付き同期応答",
  "timeline.megolmReasonKeyShareFailure": "鍵共有失敗後の再試行",
  "timeline.megolmReasonStoreMissing": "セッション記録を利用できません",
  "timeline.megolmReasonInvalidated": "セッションが無効化されました",
  "timeline.megolmReasonUnknown": "理由不明",
  "timeline.megolmReasonNotRetained": "理由を利用できません",
  "timeline.originalEventSource": "元イベントソース",
  "timeline.copyOriginalEventSource": "元イベントソースをコピー",
  "timeline.sourceSender": "送信者",
  "timeline.sourceBody": "本文",
  "timeline.sourceMetadata": "状態",
  "timeline.sourceNoBody": "本文なし",
  "timeline.sourceHasMedia": "メディア",
  "timeline.threadComposer": "スレッド入力欄",
  "timeline.threadPlaceholder": "返信",
  "timeline.unsent": "未送信",
  "timeline.sending": "送信中",
  "timeline.openFailed": "そのメッセージを開けませんでした",
  "timeline.notSentTextKept": "送信できませんでした。入力した文章は入力欄に戻しました。",
  "timeline.emptyRoom": "まだメッセージはありません",
  "timeline.emptyThread": "最初の返信を書いてスレッドを始めましょう",
  "timeline.notSent": "送信されていません",
  "timeline.sendWaiting": "送信待ち",
  "timeline.cancelledSend": "キャンセル済み",
  "timeline.sent": "送信済み",
  "timeline.resendSend": "再送信",
  "timeline.deleteSend": "削除",
  "timeline.cancelSend": "送信をキャンセル",
  "timeline.unsentBar": "未送信のメッセージがあります",
  "timeline.resendAll": "すべて再送信",
  "timeline.cancelAll": "すべてキャンセル",
  "timeline.downloadMedia": "{filename}をダウンロード",
  "timeline.downloadDefaultImageName": "Koushi_Image",
  "timeline.encryptedMedia": "暗号化済み",
  "timeline.mediaDownloadPending": "ダウンロード中…",
  "timeline.mediaDownloadFailed": "ダウンロードに失敗しました",
  "timeline.mediaDownloadTooLarge": "ダウンロードするには大きすぎます",
  "timeline.mediaDownloadRetry": "再試行",
  "timeline.mediaOpenFile": "ファイルを開く",
  "timeline.mediaTextPreviewOpen": "{filename} をプレビュー",
  "timeline.mediaTextPreviewFailed": "このファイルはテキストとしてプレビューできません。",
  "timeline.mediaDocumentOpen": "{filename} をドキュメントとして開く",
  "timeline.mediaDocumentContents": "目次",
  "timeline.mediaDocumentReply": "返信",
  "timeline.mediaDocumentReplyBlock": "選択した箇所を引用して返信",
  "timeline.mediaDocumentVersion": "v{version}",
  "timeline.mediaDocumentDiffWithPrevious": "v{version} との差分",
  "timeline.mediaDocumentDiffRegion": "ドキュメントの差分",
  "timeline.mediaDocumentDiffVersions": "v{previousVersion} から v{currentVersion} への変更",
  "timeline.mediaDocumentDiffStats": "{added} 行追加、{removed} 行削除",
  "timeline.mediaDocumentDiffLoading": "差分を読み込み中…",
  "timeline.mediaDocumentDiffEmpty": "これらのバージョン間に差分はありません。",
  "timeline.mediaDocumentDiffFailed": "これらのバージョンを比較できませんでした。",
  "timeline.mediaPdfPreviewOpen": "{filename} を開く",
  "timeline.mediaPdfTooLarge": "プレビューするには大きすぎます",
  "timeline.mediaPlayerTooLarge": "大きすぎるためここでは再生できません。保存して開いてください。",
  "timeline.mediaPlayerUnsupportedFormat": "この形式はここでは再生できません。保存して開いてください。",
  "timeline.mediaPlayerPlay": "再生",
  "timeline.mediaPlayerPause": "一時停止",
  "timeline.mediaPlayerMute": "ミュート",
  "timeline.mediaPlayerUnmute": "ミュート解除",
  "timeline.mediaPlayerSeek": "再生位置",
  "timeline.mediaPlayerVolume": "音量",
  "timeline.mediaPdfPreviewFailed": "この PDF はプレビューできません。",
  "timeline.pdfViewerPage": "{count} ページ中 {page} ページ",
  "timeline.pdfViewerPrevious": "前のページ",
  "timeline.pdfViewerNext": "次のページ",
  "timeline.pdfViewerZoomIn": "拡大",
  "timeline.pdfViewerZoomOut": "縮小",
  "timeline.pdfViewerZoomLevel": "拡大率 {percent}%",
  "timeline.pdfViewerFitWidth": "幅に合わせる",
  "timeline.pdfViewerLoading": "PDF を読み込み中…",
  "timeline.pdfViewerThumbnail": "{filename} の1ページ目",
  "timeline.pdfContentPartial": "一部の内容を表示できませんでした。",
  "timeline.mediaAudioPlayer": "{filename} の音声プレイヤー",
  "timeline.mediaVideoPlayer": "{filename} の動画プレイヤー",
  "timeline.mediaDetails": "{filename}のメディア詳細を表示",
  "timeline.mediaDetailsTitle": "メディア詳細",
  "timeline.closeMediaDetails": "メディア詳細を閉じる",
  "timeline.threadReplyCountOne": "返信 1 件",
  "timeline.threadReplyCountMany": "返信 {count} 件",
  "timeline.threadRoot": "スレッド元 {eventId}",
  "timeline.threadSummaryWithBody": "{count} · {preview}",
  "timeline.threadSummaryWithPreview": "{count} · {sender}: {preview}",
  "timeline.threadSummaryWithSender": "{count} · {sender}",
  "timeline.threadNotificationCount": "スレッドの未読 · {count}",
  "timeline.typingMany": "{count} 人が入力中",
  "timeline.typingOne": "{user} が入力中",
  "timeline.threadReply": "スレッドへの返信",
  "timeline.replyToThreadAuthor": "{sender}の投稿への返信",
  "timeline.openThreadSummary": "スレッドを開く、{summary}",
  "timeline.viewReplies": "新しい返信を見る · {count}",
  "workspace.activity": "アクティビティ",
  "workspace.createSpace": "スペースを作成",
  "workspace.explore": "探索",
  "workspace.homeAttention": "{name}、未読メッセージ {unread} 件、招待 {invites} 件",
  "workspace.railActivityAbove": "上のスペースに未読メッセージ {count} 件",
  "workspace.railActivityBelow": "下のスペースに未読メッセージ {count} 件",
  "workspace.railMentionsAbove": "上のスペースに未読メッセージ {count} 件（メンションを含む）",
  "workspace.railMentionsBelow": "下のスペースに未読メッセージ {count} 件（メンションを含む）",
  "workspace.filters": "フィルター",
  "workspace.home": "ホーム",
  "workspace.invites": "招待",
  "workspace.favourites": "お気に入り",
  "workspace.lowPriority": "低優先度",
  "workspace.newDm": "新しいDM",
  "workspace.notJoined": "未参加",
  "roomList.membershipInvited": "招待済み",
  "roomList.membershipKnocked": "参加申請中",
  "roomList.membershipNotJoined": "未入室",
  "roomList.membershipUnknown": "参照不可",
  "roomList.suggested": "おすすめ",
  "roomList.suggestedDescription": "このスペースのおすすめルーム",
  "space.suggestToMembers": "{space} のメンバーにおすすめする",
  "space.suggestToMembersFor": "{room} を {space} のメンバーにおすすめする",
  "space.suggestSaving": "保存中…",
  "space.suggestFailed": "おすすめ設定を更新できませんでした: {reason}",
  "suggestedRooms.offerTitle": "{space} のおすすめルームに一括入室しますか？",
  "suggestedRooms.offerCopy": "このスペースがおすすめしているルームです。「すべて入室」を選ぶまで入室しません。",
  "suggestedRooms.listLabel": "おすすめルーム",
  "suggestedRooms.joinAll": "すべて入室",
  "suggestedRooms.skip": "スキップ",
  "suggestedRooms.joining": "入室中…",
  "suggestedRooms.resultTitle": "一部のおすすめルームに入室できませんでした",
  "suggestedRooms.resultCopy": "ほかのおすすめルームには入室しました。",
  "suggestedRooms.joined": "入室済み",
  "suggestedRooms.failed": "未入室: {reason}",
  "suggestedRooms.done": "閉じる",
  "workspace.people": "Direct Messages",
  "workspace.rooms": "ルーム",
  "workspace.resizeRoomList": "ルームリストの幅を変更",
  "workspace.resizeRightPanel": "右パネルの幅を変更",
  "workspace.scheduledMessages": "予約メッセージ",
  "workspace.search": "検索",
  "workspace.searchEverywhere": "すべてを検索",
  "workspace.searchInRoom": "{roomName}内を検索",
  "workspace.searchPlaceholder": "{spaceName}内を検索",
  "workspace.searchScope": "検索範囲",
  "workspace.spaceInfoSettings": "スペース情報と設定",
  "workspace.threads": "スレッド",
  "workspace.userSettings": "アカウント設定",
  "workspace.workspaces": "ワークスペース",
  "spaceMembers.title": "スペースのメンバー",
  "spaceMembers.search": "スペースのメンバーを検索",
  "spaceMembers.navLabel": "メンバー",
  "spaceMembers.navAccessible": "メンバー、参加 {joined} 人、子ルームのみ {childOnly} 人",
  "spaceMembers.joinedCount": "参加 {count} 人",
  "spaceMembers.joinedCountOne": "参加 {count} 人",
  "spaceMembers.sectionJoined": "スペースのメンバー",
  "spaceMembers.sectionInvited": "招待保留",
  "spaceMembers.sectionChildOnly": "スペース未参加",
  "spaceMembers.childRoomContext": "参加中の子ルーム: {rooms}",
  "spaceMembers.childRoomCountOne": "参加中の子ルーム {count} 個",
  "spaceMembers.childRoomCount": "参加中の子ルーム {count} 個",
  "spaceMembers.invite": "スペースに招待",
  "spaceMembers.inviting": "招待中…",
  "spaceMembers.invited": "招待済み",
  "spaceMembers.joined": "参加済み",
  "spaceMembers.invitePending": "招待保留",
  "spaceMembers.inviteFailed": "招待に失敗しました。もう一度お試しください。",
  "spaceMembers.cancelInvite": "招待を取り消す",
  "spaceMembers.cancelInvitePending": "取消中…",
  "spaceMembers.cancelInviteFailed": "招待を取り消せませんでした。もう一度お試しください。",
  "spaceMembers.loadFailed": "メンバーの読み込みに失敗しました。もう一度お試しください。",
  "spaceMembers.inviteSettingsUnavailable": "スペースの設定を読み込むまで招待できません",
  "spaceMembers.inviteOperationPending": "現在のメンバー操作が完了するまでお待ちください",
  "spaceMembers.noResults": "スペースのメンバーが見つかりません",
  "spaceMembers.roleSelect": "{name}のロール",
  "spaceMembers.roleUpdateFailed": "このメンバーのロールを変更できませんでした。もう一度お試しください。",
  "spaceMembers.roleReload": "ロールを再読み込み",
  "spaceMembers.roleConfirmTitle": "ロール変更の確認",
  "spaceMembers.roleConfirmCopy": "{name}のロールを{role}に変更しますか？",
  "spaceMembers.roleConfirmAction": "ロールを変更",
  "threads.empty": "スレッドがありません",
  "threads.error": "スレッドを読み込めませんでした",
  "threads.loading": "スレッドを読み込み中…",
  "threads.open": "スレッドを開く",
  "threads.replyCount": "返信 {count} 件",
  "threads.replyCountOne": "返信 {count} 件",
  "threads.openUnreadRoot": "未読スレッドを開く",
  "threads.title": "スレッド",
  "settings.searchHistory": "検索履歴",
  "settings.searchHistoryCrawler": "クローラー",
  "settings.searchHistoryPause": "バックグラウンド処理を一時停止",
  "settings.searchHistoryResume": "バックグラウンド処理を再開",
  "settings.searchHistoryRebuild": "検索データベースを再構築",
  "settings.searchHistoryRebuildConfirm": "検索データベースを再構築しますか？ローカル検索インデックスを消去し、ルーム履歴を再クロールします。",
  "settings.searchHistoryBudget": "バックグラウンド処理",
  "settings.searchHistoryBudgetDescription": "検索クロールとメディアの先読みは全アカウントでこの予算を共有します。オフにすると両方を一時停止します。",
  "settings.searchHistorySpeed": "バックグラウンド処理の速度",
  "settings.searchHistorySpeedStandard": "標準",
  "settings.searchHistorySpeedFast": "高速",
  "settings.searchHistorySpeedSlow": "低速",
  "settings.searchHistorySpeedPaused": "オフ",
  "settings.searchHistorySpeedCurrent": "選択中",
  "settings.searchHistoryIncludeCaptions": "メディアキャプションをインデックス",
  "settings.searchHistoryIncludeFilenames": "ファイル名をインデックス",
  "settings.searchHistoryActivity": "検索クローラーの動作状況",
  "settings.searchHistoryIndexingProgress": "メッセージ履歴をインデックス中... {completed}/{total}ルーム",
  "settings.searchHistoryPausedProgress": "メッセージ履歴のインデックスは一時停止中です。{completed}/{total}ルームをインデックス済み",
  "settings.searchHistoryActivitySummary": "実行中 {running}、ライブ検索待ち {waiting}、待機 {queued}、完了 {completed}、失敗 {failed}",
  "settings.searchHistoryActivityIdle": "現在インデックス中のルームはありません。",
  "settings.searchHistoryActivityLastIndexed": "最後にインデックスしたルーム: {room}（{age}）。",
  "settings.searchHistoryActivityJustNow": "たった今",
  "settings.searchHistoryActivityMinutesAgo": "{count}分前",
  "settings.searchHistoryActivityHoursAgo": "{count}時間前",
  "settings.searchHistoryActivityDaysAgo": "{count}日前",
  "settings.searchHistoryActivityHint": "処理済みは読み取ったタイムラインイベント数、インデックス済みはローカル検索DBに登録した検索可能メッセージ数です。",
  "settings.searchHistoryRoomStatus": "ルームインデックス状況",
  "settings.searchHistoryRoomIdle": "未開始",
  "settings.searchHistoryRoomQueued": "待機中",
  "settings.searchHistoryRoomRunning": "インデックス中（処理済み: {processed}件、インデックス済み: {indexed}件）",
  "settings.searchHistoryRoomWaitingForLiveSearch": "ライブ検索待ち（処理済み: {processed}件）",
  "settings.searchHistoryRoomCompleted": "完了（{indexed}件インデックス済み）",
  "settings.searchHistoryRoomFailed": "失敗",
  "settings.searchHistoryStartRoom": "開始",
  "settings.searchHistoryReindexRoom": "再インデックス",
  "settings.searchHistoryStopRoom": "停止",
  "settings.searchHistoryRoomUnknown": "ルーム",
  "historyExport.section": "履歴のダウンロード",
  "historyExport.spaceSection": "スペースの履歴のダウンロード",
  "historyExport.open": "ダウンロード",
  "historyExport.hint": "このルームのメッセージと添付ファイルを、ブラウザで読めるページと一緒にフォルダに保存します。",
  "historyExport.spaceHint": "参加しているこのスペースのルーム（DMを除く）を、まとめて1つのフォルダに保存します。",
  "historyExport.title": "履歴をダウンロード",
  "historyExport.spaceTitle": "スペースの履歴をダウンロード",
  "historyExport.range": "範囲",
  "historyExport.rangeAll": "取得可能な全履歴",
  "historyExport.rangePeriod": "期間指定",
  "historyExport.startDate": "開始日",
  "historyExport.endDate": "終了日",
  "historyExport.timeZone": "日付は{timeZone}のタイムゾーンで扱い、終了日を含みます。",
  "historyExport.invalidPeriod": "終了日には開始日以降の日付を選んでください。",
  "historyExport.availability": "保存できる範囲は、履歴の閲覧権限、サーバー上の履歴、この端末の復号能力によって決まります。",
  "historyExport.plaintextWarning": "暗号化されたメッセージと添付ファイルも暗号化せずに保存されます。フォルダを開ける人は誰でも内容を読めます。",
  "historyExport.attachments": "添付ファイルはすべてダウンロードします。大きなルームでは時間がかかり、ディスク容量も多く使います。",
  "historyExport.resumeHint": "以前のダウンロードを続けるには、そのフォルダを選んでください。",
  "historyExport.save": "フォルダを選んでダウンロード",
  "historyExport.folderDialogTitle": "履歴の保存先を選択",
  "historyExport.preparing": "準備しています…",
  "historyExport.roomsProgress": "{total}ルーム中{done}ルーム完了",
  "historyExport.phasePending": "待機中",
  "historyExport.phaseFetching": "メッセージを取得中：{fetched}件",
  "historyExport.phaseAttachments": "添付ファイルをダウンロード中：{total}件中{done}件",
  "historyExport.phaseRendering": "ページを作成中",
  "historyExport.phaseCompleted": "完了：イベント{exported}件、添付ファイル{attachments}件",
  "historyExport.phaseSkipped": "スキップ：未参加",
  "historyExport.phaseFailed": "失敗",
  "historyExport.roomFailedNetwork": "サーバーから履歴を取得できませんでした。",
  "historyExport.roomFailedSdk": "予期しないエラーが発生しました。",
  "historyExport.roomFailedWrite": "フォルダに書き込めませんでした。",
  "historyExport.attachmentsFailed": "{count}件の添付ファイルをダウンロードできませんでした。",
  "historyExport.undecryptable": "{count}件のイベントは復号できず、内容なしで保存されました。",
  "historyExport.stopping": "中止しています…",
  "historyExport.stop": "中止",
  "historyExport.continuesInBackground": "このダイアログを閉じてもダウンロードは続きます。",
  "historyExport.completed": "ダウンロードが完了しました。",
  "historyExport.completedWithFailures": "ダウンロードが完了しました。{count}ルームは失敗しました。",
  "historyExport.stopped": "中止しました。完了したルームは残っています。同じフォルダを選ぶと続きから再開できます。",
  "historyExport.failed": "エラーのため中断しました。完了したルームは残っています。",
  "historyExport.failedInvalidRange": "期間が正しくありません。",
  "historyExport.failedRoomNotFound": "このルームは利用できなくなりました。",
  "historyExport.failedSpaceNotFound": "このスペースは利用できなくなりました。",
  "historyExport.failedDestination": "フォルダを使用できませんでした。",
  "historyExport.failedManifestMismatch": "このフォルダには別のダウンロードが入っています。別のフォルダを選んでください。",
  "historyExport.failedWrite": "フォルダに書き込めませんでした。",
  "historyExport.failedNoSpace": "ディスクがいっぱいです。空きを作ってから再試行してください。",
  "historyExport.failedNetwork": "サーバーから履歴を取得できませんでした。",
  "historyExport.failedSdk": "予期しないエラーが発生しました。",
  "historyExport.notStarted": "ダウンロードを開始できませんでした。もう一度お試しください。",
  "historyExport.busy": "別のダウンロードが進行中です。",
  "historyExport.retryFailed": "失敗したものを再試行",
  "historyExport.resume": "続きから再開",
  "historyExport.again": "新しくダウンロード",
  "historyExport.periodTooEarly": "1970年以降の日付を選んでください。",
  "historyExport.summaryRunning": "ダウンロード中：{total}ルーム中{done}ルーム完了",
  "historyExport.page.edited": "（編集済み）",
  "historyExport.page.inReplyTo": "{name}への返信",
  "historyExport.page.replyUnavailable": "このダウンロードに含まれないメッセージへの返信",
  "historyExport.page.threadReply": "スレッドの返信",
  "historyExport.page.threadRootLink": "スレッドの最初",
  "historyExport.page.redacted": "削除されたメッセージ",
  "historyExport.page.undecryptable": "復号できなかったメッセージ",
  "historyExport.page.notRetrieved": "未取得",
  "historyExport.page.tooLarge": "大きすぎるため未取得",
  "historyExport.page.reactions": "リアクション",
  "historyExport.page.timesInZone": "時刻は{timeZone}で表示しています。",
  "historyExport.page.exportedAt": "ダウンロード日時：{date}",
  "historyExport.page.rangeAll": "取得可能な全履歴",
  "historyExport.page.rangePeriod": "{start}〜{end}",
  "historyExport.page.roomsHeading": "ルーム",
  "historyExport.page.statusCompleted": "完了",
  "historyExport.page.statusSkipped": "スキップ（未参加）",
  "historyExport.page.statusFailed": "失敗",
  "historyExport.page.statusPending": "未ダウンロード",
  "historyExport.page.eventsCount": "イベント{count}件",
  "historyExport.page.attachmentsCount": "添付ファイル{count}件",
  "historyExport.page.failedAttachmentsCount": "{count}件未取得",
  "historyExport.page.stateJoined": "{name}が参加しました",
  "historyExport.page.stateLeft": "{name}が退出しました",
  "historyExport.page.stateInvited": "{name}が{target}を招待しました",
  "historyExport.page.stateRemoved": "{name}が{target}を退出させました",
  "historyExport.page.stateBanned": "{name}が{target}の参加を禁止しました",
  "historyExport.page.stateRenamed": "{name}がルーム名を「{value}」に変更しました",
  "historyExport.page.stateTopic": "{name}がトピックを「{value}」に変更しました",
  "historyExport.page.stateAvatar": "{name}がルームの画像を変更しました",
  "historyExport.page.stateOther": "{name}が{type}を変更しました",
};

const pseudo: Catalog = Object.fromEntries(
  Object.entries(en).map(([id, value]) => [id, pseudoLocalize(value)])
) as Catalog;

export const catalogs: Record<Locale, Catalog> = {
  en,
  ja,
  "zh-Hans": zhHans,
  "zh-Hant": zhHant,
  ko,
  pseudo
};

/**
 * The BCP 47 tag for presentation formatting (`Intl`, `<html lang>` of
 * generated artifacts) of a Rust-resolved catalog locale. The pseudo catalog
 * formats as English.
 */
export function localeLanguageTag(locale: Locale): Exclude<Locale, "pseudo"> {
  return locale === "pseudo" ? "en" : locale;
}

/**
 * Resolve a catalog-owned string that becomes part of a generated artifact and
 * must not be translated or pseudo-localized (#1135). The id stays in the
 * catalog so product text keeps one owner.
 */
export function tInvariant(id: MessageId): string {
  return en[id];
}

/**
 * The `{name}` placeholder grammar of a catalog template. Owned here so a
 * caller that has to render a template's parts itself (for example to give a
 * remote-text value its own `dir="auto"` element) parses exactly what `t`
 * interpolates.
 */
export const MESSAGE_PLACEHOLDER_PATTERN = /\{([a-zA-Z0-9_]+)\}/g;

/** A count message whose singular form is the `…One` sibling id (#1546). */
export type CountMessageId = {
  [K in MessageId]: `${K}One` extends MessageId ? K : never;
}[MessageId];

/**
 * #1546: render a count message, choosing the `…One` form for exactly 1. The
 * key is chosen on the numeric `count`; `values.count` may carry its formatted
 * text, and defaults to the number.
 */
export function tCount(id: CountMessageId, count: number, values: MessageValues = {}): string {
  const selected: MessageId = count === 1 ? `${id}One` : id;
  return t(selected, { count, ...values });
}

export function t(
  id: MessageId,
  values: MessageValues = {},
  locale?: Locale,
  pseudoMode: ActivePseudoLocaleMode = locale ? "accented" : activePseudoLocale
): string {
  const selectedLocale = locale ?? activeLocale;
  const template =
    selectedLocale === "pseudo" && pseudoMode === "bidi"
      ? pseudoLocalize(catalogs.en[id], "bidi")
      : catalogs[selectedLocale][id] ?? catalogs.en[id];
  return template.replace(MESSAGE_PLACEHOLDER_PATTERN, (_, key: string) =>
    String(values[key] ?? `{${key}}`)
  );
}
