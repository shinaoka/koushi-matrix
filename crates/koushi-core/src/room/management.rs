use super::actor::RoomActor;
use super::operations::{classify_room_error, operation_failure_kind};
use koushi_protocol::command::RoomAccessDraftCommand;
use koushi_protocol::event::{CoreEvent, RoomEvent};
use koushi_protocol::failure::{CoreFailure, RoomFailureKind};
use koushi_protocol::ids::RequestId;
use koushi_sdk::{
    MatrixRoomHistoryVisibility, MatrixRoomJoinRule, MatrixRoomMemberRole, MatrixRoomMemberSummary,
    MatrixRoomModerationAction, MatrixRoomPermissionFacts, MatrixRoomSettingChange,
    MatrixRoomSettingsSnapshot, MatrixUserTrustState,
};
use koushi_state::{
    AppAction, RestrictedConditions, RoomAccessCondition, RoomAllowTarget, RoomAllowTargetKind,
    RoomHistoryVisibility, RoomJoinRule, RoomMemberRole, RoomMemberRoleOption, RoomMemberSummary,
    RoomModerationAction, RoomPermissionFacts, RoomSettingChange, RoomSettingsSnapshot,
    UserTrustState,
};

fn room_settings_snapshot_from_sdk(settings: MatrixRoomSettingsSnapshot) -> RoomSettingsSnapshot {
    RoomSettingsSnapshot {
        room_id: settings.room_id,
        name: settings.name,
        topic: settings.topic,
        avatar_url: settings.avatar_url,
        canonical_alias: settings.canonical_alias,
        alternate_aliases: settings.alternate_aliases,
        share_link: settings.share_link,
        join_rule: room_join_rule_from_sdk(settings.join_rule),
        access: room_access_condition_from_sdk(settings.access),
        history_visibility: room_history_visibility_from_sdk(settings.history_visibility),
        permissions: room_permission_facts_from_sdk(settings.permissions),
        members: settings
            .members
            .into_iter()
            .map(room_member_summary_from_sdk)
            .collect(),
    }
}

fn room_member_summary_from_sdk(member: MatrixRoomMemberSummary) -> RoomMemberSummary {
    let display_label = member
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|display_name| !display_name.is_empty())
        .unwrap_or(member.user_id.as_str())
        .to_owned();
    RoomMemberSummary {
        membership: member.membership,
        user_id: member.user_id,
        display_name: member.display_name,
        display_label: display_label.clone(),
        original_display_label: display_label,
        avatar_url: member.avatar_url,
        power_level: member.power_level,
        role: room_member_role_from_sdk(member.role),
        role_options: member
            .role_options
            .into_iter()
            .map(|option| RoomMemberRoleOption {
                power_level: option.power_level,
                role: room_member_role_from_sdk(option.role),
                requires_confirmation: option.requires_confirmation,
            })
            .collect(),
        user_trust: member.user_trust.map(user_trust_state_from_sdk),
    }
}

fn user_trust_state_from_sdk(state: MatrixUserTrustState) -> UserTrustState {
    match state {
        MatrixUserTrustState::Unverified => UserTrustState::Unverified,
        MatrixUserTrustState::Verified => UserTrustState::Verified,
        MatrixUserTrustState::IdentityReset => UserTrustState::IdentityReset,
    }
}

fn room_member_role_from_sdk(role: MatrixRoomMemberRole) -> RoomMemberRole {
    match role {
        MatrixRoomMemberRole::Creator => RoomMemberRole::Creator,
        MatrixRoomMemberRole::Administrator => RoomMemberRole::Administrator,
        MatrixRoomMemberRole::Moderator => RoomMemberRole::Moderator,
        MatrixRoomMemberRole::User => RoomMemberRole::User,
    }
}

pub(super) fn room_join_rule_from_sdk(join_rule: MatrixRoomJoinRule) -> RoomJoinRule {
    match join_rule {
        MatrixRoomJoinRule::Public => RoomJoinRule::Public,
        MatrixRoomJoinRule::Invite => RoomJoinRule::Invite,
        MatrixRoomJoinRule::Knock => RoomJoinRule::Knock,
        MatrixRoomJoinRule::Restricted => RoomJoinRule::Restricted,
        MatrixRoomJoinRule::KnockRestricted => RoomJoinRule::KnockRestricted,
        MatrixRoomJoinRule::Private => RoomJoinRule::Private,
        MatrixRoomJoinRule::Unknown => RoomJoinRule::Unknown,
    }
}

