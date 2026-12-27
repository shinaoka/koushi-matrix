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
//! behind it was looked at (`processes`). Who sent a message cannot be told, so
//! one only shows this client, and what it carries is not read, also when a
//! Tauri client sent the browser's answer. Nor is a window sent that answer: a
//! second start of this client brings it through a pipe (`pipe`).

use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::mpsc,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HWND,
        LPARAM, LRESULT, LocalFree, SetLastError, WPARAM,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    System::{
        DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
    },
    UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, FindWindowExW, GWL_EXSTYLE, GetDesktopWindow, GetMessageW,
        GetWindowLongW, MSG, MSGFLT_ALLOW, PM_NOREMOVE, PeekMessageW, RegisterClassExW,
        SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE, WM_COPYDATA, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

use super::*;

#[path = "windows_pipe.rs"]
mod pipe;
#[path = "windows_processes.rs"]
mod processes;

/// `identifier` in `apps/desktop/src-tauri/tauri.conf.json`.
const IDENTIFIER: &str = "chat.koushi.desktop";
/// `WMCOPYDATA_SINGLE_INSTANCE_DATA` of the plugin.
const ARGUMENTS: usize = 1542;
/// What the plugin takes for a start without arguments:
/// `folder|program|argument|...`, ended by a zero.
const SHOW: &[u8] = b"|koushi\0";
/// What the plugin's window has and this client's never had. `place` must not
/// make one with these.
const PLUGIN_STYLE: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT;
/// For another client that is starting or ending.
const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(50);
/// Windows of the right name that are looked at. There is one, unless another
/// program makes some.
const WINDOWS: usize = 64;

/// Who may use the mutex: its owner, administrators, the system, and whoever is
/// logged in here. Without the last, a Tauri client could not open the mutex of
/// a client that was started as administrator, and would start.
const ACCESS: &str = "D:(A;;0x1F0001;;;OW)(A;;0x1F0001;;;BA)(A;;0x1F0001;;;SY)(A;;0x1F0001;;;IU)";

pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
    let elsewhere = Elsewhere {
        programs: vec![processes::TAURI.to_owned()],
        patience: PATIENCE,
    };
    claim_as(IDENTIFIER, PATIENCE, answers::own(), asks, elsewhere)
}

pub fn hand_over() -> Handed {
    let names = Names::of(IDENTIFIER);
    find(&names).map_or(Handed::Nobody, |window| {
        hand(&names, window, &answers::own(), PATIENCE)
    })
}

/// Has the client behind the window show itself, and gives it the browser's
/// answers if it is this very program. That it shows itself does not say that it
/// has them: only its word through the pipe does. The Tauri client, which cannot
/// give it, is only shown; a client that is not known to be that one, for
/// whatever reason, is one that did not get them.
fn hand(names: &Names, window: HWND, answers: &[String], patience: Duration) -> Handed {
    let begin = Instant::now();
    let Some(client) = processes::behind(window) else {
        return Handed::Nobody;
    };
    // Before it is told anything, as its window may be gone after that.
    let tauri = is_tauri(window, &client);
    if !tell(window, patience) {
        return Handed::Nobody;
    }
    if answers.is_empty() || tauri {
        return Handed::Over;
    }
    if processes::same_program(client.number).is_none() {
        // A native one in another folder, most likely. Not told them.
        return Handed::Undelivered;
    }
    let left = || patience.saturating_sub(begin.elapsed());
    if pipe::deliver(names, client.number, answers, left()) {
        Handed::Over
    } else if tell(window, left()) {
        Handed::Undelivered
    } else {
        // It has begun to close since it was asked first.
        Handed::Nobody
    }
}

/// Whether the window is one that the Tauri client's plugin made. Neither the
/// file's name, which a native client has, too, nor a pipe that is not there,
/// which a native client may have failed to make, says so.
fn is_tauri(window: HWND, client: &processes::Client) -> bool {
    // SAFETY: no pointers. A window that is gone has no style.
    let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) }.cast_unsigned();
    client.runs(processes::TAURI) && style & PLUGIN_STYLE == PLUGIN_STYLE
}

pub(super) struct Names {
    pub(super) mutex: Vec<u16>,
    pub(super) class: Vec<u16>,
    pub(super) window: Vec<u16>,
    pipe: String,
}

