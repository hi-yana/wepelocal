//! Windows-local, current-account transport. One nonempty message is one frame.
//! Call from a worker outside impersonation. The caller owns root identity,
//! protocol validation, and the lifetime and operation budget of each session.

pub(crate) mod security;

#[cfg(test)]
mod tests;

use std::fmt::{self, Write as _};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, SetNamedPipeHandleState,
};
use windows_sys::Win32::System::Threading::CreateEventW;
use windows_sys::core::BOOL;

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_TIMEOUT: Duration = Duration::from_secs(5);
const READ_CAP: u32 = MAX_FRAME_BYTES as u32 + 1;
const RETRY_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidTimeout,
    TimedOut,
    EmptyFrame,
    FrameTooLarge,
    ShortWrite,
    PeerClosed,
    UnexpectedOwner,
    Closed,
    Windows { operation: &'static str, code: u32 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTimeout => write!(
                f,
                "pipe timeout must be positive and at most {MAX_TIMEOUT:?}"
            ),
            Self::TimedOut => f.write_str("pipe operation timed out"),
            Self::EmptyFrame => f.write_str("empty pipe frame"),
            Self::FrameTooLarge => write!(f, "pipe frame exceeds {MAX_FRAME_BYTES} bytes"),
            Self::ShortWrite => f.write_str("incomplete pipe frame write"),
            Self::PeerClosed => f.write_str("pipe peer disconnected"),
            Self::UnexpectedOwner => f.write_str("pipe owner is not the current account"),
            Self::Closed => f.write_str("pipe is no longer usable"),
            Self::Windows { operation, code } => write!(f, "{operation} failed (Win32 {code})"),
        }
    }
}

impl std::error::Error for Error {}

/// A local-only name derived from a trusted, stable per-root namespace.
/// Supply distinct values for distinct roots, including copies of the same root.
/// Do not take this value from an IPC request. It is not a credential.
pub struct PipeName(Vec<u16>);

impl PipeName {
    pub fn for_root(namespace: [u8; 32]) -> Self {
        let mut name = String::from(r"\\.\pipe\wepelocal-v1-");
        for byte in namespace {
            let _ = write!(name, "{byte:02x}");
        }
        Self(name.encode_utf16().chain([0]).collect())
    }
}

/// Keeps the first instance alive between sessions. Only one peer can connect at a time.
pub struct Listener(Option<OwnedHandle>);

impl Listener {
    pub fn bind(name: &PipeName) -> Result<Self, Error> {
        let descriptor = security::current_user_descriptor()?;
        let attrs = descriptor.attributes();
        // SAFETY: Name and security descriptor are valid for the call; the handle is not inherited.
        let raw = unsafe {
            CreateNamedPipeW(
                name.0.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                READ_CAP,
                READ_CAP,
                0,
                &attrs,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateNamedPipeW"));
        }
        // SAFETY: CreateNamedPipeW returned a new owned handle.
        Ok(Self(Some(unsafe { OwnedHandle::from_raw_handle(raw) })))
    }

    pub fn accept(&mut self, timeout: Duration) -> Result<Connection<'_>, Error> {
        let millis = timeout_ms(timeout)?;
        let raw = self.raw()?;
        // SAFETY: The listener is overlapped; the helper retains the operation state until completion.
        let result = unsafe {
            overlapped(raw, millis, "ConnectNamedPipe", true, |op| {
                ConnectNamedPipe(raw, op)
            })
        };
        if let Err(error) = result {
            // A client can win the race with cancellation. Do not carry it over to the next accept.
            self.disconnect();
            return Err(error);
        }
        Ok(Connection {
            endpoint: Endpoint::Server(self),
            failed: false,
        })
    }

    fn raw(&self) -> Result<HANDLE, Error> {
        self.0
            .as_ref()
            .map(AsRawHandle::as_raw_handle)
            .ok_or(Error::Closed)
    }

    fn disconnect(&mut self) {
        if let Ok(raw) = self.raw() {
            // SAFETY: The listener still owns the handle and no operation is pending.
            if unsafe { DisconnectNamedPipe(raw) } == 0 && win32_code() != ERROR_PIPE_NOT_CONNECTED
            {
                self.0 = None;
            }
        }
    }
}

enum Endpoint<'a> {
    Client(OwnedHandle),
    Server(&'a mut Listener),
}

/// A duplex connection. Drop after a transport I/O failure; it cannot be reused.
/// Before dropping a server connection after a write, wait for the peer to read
/// and close (or acknowledge). Disconnect discards unread messages. There is no
/// unbounded flush on drop.
pub struct Connection<'a> {
    endpoint: Endpoint<'a>,
    failed: bool,
}