/// Mirror of the SDK's verified access facts (#1177): the rule's availability,
/// the restricted allow-condition completeness and the target kinds.
pub(super) fn room_access_condition_from_sdk(
    facts: koushi_sdk::MatrixRoomAccessFacts,
) -> RoomAccessCondition {
    RoomAccessCondition {
        join_rule: facts.join_rule.map(room_join_rule_from_sdk),
        restricted: facts.restricted.map(restricted_conditions_from_sdk),
        allow_targets: facts
            .allow_targets
            .into_iter()
            .map(|target| RoomAllowTarget {
                kind: allow_target_kind_from_sdk(target.kind),
                room_id: target.room_id,
            })
            .collect(),
    }
}

/// Mirror of the SDK's restricted-allow-condition completeness (#1220).
pub(super) fn restricted_conditions_from_sdk(
    conditions: koushi_sdk::MatrixRestrictedCompleteness,
) -> RestrictedConditions {
    match conditions {
        koushi_sdk::MatrixRestrictedCompleteness::NotInspected => {
            RestrictedConditions::NotInspected
        }
        koushi_sdk::MatrixRestrictedCompleteness::ConfirmedEmpty => {
            RestrictedConditions::ConfirmedEmpty
        }
        koushi_sdk::MatrixRestrictedCompleteness::MembershipOnly => {
            RestrictedConditions::MembershipOnly
        }
        koushi_sdk::MatrixRestrictedCompleteness::MembershipPlusUnsupported => {
            RestrictedConditions::MembershipPlusUnsupported
        }
        koushi_sdk::MatrixRestrictedCompleteness::UnsupportedOnly => {
            RestrictedConditions::UnsupportedOnly
        }
    }
}

/// Mirror of the SDK's verified allow-target kind (#1220).
pub(super) fn allow_target_kind_from_sdk(
    kind: koushi_sdk::MatrixAllowTargetKind,
) -> RoomAllowTargetKind {
    match kind {
        koushi_sdk::MatrixAllowTargetKind::Space => RoomAllowTargetKind::Space,
        koushi_sdk::MatrixAllowTargetKind::Room => RoomAllowTargetKind::Room,
        koushi_sdk::MatrixAllowTargetKind::Unknown => RoomAllowTargetKind::Unknown,
    }
}

pub(super) fn room_join_rule_to_sdk(join_rule: RoomJoinRule) -> MatrixRoomJoinRule {
    match join_rule {
        RoomJoinRule::Public => MatrixRoomJoinRule::Public,
        RoomJoinRule::Invite => MatrixRoomJoinRule::Invite,
        RoomJoinRule::Knock => MatrixRoomJoinRule::Knock,
        RoomJoinRule::Restricted => MatrixRoomJoinRule::Restricted,
        RoomJoinRule::KnockRestricted => MatrixRoomJoinRule::KnockRestricted,
        RoomJoinRule::Private => MatrixRoomJoinRule::Private,
        RoomJoinRule::Unknown => MatrixRoomJoinRule::Unknown,
    }
}

pub(super) fn room_history_visibility_from_sdk(
    history_visibility: MatrixRoomHistoryVisibility,
) -> RoomHistoryVisibility {
    match history_visibility {
        MatrixRoomHistoryVisibility::WorldReadable => RoomHistoryVisibility::WorldReadable,
        MatrixRoomHistoryVisibility::Shared => RoomHistoryVisibility::Shared,
        MatrixRoomHistoryVisibility::Invited => RoomHistoryVisibility::Invited,
        MatrixRoomHistoryVisibility::Joined => RoomHistoryVisibility::Joined,
    }
}

