//! The mark on Windows, as `tauri-plugin-single-instance` 2.4 makes it: a
//! mutex that exists, and a window that takes a second start's arguments.
//!
//! The plugin leaves only when it finds both. When it finds the mutex without
//! the window it starts anyway, unmarked. So whenever this process has a handle
//! to the mutex, its window is there: made before, and gone after. A process
//! that made the mutex anew is then alone, because every Tauri client keeps its
//! handle until it leaves, also one that started unmarked.
//!
//! Both names belong to one login session. A Tauri client that the same person
//! runs in another session is looked for among the processes, once, at the
//! start. One that is started there later sees no mark and is not kept out.
//! Until that look is over the window takes nothing, and when one is found the
//! mark is given up again.
//!
//! The names are no secret. Nothing is told to a window before the process
//! behind it was looked at (`processes`). A message's arguments are believed
//! only when it names a window of another Koushi, which the plugin never does:
//! any other message shows this client and its arguments are dropped, also the
//! browser's answer from a Tauri client.

use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::mpsc,
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE,
            HWND, LPARAM, LRESULT, LocalFree, SetLastError, WPARAM,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        System::{
            DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
        },
        UI::WindowsAndMessaging::{
            ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
            DispatchMessageW, FindWindowExW, GetDesktopWindow, GetMessageW, HWND_MESSAGE,
            MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MSG, MSGFLT_ALLOW, MessageBoxW, PM_NOREMOVE,
            PeekMessageW, RegisterClassExW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE,
            WM_COPYDATA, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
    w,
};

use super::*;
use crate::resident::Address;

#[path = "windows_processes.rs"]
mod processes;

/// `identifier` in `apps/desktop/src-tauri/tauri.conf.json`.
const IDENTIFIER: &str = "chat.koushi.desktop";
/// `WMCOPYDATA_SINGLE_INSTANCE_DATA` of the plugin.
const ARGUMENTS: usize = 1542;
/// More than a command line can hold, in any encoding.
const LONGEST: usize = 1 << 20;
/// For another client that is starting or ending.
const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(50);
/// Windows of the right name that are looked at. There is one, unless another
/// program makes some.
const WINDOWS: usize = 64;

/// Who may use the mutex: its owner, administrators, the system, and whoever is
/// logged in here. Without the last, a Tauri client could not open the mutex of
/// a client that was started as administrator, and would start.
const ACCESS: *const u16 =
    w!("D:(A;;0x1F0001;;;OW)(A;;0x1F0001;;;BA)(A;;0x1F0001;;;SY)(A;;0x1F0001;;;IU)");

pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
    let elsewhere = Elsewhere {
        programs: vec![processes::TAURI.to_owned()],
        patience: PATIENCE,
    };
    claim_as(IDENTIFIER, PATIENCE, own_message(), asks, elsewhere)
}

