use zbus::blocking::Connection;
use zbus::interface;

use super::{WATCHER_NAME, WATCHER_PATH, host_registered};
use crate::tray::test_bus::PrivateBus;

/// Serves a watcher on its own connection, as a desktop shell would.
fn serve_watcher(bus: &PrivateBus, host_registered: bool) -> Connection {
    bus.connection_builder()
        .serve_at(WATCHER_PATH, FakeWatcher { host_registered })
        .expect("serve the watcher object")
        .name(WATCHER_NAME)
        .expect("watcher name")
        .build()
        .expect("own the watcher name")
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
    let _watcher = serve_watcher(&bus, false);

    assert!(!host_registered(&bus.connect()));
}

#[test]
fn a_watcher_with_a_registered_host_has_a_host() {
    let bus = PrivateBus::start();
    let _watcher = serve_watcher(&bus, true);

    assert!(host_registered(&bus.connect()));
}
