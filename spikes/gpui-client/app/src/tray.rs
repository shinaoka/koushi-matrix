//! The tray icon that brings back the window on Linux and Windows. It carries
//! two commands and no Matrix data. macOS has the Dock instead.

#[cfg(target_os = "linux")]
pub use linux::Tray;
#[cfg(target_os = "macos")]
pub use none::Tray;
#[cfg(windows)]
pub use windows::Tray;

#[cfg(not(target_os = "macos"))]
const ID: &str = "koushi-gpui-tray";
#[cfg(not(target_os = "macos"))]
const NAME: &str = "Koushi GPUI";

/// The icon as RGBA, with its width and height.
#[cfg(not(target_os = "macos"))]
fn icon() -> Option<(Vec<u8>, u32, u32)> {
    const PNG: &[u8] = include_bytes!("../../../../apps/desktop/src-tauri/icons/32x32.png");
    let icon = image::load_from_memory(PNG).ok()?.into_rgba8();
    let (width, height) = icon.dimensions();
    Some((icon.into_raw(), width, height))
}

#[cfg(target_os = "macos")]
mod none {
    use futures::channel::mpsc::UnboundedSender;

    pub enum Tray {}

    impl Tray {
        pub fn start(_: UnboundedSender<crate::resident::Ask>) -> Option<Self> {
            None
        }

        pub fn reachable(&self) -> bool {
            match *self {}
        }

        pub fn relabel(&mut self) {
            match *self {}
        }
    }
}

/// A StatusNotifierItem, as the shipping client serves it.
#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use futures::channel::mpsc::UnboundedSender;
    use ksni::{
        blocking::{Handle, TrayMethods as _},
        menu::{MenuItem, StandardItem},
    };

    use super::{ID, NAME};
    use crate::{i18n::t, resident::Ask};

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    /// The close button waits for the answer.
    const PATIENCE: Duration = Duration::from_millis(500);

    pub struct Tray(Handle<Item>);

    impl Tray {
        pub fn start(asks: UnboundedSender<Ask>) -> Option<Self> {
            Item {
                asks,
                labels: labels(),
            }
            .assume_sni_available(true)
            .spawn()
            .ok()
            .map(Self)
        }

        /// The item can be served without anything that shows it, and a panel
        /// can come and go, so the session is asked each time.
        pub fn reachable(&self) -> bool {
            zbus::blocking::connection::Builder::session()
                .map(|builder| builder.method_timeout(PATIENCE))
                .and_then(|builder| builder.build())
                .and_then(|session| {
                    zbus::blocking::proxy::Builder::<zbus::blocking::Proxy<'static>>::new(&session)
                        .destination(WATCHER)?
                        .path("/StatusNotifierWatcher")?
                        .interface(WATCHER)?
                        .cache_properties(zbus::proxy::CacheProperties::No)
                        .build()
                })
                .and_then(|watcher| watcher.get_property("IsStatusNotifierHostRegistered"))
                .unwrap_or(false)
        }

        pub fn relabel(&mut self) {
            let labels = labels();
            self.0.update(move |item| item.labels = labels);
        }
    }

    fn labels() -> [(String, Ask); 2] {
        [
            (t("menu.showKoushi").to_string(), Ask::Show),
            (t("menu.quit").to_string(), Ask::Quit),
        ]
    }

    struct Item {
        asks: UnboundedSender<Ask>,
        labels: [(String, Ask); 2],
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            ID.into()
        }

        fn title(&self) -> String {
            NAME.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            // ARGB in network byte order.
            super::icon()
                .map(|(rgba, width, height)| ksni::Icon {
                    width: width as i32,
                    height: height as i32,
                    data: rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
                        .collect(),
                })
                .into_iter()
                .collect()
        }

        fn activate(&mut self, _: i32, _: i32) {
            let _ = self.asks.unbounded_send(Ask::Show);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            self.labels
                .iter()
                .map(|(label, ask)| {
                    let ask = *ask;
                    StandardItem {
                        label: label.clone(),
                        activate: Box::new(move |item: &mut Self| {
                            let _ = item.asks.unbounded_send(ask);
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        }
    }
}

/// An icon in the notification area, through the crate Tauri uses for it.
#[cfg(windows)]
mod windows {
    use std::sync::Arc;

    use futures::channel::mpsc::UnboundedSender;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    use super::{ID, NAME};
    use crate::{i18n::t, resident::Ask};

    const SHOW: &str = "show";
    const QUIT: &str = "quit";

    pub struct Tray {
        _icon: TrayIcon,
        show: MenuItem,
        quit: MenuItem,
    }

    impl Tray {
        /// On the main thread, whose message loop is GPUI's.
        pub fn start(asks: UnboundedSender<Ask>) -> Option<Self> {
            let show = MenuItem::with_id(SHOW, t("menu.showKoushi"), true, None);
            let quit = MenuItem::with_id(QUIT, t("menu.quit"), true, None);
            let menu = Menu::with_items(&[&show, &quit]).ok()?;
            let (rgba, width, height) = super::icon()?;
            let icon = TrayIconBuilder::new()
                .with_id(ID)
                .with_tooltip(NAME)
                .with_icon(Icon::from_rgba(rgba, width, height).ok()?)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .ok()?;
            let clicks = asks.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = clicks.unbounded_send(Ask::Show);
                }
            }));
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let ask = match event.id.as_ref() {
                    SHOW => Ask::Show,
                    QUIT => Ask::Quit,
                    _ => return,
                };
                let _ = asks.unbounded_send(ask);
            })));
            Some(Self {
                _icon: icon,
                show,
                quit,
            })
        }

        pub fn reachable(&self) -> bool {
            true
        }

        pub fn relabel(&mut self) {
            self.show.set_text(t("menu.showKoushi"));
            self.quit.set_text(t("menu.quit"));
        }
    }
}
