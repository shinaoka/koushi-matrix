//! Updates of the application: one dialog that says where they stand, as in the
//! shipped client. It opens by itself for a version it has not offered yet.

use futures::{StreamExt as _, channel::mpsc::UnboundedReceiver};
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    state::{SettingsPatch, UpdatesSettings},
    updates::{
        DesktopUpdateFailureStage as Stage, DesktopUpdateState as State,
        DesktopUpdateUnsupportedReason as Reason, UpdateMsg, Updates,
    },
};

use crate::{
    i18n::{t, tf},
    settings::ui::{switch_card, update_settings},
    store::Store,
};

/// The key releases are signed with. Only the release build is given one.
pub const PUBLIC_KEY: Option<&str> = option_env!("KOUSHI_UPDATER_PUBLIC_KEY");

pub struct UpdateCenter {
    updates: Updates,
    state: State,
    _pump: Task<()>,
}

/// A version not offered before.
pub struct Offered;
impl EventEmitter<Offered> for UpdateCenter {}

struct Center(Entity<UpdateCenter>);
impl Global for Center {}

pub fn center(cx: &App) -> Option<Entity<UpdateCenter>> {
    cx.try_global::<Center>().map(|center| center.0.clone())
}

impl UpdateCenter {
    /// Makes the one of this process.
    pub fn start(
        updates: Updates,
        mut messages: UnboundedReceiver<UpdateMsg>,
        cx: &mut App,
    ) -> Entity<Self> {
        let center = cx.new(|cx: &mut Context<Self>| Self {
            state: updates.state(),
            updates,
            _pump: cx.spawn(async move |this, cx| {
                while let Some(message) = messages.next().await {
                    let told = this.update(cx, |this, cx| match message {
                        UpdateMsg::State(state) => this.show(state, cx),
                        UpdateMsg::Restart => cx.restart(),
                        #[cfg(target_os = "windows")]
                        UpdateMsg::Install => cx.quit(),
                    });
                    if told.is_err() {
                        return;
                    }
                }
            }),
        });
        cx.set_global(Center(center.clone()));
        center
    }

    fn show(&mut self, state: State, cx: &mut Context<Self>) {
        // Every check makes a new offer: closing the dialog is for today only.
        if matches!(state, State::Available { ignored: false, .. })
            && !matches!(self.state, State::Available { .. })
        {
            cx.emit(Offered);
        }
        self.state = state;
        cx.notify();
        #[cfg(feature = "updater-qa")]
        self.qa_advance(cx);
    }

    pub fn stop(&self) {
        self.updates.stop();
    }

    /// Windows: whether an update is waiting for the client to shut down.
    #[cfg(target_os = "windows")]
    pub fn has_pending_install(&self) -> bool {
        self.updates.has_pending_install()
    }

    /// Windows: starts the installer once the client has shut down.
    #[cfg(target_os = "windows")]
    pub fn finish_install(&self) -> bool {
        self.updates.finish_install()
    }
}

#[cfg(feature = "updater-qa")]
fn qa_log(line: &str) {
    let Some(path) = std::env::var_os("KOUSHI_UPDATER_QA_LOG") else {
        return;
    };
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "pid={} {line}", std::process::id());
    }
}

/// CI only: records which client started, before the first update check.
#[cfg(feature = "updater-qa")]
pub fn qa_log_start(version: &str) {
    let mode = std::env::var("KOUSHI_UPDATER_QA_MODE").unwrap_or_default();
    qa_log(&format!("start version={version} mode={mode}"));
}