pub(super) fn room_history_visibility_to_sdk(
    history_visibility: RoomHistoryVisibility,
) -> MatrixRoomHistoryVisibility {
    match history_visibility {
        RoomHistoryVisibility::WorldReadable => MatrixRoomHistoryVisibility::WorldReadable,
        RoomHistoryVisibility::Shared => MatrixRoomHistoryVisibility::Shared,
        RoomHistoryVisibility::Invited => MatrixRoomHistoryVisibility::Invited,
        RoomHistoryVisibility::Joined => MatrixRoomHistoryVisibility::Joined,
    }
}

pub(super) fn room_directory_visibility_from_sdk(
    visibility: koushi_sdk::MatrixRoomDirectoryVisibility,
) -> koushi_state::RoomDirectoryVisibility {
    match visibility {
        koushi_sdk::MatrixRoomDirectoryVisibility::Public => {
            koushi_state::RoomDirectoryVisibility::Public
        }
        koushi_sdk::MatrixRoomDirectoryVisibility::Private => {
            koushi_state::RoomDirectoryVisibility::Private
        }
    }
}

fn room_permission_facts_from_sdk(permissions: MatrixRoomPermissionFacts) -> RoomPermissionFacts {
    RoomPermissionFacts {
        can_edit_settings: permissions.can_edit_settings,
        can_change_join_rule: permissions.can_change_join_rule,
        can_change_topic: permissions.can_change_topic,
        can_edit_roles: permissions.can_edit_roles,
        can_invite: permissions.can_invite,
        can_kick: permissions.can_kick,
        can_ban: permissions.can_ban,
        can_unban: permissions.can_unban,
    }
}

fn room_setting_change_to_sdk(change: RoomSettingChange) -> MatrixRoomSettingChange {
    match change {
        RoomSettingChange::Name(name) => MatrixRoomSettingChange::Name(name),
        RoomSettingChange::Topic(topic) => MatrixRoomSettingChange::Topic(topic),
        RoomSettingChange::AvatarUrl(avatar_url) => MatrixRoomSettingChange::AvatarUrl(avatar_url),
        RoomSettingChange::AvatarImage { mime_type, bytes } => {
            MatrixRoomSettingChange::AvatarImage { mime_type, bytes }
        }
        RoomSettingChange::JoinRule(join_rule) => {
            MatrixRoomSettingChange::JoinRule(room_join_rule_to_sdk(join_rule))
        }
        RoomSettingChange::AccessPolicy(policy) => MatrixRoomSettingChange::AccessPolicy {
            rule: room_join_rule_to_sdk(policy.rule),
            allow: policy.allow_targets,
        },
        RoomSettingChange::HistoryVisibility(history_visibility) => {
            MatrixRoomSettingChange::HistoryVisibility(room_history_visibility_to_sdk(
                history_visibility,
            ))
        }
    }
}

/// Map a state-level access-policy rejection to the public failure kind (#1177).
fn access_policy_failure_kind(kind: koushi_state::OperationFailureKind) -> RoomFailureKind {
    use koushi_state::OperationFailureKind;
    match kind {
        OperationFailureKind::UnsupportedPolicyCondition => {
            RoomFailureKind::UnsupportedPolicyCondition
        }
        OperationFailureKind::PolicyNotVerified => RoomFailureKind::PolicyNotVerified,
        OperationFailureKind::Forbidden => RoomFailureKind::Forbidden,
        OperationFailureKind::NotFound => RoomFailureKind::NotFound,
        OperationFailureKind::Network => RoomFailureKind::Network,
        OperationFailureKind::Timeout
        | OperationFailureKind::TooLarge
        | OperationFailureKind::Invalid
        | OperationFailureKind::Sdk => RoomFailureKind::Sdk,
    }
}

fn room_moderation_action_to_sdk(action: RoomModerationAction) -> MatrixRoomModerationAction {
    match action {
        RoomModerationAction::Kick => MatrixRoomModerationAction::Kick,
        RoomModerationAction::Ban => MatrixRoomModerationAction::Ban,
        RoomModerationAction::Unban => MatrixRoomModerationAction::Unban,
    }
}

fn room_moderation_allowed(
    permissions: &RoomPermissionFacts,
    action: RoomModerationAction,
) -> bool {
    match action {
        RoomModerationAction::Kick => permissions.can_kick,
        RoomModerationAction::Ban => permissions.can_ban,
        RoomModerationAction::Unban => permissions.can_unban,
    }
}

