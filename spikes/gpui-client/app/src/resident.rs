//! The app outlives its window, by the rules of the shipping client
//! (`docs/architecture/overview.md`, "Desktop Window Lifecycle And Tray").
//!
//! macOS hides the window and keeps it as it is; the Dock brings it back.
//! GPUI can hide a window nowhere else, so on Linux and Windows the window
//! goes and the tray makes a new one. Without a tray, or with the setting off,
//! closing the window there ends the app: nothing could bring it back.

use futures::{StreamExt as _, channel::mpsc};
use gpui_kit::*;

use crate::{
    Login,
    accounts::AccountTabs,
    layout,
    shell::{self, Shell},
    tray::Tray,
};

const MIN_SIZE: (f32, f32) = (640., 420.);

/// What the tray, or a second start of the app, asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Show,
    /// The browser returned from a sign-in, to a second start.
    Return(Address),
    Quit,
}

/// Signs an account in, so it is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Address(pub String);

impl std::fmt::Debug for Address {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Address(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Close {
    /// The window stays, out of sight.
    Hide,
    /// The window goes and the app stays.
    Leave,
    Quit,
}

fn on_close(hides: bool, tray: impl FnOnce() -> bool, close_to_tray: bool) -> Close {
    if hides {
        Close::Hide
    } else if close_to_tray && tray() {
        Close::Leave
    } else {
        Close::Quit
    }
}

struct Resident {
    tabs: Entity<AccountTabs>,
    /// For the first window only.
    login: Option<Login>,
    window: Option<AnyWindowHandle>,
    opening: bool,
    /// The window is about to go, and the app is to stay.
    staying: bool,
    bounds: Option<WindowBounds>,
    tray: Option<Tray>,
    _asks: Task<()>,
}

impl Global for Resident {}

/// A client that is closing must not take what it will not do any more: from
/// then on a second start is told so, waits for the end and starts by itself.
/// Called before anything else that is to happen at the end, which can take a
/// while.
#[cfg(windows)]
pub fn hear_nothing_when_closing(asks: mpsc::UnboundedSender<Ask>, cx: &App) {
    cx.on_app_quit(move |_| {
        asks.close_channel();
        async {}
    })
    .detach();
}

/// Opens the window and keeps the app running without it.
pub fn start(
    tabs: Entity<AccountTabs>,
    login: Option<Login>,
    asks: (mpsc::UnboundedSender<Ask>, mpsc::UnboundedReceiver<Ask>),
    cx: &mut App,
) {
    cx.set_quit_mode(QuitMode::Explicit);
    let (sender, mut asked) = asks;
    let pump = cx.spawn({
        let tabs = tabs.clone();
        async move |cx| {
            while let Some(ask) = asked.next().await {
                cx.update(|cx| answer(ask, &tabs, cx));
            }
        }
    });
    cx.set_global(Resident {
        tabs,
        login,
        window: None,
        opening: false,
        staying: false,
        bounds: None,
        tray: Tray::start(sender),
        _asks: pump,
    });
    cx.on_window_closed(|cx, _| {
        if !cx.windows().is_empty() {
            return;
        }
        let resident = cx.global_mut::<Resident>();
        resident.window = None;
        if !std::mem::take(&mut resident.staying) {
            cx.quit();
        }
    })
    .detach();
    show(cx);
}

/// Does what was asked for.
pub fn answer(ask: Ask, tabs: &Entity<AccountTabs>, cx: &mut App) {
    match ask {
        Ask::Show => show(cx),
        // Ignored unless a tab waits for exactly this answer.
        Ask::Return(Address(url)) => {
            tabs.read(cx).accounts().browser_return().open(&url);
        }
        Ask::Quit => cx.quit(),
    }
}

/// Brings the window to the front, or makes one.
pub fn show(cx: &mut App) {
    // The caller may be in the middle of an update of what the window shows,
    // or, as for the Dock, outside of any, where nothing deferred would run.
    cx.spawn(async move |cx| cx.update(show_now)).detach();
}

fn show_now(cx: &mut App) {
    let Some(resident) = cx.try_global::<Resident>() else {
        return;
    };
    let (window, opening) = (resident.window, resident.opening);
    cx.activate(true);
    let shown = window.is_some_and(|window| {
        window
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    });
    if !shown && !opening {
        open(cx);
    }
}

fn open(cx: &mut App) {
    let resident = cx.global_mut::<Resident>();
    resident.opening = true;
    resident.staying = false;
    let (tabs, login, bounds) = (
        resident.tabs.clone(),
        resident.login.take(),
        resident.bounds.take(),
    );
    let bounds = bounds.unwrap_or_else(|| {
        // A screen may be gone since the window was last seen.
        let saved = layout::saved(cx).window;
        match saved.map(|saved| layout::fit(saved, &layout::screens(cx), MIN_SIZE)) {
            Some(fitted) => fitted.bounds(),
            None => WindowBounds::Windowed(Bounds::centered(None, size(px(1200.), px(800.)), cx)),
        }
    });
    let opened = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
            ..shell::window_options()
        },
        cx,
        move |window, cx| {
            let shell = cx.new(|cx| Shell::new(tabs, login, window, cx));
            let weak = shell.downgrade();
            window.on_window_should_close(cx, move |window, cx| may_close(&weak, window, cx));
            shell
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let resident = cx.global_mut::<Resident>();
            resident.opening = false;
            match opened {
                Ok((window, shell)) => {
                    #[cfg(windows)]
                    let tabs = resident.tabs.clone();
                    resident.window = Some(window);
                    cx.set_global(Front(window, shell.downgrade()));
                    // The taskbar button is new; show what was already waiting.
                    #[cfg(windows)]
                    tabs.read(cx).refresh_badge();
                }
                // An app without a window or a way to one is of no use.
                Err(_) => cx.quit(),
            }
        });
    })
    .detach();
}

