//! What an account switcher shows, and what happens when a tab's session turns
//! out to belong to another tab.
//!
//! Every desktop shell draws the same tabs and the same badge, so the status of
//! a tab, which counts it shows and the total over all accounts are decided
//! here and not in a shell.

use koushi_state::AppState;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountTabStatus {
    AddAccount,
    Restoring,
    Authenticating,
    NeedsVerification,
    Ready,
    SignedOut,
    LoggingOut,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountTabSummary {
    pub id: String,
    pub account_key: Option<String>,
    pub homeserver: Option<String>,
    pub display_name: Option<String>,
    pub device_id: Option<String>,
    pub device_display_name: Option<String>,
    /// The account's own avatar media resource, independent of whether a
    /// thumbnail has been fetched yet (#2059).
    pub avatar_mxc_uri: Option<String>,
    pub avatar_source_ref: Option<String>,
    pub status: AccountTabStatus,
    pub unread_count: u64,
    pub invite_count: u64,
    /// Whether the strip draws the unread and invite counts for this tab. An
    /// agent account (#2110) raises no badge or banner, so it draws neither: an
    /// invite is a count of the same owner-facing kind and the core already
    /// zeroes the badge that includes it. The counts themselves stay accurate
    /// and the invites remain in the account's own room list.
    pub shows_counts: bool,
    /// The strip hides this tab while it is not selected: an agent account that
    /// asked for it and is `Ready`. A tab that needs the owner (verification,
    /// error, restoring, signing in or out) stays visible with its signal.
    pub hidden: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountTabsSnapshot {
    pub selected_tab_id: String,
    pub tabs: Vec<AccountTabSummary>,
    pub badge_count: u64,
}

/// Why a tab could not keep the session that signed in on it. That login is
/// already retired, without revoking or deleting anything stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TabSessionConflict {
    /// The account has a tab already; the shell shows that one.
    SignedInElsewhere(AccountTabId),
    /// A signed-out account's tab was answered with another account.
    IdentityMismatch,
}

impl AccountRuntimeManager {
    /// The tabs as an account switcher draws them. Reads only the small
    /// per-account projection under each connection's snapshot borrow; the
    /// full account state is never cloned for unrelated tabs.
    pub fn tabs_snapshot(&self) -> AccountTabsSnapshot {
        let selected_tab_id = self.selected_tab_id().as_str().to_owned();
        let projections = self
            .tab_connections_without_events()
            .into_iter()
            .map(|(tab, connection)| {
                connection
                    .with_state_snapshot(|state| account_tab_projection_from_state(&tab, state))
            })
            .collect::<Vec<_>>();
        account_tabs_snapshot_from_projections(selected_tab_id, projections)
    }

    /// One tab's small summary projection, for the watcher to decide whether
    /// the account strip actually changed.
    pub fn tab_summary(&self, id: &AccountTabId) -> Option<AccountTabSummary> {
        let (tab, connection) = self
            .tab_connections_without_events()
            .into_iter()
            .find(|(tab, _)| tab.id == *id)?;
        Some(
            connection
                .with_state_snapshot(|state| account_tab_projection_from_state(&tab, state).0),
        )
    }

    /// Ties a tab to the account that signed in on it. Shells call this for
    /// every state of every tab; it does nothing once the tab is bound.
    /// `connection` must belong to the tab.
    pub async fn settle_tab_session(
        &self,
        id: &AccountTabId,
        connection: &mut CoreConnection,
        session: &SessionState,
    ) -> Option<TabSessionConflict> {
        let info = session.account_info()?;
        if self.is_session_binding_current(id, info) {
            return None;
        }
        let conflict = match self.bind_authenticated_session(id, info).await {
            Ok(BindAccountOutcome::Duplicate(existing)) => {
                TabSessionConflict::SignedInElsewhere(existing)
            }
            Ok(BindAccountOutcome::IdentityMismatch { .. }) => TabSessionConflict::IdentityMismatch,
            Ok(BindAccountOutcome::Bound(_)) | Err(_) => return None,
        };
        retire_rejected_login(connection).await.then_some(conflict)
    }
}

async fn retire_rejected_login(connection: &mut CoreConnection) -> bool {
    let request_id = connection.next_request_id();
    if connection
        .command(CoreCommand::Account(AccountCommand::ChangeHomeserver {
            request_id,
        }))
        .await
        .is_err()
    {
        return false;
    }
    executor::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if matches!(connection.snapshot().session, SessionState::SignedOut) {
                return true;
            }
            if connection.next_versioned_snapshot().await.is_none() {
                return false;
            }
        }
    })
    .await
    .unwrap_or(false)
}