impl RoomActor {
    /// Read the open room's confirmed directory publication and install it for
    /// the preview (#1177). A failed read is a distinct `Failed`, never a guess.
    async fn observe_room_directory_visibility(
        &self,
        session: &koushi_sdk::MatrixClientSession,
        room_id: &str,
    ) {
        let visibility = match koushi_sdk::get_room_directory_visibility(session, room_id).await {
            Ok(visibility) => room_directory_visibility_from_sdk(visibility),
            Err(_) => koushi_state::RoomDirectoryVisibility::Failed,
        };
        self.reduce_reliable(vec![AppAction::RoomDirectoryVisibilityObserved {
            room_id: room_id.to_owned(),
            visibility,
        }])
        .await;
    }

    pub(super) async fn observe_loaded_topic(
        &self,
        updated: Option<&std::collections::BTreeSet<String>>,
    ) {
        let (Some(room_id), Some(session)) = (&self.settings_room_id, &self.session) else {
            return;
        };
        if updated.is_some_and(|rooms| !rooms.contains(room_id)) {
            return;
        }
        if let Ok((topic, can_change_topic)) =
            koushi_sdk::get_room_topic_metadata(session, room_id).await
        {
            self.reduce_reliable(vec![AppAction::RoomTopicObserved {
                room_id: room_id.clone(),
                account_epoch: self.settings_account_epoch,
                topic,
                can_change_topic,
            }])
            .await;
        }
    }

    /// Re-admit the retained management target after a backend handoff too.
    pub(super) async fn admit_loaded_settings_room(&self) {
        let (Some(target), Some(session), Some(backend_generation)) = (
            &self.settings_room_id,
            &self.session,
            self.room_list_backend_generation
                .filter(|generation| *generation != 0),
        ) else {
            return;
        };
        let Ok(room_id) = target.parse::<matrix_sdk::ruma::OwnedRoomId>() else {
            return;
        };
        if !session
            .client()
            .get_room(&room_id)
            .is_some_and(|room| room.state() == matrix_sdk::RoomState::Joined)
        {
            return;
        }
        // Existing admission owns the same-session binding and teardown gate;
        // the manager owns generation/leave fences and exact reconciliation.
        let Ok(admitted) = self.begin_residency_operation() else {
            return;
        };
        let _ = admitted
            .residency
            .settings_room_observed(&admitted.permit, backend_generation, room_id)
            .await;
    }

