use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use zbus::blocking::{Connection, connection};
use zbus::interface;

use super::{WATCHER_NAME, WATCHER_PATH, host_registered};

/// A private session bus, so the tests never see the developer's real watcher
/// and behave the same on CI.
struct PrivateBus {
    daemon: Child,
    address: String,
}

impl PrivateBus {
    fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is required for the StatusNotifier tests");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().expect("dbus-daemon stdout"))
            .read_line(&mut address)
            .expect("dbus-daemon prints its address");
        Self {
            daemon,
            address: address.trim().to_owned(),
        }
    }

    fn connect(&self) -> Connection {
        connection::Builder::address(self.address.as_str())
            .expect("valid bus address")
            .build()
            .expect("connect to the private bus")
    }

    /// Serves a watcher on its own connection, as a desktop shell would.
    fn serve_watcher(&self, host_registered: bool) -> Connection {
        connection::Builder::address(self.address.as_str())
            .expect("valid bus address")
            .serve_at(WATCHER_PATH, FakeWatcher { host_registered })
            .expect("serve the watcher object")
            .name(WATCHER_NAME)
            .expect("watcher name")
            .build()
            .expect("own the watcher name")
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

struct FakeWatcher {
    host_registered: bool,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl FakeWatcher {
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        self.host_registered
    }
}

#[test]
fn a_bus_without_a_watcher_has_no_host() {
    let bus = PrivateBus::start();

    assert!(!host_registered(&bus.connect()));
}

#[test]
fn a_watcher_without_a_registered_host_has_no_host() {
    let bus = PrivateBus::start();
    let _watcher = bus.serve_watcher(false);

    assert!(!host_registered(&bus.connect()));
}

#[test]
fn a_watcher_with_a_registered_host_has_a_host() {
    let bus = PrivateBus::start();
    let _watcher = bus.serve_watcher(true);

    assert!(host_registered(&bus.connect()));
}
