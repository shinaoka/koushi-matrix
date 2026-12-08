//! The vendored tray-icon must hand Koushi the activation token the
//! StatusNotifier host sent with a click (#2327). Without it KWin refuses to
//! raise the window from a tray click.
//!
//! ksni connects to the session bus named by `DBUS_SESSION_BUS_ADDRESS`, so the
//! test reruns itself in a child process pointed at a private bus instead of
//! changing this process's environment.

use std::process::Command;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};

use crate::tray::test_bus::PrivateBus;

const CHILD_ENV: &str = "KOUSHI_TRAY_ACTIVATION_TOKEN_CHILD";
const ITEM_PATH: &str = "/StatusNotifierItem";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const TOKEN: &str = "synthetic-activation-token";

#[test]
fn a_tray_click_hands_over_the_hosts_activation_token() {
    if std::env::var_os(CHILD_ENV).is_some() {
        click_the_tray_on_the_session_bus();
        return;
    }
    let bus = PrivateBus::start();
    let (_, module) = module_path!()
        .split_once("::")
        .expect("module path has a crate prefix");
    let status = Command::new(std::env::current_exe().expect("test binary path"))
        .args([
            "--exact",
            &format!("{module}::a_tray_click_hands_over_the_hosts_activation_token"),
            "--test-threads=1",
        ])
        .env(CHILD_ENV, "1")
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .status()
        .expect("rerun the test on the private bus");
    assert!(status.success(), "the private-bus run failed: {status}");
}

fn click_the_tray_on_the_session_bus() {
    let _tray = tray_icon::TrayIconBuilder::new()
        .with_tooltip("Koushi test")
        .build()
        .expect("build the StatusNotifierItem tray");
    let connection = Connection::session().expect("private session bus");
    let item = Proxy::new(
        &connection,
        wait_for_item_name(&connection),
        ITEM_PATH,
        ITEM_INTERFACE,
    )
    .expect("tray item proxy");

    // Plasma sends the token, then the click.
    let _: () = item
        .call("ProvideXdgActivationToken", &(TOKEN,))
        .expect("provide the token");
    let _: () = item.call("Activate", &(0_i32, 0_i32)).expect("left click");
    assert_eq!(tray_icon::take_activation_token().as_deref(), Some(TOKEN));
    assert_eq!(
        tray_icon::take_activation_token(),
        None,
        "a token raises one window only"
    );

    // A click the host sent no token for must not reuse an old one.
    let _: () = item
        .call("ProvideXdgActivationToken", &(TOKEN,))
        .expect("provide the token");
    let _: () = item
        .call("SecondaryActivate", &(0_i32, 0_i32))
        .expect("middle click");
    let _: () = item.call("Activate", &(0_i32, 0_i32)).expect("left click");
    assert_eq!(tray_icon::take_activation_token(), None);
}

/// The tray owns `org.kde.StatusNotifierItem-<pid>-<n>` once ksni is serving.
fn wait_for_item_name(connection: &Connection) -> String {
    let prefix = format!("{ITEM_INTERFACE}-{}-", std::process::id());
    let dbus = DBusProxy::new(connection).expect("bus daemon proxy");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let names = dbus.list_names().expect("list bus names");
        if let Some(name) = names.iter().find(|name| name.starts_with(&prefix)) {
            return name.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "the tray never took its bus name"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
