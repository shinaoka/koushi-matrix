//! Hands a tray click's XDG activation token to GDK (#2327).
//!
//! On Wayland a window may come to the front only with an activation token
//! for the input that asked for it. A tray click goes to the panel, not to
//! Koushi, so the token comes from the StatusNotifier host with the click.
//! GTK 3 focuses a window with the display's startup notification id when one
//! is set; without it GTK asks for a token for its own last input serial,
//! which KWin refuses, and the window stays behind.

use gtk::glib::{Type, object::ObjectType, prelude::ObjectExt, translate::from_glib};

/// Makes `token` the activation token of the next window focus. Must run on
/// the GTK main thread, before the window is shown or focused. Does nothing
/// outside Wayland.
pub(crate) fn set_startup_notification_id(token: &str) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    // SAFETY: only registers and returns the GType.
    let wayland_display: Type =
        unsafe { from_glib(gdk_wayland_sys::gdk_wayland_display_get_type()) };
    if !display.type_().is_a(wayland_display) {
        return;
    }
    let Ok(token) = std::ffi::CString::new(token) else {
        return;
    };
    // SAFETY: `display` is a GdkWaylandDisplay (checked above), and GDK
    // copies the string.
    unsafe {
        gdk_wayland_sys::gdk_wayland_display_set_startup_notification_id(
            display.as_ptr().cast(),
            token.as_ptr(),
        );
    }
}
