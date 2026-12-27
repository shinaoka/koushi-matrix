//! Whose a process is. The names of a window, a mutex and a pipe are no secret,
//! so none says who made it: before this client tells anyone anything, or
//! believes what it is told, it looks at the process itself.
//!
//! A window is told something when its process belongs to the same user and its
//! program has the Tauri client's file name or this one's. That keeps out other
//! people's programs and those that only use the names. It does not keep out a
//! program of the same user that is made to look like Koushi.
//!
//! The browser's answer is believed only from a process of the same user that
//! runs the very file this one runs. A file name is not enough there.

use std::{
    ffi::c_void,
    ptr::null_mut,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
        LocalFree,
    },
    Security::{
        Authorization::ConvertSidToStringSidW, EqualSid, GetTokenInformation, PSID, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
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
pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: made from a handle that its maker was given to close, once.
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

    /// Points into this value.
    fn identifier(&self) -> PSID {
        // SAFETY: the buffer was filled in by the system with this structure.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn is(&self, other: &Self) -> bool {
        // SAFETY: both identifiers are valid, and live as long as their users.
        unsafe { EqualSid(self.identifier(), other.identifier()) != 0 }
    }
}

/// This user, as the system's text form of access rights names one.
pub fn user() -> Option<String> {
    // SAFETY: as in `koushi`.
    let user = User::of(unsafe { GetCurrentProcess() })?;
    let mut text = null_mut();
    // SAFETY: the identifier is valid, and `text` receives a text that ends with
    // a zero and is freed here, after it was copied.
    unsafe {
        if ConvertSidToStringSidW(user.identifier(), &mut text) == 0 {
            return None;
        }
        let length = (0..).take_while(|&unit| *text.add(unit) != 0).count();
        let copied = String::from_utf16(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        copied.ok()
    }
}

/// The path of the file that a process runs.
fn path(process: HANDLE) -> Option<Vec<u16>> {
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
    path.truncate(length as usize);
    Some(path)
}

/// Its name alone.
fn program(process: HANDLE) -> Option<String> {
    let path = String::from_utf16_lossy(&path(process)?);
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
/// is this user's. `None` also when that cannot be told, as of a process that
/// runs as administrator when this one does not.
fn of_this_user(process: u32) -> Option<Owned> {
    // SAFETY: no pointers; the handle is closed when dropped.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return None;
    }
    let handle = Owned(handle);
    // SAFETY: as in `koushi`.
    let own = User::of(unsafe { GetCurrentProcess() })?;
    User::of(handle.0)?.is(&own).then_some(handle)
}

/// Such a process when it runs one of these programs.
fn trusted(process: u32, programs: &[impl AsRef<str>]) -> Option<Owned> {
    let handle = of_this_user(process)?;
    is_one_of(&program(handle.0)?, programs).then_some(handle)
}

/// Such a process when it runs the same file as this one, by the path that the
/// system reports. The same file reached by another path does not count. Nor
/// does one that differs in upper and lower case: in some folders that is
/// another file.
pub fn same_program(process: u32) -> Option<Owned> {
    let handle = of_this_user(process)?;
    // SAFETY: as in `koushi`.
    let own = path(unsafe { GetCurrentProcess() })?;
    (path(handle.0)? == own).then_some(handle)
}

/// `None` when there is no such window any more.
fn owner(window: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: `process` is written, and a window that is gone makes this fail.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    (thread != 0).then_some(process)
}

/// A process that has a window.
pub struct Client {
    pub number: u32,
    /// So that the number stays its own.
    held: Owned,
}

impl Client {
    /// Whether its program has this file name.
    pub fn runs(&self, name: &str) -> bool {
        program(self.held.0).is_some_and(|program| is_one_of(&program, &[name]))
    }
}

/// The process behind the window, when it is a Koushi of this user.
pub fn behind(window: HWND) -> Option<Client> {
    let number = owner(window)?;
    let held = trusted(number, &koushi())?;
    // Asked again while the process is held: its number was not another one's.
    (owner(window) == Some(number)).then_some(Client { number, held })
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

/// Waits for such processes to end, and calls `meanwhile` again and again.
/// `false` when one still runs after that time, or it cannot be told.
pub fn gone(programs: &[impl AsRef<str>], patience: Duration, meanwhile: impl Fn()) -> bool {
    let start = Instant::now();
    while another_runs(programs) != Some(false) {
        if start.elapsed() >= patience {
            return false;
        }
        meanwhile();
        std::thread::sleep(PAUSE);
    }
    true
}