struct Front(AnyWindowHandle, WeakEntity<Shell>);
impl Global for Front {}

/// Closes the window as its close button does.
pub fn close(cx: &mut App) {
    cx.defer(|cx| {
        let Some((window, shell)) = cx.try_global::<Front>().map(|f| (f.0, f.1.clone())) else {
            return;
        };
        window
            .update(cx, |_, window, cx| {
                if may_close(&shell, window, cx) {
                    window.remove_window();
                }
            })
            .ok();
    });
}

/// Whether the window goes. When it does not, it is hidden.
fn may_close(shell: &WeakEntity<Shell>, window: &mut Window, cx: &mut App) -> bool {
    let close_to_tray = shell
        .read_with(cx, |shell, cx| shell.close_to_tray(cx))
        .unwrap_or(false);
    let hides = cfg!(target_os = "macos");
    // `KOUSHI_GPUI_LEAVE=1` shows on a Mac what Linux and Windows do.
    #[cfg(feature = "driver")]
    let hides = hides && std::env::var_os("KOUSHI_GPUI_LEAVE").is_none();
    let tray = || {
        #[cfg(feature = "driver")]
        if std::env::var_os("KOUSHI_GPUI_LEAVE").is_some() {
            return true;
        }
        let tray = cx.global::<Resident>().tray.as_ref();
        tray.is_some_and(Tray::reachable)
    };
    let close = on_close(hides, tray, close_to_tray);
    if close == Close::Hide {
        hide(window, cx);
        return false;
    }
    let bounds = window.window_bounds();
    let resident = cx.global_mut::<Resident>();
    resident.bounds = Some(bounds);
    resident.staying = close == Close::Leave;
    // No window is looked at any more, whatever was reported last.
    resident.tabs.clone().read(cx).accounts().set_focused(false);
    true
}

/// The language changed.
pub fn relabel(cx: &mut App) {
    if cx.has_global::<Resident>()
        && let Some(tray) = &mut cx.global_mut::<Resident>().tray
    {
        tray.relabel();
    }
}