impl Connection<'static> {
    pub fn connect(name: &PipeName, timeout: Duration) -> Result<Self, Error> {
        timeout_ms(timeout)?;
        let start = Instant::now();
        let user = security::CurrentUser::query()?;
        loop {
            // SAFETY: Name is NUL-terminated and always local. Anonymous SQOS prevents a
            // server from impersonating the client even before its ownership is checked.
            let raw = unsafe {
                CreateFileW(
                    name.0.as_ptr(),
                    security::CLIENT_ACCESS,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                    null_mut(),
                )
            };
            if raw != INVALID_HANDLE_VALUE {
                // SAFETY: CreateFileW returned a new owned handle.
                let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
                user.verify_owner(&handle)?;
                // SAFETY: The handle is live and the mode pointer is valid for the call.
                if unsafe { SetNamedPipeHandleState(raw, &PIPE_READMODE_MESSAGE, null(), null()) }
                    == 0
                {
                    return Err(last_error("SetNamedPipeHandleState"));
                }
                if start.elapsed() >= timeout {
                    return Err(Error::TimedOut);
                }
                return Ok(Self {
                    endpoint: Endpoint::Client(handle),
                    failed: false,
                });
            }
            match win32_code() {
                ERROR_PIPE_BUSY | ERROR_FILE_NOT_FOUND => {
                    let remaining = timeout.saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        return Err(Error::TimedOut);
                    }
                    thread::sleep(remaining.min(RETRY_INTERVAL));
                    if start.elapsed() >= timeout {
                        return Err(Error::TimedOut);
                    }
                }
                code => {
                    return Err(Error::Windows {
                        operation: "CreateFileW",
                        code,
                    });
                }
            }
        }
    }
}

impl Connection<'_> {
    pub fn read_frame(&mut self, timeout: Duration) -> Result<Vec<u8>, Error> {
        let raw = self.raw()?;
        let millis = timeout_ms(timeout)?;
        let mut frame = vec![0; READ_CAP as usize];
        // SAFETY: The handle is overlapped and the buffer lives until the helper retires the read.
        let result = unsafe {
            overlapped(raw, millis, "ReadFile", false, |op| {
                ReadFile(raw, frame.as_mut_ptr(), READ_CAP, null_mut(), op)
            })
        }
        .and_then(|count| {
            let count = count as usize;
            validate_size(count)?;
            frame.truncate(count);
            Ok(frame)
        });
        self.failed = result.is_err();
        result
    }

    pub fn write_frame(&mut self, frame: &[u8], timeout: Duration) -> Result<(), Error> {
        let raw = self.raw()?;
        let millis = timeout_ms(timeout)?;
        validate_size(frame.len())?;
        let size = frame.len() as u32;
        // SAFETY: The handle is overlapped and the slice lives until the helper retires the write.
        let result = unsafe {
            overlapped(raw, millis, "WriteFile", false, |op| {
                WriteFile(raw, frame.as_ptr(), size, null_mut(), op)
            })
        }
        .and_then(|count| {
            if count == size {
                Ok(())
            } else {
                Err(Error::ShortWrite)
            }
        });
        self.failed = result.is_err();
        result
    }

    fn raw(&self) -> Result<HANDLE, Error> {
        if self.failed {
            return Err(Error::Closed);
        }
        match &self.endpoint {
            Endpoint::Client(handle) => Ok(handle.as_raw_handle()),
            Endpoint::Server(listener) => listener.raw(),
        }
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        if let Endpoint::Server(listener) = &mut self.endpoint {
            listener.disconnect();
        }
    }
}

fn timeout_ms(timeout: Duration) -> Result<u32, Error> {
    if timeout.is_zero() || timeout > MAX_TIMEOUT {
        return Err(Error::InvalidTimeout);
    }
    Ok(timeout.as_nanos().div_ceil(1_000_000) as u32)
}

fn validate_size(size: usize) -> Result<(), Error> {
    match size {
        0 => Err(Error::EmptyFrame),
        1..=MAX_FRAME_BYTES => Ok(()),
        _ => Err(Error::FrameTooLarge),
    }
}

// The caller must start exactly one overlapped operation on `raw`, with any
// borrowed buffers kept alive across this function, including cancellation.
unsafe fn overlapped(
    raw: HANDLE,
    millis: u32,
    operation: &'static str,
    accepting: bool,
    start: impl FnOnce(*mut OVERLAPPED) -> BOOL,
) -> Result<u32, Error> {
    // SAFETY: An unnamed, non-inheritable, manual-reset event needs no external storage.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(last_error("CreateEventW"));
    }
    // SAFETY: CreateEventW returned a new owned handle.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut op = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let op = &raw mut op;
    if start(op) == 0 {
        match win32_code() {
            ERROR_PIPE_CONNECTED if accepting => return Ok(0),
            ERROR_IO_PENDING => (),
            code => return Err(io_error(operation, code)),
        }
    } else if accepting {
        return Ok(0);
    }

    let mut count = 0;
    // SAFETY: `op`, its event, and any I/O buffer remain live until completion.
    if unsafe { GetOverlappedResultEx(raw, op, &mut count, millis, 0) } != 0 {
        return Ok(count);
    }
    let code = win32_code();
    // SAFETY: Cancellation may race with completion. Drain the exact operation even
    // when CancelIoEx reports it no longer exists; the OS must release `op` and its buffer.
    unsafe {
        CancelIoEx(raw, op);
        GetOverlappedResult(raw, op, &mut count, 1);
    }
    Err(io_error(operation, code))
}

fn win32_code() -> u32 {
    // SAFETY: GetLastError reads the calling thread's error state.
    unsafe { GetLastError() }
}

fn last_error(operation: &'static str) -> Error {
    Error::Windows {
        operation,
        code: win32_code(),
    }
}

fn io_error(operation: &'static str, code: u32) -> Error {
    match code {
        WAIT_TIMEOUT => Error::TimedOut,
        ERROR_MORE_DATA => Error::FrameTooLarge,
        ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED => Error::PeerClosed,
        _ => Error::Windows { operation, code },
    }
}
