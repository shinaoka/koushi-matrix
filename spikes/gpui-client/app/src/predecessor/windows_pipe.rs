//! The way an address that the browser returned to takes from a second start to
//! the client that runs. A window message cannot be it: Windows does not say
//! who sent one, and whatever a message says about that its sender chose.
//!
//! At a pipe the system itself knows the process at each end. Each side asks it
//! before it says or believes anything, and goes on only when that process is
//! of the same user and runs the same program file as this one (`processes`).
//! The system also lets nobody but this user open the pipe.
//!
//! The name has the number of the process that listens, so that a second start
//! knows whose pipe it must be. Whoever takes that name first keeps the address
//! from arriving, but does not get it.

use windows_sys::Win32::{
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_MESSAGE, WaitNamedPipeW,
        },
        Threading::{CreateEventW, INFINITE},
    },
};
use windows_sys::core::BOOL;

use super::{
    processes::{self, Owned},
    *,
};
use crate::resident::Address;

/// More than a command line can hold, in UTF-8.
const LONGEST: u32 = 1 << 17;
/// For a caller that was let in. It has everything ready when it calls.
const CALLER: Duration = Duration::from_secs(1);

/// Runs something that may take a while, for this long at most. How many bytes
/// it moved, or the system's error.
///
/// # Safety
///
/// `start` starts one operation on `pipe`, which was opened for overlapped use,
/// with the structure it is given, and returns what the system returned. What
/// the operation reads or writes lives until this returns.
unsafe fn within(
    pipe: &Owned,
    milliseconds: u32,
    start: impl FnOnce(*mut OVERLAPPED) -> BOOL,
) -> Result<usize, u32> {
    // SAFETY: null means the usual access and no name. The error is read at
    // once.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        // SAFETY: takes nothing. Nothing was called since.
        return Err(unsafe { GetLastError() });
    }
    let event = Owned(event);
    let mut operation = OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    };
    let operation = &raw mut operation;
    let mut length = 0;
    // SAFETY: `operation` and the event live until the end of this function,
    // and the operation is over by then: the last call waits for that, also
    // after it was cancelled. Errors are read at once.
    unsafe {
        if start(operation) == 0 {
            let error = GetLastError();
            if error != ERROR_IO_PENDING {
                return Err(error);
            }
        }
        if GetOverlappedResultEx(pipe.0, operation, &mut length, milliseconds, 0) == 0 {
            // Without an effect when it is over already.
            CancelIoEx(pipe.0, operation);
            if GetOverlappedResult(pipe.0, operation, &mut length, 1) == 0 {
                return Err(GetLastError());
            }
        }
    }
    Ok(length as usize)
}

fn milliseconds(time: Duration) -> u32 {
    // The largest one means without an end, and none the pipe's own default.
    u32::try_from(time.as_millis()).map_or(INFINITE - 1, |time| time.clamp(1, INFINITE - 1))
}

/// One message. `None` also when it is longer than `buffer`.
fn read<'a>(pipe: &Owned, buffer: &'a mut [u8], patience: Duration) -> Option<&'a [u8]> {
    let (to, length) = (buffer.as_mut_ptr(), u32::try_from(buffer.len()).ok()?);
    // SAFETY: the pipe is open, and `buffer` is as long as said and borrowed
    // until after the call.
    let read = unsafe {
        within(pipe, milliseconds(patience), |operation| {
            ReadFile(pipe.0, to, length, null_mut(), operation)
        })
    };
    buffer.get(..read.ok()?)
}

fn write(pipe: &Owned, said: &[u8], patience: Duration) -> bool {
    let Ok(length) = u32::try_from(said.len()) else {
        return false;
    };
    // SAFETY: the pipe is open, and `said` is as long as said and borrowed until
    // after the call.
    let written = unsafe {
        within(pipe, milliseconds(patience), |operation| {
            WriteFile(pipe.0, said.as_ptr(), length, null_mut(), operation)
        })
    };
    written == Ok(said.len())
}

/// The end that listens.
pub struct Listener(Owned);

// SAFETY: a handle to a pipe belongs to the process, not to a thread.
unsafe impl Send for Listener {}

