use super::*;
use crate::BridgeAccount;

struct NoAccounts;
impl BridgeAccounts for NoAccounts {
    fn accounts(&self) -> Vec<BridgeAccount> {
        Vec::new()
    }
}

/// A host whose package holds a launcher.
fn host(folder: &Path) -> Arc<AssistantHost> {
    std::fs::write(folder.join("koushi-mcp"), b"synthetic launcher").unwrap();
    std::fs::write(folder.join("koushi-mcp.exe"), b"synthetic launcher").unwrap();
    AssistantHost::new(folder.join("data"), Some(&folder.join("app")))
}

fn status(host: &AssistantHost) -> BridgeStatus {
    host.broker.subscribe().borrow().bridge
}

// Socket paths are short on macOS, so not in the nested default folder.
fn folder() -> tempfile::TempDir {
    let base = if cfg!(unix) {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    tempfile::tempdir_in(base).unwrap()
}

#[tokio::test]
async fn the_switch_starts_and_stops_the_bridge() {
    let folder = folder();
    let host = host(folder.path());
    let endpoint = folder.path().join("data/mcp/endpoint.json");

    host.apply(Arc::new(NoAccounts), true).await;
    assert_eq!(status(&host), BridgeStatus::Running);
    assert!(endpoint.is_file());

    host.apply(Arc::new(NoAccounts), false).await;
    assert_eq!(status(&host), BridgeStatus::Disabled);
    assert!(!endpoint.exists());
}

#[tokio::test]
async fn nothing_starts_once_the_process_ends() {
    let folder = folder();
    let host = host(folder.path());
    host.apply(Arc::new(NoAccounts), true).await;
    host.stop_now();
    host.apply(Arc::new(NoAccounts), true).await;
    assert!(!folder.path().join("data/mcp/endpoint.json").exists());
}

#[tokio::test]
async fn a_package_without_a_launcher_registers_nothing() {
    let folder = folder();
    let host = AssistantHost::new(folder.path().join("data"), Some(&folder.path().join("app")));
    let outcome = host.register(RegistrationClient::ClaudeCode).await;
    assert!(outcome == RegisterOutcome::LauncherUnavailable);
}

#[cfg(not(target_os = "linux"))]
#[tokio::test]
async fn the_extension_goes_to_the_downloads_and_says_whether_it_opened() {
    let folder = folder();
    let host = host(folder.path());
    let downloads = folder.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let create = |downloads: PathBuf, opens| {
        let host = Arc::clone(&host);
        async move {
            host.create_extension("1.2.3", b"icon", Some(downloads), move |_| opens)
                .await
        }
    };
    let there = |folder: &Path| {
        folder
            .join(extension::FILE_NAME)
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(
        create(downloads.clone(), true).await,
        ExtensionOutcome::Opened {
            path: there(&downloads)
        }
    );
    // Without that folder it is kept with the data.
    assert_eq!(
        create(folder.path().join("missing"), false).await,
        ExtensionOutcome::Saved {
            path: there(&folder.path().join("data").join("mcp"))
        }
    );
}