/// Tells the user that something waits, without taking the keyboard: a hidden
/// window comes back, and the Dock icon jumps once.
pub fn call_attention(cx: &mut App) {
    let Some(resident) = cx.try_global::<Resident>() else {
        return;
    };
    let (window, opening) = (resident.window, resident.opening);
    if window.is_none() && !opening {
        // It may be asked for in the middle of an update of what it shows.
        cx.defer(open);
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
        if let Some(marker) = objc2::MainThreadMarker::new() {
            NSApplication::sharedApplication(marker)
                .requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
        }
        let Some(window) = window else { return };
        cx.spawn(async move |cx| {
            let native = window
                .update(cx, |_, window, _| native(window))
                .ok()
                .flatten();
            // It calls back into GPUI, which is not busy here.
            let Some(native) = native else { return };
            if native.isMiniaturized() {
                native.deminiaturize(None);
            } else if !native.isVisible() {
                native.orderFront(None);
            }
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
fn native(window: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    match HasWindowHandle::window_handle(window) {
        Ok(handle) => match handle.as_raw() {
            // SAFETY: GPUI hands out the view of a window that is open, on the
            // main thread, and the window is retained before this returns.
            RawWindowHandle::AppKit(handle) => {
                unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
            }
            _ => None,
        },
        Err(_) => None,
    }
}

#[cfg(target_os = "macos")]
fn hide(window: &mut Window, cx: &mut App) {
    let Some(native) = native(window) else { return };
    crate::player::pause_all(cx);
    // A hidden full-screen window would leave its empty space behind, and one
    // on its way out of it cannot be hidden.
    let left = window.is_fullscreen().then(|| left_fullscreen(&native));
    if left.is_some() {
        window.toggle_fullscreen();
    }
    // Later: hiding calls back into GPUI, which is busy with this event.
    cx.spawn(async move |cx| {
        if let Some((_observer, left)) = left {
            let limit = cx
                .background_executor()
                .timer(std::time::Duration::from_secs(5));
            futures::future::select(left, limit).await;
        }
        native.orderOut(None);
    })
    .detach();
}

/// Resolves once the window has left full screen, while the observer is held.
#[cfg(target_os = "macos")]
fn left_fullscreen(
    window: &objc2_app_kit::NSWindow,
) -> (Observer, futures::channel::oneshot::Receiver<()>) {
    use objc2_app_kit::NSWindowDidExitFullScreenNotification;
    use objc2_foundation::{NSNotification, NSNotificationCenter};

    let (tell, left) = futures::channel::oneshot::channel();
    let tell = std::cell::Cell::new(Some(tell));
    let told = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
        if let Some(tell) = tell.take() {
            let _ = tell.send(());
        }
    });
    // SAFETY: AppKit posts this on the main thread, where the block was made
    // and where it runs, as no queue is named.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSWindowDidExitFullScreenNotification),
            Some(window),
            None,
            &told,
        )
    };
    (Observer(observer), left)
}

#[cfg(target_os = "macos")]
struct Observer(
    objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
);

#[cfg(target_os = "macos")]
impl Drop for Observer {
    fn drop(&mut self) {
        let center = objc2_foundation::NSNotificationCenter::defaultCenter();
        // SAFETY: this is the observer that the centre returned.
        unsafe { center.removeObserver(self.0.as_ref()) };
    }
}

#[cfg(not(target_os = "macos"))]
fn hide(_: &mut Window, _: &mut App) {}

#[cfg(test)]
mod tests {
    use super::{Address, Ask, Close, on_close};

    #[test]
    fn the_browsers_answer_is_never_printed() {
        let ask = Ask::Return(Address("scheme:/callback?code=synthetic".to_owned()));
        assert_eq!(format!("{ask:?}"), "Return(Address(..))");
    }

    #[test]
    fn only_a_window_that_can_come_back_is_put_away() {
        // macOS has the Dock, whatever the setting for the tray says.
        for setting in [true, false] {
            let close = on_close(true, || panic!("macOS needs no tray"), setting);
            assert_eq!(close, Close::Hide);
        }
        assert_eq!(on_close(false, || true, true), Close::Leave);
        assert_eq!(on_close(false, || false, true), Close::Quit);
        assert_eq!(on_close(false, || true, false), Close::Quit);
    }
}