#[cfg(feature = "updater-qa")]
impl UpdateCenter {
    /// CI only: drives the in-app update through check, download and install,
    /// or verifies that a wrong signature is refused. Never in user builds.
    fn qa_advance(&mut self, cx: &mut Context<Self>) {
        let Ok(mode) = std::env::var("KOUSHI_UPDATER_QA_MODE") else {
            return;
        };
        let state = self.state.clone();
        let json = serde_json::to_string(&state).unwrap_or_else(|_| "null".to_owned());
        qa_log(&format!("state={json}"));
        match (mode.as_str(), state) {
            (
                "update",
                State::Available {
                    generation,
                    notification_only: false,
                    ..
                },
            ) => {
                qa_log(&format!("action=download generation={generation}"));
                self.updates.download(generation);
            }
            ("update", State::Ready { version }) => {
                qa_log(&format!("action=install version={version}"));
                self.updates.install();
            }
            ("update", State::UpToDate { version }) => {
                qa_log(&format!("result=up_to_date version={version}"));
                cx.quit();
            }
            (
                "wrong-signature",
                State::Available {
                    generation,
                    notification_only: false,
                    ..
                },
            ) => {
                qa_log(&format!("action=download generation={generation}"));
                self.updates.download(generation);
            }
            (
                "wrong-signature",
                State::Failed {
                    stage: Stage::DownloadOrVerify,
                },
            ) => {
                qa_log("result=wrong_signature_refused");
                cx.quit();
            }
            ("wrong-signature", State::UpToDate { version }) => {
                qa_log(&format!("result=unexpected_up_to_date version={version}"));
                cx.quit();
            }
            (_, State::Failed { stage }) => {
                qa_log(&format!("result=failed stage={stage:?}"));
                cx.quit();
            }
            _ => {}
        }
    }
}

/// Opens the dialog and asks for a check, as the menu entry does.
pub fn check(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    if let Some(center) = center(cx) {
        center.read(cx).updates.check();
        open(store, window, cx);
    }
}

pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let Some(center) = center(cx) else { return };
    let view = cx.new(|cx| UpdatesView {
        _observe: [
            cx.observe(&center, |_, _, cx| cx.notify()),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ],
        center,
        store,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("settings.updateTitle"))
            .w(px(480.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct UpdatesView {
    center: Entity<UpdateCenter>,
    store: Entity<Store>,
    _observe: [Subscription; 2],
}

fn status(state: &State) -> SharedString {
    let with = |id, version: &str| tf(id, &[("version", version)]);
    match state {
        State::Unsupported {
            reason: Reason::PackageManaged,
        } => t("settings.updatePackageManaged"),
        State::Unsupported {
            reason: Reason::Build,
        } => t("settings.updateUnsupported"),
        State::Idle => t("settings.updateIdle"),
        State::UpToDate { version } => with("settings.updateUpToDate", version),
        State::Checking => t("settings.updateChecking"),
        State::Available {
            version,
            notification_only: true,
            ..
        } => with("settings.updateAvailableManual", version),
        State::Available { version, .. } => with("settings.updateAvailable", version),
        State::Downloading { version } => with("settings.updateDownloading", version),
        State::Ready { version } => with("settings.updateReady", version),
        State::Installing { version } => with("settings.updateInstalling", version),
        State::Failed {
            stage: Stage::Install,
        } => t("settings.updateInstallFailed"),
        State::Failed { .. } => t("settings.updateCheckFailed"),
    }
}

fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && !url.chars().any(char::is_whitespace)
}

fn release_page_url(release_url: Option<&str>) -> String {
    release_url
        .map(str::trim)
        .filter(|url| is_http_url(url))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/releases", crate::settings::HELP_REPOSITORY_URL))
}

impl UpdatesView {
    fn save(
        &self,
        change: impl Fn(&mut UpdatesSettings, bool) + 'static,
        cx: &App,
    ) -> impl Fn(bool, &mut Window, &mut App) + 'static {
        let store = self.store.clone();
        let current = store.read(cx).state().settings.values.updates;
        move |on, _, cx| {
            let mut updates = current;
            change(&mut updates, on);
            let patch = SettingsPatch {
                updates: Some(updates),
                ..Default::default()
            };
            update_settings(&store, cx, patch);
        }
    }

    fn button(
        &self,
        id: &'static str,
        label: &'static str,
        act: impl Fn(&Updates) + 'static,
    ) -> Button {
        let center = self.center.clone();
        Button::new(id)
            .label(t(label))
            .on_click(move |_, _, cx| act(&center.read(cx).updates))
    }
}

impl Render for UpdatesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.center.read(cx).state.clone();
        let settings = self.store.read(cx).state().settings.values.updates;
        let unsupported = matches!(state, State::Unsupported { .. });
        // The channel is settled once a version of it is being fetched.
        let fetching = matches!(
            state,
            State::Downloading { .. } | State::Ready { .. } | State::Installing { .. }
        );
        let buttons = match &state {
            State::Idle | State::UpToDate { .. } | State::Failed { .. } => {
                vec![self.button("update-check", "settings.updateCheck", Updates::check)]
            }
            State::Available {
                version,
                generation,
                notification_only,
                release_url,
                ignored,
                ..
            } => {
                let (version, generation) = (version.clone(), *generation);
                let primary = if *notification_only {
                    let url = release_page_url(release_url.as_deref());
                    Button::new("update-release-page")
                        .label(t("settings.updateReleasePage"))
                        .primary()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                } else {
                    self.button(
                        "update-download",
                        "settings.updateDownload",
                        move |updates| updates.download(generation),
                    )
                    .primary()
                };
                let mut buttons = vec![primary];
                if !ignored {
                    buttons.push(self.button(
                        "update-ignore",
                        "settings.updateIgnore",
                        move |updates| updates.ignore(&version),
                    ));
                }
                buttons
            }
            State::Ready { .. } => vec![
                self.button("update-restart", "settings.updateRestart", Updates::install)
                    .primary(),
            ],
            State::Checking => vec![
                self.button("update-check", "settings.updateCheck", |_| {})
                    .disabled(true),
            ],
            _ => Vec::new(),
        };
        let (ignored, check_failed) = match state {
            State::Available {
                ignored,
                check_failed,
                ..
            } => (ignored, check_failed),
            _ => (false, false),
        };
        let status_text = status(&state);
        v_flex()
            .w_full()
            .gap_3()
            .child(switch_card(
                "update-auto",
                None,
                t("settings.autoUpdate"),
                Some(t("settings.autoUpdateDescription")),
                settings.auto_check,
                unsupported,
                self.save(|updates, on| updates.auto_check = on, cx),
                cx,
            ))
            .child(switch_card(
                "update-prereleases",
                None,
                t("settings.includePrereleases"),
                Some(t("settings.includePrereleasesDescription")),
                settings.include_prereleases,
                unsupported || fetching,
                self.save(|updates, on| updates.include_prereleases = on, cx),
                cx,
            ))
            .when(check_failed, |this| {
                this.child(crate::ui::problem(t("settings.updateCheckFailed"), cx))
            })
            .child(
                div()
                    .text_sm()
                    .child(status_text.clone())
                    .test_text(status_text),
            )
            .when(ignored, |this| {
                this.child(crate::ui::muted(t("settings.updateIgnored"), cx))
            })
            .when(!buttons.is_empty(), |this| {
                this.child(h_flex().gap_2().flex_wrap().children(buttons))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn manual_update_texts_are_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("settings.updateAvailableManual");
        crate::i18n::assert_in_every_catalogue("settings.updateReleasePage");
    }

    #[core::prelude::v1::test]
    fn manual_update_status_and_release_page_url() {
        let manual = State::Available {
            version: "2.0.0".into(),
            generation: 1,
            notification_only: true,
            release_url: None,
            ignored: false,
            check_failed: false,
        };
        let downloadable = State::Available {
            version: "2.0.0".into(),
            generation: 1,
            notification_only: false,
            release_url: None,
            ignored: false,
            check_failed: false,
        };
        assert_eq!(
            status(&manual),
            tf("settings.updateAvailableManual", &[("version", "2.0.0")])
        );
        assert_eq!(
            status(&downloadable),
            tf("settings.updateAvailable", &[("version", "2.0.0")])
        );
        assert_ne!(status(&manual), status(&downloadable));

        let default_page = format!("{}/releases", crate::settings::HELP_REPOSITORY_URL);
        let tag_page = format!("{default_page}/tag/v2.0.0");
        assert_eq!(release_page_url(Some(&tag_page)), tag_page);
        assert_eq!(release_page_url(None), default_page);
        assert_eq!(release_page_url(Some("   ")), default_page);
        assert_eq!(release_page_url(Some("javascript:alert(1)")), default_page);
        assert_eq!(release_page_url(Some("https://")), default_page);
    }
}