/// Shows why this process does not start, and waits until that was read. It has
/// no other window, and one started from the desktop has no console to read.
pub fn show_refusal(title: &str, reason: &str) {
    let wide = |text: &str| format!("{text}\0").encode_utf16().collect::<Vec<u16>>();
    let (title, reason) = (wide(title), wide(reason));
    // SAFETY: both texts end with a zero and live until the call returns, and
    // null means that the message belongs to no window.
    unsafe {
        MessageBoxW(
            null_mut(),
            reason.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
}

pub fn hand_over() -> bool {
    find(&Names::of(IDENTIFIER)).is_some_and(|window| tell(window, &own_message(), PATIENCE))
}

/// What this process was started with.
pub(super) fn own_message() -> Vec<u8> {
    let folder = std::env::current_dir().unwrap_or_default();
    let arguments = std::env::args_os().map(|argument| argument.to_string_lossy().into_owned());
    message::write(&folder.to_string_lossy(), arguments)
}

pub(super) struct Names {
    pub(super) mutex: Vec<u16>,
    pub(super) class: Vec<u16>,
    pub(super) window: Vec<u16>,
}

impl Names {
    pub(super) fn of(identifier: &str) -> Self {
        let wide = |end: &str| format!("{identifier}-{end}\0").encode_utf16().collect();
        Self {
            mutex: wide("sim"),
            class: wide("sic"),
            window: wide("siw"),
        }
    }
}

/// The look for clients that the mark does not reach.
pub(super) struct Elsewhere {
    /// File names. None of them may run.
    pub(super) programs: Vec<String>,
    /// How long one that runs is waited for.
    pub(super) patience: Duration,
}

thread_local! {
    /// Of the thread that made the window, which is where it is called. There
    /// is none before this process is sure to stay.
    static ASKS: RefCell<Option<UnboundedSender<Ask>>> = const { RefCell::new(None) };
}

/// The window belongs to a thread of its own, so that a second start is
/// answered however busy the app is, and until the process ends.
pub(super) fn claim_as(
    identifier: &str,
    patience: Duration,
    said: Vec<u8>,
    asks: UnboundedSender<Ask>,
    elsewhere: Elsewhere,
) -> Claim {
    let names = Names::of(identifier);
    let (tell, told) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("koushi-predecessor".into())
        .spawn(move || {
            let mark = match take(&names, patience, &said) {
                Ok(mark) => mark,
                Err(claim) => {
                    let _ = tell.send(claim);
                    return;
                }
            };
            // The mark says that no Tauri client runs in this session. One that
            // is just ending, or that starts now and finds the mark, is gone
            // soon, if the window answers it.
            if !processes::gone(&elsewhere.programs, elsewhere.patience, answer_waiting) {
                // Before anyone hears of it: the refusal is shown for as long
                // as nobody reads it.
                mark.remove();
                let _ = tell.send(Claim::Elsewhere);
                return;
            }
            ASKS.set(Some(asks));
            let _ = tell.send(Claim::Ours);
            answer_forever()
        });
    if thread.is_err() {
        return Claim::Unknown;
    }
    told.recv().unwrap_or(Claim::Unknown)
}

/// The mark, or why this process does not have it.
fn take(names: &Names, patience: Duration, said: &[u8]) -> Result<Mark, Claim> {
    if !register(names) {
        return Err(Claim::Unknown);
    }
    let start = Instant::now();
    loop {
        let failure = match find(names) {
            Some(window) => {
                let left = patience.saturating_sub(start.elapsed());
                if tell(window, said, left) {
                    return Err(Claim::Running);
                }
                // It ended just now, or does not answer.
                None
            }
            // That none was found proves nothing; whether the mutex is there
            // decides.
            None => match place(names) {
                Placed::Ours(mark) => return Ok(mark),
                // A client is between making the one and the other, or between
                // removing them, or runs unmarked, or its window cannot be
                // trusted.
                Placed::Taken => None,
                // Tried again all the same: access to the mutex of a client
                // that runs as administrator is denied until that one ends.
                Placed::Failed(error) => Some(error),
            },
        };
        if start.elapsed() >= patience {
            return Err(failure.map_or(Claim::Unknown, Claim::Failed));
        }
        std::thread::sleep(PAUSE);
    }
}

pub(super) fn register(names: &Names) -> bool {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(answer),
        cbClsExtra: 0,
        cbWndExtra: 0,
        // SAFETY: null names this program, which is never unloaded.
        hInstance: unsafe { GetModuleHandleW(null()) },
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: names.class.as_ptr(),
        hIconSm: null_mut(),
    };
    // SAFETY: `class` is filled in, its name ends with a zero and is copied, and
    // `answer` has the signature of a window procedure. The error is read at
    // once. Classes are each process's own, so one that is there is this one.
    unsafe { RegisterClassExW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS }
}

/// Stays when this value is dropped: only `remove` takes it away before the
/// process ends.
#[derive(Debug)]
pub(super) struct Mark {
    mutex: HANDLE,
    window: HWND,
}

impl Mark {
    /// On the thread that made it. The mutex goes first, so that it is never
    /// there without the window.
    fn remove(self) {
        // SAFETY: both were made by `place`, on this thread, and are used no
        // more.
        unsafe {
            CloseHandle(self.mutex);
            DestroyWindow(self.window);
        }
    }
}

#[derive(Debug)]
pub(super) enum Placed {
    Ours(Mark),
    /// The mutex was there already.
    Taken,
    /// The window or the mutex cannot be made: the system's error.
    Failed(u32),
}

/// Makes the window and then the mutex, or leaves neither.
pub(super) fn place(names: &Names) -> Placed {
    // Found by its name although it is never shown. One for messages only
    // (`HWND_MESSAGE`) would not be.
    // SAFETY: the class is registered by this process, both names end with a
    // zero, and no other pointer is passed.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            names.class.as_ptr(),
            names.window.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if window.is_null() {
        // SAFETY: takes nothing. Nothing was called since.
        return Placed::Failed(unsafe { GetLastError() });
    }
    // From a client with fewer rights than this one. When this fails, that one
    // leaves all the same, but is not heard.
    // SAFETY: `window` was made above, by this thread, and null asks for no
    // report.
    unsafe { ChangeWindowMessageFilterEx(window, WM_COPYDATA, MSGFLT_ALLOW, null_mut()) };
    match make_mutex(names) {
        Ok(mutex) => Placed::Ours(Mark { mutex, window }),
        Err(placed) => {
            // SAFETY: as above; there is no handle to the mutex by now.
            unsafe { DestroyWindow(window) };
            placed
        }
    }
}

/// The mutex, when it was not there before.
fn make_mutex(names: &Names) -> Result<HANDLE, Placed> {
    let mut descriptor: *mut c_void = null_mut();
    // SAFETY: `ACCESS` ends with a zero, `descriptor` receives a pointer that is
    // freed below, and its length is not asked for.
    let described = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            ACCESS,
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    if described == 0 {
        // SAFETY: takes nothing. Nothing was called since.
        return Err(Placed::Failed(unsafe { GetLastError() }));
    }
    let access = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: `access` and its descriptor live until after the call, which
    // copies them, and the name ends with a zero. The error is read at once.
    let (mutex, error) = unsafe {
        SetLastError(0);
        let mutex = CreateMutexW(&access, 0, names.mutex.as_ptr());
        (mutex, GetLastError())
    };
    // SAFETY: allocated by the conversion above and used no more.
    unsafe { LocalFree(descriptor) };
    if mutex.is_null() {
        // Not the same as a mutex that is there: access to that one may be
        // denied, or the name is another kind of object's.
        return Err(Placed::Failed(error));
    }
    if error == ERROR_ALREADY_EXISTS {
        // Kept open it would outlive its owner, and count as a mark.
        // SAFETY: a handle of this function's own, used no more.
        unsafe { CloseHandle(mutex) };
        return Err(Placed::Taken);
    }
    Ok(mutex)
}

/// The window of a Koushi of this user. Windows of the same name that belong to
/// anyone else are passed over. `None` is no proof that no client runs: its
/// window may not be there yet, or may not be known to be its own.
pub(super) fn find(names: &Names) -> Option<HWND> {
    let mut window = null_mut();
    for _ in 0..WINDOWS {
        // SAFETY: both names end with a zero. A `window` that is gone by now
        // makes the call fail.
        window = unsafe {
            FindWindowExW(
                GetDesktopWindow(),
                window,
                names.class.as_ptr(),
                names.window.as_ptr(),
            )
        };
        if window.is_null() {
            return None;
        }
        if processes::owns(window) {
            return Some(window);
        }
    }
    None
}

/// A window that a message can name as its sender. Never shown, and found by
/// nobody who looks for the mark. Destroyed when dropped.
struct Sender(HWND);

impl Sender {
    /// Names no window when none can be made: the message then shows the other
    /// client all the same.
    fn new() -> Self {
        // SAFETY: a class every process has, both texts end with a zero, and
        // the other pointers may be null.
        Self(unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!(""),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: made by `new`, on this thread, which it cannot leave.
            unsafe { DestroyWindow(self.0) };
        }
    }
}

/// Whether the window took the message, as this one's and the plugin's do. It
/// names a window of this process, without which a native client would drop the
/// arguments.
pub(super) fn tell(window: HWND, said: &[u8], patience: Duration) -> bool {
    let Ok(length) = u32::try_from(said.len()) else {
        return false;
    };
    let data = COPYDATASTRUCT {
        dwData: ARGUMENTS,
        cbData: length,
        lpData: said.as_ptr().cast_mut().cast(),
    };
    let sender = Sender::new();
    let mut taken = 0;
    // SAFETY: `data` and the bytes it points to live until the call returns, and
    // the system copies them for the receiver, which may only read. A window
    // that is gone makes the call fail.
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            sender.0 as WPARAM,
            &raw const data as LPARAM,
            SMTO_ABORTIFHUNG,
            u32::try_from(patience.as_millis())
                .unwrap_or(u32::MAX)
                .max(1),
            &mut taken,
        )
    };
    sent != 0 && taken == 1
}