    pub(super) async fn handle_load_room_settings(
        &mut self,
        request_id: RequestId,
        room_id: String,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::get_room_settings_snapshot(session, &room_id).await {
            Ok(settings) => {
                self.settings_room_id = Some(room_id.clone());
                self.admit_loaded_settings_room().await;
                let settings = room_settings_snapshot_from_sdk(settings);
                // Request-outcome settlement may accept this exact baseline generation for an
                // idempotent reload, so the authoritative reduction must complete before the
                // correlated RoomSettingsLoaded event is emitted.
                self.reduce_reliable(vec![AppAction::RoomSettingsSnapshotLoaded {
                    room_id: room_id.clone(),
                    settings: settings.clone(),
                }])
                .await;
                self.observe_room_directory_visibility(session, &room_id)
                    .await;
                self.emit(CoreEvent::Room(RoomEvent::RoomSettingsLoaded {
                    request_id,
                    settings,
                }));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }

    pub(super) async fn handle_set_room_access_draft(&self, command: RoomAccessDraftCommand) {
        // The reducer owns scope admission and canonicalization; a stale scope
        // is ignored there rather than applied to another room.
        let action = match command {
            RoomAccessDraftCommand::Rule { scope, rule } => {
                AppAction::RoomAccessDraftRuleSet { scope, rule }
            }
            RoomAccessDraftCommand::AllowTargets {
                scope,
                allow_targets,
            } => AppAction::RoomAccessDraftAllowTargetsSet {
                scope,
                allow_targets,
            },
            RoomAccessDraftCommand::ToggleAllowTarget {
                scope,
                target,
                selected,
            } => AppAction::RoomAccessDraftAllowTargetToggled {
                scope,
                target,
                selected,
            },
            RoomAccessDraftCommand::History { scope, history } => {
                AppAction::RoomAccessDraftHistorySet { scope, history }
            }
            RoomAccessDraftCommand::Reset { scope } => AppAction::RoomAccessDraftReset { scope },
            RoomAccessDraftCommand::Open { scope, create } => {
                // #1416: the default address suffix is drawn here so the
                // reducer stays deterministic; any renderer value is ignored.
                let create = create.map(|mut seed| {
                    seed.address_suffix = Some(koushi_sdk::random_room_address_suffix());
                    seed
                });
                AppAction::RoomAccessDraftOpened { scope, create }
            }
        };
        self.reduce_reliable(vec![action]).await;
    }

    pub(super) async fn handle_update_room_setting(
        &self,
        request_id: RequestId,
        room_id: String,
        change: RoomSettingChange,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let settings = match koushi_sdk::get_room_settings_snapshot(session, &room_id).await {
            Ok(settings) => room_settings_snapshot_from_sdk(settings),
            Err(error) => {
                let kind = classify_room_error(&error);
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
                return;
            }
        };
        self.reduce_reliable(vec![AppAction::RoomSettingsSnapshotLoaded {
            room_id: room_id.clone(),
            settings: settings.clone(),
        }])
        .await;
        if !settings.permissions.allows_setting_change(&change) {
            // #1177: a pre-send rejection is a settled failure transition, not a
            // pending request with only a broadcast failure event; otherwise the
            // reducer's preserved snapshot could leave the operation pending.
            self.reduce_reliable(vec![
                AppAction::RoomSettingUpdateRequested {
                    request_id: request_id.sequence,
                    room_id: room_id.clone(),
                    change,
                },
                AppAction::RoomSettingUpdateFailed {
                    request_id: request_id.sequence,
                    room_id,
                    kind: koushi_state::OperationFailureKind::Forbidden,
                },
            ])
            .await;
            self.emit_failure(
                request_id,
                CoreFailure::RoomOperationFailed {
                    kind: RoomFailureKind::Forbidden,
                },
            );
            return;
        }

        // #1177: re-validate the current access content from this pre-send read.
        // An unmodelled or uninspectable policy, or a newly selected target that
        // is not a joined verified Space, is rejected before any state event is
        // sent.
        if let RoomSettingChange::AccessPolicy(policy) = &change {
            let rejection = match settings.access_policy_rejection(policy) {
                Some(kind) => Some(kind),
                None => {
                    let mut joined_targets = std::collections::BTreeSet::new();
                    for target in &policy.allow_targets {
                        if koushi_sdk::matrix_is_joined_verified_space(session, target).await {
                            joined_targets.insert(target.clone());
                        }
                    }
                    koushi_state::access_policy_target_rejection(&settings, policy, |target| {
                        joined_targets.contains(target)
                    })
                }
            };
            if let Some(kind) = rejection {
                // #1177: settle the raw pre-send rejection so the operation does
                // not stay pending behind a presentation-preserved snapshot.
                self.reduce_reliable(vec![
                    AppAction::RoomSettingUpdateRequested {
                        request_id: request_id.sequence,
                        room_id: room_id.clone(),
                        change,
                    },
                    AppAction::RoomSettingUpdateFailed {
                        request_id: request_id.sequence,
                        room_id,
                        kind,
                    },
                ])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::RoomOperationFailed {
                        kind: access_policy_failure_kind(kind),
                    },
                );
                return;
            }
        }

        self.reduce_reliable(vec![AppAction::RoomSettingUpdateRequested {
            request_id: request_id.sequence,
            room_id: room_id.clone(),
            change: change.clone(),
        }])
        .await;

        match koushi_sdk::update_room_setting(
            session,
            &room_id,
            room_setting_change_to_sdk(change.clone()),
        )
        .await
        {
            Ok(settings) => {
                let settings = room_settings_snapshot_from_sdk(settings);
                self.reduce_reliable(vec![AppAction::RoomSettingUpdateSucceeded {
                    request_id: request_id.sequence,
                    room_id,
                    change,
                    settings: settings.clone(),
                }])
                .await;
                self.emit(CoreEvent::Room(RoomEvent::RoomSettingUpdated {
                    request_id,
                    settings,
                }));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.reduce_reliable(vec![AppAction::RoomSettingUpdateFailed {
                    request_id: request_id.sequence,
                    room_id,
                    kind: operation_failure_kind(kind),
                }])
                .await;
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }

    pub(super) async fn handle_moderate_room_member(
        &self,
        request_id: RequestId,
        room_id: String,
        target_user_id: String,
        action: RoomModerationAction,
        reason: Option<String>,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let settings = match koushi_sdk::get_room_settings_snapshot(session, &room_id).await {
            Ok(settings) => room_settings_snapshot_from_sdk(settings),
            Err(error) => {
                let kind = classify_room_error(&error);
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
                return;
            }
        };
        self.reduce_reliable(vec![AppAction::RoomSettingsSnapshotLoaded {
            room_id: room_id.clone(),
            settings: settings.clone(),
        }])
        .await;
        if !room_moderation_allowed(&settings.permissions, action) {
            self.reduce_reliable(vec![AppAction::RoomModerationRequested {
                request_id: request_id.sequence,
                room_id,
                target_user_id,
                action,
                reason,
            }])
            .await;
            self.emit_failure(
                request_id,
                CoreFailure::RoomOperationFailed {
                    kind: RoomFailureKind::Forbidden,
                },
            );
            return;
        }

        self.reduce_reliable(vec![AppAction::RoomModerationRequested {
            request_id: request_id.sequence,
            room_id: room_id.clone(),
            target_user_id: target_user_id.clone(),
            action,
            reason: reason.clone(),
        }])
        .await;

        match koushi_sdk::moderate_room_member(
            session,
            &room_id,
            &target_user_id,
            room_moderation_action_to_sdk(action),
            reason.as_deref(),
        )
        .await
        {
            Ok(()) => {
                self.reduce_reliable(vec![AppAction::RoomModerationSucceeded {
                    request_id: request_id.sequence,
                    room_id: room_id.clone(),
                    target_user_id: target_user_id.clone(),
                    action,
                }])
                .await;
                self.emit(CoreEvent::Room(RoomEvent::RoomMemberModerated {
                    request_id,
                    room_id,
                    target_user_id,
                    action,
                }));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.reduce_reliable(vec![AppAction::RoomModerationFailed {
                    request_id: request_id.sequence,
                    room_id,
                    target_user_id,
                    action,
                    kind: operation_failure_kind(kind),
                }])
                .await;
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }

    pub(super) async fn handle_update_room_member_role(
        &self,
        request_id: RequestId,
        room_id: String,
        target_user_id: String,
        power_level: i64,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let settings = match koushi_sdk::get_room_settings_snapshot(session, &room_id).await {
            Ok(settings) => room_settings_snapshot_from_sdk(settings),
            Err(error) => {
                let kind = classify_room_error(&error);
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
                return;
            }
        };
        self.reduce_reliable(vec![AppAction::RoomSettingsSnapshotLoaded {
            room_id: room_id.clone(),
            settings: settings.clone(),
        }])
        .await;
        if !settings.permissions.can_edit_roles {
            self.reduce_reliable(vec![AppAction::RoomMemberRoleUpdateRequested {
                request_id: request_id.sequence,
                room_id,
                target_user_id,
                power_level,
            }])
            .await;
            self.emit_failure(
                request_id,
                CoreFailure::RoomOperationFailed {
                    kind: RoomFailureKind::Forbidden,
                },
            );
            return;
        }

        self.reduce_reliable(vec![AppAction::RoomMemberRoleUpdateRequested {
            request_id: request_id.sequence,
            room_id: room_id.clone(),
            target_user_id: target_user_id.clone(),
            power_level,
        }])
        .await;

        match koushi_sdk::update_room_member_power_level(
            session,
            &room_id,
            &target_user_id,
            power_level,
        )
        .await
        {
            Ok(settings) => {
                let settings = room_settings_snapshot_from_sdk(settings);
                self.reduce_reliable(vec![
                    AppAction::RoomSettingsSnapshotLoaded {
                        room_id: room_id.clone(),
                        settings,
                    },
                    AppAction::RoomMemberRoleUpdateRequested {
                        request_id: request_id.sequence,
                        room_id: room_id.clone(),
                        target_user_id: target_user_id.clone(),
                        power_level,
                    },
                    AppAction::RoomMemberRoleUpdateSucceeded {
                        request_id: request_id.sequence,
                        room_id: room_id.clone(),
                        target_user_id: target_user_id.clone(),
                        power_level,
                    },
                ])
                .await;
                self.emit(CoreEvent::Room(RoomEvent::RoomMemberRoleUpdated {
                    request_id,
                    room_id,
                    target_user_id,
                    power_level,
                }));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.reduce_reliable(vec![AppAction::RoomMemberRoleUpdateFailed {
                    request_id: request_id.sequence,
                    room_id,
                    target_user_id,
                    kind: operation_failure_kind(kind),
                }])
                .await;
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::room_settings_snapshot_from_sdk;

    use koushi_sdk::{
        MatrixRoomHistoryVisibility, MatrixRoomJoinRule, MatrixRoomMemberRole,
        MatrixRoomMemberRoleOption, MatrixRoomMemberSummary, MatrixRoomPermissionFacts,
        MatrixRoomSettingsSnapshot,
    };

    use koushi_state::RoomMemberRole;

    #[test]
    fn room_settings_snapshot_mapping_preserves_role_power_and_role_permission_facts() {
        let settings = MatrixRoomSettingsSnapshot {
            share_link: Some("https://matrix.to/#/%23private%3Aexample.invalid".to_owned()),
            room_id: "!room:example.invalid".to_owned(),
            name: Some("Private room".to_owned()),
            topic: Some("Private topic".to_owned()),
            avatar_url: Some("mxc://example.invalid/avatar".to_owned()),
            canonical_alias: Some("#private:example.invalid".to_owned()),
            alternate_aliases: vec!["#alternate:example.invalid".to_owned()],
            join_rule: MatrixRoomJoinRule::Invite,
            access: koushi_sdk::MatrixRoomAccessFacts::default(),
            history_visibility: MatrixRoomHistoryVisibility::Shared,
            permissions: MatrixRoomPermissionFacts {
                can_edit_settings: true,
                can_change_join_rule: true,
                can_change_topic: true,
                can_edit_roles: true,
                can_invite: true,
                can_kick: true,
                can_ban: false,
                can_unban: false,
            },
            members: vec![MatrixRoomMemberSummary {
                membership: koushi_state::RoomMemberMembership::Invited,
                user_id: "@member:example.invalid".to_owned(),
                display_name: Some("Private member".to_owned()),
                avatar_url: Some("mxc://example.invalid/member-avatar".to_owned()),
                power_level: Some(50),
                role: MatrixRoomMemberRole::Moderator,
                role_options: vec![MatrixRoomMemberRoleOption {
                    power_level: 0,
                    role: MatrixRoomMemberRole::User,
                    requires_confirmation: false,
                }],
                user_trust: None,
            }],
        };

        let mapped = room_settings_snapshot_from_sdk(settings);

        assert!(mapped.permissions.can_edit_roles);
        assert_eq!(mapped.members[0].role_options[0].power_level, 0);
        assert!(mapped.permissions.can_invite);
        assert_eq!(
            mapped.share_link.as_deref(),
            Some("https://matrix.to/#/%23private%3Aexample.invalid")
        );
        let member = mapped.members.first().expect("member summary");
        assert_eq!(member.power_level, Some(50));
        assert_eq!(member.role, RoomMemberRole::Moderator);
        assert_eq!(
            member.membership,
            koushi_state::RoomMemberMembership::Invited
        );
        let debug = format!("{mapped:?}");
        assert!(!debug.contains("Private room"), "{debug}");
        assert!(!debug.contains("Private topic"), "{debug}");
        assert!(!debug.contains("@member:example.invalid"), "{debug}");
        assert!(!debug.contains("mxc://example.invalid"), "{debug}");
    }
}
