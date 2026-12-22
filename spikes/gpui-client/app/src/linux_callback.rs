//! Linux desktop delivery to the default profile that started sign-in.
//! Only the bridge decides whether an address matches a pending attempt.
use std::collections::HashMap;

use koushi_gpui_bridge::sign_in::BrowserReturn;
use zbus::{
    blocking::{Connection, connection::Builder, fdo::DBusProxy},
    zvariant::OwnedValue,
};

const NAME: &str = "com.github.shinaoka.koushi-gpui";
const PATH: &str = "/com/github/shinaoka/koushi_gpui";
type PlatformData = HashMap<String, OwnedValue>;

struct Handler(BrowserReturn);

#[zbus::interface(name = "org.freedesktop.Application")]
impl Handler {
    fn open(&self, uris: Vec<String>, _platform_data: PlatformData) {
        for uri in uris {
            self.0.open(&uri);
        }
    }
}

pub fn listen(browser: BrowserReturn) -> zbus::Result<Connection> {
    Builder::session()?
        .name(NAME)?
        .serve_at(PATH, Handler(browser))?
        .build()
}

// Desktops without D-Bus activation use the desktop entry's Exec line.
// Never start another application or touch a profile in the forwarding process.
fn forward(uri: &str) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let owner = DBusProxy::new(&bus)?.get_name_owner(NAME.try_into()?)?;
    bus.call_method(
        Some(owner.as_str()),
        PATH,
        Some("org.freedesktop.Application"),
        "Open",
        &([uri].as_slice(), PlatformData::new()),
    )?;
    Ok(())
}

pub fn handle_launch() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--open-url")) {
        return;
    }
    if let Some(uri) = args.next()
        && args.next().is_none()
        && let Some(uri) = uri.to_str()
        && uri.starts_with(&format!("{NAME}:"))
        && forward(uri).is_ok()
    {
        std::process::exit(0);
    }
    super::fail("Could not deliver browser sign-in to the running client")
}