impl Names {
    pub(super) fn of(identifier: &str) -> Self {
        let wide = |end: &str| format!("{identifier}-{end}\0").encode_utf16().collect();
        Self {
            mutex: wide("sim"),
            class: wide("sic"),
            window: wide("siw"),
            pipe: format!(r"\\.\pipe\{identifier}-returns"),
        }
    }

    /// Of the client with this number. These names are shared by all sessions.
    fn pipe(&self, process: u32) -> Vec<u16> {
        format!("{}-{process}\0", self.pipe)
            .encode_utf16()
            .collect()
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
    answers: Vec<String>,
    asks: UnboundedSender<Ask>,
    elsewhere: Elsewhere,
) -> Claim {
    let names = Names::of(identifier);
    let (tell, told) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("koushi-predecessor".into())
        .spawn(move || {
            let mark = match take(&names, patience, &answers) {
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
            // Before the window takes anything: a second start that was answered
            // finds the pipe. Without one this client is only shown, and a second
            // start with an address says that it could not bring it.
            if let Some(pipe) = pipe::Listener::new(&names, std::process::id()) {
                let asks = asks.clone();
                let _ = std::thread::Builder::new()
                    .name("koushi-returns".into())
                    .spawn(move || pipe.listen(asks));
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
fn take(names: &Names, patience: Duration, answers: &[String]) -> Result<Mark, Claim> {
    if !register(names) {
        return Err(Claim::Unknown);
    }
    let begin = Instant::now();
    loop {
        let failure = match find(names) {
            Some(window) => {
                let left = patience.saturating_sub(begin.elapsed());
                match hand(names, window, answers, left) {
                    Handed::Over => return Err(Claim::Running),
                    Handed::Undelivered => return Err(Claim::Undelivered),
                    // It ended just now, or does not answer.
                    Handed::Nobody => None,
                }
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
        if begin.elapsed() >= patience {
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

/// Who may use an object, as the system wants it said. Freed when dropped.
struct Access(*mut c_void);

impl Access {
    /// From the system's text form of it, or the system's error.
    fn new(text: &str) -> Result<Self, u32> {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: `text` ends with a zero, `descriptor` receives a pointer that
        // is freed when dropped, and its length is not asked for. The error is
        // read at once.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(GetLastError());
            }
        }
        Ok(Self(descriptor))
    }

    /// Points into this value.
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion in `new`, and freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// The mutex, when it was not there before.
fn make_mutex(names: &Names) -> Result<HANDLE, Placed> {
    let access = Access::new(ACCESS).map_err(Placed::Failed)?;
    // SAFETY: `access` lives until after the call, which copies what it points
    // to, and the name ends with a zero. The error is read at once.
    let (mutex, error) = unsafe {
        SetLastError(0);
        let mutex = CreateMutexW(&access.attributes(), 0, names.mutex.as_ptr());
        (mutex, GetLastError())
    };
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
        if processes::behind(window).is_some() {
            return Some(window);
        }
    }
    None
}

/// Asks the client behind the window to show itself, and says nothing else.
/// Whether the window took the message, as this one's and the plugin's do.
fn tell(window: HWND, patience: Duration) -> bool {
    let data = COPYDATASTRUCT {
        dwData: ARGUMENTS,
        cbData: SHOW.len() as u32,
        lpData: SHOW.as_ptr().cast_mut().cast(),
    };
    let mut taken = 0;
    // SAFETY: `data` lives until the call returns, and so do the bytes it points
    // to. The system copies them for the receiver, which may only read. A window
    // that is gone makes the call fail.
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            0,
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
            // Anyone can send this and name any window as the sender, so it
            // means no more than that a client was started. What it carries is
            // not even looked at.
            // SAFETY: with this message the system passes null or a structure
            // that it copied for the receiver and keeps until this returns.
            let data = unsafe { (second as *const COPYDATASTRUCT).as_ref() };
            if data.is_none_or(|data| data.dwData != ARGUMENTS) {
                return 1;
            }
            ASKS.with_borrow(|asks| {
                // This process may not stay, or is closing
                // (`resident::hear_nothing_when_closing`), so the sender must
                // not leave.
                let taken = asks
                    .as_ref()
                    .is_some_and(|asks| asks.unbounded_send(Ask::Show).is_ok());
                LRESULT::from(taken)
            })
        }
        // Whoever closes every window of this process must not take the mark
        // from it while it runs.
        WM_CLOSE => 0,
        // SAFETY: the arguments are the system's own, passed on unchanged.
        _ => unsafe { DefWindowProcW(window, message, first, second) },
    }
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
