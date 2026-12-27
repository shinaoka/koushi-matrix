//! Whose a process is. The names of a window and a mutex are no secret, so
//! neither says who made it: before this client tells a window anything, or
//! believes a message, it looks at the process behind it.
//!
//! A process is trusted when it belongs to the same user and its program has
//! the Tauri client's file name or this one's. That keeps out other people's
//! programs and those that only use the names. It does not keep out a program
//! of the same user that is made to look like Koushi.

use std::{
    ffi::c_void,
    ptr::null_mut,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
    },
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

/// The Tauri client's program: `apps/desktop/src-tauri` names no other.
pub const TAURI: &str = "koushi-desktop.exe";
/// The longest path Windows knows, with its zero.
const LONGEST_PATH: usize = 1 << 15;
const PAUSE: Duration = Duration::from_millis(100);

/// Closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: made from a handle this module was given to close, once.
        unsafe { CloseHandle(self.0) };
    }
}

/// A `TOKEN_USER` and the identifier it points to, on the heap: the pointer
/// stays right when this value moves.
struct User(Vec<u64>);

impl User {
    /// `None` when the system does not say.
    fn of(process: HANDLE) -> Option<Self> {
        let mut token = null_mut();
        // SAFETY: the caller's handle is open, or stands for this process, and
        // `token` receives a handle that is closed below.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let token = Owned(token);
        // The structure with the longest identifier has 84 bytes.
        let mut user = vec![0u64; 16];
        let mut length = 0;
        // SAFETY: the buffer is as long as said, and aligned for the structure.
        let told = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                user.as_mut_ptr().cast::<c_void>(),
                size_of_val(user.as_slice()) as u32,
                &mut length,
            )
        };
        (told != 0).then_some(Self(user))
    }

    fn is(&self, other: &Self) -> bool {
        // SAFETY: both buffers were filled in by the system with this
        // structure, whose pointer is to a valid identifier in the same buffer.
        unsafe {
            let sid = |user: &Self| (*user.0.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            EqualSid(sid(self), sid(other)) != 0
        }
    }
}

/// The file name of a process's program.
fn program(process: HANDLE) -> Option<String> {
    let mut path = vec![0u16; LONGEST_PATH];
    let mut length = path.len() as u32;
    // SAFETY: the caller's handle is open, or stands for this process, and
    // `path` has the length that is said.
    let told = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length)
    };
    if told == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(path.get(..length as usize)?);
    path.rsplit('\\').next().map(str::to_owned)
}

/// The programs that may hold the mark: the Tauri client and this one.
fn koushi() -> Vec<String> {
    // SAFETY: takes nothing; the value stands for this process and is not to be
    // closed.
    let own = program(unsafe { GetCurrentProcess() });
    own.into_iter().chain([TAURI.to_owned()]).collect()
}

fn is_one_of(program: &str, programs: &[impl AsRef<str>]) -> bool {
    programs
        .iter()
        .any(|one| program.eq_ignore_ascii_case(one.as_ref()))
}

/// The process, held so that its number is not given to another one, when it
/// is this user's and runs one of these programs. `None` also when that cannot
/// be told, as of a process that runs as administrator when this one does not.
fn trusted(process: u32, programs: &[impl AsRef<str>]) -> Option<Owned> {
    // SAFETY: no pointers; the handle is closed when dropped.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return None;
    }
    let handle = Owned(handle);
    // SAFETY: as in `koushi`.
    let own = User::of(unsafe { GetCurrentProcess() })?;
    (User::of(handle.0)?.is(&own) && is_one_of(&program(handle.0)?, programs)).then_some(handle)
}

/// `None` when there is no such window any more.
fn owner(window: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: `process` is written, and a window that is gone makes this fail.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    (thread != 0).then_some(process)
}

/// Whether the window is of a Koushi of this user.
pub fn owns(window: HWND) -> bool {
    let Some(process) = owner(window) else {
        return false;
    };
    // Asked again while the process is held: its number was not another one's.
    trusted(process, &koushi()).is_some_and(|_held| owner(window) == Some(process))
}

/// Whether a message to this process may come from another Koushi of this user,
/// as far as Windows tells. It does not say who sent a message; the sender may
/// name a window of its own. The plugin names none. It waits for the answer,
/// though, so its process is there while this is asked: a message is false when
/// no other Koushi runs.
pub fn may_have_sent(window: HWND) -> bool {
    if window.is_null() {
        return another_runs(&koushi()) == Some(true);
    }
    owner(window) != Some(std::process::id()) && owns(window)
}

/// Whether this user runs another process of one of these programs, in any
/// login session. `None` when the processes cannot be listed. One whose user
/// cannot be told does not count: it is most likely another person's.
pub fn another_runs(programs: &[impl AsRef<str>]) -> Option<bool> {
    // SAFETY: no pointers; the handle is closed when dropped.
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if list == INVALID_HANDLE_VALUE {
        return None;
    }
    let list = Owned(list);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `list` is open, and `entry` says its own size.
    let mut more = unsafe { Process32FirstW(list.0, &mut entry) } != 0;
    while more {
        let name = entry.szExeFile.split(|unit| *unit == 0).next();
        let name = String::from_utf16_lossy(name.unwrap_or_default());
        if entry.th32ProcessID != std::process::id()
            && is_one_of(&name, programs)
            && trusted(entry.th32ProcessID, programs).is_some()
        {
            return Some(true);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(list.0, &mut entry) } != 0;
    }
    // SAFETY: takes nothing. Nothing was called since the list ended.
    (unsafe { GetLastError() } == ERROR_NO_MORE_FILES).then_some(false)
}

/// Waits for such processes to end. `false` when one still runs after that
/// time, or it cannot be told.
pub fn gone(programs: &[impl AsRef<str>], patience: Duration) -> bool {
    let start = Instant::now();
    while another_runs(programs) != Some(false) {
        if start.elapsed() >= patience {
            return false;
        }
        std::thread::sleep(PAUSE);
    }
    true
}
