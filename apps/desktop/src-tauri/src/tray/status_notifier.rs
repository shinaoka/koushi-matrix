//! Whether a StatusNotifierItem host can show Koushi's tray on Linux (#2327).
//!
//! The Linux tray uses the StatusNotifierItem D-Bus protocol (Tauri's
//! `linux-ksni` feature), and tray-icon spawns that service with
//! `assume_sni_available(true)`. Building the tray therefore succeeds even
//! when nothing can display it: GNOME without an AppIndicator extension, a bare
//! compositor, or the private bus of the Linux GUI QA lane. Hiding the only
//! window into such a tray would leave Koushi unreachable.
//!
//! The session's StatusNotifierWatcher is the authority. It owns
//! `org.kde.StatusNotifierWatcher` and reports through
//! `IsStatusNotifierHostRegistered` whether any host (a panel or an extension)
//! displays items. No watcher on the bus means no host.

use std::time::Duration;

use zbus::blocking::{Connection, Proxy, connection, proxy};
use zbus::proxy::CacheProperties;

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";
const HOST_REGISTERED_PROPERTY: &str = "IsStatusNotifierHostRegistered";

/// Upper bound on each D-Bus call. The close handler waits on this query, so a
/// hung bus or watcher must not freeze the window for long.
const QUERY_TIMEOUT: Duration = Duration::from_millis(500);

/// Asks the session bus whether a StatusNotifierItem host is registered.
///
/// Any failure (no session bus, no watcher, a timeout, a malformed reply)
/// answers `false`: an unconfirmed host must never enable close-to-hide.
pub(crate) fn session_host_registered() -> bool {
    connection::Builder::session()
        .map(|builder| builder.method_timeout(QUERY_TIMEOUT))
        .and_then(connection::Builder::build)
        .is_ok_and(|connection| host_registered(&connection))
}

/// Asks the watcher reachable through `connection` whether a host is
/// registered.
pub(crate) fn host_registered(connection: &Connection) -> bool {
    watcher_proxy(connection)
        .and_then(|watcher| watcher.get_property::<bool>(HOST_REGISTERED_PROPERTY))
        .unwrap_or(false)
}

fn watcher_proxy(connection: &Connection) -> zbus::Result<Proxy<'static>> {
    // Uncached: a cached proxy subscribes to change signals and waits for the
    // initial property fetch, which is wasted work for a single read.
    proxy::Builder::<Proxy<'static>>::new(connection)
        .destination(WATCHER_NAME)?
        .path(WATCHER_PATH)?
        .interface(WATCHER_INTERFACE)?
        .cache_properties(CacheProperties::No)
        .build()
}

#[cfg(test)]
#[path = "status_notifier_tests.rs"]
mod tests;