/// Answers those who wait for the window now. The plugin waits without an end.
fn answer_waiting() {
    let mut message = MSG::default();
    // SAFETY: `message` may be written, and null means every window of this
    // thread. What others sent is answered inside of the call; what was posted
    // stays for `answer_forever`.
    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
}

/// Messages to the window are answered inside of `GetMessageW`.
fn answer_forever() -> ! {
    let mut message = MSG::default();
    loop {
        // SAFETY: `message` is written before it is read, and null means every
        // window of this thread.
        unsafe {
            if GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }
}

/// The window's procedure.
unsafe extern "system" fn answer(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    match message {
        WM_COPYDATA => {
            // SAFETY: with this message the system passes a structure and bytes
            // that it copied for the receiver and keeps until this returns.
            let Some(returns) = (unsafe { received(second as *const COPYDATASTRUCT) }) else {
                return 1;
            };
            ASKS.with_borrow(|asks| {
                // This process may not stay, so the sender must not leave.
                let Some(asks) = asks else { return 0 };
                if processes::is_another(first as HWND) {
                    for url in returns {
                        let _ = asks.unbounded_send(Ask::Return(Address(url)));
                    }
                }
                let _ = asks.unbounded_send(Ask::Show);
                1
            })
        }
        // Whoever closes every window of this process must not take the mark
        // from it while it runs.
        WM_CLOSE => 0,
        // SAFETY: the arguments are the system's own, passed on unchanged.
        _ => unsafe { DefWindowProcW(window, message, first, second) },
    }
}

/// The browser's answers in a second start's arguments. `None` for a message
/// about something else.
///
/// # Safety
///
/// `data` is null or points to a structure whose `lpData` is null or points to
/// `cbData` bytes, all of it readable and unchanged during the call.
unsafe fn received(data: *const COPYDATASTRUCT) -> Option<Vec<String>> {
    // SAFETY: promised by the caller.
    let data = unsafe { data.as_ref() }?;
    if data.dwData != ARGUMENTS {
        return None;
    }
    let length = data.cbData as usize;
    if data.lpData.is_null() || length > LONGEST {
        return Some(Vec::new());
    }
    // SAFETY: not null, and as long as the caller promised.
    let said = unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), length) };
    Some(message::returns(said))
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
