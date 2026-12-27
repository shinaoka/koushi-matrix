//! On a session bus of their own, which the user's Koushi is not on.

use futures::channel::mpsc::unbounded;
use koushi_gpui_bridge::sign_in::REDIRECT_URI;
use zbus::blocking::connection;

use super::{
    platform::{bring, session},
    *,
};
use crate::resident::Address;

const PRIVATE: &str = "KOUSHI_TEST_PRIVATE_BUS";
const NAME: &str = "chat.koushi.desktop.SingleInstance";

fn answer_url() -> String {
    format!("{REDIRECT_URI}?code=synthetic&state=synthetic")
}

/// `false` in the process that ran the test on a bus of its own instead.
fn on_a_private_bus(test: &str) -> bool {
    if std::env::var_os(PRIVATE).is_some() {
        return true;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new("dbus-run-session")
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        // The last one is what the browser would start a client with. To the
        // harness it is the name of one more test, which there is not.
        .args(["--exact", &format!("{module}::{test}"), &answer_url()])
        .env(PRIVATE, "1")
        .status()
        .unwrap();
    assert!(status.success());
    false
}

#[test]
fn a_second_start_leaves_only_when_the_first_took_the_address() {
    if !on_a_private_bus("a_second_start_leaves_only_when_the_first_took_the_address") {
        return;
    }
    let (asks, mut asked) = unbounded();
    assert_eq!(claim(asks.clone()), Claim::Ours);
    assert_eq!(claim(asks.clone()), Claim::Running);
    let returned = Ask::Return(Address(answer_url()));
    assert_eq!(asked.try_recv().ok(), Some(returned));
    assert_eq!(asked.try_recv().ok(), Some(Ask::Show));

    // Without an address it is only shown.
    let start = || vec!["koushi-desktop".to_owned()];
    assert_eq!(bring(session(), start()), Claim::Running);
    assert_eq!(asked.try_recv().ok(), Some(Ask::Show));
    assert!(asked.try_recv().is_err());

    // It still has the name, but nobody hears what it is told.
    drop(asked);
    assert_eq!(claim(asks), Claim::Undelivered);
    assert_eq!(bring(session(), start()), Claim::Unknown);
}

/// Takes an address as the Tauri client does, and answers in any case:
/// `handle_cli_arguments` of `tauri-plugin-deep-link` 2.4.9.
struct Tauri(std::sync::mpsc::Sender<Option<String>>);

#[zbus::interface(name = "org.SingleInstance.DBus")]
impl Tauri {
    fn execute_callback(&self, arguments: Vec<String>, _folder: String) {
        let mut arguments = arguments.into_iter();
        arguments.next();
        let url = arguments.next();
        let alone = arguments.next().is_none();
        let _ = self.0.send(url.filter(|_| alone));
    }
}

/// `parse_args` takes an address among other arguments, the Tauri client does
/// not.
#[test]
fn the_tauri_client_gets_each_address_alone() {
    if !on_a_private_bus("the_tauri_client_gets_each_address_alone") {
        return;
    }
    let (took, taken) = std::sync::mpsc::channel();
    let _tauri = connection::Builder::session()
        .and_then(|builder| builder.name(NAME))
        .and_then(|builder| builder.serve_at("/chat/koushi/desktop/SingleInstance", Tauri(took)))
        .and_then(connection::Builder::build)
        .unwrap();
    let another = format!("{REDIRECT_URI}?code=another&state=another");
    let start = |arguments: &[&str]| {
        let program = ["koushi-desktop"].iter().chain(arguments);
        let arguments = program.map(|&argument| argument.to_owned()).collect();
        assert_eq!(bring(session(), arguments), Claim::Running);
        taken.try_iter().collect::<Vec<_>>()
    };
    let url = answer_url();
    let one = [Some(url.clone())];
    assert!(start(&[&url]) == one);
    assert!(start(&[&url, "--extra"]) == one);
    assert!(start(&["--data-dir", "folder", &url]) == one);
    assert!(start(&[&url, &another]) == [Some(url.clone()), Some(another.clone())]);
    // Without an address it hears of the start all the same, and is shown.
    assert!(start(&[]) == [None]);
    assert!(start(&["--extra", "--more"]) == [None]);

    // The test harness was started with more than the address, too.
    let (asks, _asked) = unbounded();
    assert_eq!(claim(asks), Claim::Running);
    assert!(taken.try_iter().collect::<Vec<_>>() == one);
}

/// Whoever has the name does not know the call, or never answers it.
#[test]
fn a_callback_that_fails_is_not_called_handed_over() {
    if !on_a_private_bus("a_callback_that_fails_is_not_called_handed_over") {
        return;
    }
    for answers in [true, false] {
        let other = connection::Builder::session()
            .and_then(|builder| builder.name(NAME))
            .and_then(connection::Builder::build)
            .unwrap();
        if answers {
            // From now on it says that there is no such object.
            other.object_server();
        }
        let (asks, mut asked) = unbounded();
        assert_eq!(claim(asks), Claim::Undelivered);
        assert!(asked.try_recv().is_err());
        other.close().unwrap();
    }
}

#[test]
fn a_session_bus_that_is_gone_is_not_called_handed_over() {
    let gone = || Err(zbus::Error::InterfaceNotFound);
    let program = "koushi-desktop".to_owned();
    assert_eq!(
        bring(gone(), vec![program.clone(), answer_url()]),
        Claim::Undelivered
    );
    assert_eq!(bring(gone(), vec![program]), Claim::Unknown);
}
