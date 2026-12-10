//! Koushi's own StatusNotifierItem tray on Linux (#2327).
//!
//! On Wayland a window comes to the front only with the XDG activation token
//! the StatusNotifier host sends with the click. ksni hands that token to the
//! tray callback, but Tauri 2.13's tray drops it, so Koushi serves the Linux
//! tray itself and keeps Tauri's tray for macOS and Windows. Gestures become
//! [`TrayCommand`]s that run on the main thread, where the token reaches GDK
//! before the window is shown.

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};
use tauri::Manager;

use super::{TRAY_ID, TRAY_MENU_ID_QUIT, TRAY_MENU_ID_SHOW, TRAY_TOOLTIP, tray_menu_labels};
use crate::desktop_menu::MenuLabels;

/// What a tray gesture asks the app to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TrayCommand {
    /// Show and focus the main window, with the host's activation token for
    /// the gesture when it sent one.
    ShowMainWindow {
        activation_token: Option<String>,
    },
    Quit,
}

type Dispatch = Box<dyn Fn(TrayCommand) + Send>;

pub(crate) struct StatusNotifierTray {
    labels: [(&'static str, String); 2],
    icon: Vec<ksni::Icon>,
    dispatch: Dispatch,
}

/// The running tray, kept in Tauri state so the menu can be re-labelled.
struct LinuxTray(Handle<StatusNotifierTray>);

impl StatusNotifierTray {
    pub(crate) fn new(
        labels: &MenuLabels,
        icon: Option<&tauri::image::Image<'_>>,
        dispatch: Dispatch,
    ) -> Self {
        Self {
            labels: owned_labels(labels),
            icon: icon.map(ksni_icon).into_iter().collect(),
            dispatch,
        }
    }

    /// Called inside a ksni event: the token is only readable there.
    fn show_main_window(&self) {
        (self.dispatch)(TrayCommand::ShowMainWindow {
            activation_token: ksni::current_xdg_activation_token(),
        });
    }
}

impl ksni::Tray for StatusNotifierTray {
    fn id(&self) -> String {
        TRAY_ID.to_owned()
    }

    fn title(&self) -> String {
        TRAY_TOOLTIP.to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: TRAY_TOOLTIP.to_owned(),
            ..Default::default()
        }
    }

    /// The primary click shows the window; the host opens the menu on the
    /// secondary click itself.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.show_main_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.labels
            .iter()
            .filter_map(|(id, label)| {
                let activate: Box<dyn Fn(&mut Self) + Send> = match *id {
                    TRAY_MENU_ID_SHOW => Box::new(|tray: &mut Self| tray.show_main_window()),
                    TRAY_MENU_ID_QUIT => {
                        Box::new(|tray: &mut Self| (tray.dispatch)(TrayCommand::Quit))
                    }
                    _ => return None,
                };
                Some(
                    StandardItem {
                        label: label.clone(),
                        activate,
                        ..Default::default()
                    }
                    .into(),
                )
            })
            .collect()
    }
}

/// Serve the tray. It builds without a host to display it; the caller asks
/// the StatusNotifierWatcher for that.
pub(crate) fn spawn(app: &tauri::App) -> Result<(), ksni::Error> {
    let handle = app.handle().clone();
    let tray = StatusNotifierTray::new(
        // Built before the webview resolves the catalog locale; the localized
        // labels arrive through `apply_labels`.
        &MenuLabels::default(),
        app.default_window_icon(),
        Box::new(move |command| run_on_main_thread(&handle, command)),
    );
    let running = tray.assume_sni_available(true).spawn()?;
    app.manage(LinuxTray(running));
    Ok(())
}

fn run_on_main_thread(app: &tauri::AppHandle, command: TrayCommand) {
    let target = app.clone();
    let _ = app.run_on_main_thread(move || match command {
        TrayCommand::ShowMainWindow { activation_token } => {
            if let Some(token) = activation_token {
                super::wayland_activation::set_startup_notification_id(&token);
            }
            crate::ensure_main_window_visible_for_handle(&target);
        }
        // Quit routes through the ordinary exit request so the graceful
        // `AppCommand::Shutdown` barrier in `run()` owns shutdown exactly once.
        TrayCommand::Quit => crate::request_application_exit(&target),
    });
}

/// Re-label the menu. A process with no tray has nothing to re-label.
pub(crate) fn apply_labels<R: tauri::Runtime>(app: &tauri::AppHandle<R>, labels: &MenuLabels) {
    if let Some(tray) = app.try_state::<LinuxTray>() {
        let labels = owned_labels(labels);
        tray.0.update(move |tray| tray.labels = labels);
    }
}

fn owned_labels(labels: &MenuLabels) -> [(&'static str, String); 2] {
    tray_menu_labels(labels).map(|(id, label)| (id, label.to_owned()))
}

/// StatusNotifierItem pixmaps are ARGB32 in network byte order.
fn ksni_icon(image: &tauri::image::Image<'_>) -> ksni::Icon {
    ksni::Icon {
        width: i32::try_from(image.width()).unwrap_or(i32::MAX),
        height: i32::try_from(image.height()).unwrap_or(i32::MAX),
        data: image
            .rgba()
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
            .collect(),
    }
}

#[cfg(test)]
#[path = "linux_tray_tests.rs"]
mod tests;