pub(super) fn account_tab_projection_from_state(
    tab: &AccountTabDescriptor,
    state: &AppState,
) -> (AccountTabSummary, u64) {
    let status = match &state.session {
        SessionState::SignedOut => {
            if tab.account_key.is_none() {
                AccountTabStatus::AddAccount
            } else {
                AccountTabStatus::SignedOut
            }
        }
        SessionState::Restoring | SessionState::SwitchingAccount { .. } => {
            AccountTabStatus::Restoring
        }
        SessionState::Authenticating { .. } | SessionState::Provisional { .. } => {
            AccountTabStatus::Authenticating
        }
        SessionState::AwaitingVerification { .. }
        | SessionState::Verifying { .. }
        | SessionState::AwaitingBootstrapConfirmation { .. } => AccountTabStatus::NeedsVerification,
        SessionState::Ready(_) => AccountTabStatus::Ready,
        SessionState::LoggingOut => AccountTabStatus::LoggingOut,
        SessionState::Rejecting { .. }
        | SessionState::Locked(_)
        | SessionState::CapabilityBlocked { .. } => AccountTabStatus::Error,
    };
    let avatar_mxc_uri = state
        .profile
        .own
        .avatar
        .as_ref()
        .map(|avatar| avatar.mxc_uri.clone());
    let avatar_source_ref =
        state
            .profile
            .own
            .avatar
            .as_ref()
            .and_then(|avatar| match &avatar.thumbnail {
                koushi_state::AvatarThumbnailState::Ready { source_ref, .. } => {
                    Some(source_ref.clone())
                }
                _ => None,
            });
    let attention = koushi_state::account_attention_summary_for_state(state);
    let agent_role = state.agent_role();
    let device_id = state
        .session
        .account_info()
        .map(|info| info.device_id.clone());
    let device_display_name = state
        .current_session_status
        .device_display_name()
        .map(str::to_owned);
    (
        AccountTabSummary {
            id: tab.id.as_str().to_owned(),
            account_key: tab.account_key.as_ref().map(|key| key.0.clone()),
            homeserver: tab.homeserver.clone(),
            display_name: state.profile.own.display_name.clone(),
            device_id,
            device_display_name,
            avatar_mxc_uri,
            avatar_source_ref,
            status,
            unread_count: attention.unread_count,
            invite_count: attention.invite_count,
            shows_counts: agent_role.is_none(),
            hidden: status == AccountTabStatus::Ready
                && agent_role.is_some_and(|role| role.hide_tab),
        },
        state.native_attention.summary.badge_count,
    )
}

pub(super) fn account_tabs_snapshot_from_projections(
    selected_tab_id: String,
    projections: impl IntoIterator<Item = (AccountTabSummary, u64)>,
) -> AccountTabsSnapshot {
    let projections = projections.into_iter().collect::<Vec<_>>();
    let badge_count = aggregate_account_badge_count(projections.iter().map(|(_, badge)| *badge));
    AccountTabsSnapshot {
        selected_tab_id,
        tabs: projections
            .into_iter()
            .map(|(summary, _)| summary)
            .collect(),
        badge_count,
    }
}

#[cfg(test)]
pub(super) fn account_tabs_snapshot_from_states(
    selected_tab_id: String,
    tab_states: impl IntoIterator<Item = (AccountTabDescriptor, AppState)>,
) -> AccountTabsSnapshot {
    account_tabs_snapshot_from_projections(
        selected_tab_id,
        tab_states
            .into_iter()
            .map(|(tab, state)| account_tab_projection_from_state(&tab, &state)),
    )
}

pub(super) fn aggregate_account_badge_count(counts: impl IntoIterator<Item = u64>) -> u64 {
    counts.into_iter().fold(0, u64::saturating_add)
}
