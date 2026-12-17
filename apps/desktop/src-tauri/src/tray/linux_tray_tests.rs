//! The Linux tray turns gestures into commands and carries the activation
//! token the StatusNotifier host sent with a click (#2327); without it KWin
//! refuses to raise the window.
//!
//! ksni connects to the session bus named by `DBUS_SESSION_BUS_ADDRESS`, so the
//! D-Bus test reruns itself in a child process pointed at a private bus instead
//! of changing this process's environment.

use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ksni::Tray;
use ksni::blocking::TrayMethods;
use ksni::menu::MenuItem;
use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};

use super::{StatusNotifierTray, TrayCommand, ksni_icon};
use crate::desktop_menu::MenuLabels;
use crate::tray::test_bus::PrivateBus;

const CHILD_ENV: &str = "KOUSHI_LINUX_TRAY_CHILD";
const ITEM_PATH: &str = "/StatusNotifierItem";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const TOKEN: &str = "synthetic-activation-token";

fn tray(labels: &MenuLabels) -> (StatusNotifierTray, Receiver<TrayCommand>) {
    let (sender, commands) = channel();
    let tray = StatusNotifierTray::new(
        labels,
        None,
        Box::new(move |command| sender.send(command).expect("test receiver")),
    );
    (tray, commands)
}

fn menu_labels(tray: &StatusNotifierTray) -> Vec<String> {
    tray.menu()
        .into_iter()
        .map(|item| match item {
            MenuItem::Standard(item) => item.label,
            _ => panic!("the tray menu holds only standard items"),
        })
        .collect()
}

#[test]
fn the_menu_follows_the_resolved_catalog() {
    let (mut tray, _) = tray(&MenuLabels::default());
    assert_eq!(menu_labels(&tray), ["Show Koushi", "Quit Koushi"]);

    tray.labels = super::owned_labels(&MenuLabels::from([
        ("menu.showKoushi".to_owned(), "显示 Koushi".to_owned()),
        ("menu.quit".to_owned(), "退出 Koushi".to_owned()),
    ]));
    assert_eq!(menu_labels(&tray), ["显示 Koushi", "退出 Koushi"]);
}

#[test]
fn menu_items_dispatch_show_and_quit() {
    let (mut tray, commands) = tray(&MenuLabels::default());
    for item in tray.menu() {
        let MenuItem::Standard(item) = item else {
            panic!("the tray menu holds only standard items");
        };
        (item.activate)(&mut tray);
    }
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [
            TrayCommand::ShowMainWindow {
                activation_token: None
            },
            TrayCommand::Quit
        ]
    );
}

#[test]
fn the_icon_is_argb_in_network_byte_order() {
    let rgba = [0x10, 0x20, 0x30, 0x40, 0xa0, 0xb0, 0xc0, 0xd0];
    let icon = ksni_icon(&tauri::image::Image::new(&rgba, 2, 1));
    assert_eq!((icon.width, icon.height), (2, 1));
    assert_eq!(icon.data, [0x40, 0x10, 0x20, 0x30, 0xd0, 0xa0, 0xb0, 0xc0]);
}

#[test]
fn a_click_carries_the_hosts_activation_token() {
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
            &format!("{module}::a_click_carries_the_hosts_activation_token"),
            "--test-threads=1",
        ])
        .env(CHILD_ENV, "1")
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .status()
        .expect("rerun the test on the private bus");
    assert!(status.success(), "the private-bus run failed: {status}");
}

fn click_the_tray_on_the_session_bus() {
    let (tray, commands) = tray(&MenuLabels::default());
    let _running = tray
        .assume_sni_available(true)
        .spawn()
        .expect("serve the tray");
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
    assert_eq!(
        commands.recv_timeout(Duration::from_secs(5)),
        Ok(TrayCommand::ShowMainWindow {
            activation_token: Some(TOKEN.to_owned())
        })
    );

    // A click the host sent no token for carries none.
    let _: () = item.call("Activate", &(0_i32, 0_i32)).expect("left click");
    assert_eq!(
        commands.recv_timeout(Duration::from_secs(5)),
        Ok(TrayCommand::ShowMainWindow {
            activation_token: None
        })
    );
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