impl Listener {
    /// The pipe of the process with this number, which is this one except in a
    /// test. `None` when it cannot be made, or another process has its name.
    pub fn new(names: &Names, process: u32) -> Option<Self> {
        let user = processes::user()?;
        let access = Access::new(&format!("D:P(A;;GRGW;;;{user})")).ok()?;
        let name = names.pipe(process);
        // One end only, and the first: nobody else can listen under this name
        // while this process does.
        // SAFETY: the name ends with a zero, and the attributes live until
        // after the call, which copies them.
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                LONGEST,
                LONGEST,
                0,
                &access.attributes(),
            )
        };
        (pipe != INVALID_HANDLE_VALUE).then(|| Self(Owned(pipe)))
    }

    /// Until the process ends, or nobody wants to hear of it any more.
    pub fn listen(self, asks: UnboundedSender<Ask>) {
        let mut buffer = vec![0; LONGEST as usize];
        loop {
            if self.called() {
                if self.answer(&mut buffer, &asks).is_err() {
                    return;
                }
            } else {
                // It hung up again already, most likely.
                std::thread::sleep(PAUSE);
            }
            self.hang_up();
        }
    }

    /// Waits for a caller. `false` when there is none after all.
    fn called(&self) -> bool {
        // SAFETY: the pipe is open, and nothing is read or written.
        let called = unsafe {
            within(&self.0, INFINITE, |operation| {
                ConnectNamedPipe(self.0.0, operation)
            })
        };
        // Or it called before this one waited for it.
        matches!(called, Ok(_) | Err(ERROR_PIPE_CONNECTED))
    }

    /// On whoever is still there.
    fn hang_up(&self) {
        // SAFETY: the pipe is open.
        unsafe { DisconnectNamedPipe(self.0.0) };
    }

    /// What the next caller says, heard as by a foreign program: without a look
    /// at who calls. Empty when it hangs up without a word.
    #[cfg(test)]
    pub fn overhear(&self) -> Vec<u8> {
        let mut buffer = vec![0; LONGEST as usize];
        let said = if self.called() {
            read(&self.0, &mut buffer, Duration::from_secs(60)).map(<[u8]>::to_vec)
        } else {
            None
        };
        self.hang_up();
        said.unwrap_or_default()
    }

    /// Hears the caller out, if it is another start of this very program. An
    /// error when nobody wants to hear of it any more.
    fn answer(&self, buffer: &mut [u8], asks: &UnboundedSender<Ask>) -> Result<(), ()> {
        let mut caller = 0;
        // SAFETY: the pipe is open, and `caller` is written.
        if unsafe { GetNamedPipeClientProcessId(self.0.0, &mut caller) } == 0 {
            return Ok(());
        }
        // Before anything is read. Held, so that its number stays its own.
        let Some(_held) = processes::same_program(caller) else {
            return Ok(());
        };
        let Some(said) = read(&self.0, buffer, CALLER) else {
            return Ok(());
        };
        for url in answers::unpack(said) {
            asks.unbounded_send(Ask::Return(Address(url)))
                .map_err(|_| ())?;
        }
        if write(&self.0, &[1], CALLER) {
            // What it has not read yet is lost when this end hangs up first.
            // It says nothing more, so this ends when it hangs up.
            let _ = read(&self.0, &mut [0], CALLER);
        }
        Ok(())
    }
}

/// The end that calls.
pub struct Caller(Owned);

impl Caller {
    /// Whoever listens there. It may learn who this one is, but not act in its
    /// name.
    pub fn new(names: &Names, process: u32, patience: Duration) -> Option<Self> {
        let name = names.pipe(process);
        let start = Instant::now();
        loop {
            // SAFETY: the name ends with a zero, and the other pointers may be
            // null. The error is read at once.
            let (pipe, error) = unsafe {
                let pipe = CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                );
                (pipe, GetLastError())
            };
            if pipe != INVALID_HANDLE_VALUE {
                return Some(Self(Owned(pipe)));
            }
            let left = patience.saturating_sub(start.elapsed());
            if error != ERROR_PIPE_BUSY || left.is_zero() {
                return None;
            }
            // Another start is being heard.
            // SAFETY: the name ends with a zero.
            unsafe { WaitNamedPipeW(name.as_ptr(), milliseconds(left)) };
        }
    }

    /// Whether the process with this number listens, and is another one of this
    /// very program.
    fn reached(&self, process: u32) -> bool {
        let mut listener = 0;
        // SAFETY: the pipe is open, and `listener` is written.
        let told = unsafe { GetNamedPipeServerProcessId(self.0.0, &mut listener) };
        told != 0 && listener == process && processes::same_program(process).is_some()
    }

    /// Whether it was heard and believed.
    pub fn say(&self, answers: &[String], patience: Duration) -> bool {
        write(&self.0, &answers::pack(answers), patience)
            && read(&self.0, &mut [0], patience) == Some(&[1])
    }
}

/// Whether there is a pipe of the client with this number, whoever made it. It
/// is not called, so its owner does not notice. When that cannot be told, there
/// may be one.
pub fn is_there(names: &Names, process: u32) -> bool {
    let name = names.pipe(process);
    // SAFETY: the name ends with a zero. The error is read at once.
    unsafe { WaitNamedPipeW(name.as_ptr(), 1) != 0 || GetLastError() != ERROR_FILE_NOT_FOUND }
}

/// Gives the browser's answers to the client with this number. `false` when it
/// has no pipe, as the Tauri client, is another program, or did not say that it
/// has them.
pub fn deliver(names: &Names, process: u32, answers: &[String], patience: Duration) -> bool {
    let start = Instant::now();
    Caller::new(names, process, patience).is_some_and(|caller| {
        caller.reached(process) && caller.say(answers, patience.saturating_sub(start.elapsed()))
    })
}
