//! AI assistants on this computer that use the accounts here, through the local
//! bridge of `koushi-mcp-host`. Its broker decides everything; the UI shows its
//! state and passes the user's answers on.

use std::{future::Future, path::PathBuf, sync::Arc};

use futures_channel::{mpsc, oneshot};
use koushi_mcp_host::desktop::AssistantHost;
pub use koushi_mcp_host::{
    Need, StoreStatus,
    consent::{
        AnswerOutcome, AssistantAccount, AssistantView, BridgeStatus, LauncherStatus,
        LauncherUnavailable, McpAssistantsState, PendingApproval,
    },
    desktop::{extension::ExtensionOutcome, register::RegisterOutcome},
    registration::{Registration, RegistrationAction, RegistrationClient, SnippetKind},
};

use crate::accounts::Accounts;

pub struct Assistants {
    host: Arc<AssistantHost>,
    runtime: tokio::runtime::Handle,
}

impl Assistants {
    /// Lets assistants in for as long as the setting allows it. `data_dir` is
    /// the one of `accounts`.
    pub fn start(
        accounts: &Accounts,
        data_dir: PathBuf,
    ) -> (Self, mpsc::UnboundedReceiver<McpAssistantsState>) {
        let runtime = accounts.inner.runtime.clone();
        let executable = std::env::current_exe().ok();
        let host = AssistantHost::new(data_dir, executable.as_deref());
        let (tx, rx) = mpsc::unbounded();
        let mut states = host.broker.subscribe();
        runtime.spawn(async move {
            loop {
                let state = states.borrow_and_update().clone();
                if tx.unbounded_send(state).is_err() || states.changed().await.is_err() {
                    return;
                }
            }
        });
        let manager = Arc::clone(&accounts.inner.manager);
        runtime.spawn(Arc::clone(&host).follow_setting(manager));
        (Self { host, runtime }, rx)
    }

    /// The state now, with the saved permissions read again.
    pub fn refresh(&self) -> McpAssistantsState {
        self.host.broker.refresh()
    }

    fn run<R: Send + 'static>(
        &self,
        work: impl Future<Output = R> + Send + 'static,
    ) -> oneshot::Receiver<R> {
        let (done, result) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = done.send(work.await);
        });
        result
    }

    pub fn answer(&self, request: u64, allow: bool) -> oneshot::Receiver<AnswerOutcome> {
        let host = Arc::clone(&self.host);
        self.run(async move { host.broker.answer(request, allow).await })
    }

    /// A failure shows in the state's `store`.
    pub fn set_permission(
        &self,
        client: String,
        account: String,
        need: Need,
        allowed: bool,
    ) -> oneshot::Receiver<()> {
        let host = Arc::clone(&self.host);
        self.run(async move {
            let broker = &host.broker;
            let _ = broker
                .set_permission(&client, &account, need, allowed)
                .await;
        })
    }

    pub fn remove(&self, client: String) -> oneshot::Receiver<()> {
        let host = Arc::clone(&self.host);
        self.run(async move {
            let _ = host.broker.remove_client(&client).await;
        })
    }

    /// Has the assistant's own command register Koushi with it.
    pub fn register(&self, client: RegistrationClient) -> oneshot::Receiver<RegisterOutcome> {
        let host = Arc::clone(&self.host);
        self.run(async move { host.register(client).await })
    }

    pub fn create_extension(
        &self,
        version: &'static str,
        icon: &'static [u8],
    ) -> oneshot::Receiver<ExtensionOutcome> {
        let host = Arc::clone(&self.host);
        self.run(async move {
            let downloads = dirs::download_dir();
            host.create_extension(version, icon, downloads, open).await
        })
    }

    /// For the end of the process, before the accounts stop.
    pub fn stop(&self) {
        self.host.stop_now();
    }

    /// Asks as an assistant would, and tells whether it was allowed.
    #[cfg(feature = "local-qa")]
    pub fn ask(&self, client: &str, account: &str, need: Need) -> oneshot::Receiver<bool> {
        let host = Arc::clone(&self.host);
        let account = account.to_owned();
        let client = koushi_mcp_host::consent::ClientIdentity {
            name: client.to_owned(),
            version: "1.0".to_owned(),
        };
        self.run(async move {
            let asked = Default::default();
            let answer = host.broker.authorize(&client, &account, need, asked);
            answer.await.is_ok()
        })
    }
}

/// Whether the system had an application for it. Elsewhere than on a Mac the
/// user is told where the file is instead.
fn open(path: &str) -> bool {
    cfg!(target_os = "macos")
        && std::process::Command::new("/usr/bin/open")
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
}
