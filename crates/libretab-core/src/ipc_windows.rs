//! Windows named-pipe transport for the local daemon IPC.
//!
//! The envelope and message types live in [`crate::ipc`]; this module only
//! moves them over a same-user named pipe. The pipe's DACL admits SYSTEM,
//! Administrators and the logged-on user, so another user cannot impersonate
//! the daemon to the dashboard or inject requests into it (ADR-0008).
//!
//! Named pipes have no filesystem path, so [`IpcListener::bind`] accepts either
//! a full `\\.\pipe\Name` path or a bare name and prefixes the latter.

// FFI for pipe creation/connection, the DACL and the user SID lives here.
#![allow(unsafe_code)]

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, NAMED_PIPE_MODE, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HRESULT, PCWSTR, PWSTR};

use crate::ipc::{
    IpcError, IpcRequest, IpcResponse, read_ipc_request, read_ipc_response, write_ipc_request,
    write_ipc_response,
};

/// How long a client retries while every server instance is busy.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Wait quantum passed to `WaitNamedPipeW` while retrying.
const CONNECT_RETRY_MS: u32 = 200;
/// Instances created per listener. Two are enough: one connected and one
/// listening, while the daemon handles one request at a time.
const MAX_INSTANCES: u32 = 2;

/// Named-pipe IPC server held by `libretabd`.
pub struct IpcListener {
    path: PathBuf,
    /// UTF-16 `\\.\pipe\Name`.
    name: Vec<u16>,
    /// A created instance that is waiting for a client, kept as a raw handle
    /// value so the listener stays `Send` (Windows handles are process-wide).
    pending: Option<usize>,
}

impl IpcListener {
    /// Create the first instance of the daemon's named pipe.
    ///
    /// `path` is a pipe path such as `\\.\pipe\LibreTabDaemon`; a bare name is
    /// prefixed with `\\.\pipe\`.
    ///
    /// # Errors
    /// Returns [`IpcError::AlreadyRunning`] when another process already owns
    /// the pipe name, or [`IpcError::Io`] when the instance cannot be created.
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let path = path.as_ref().to_path_buf();
        let name = wide(&pipe_name(&path));
        let mut listener = Self {
            path,
            name,
            pending: None,
        };
        // `FILE_FLAG_FIRST_PIPE_INSTANCE` turns a name collision into
        // ERROR_ACCESS_DENIED, which distinguishes a running daemon from a
        // stale name.
        listener.pending = Some(listener.create_instance(true)?);
        Ok(listener)
    }

    /// A named pipe cannot be switched to non-blocking `accept`.
    ///
    /// The daemon only uses blocking accepts, so this exists for API parity
    /// with the Unix listener.
    ///
    /// # Errors
    /// Returns [`IpcError::UnsupportedPlatform`] when `nonblocking` is true.
    pub fn set_nonblocking(&self, nonblocking: bool) -> Result<(), IpcError> {
        if nonblocking {
            return Err(IpcError::UnsupportedPlatform);
        }
        Ok(())
    }

    /// Wait for one client, then prepare the next instance.
    ///
    /// # Errors
    /// Propagates pipe creation or connection I/O errors.
    pub fn accept(&mut self) -> Result<IpcConnection, IpcError> {
        let raw = match self.pending.take() {
            Some(raw) => raw,
            None => self.create_instance(false)?,
        };
        let handle = HANDLE(raw as *mut c_void);
        // SAFETY: `handle` is an unconnected instance created by this listener.
        match unsafe { ConnectNamedPipe(handle, None) } {
            Ok(()) => {}
            // The client connected between creation and this call.
            Err(err) if err.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0) => {}
            Err(err) => {
                // SAFETY: the instance is owned here and is not returned.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(IpcError::Io(std::io::Error::other(err)));
            }
        }

        // Create the next listening instance before the daemon spends time on
        // this client, so a second CLI/GUI can connect instead of failing with
        // ERROR_PIPE_BUSY. A failure here is retried on the next accept.
        if let Ok(next) = self.create_instance(false) {
            self.pending = Some(next);
        }

        // SAFETY: the connected handle is owned here and moves into the File,
        // which closes it once.
        let stream = unsafe { File::from_raw_handle(handle.0) };
        Ok(IpcConnection { stream })
    }

    /// Pipe path this listener is bound to.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn create_instance(&self, first: bool) -> Result<usize, IpcError> {
        let descriptor = security_descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // Local IPC only: refuse SMB clients even if they authenticate as this
        // user.
        let pipe_mode = NAMED_PIPE_MODE(
            PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0 | PIPE_REJECT_REMOTE_CLIENTS.0,
        );
        // SAFETY: `name` is a live NUL-terminated UTF-16 string and `attributes`
        // (including the descriptor it points at) outlives the call.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(self.name.as_ptr()),
                open_mode,
                pipe_mode,
                MAX_INSTANCES,
                0,
                0,
                0,
                Some(&attributes),
            )
        };
        // Capture the error before `LocalFree` runs: another call may overwrite
        // the thread's last-error value.
        let last_error = if handle.is_invalid() {
            // SAFETY: the preceding call failed, so this is its error code.
            Some(unsafe { windows::Win32::Foundation::GetLastError() })
        } else {
            None
        };
        // SAFETY: the descriptor came from the security-descriptor helper and
        // is no longer needed once the instance exists.
        unsafe {
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        if let Some(code) = last_error {
            if code == ERROR_ACCESS_DENIED {
                return Err(IpcError::AlreadyRunning(self.path.clone()));
            }
            return Err(IpcError::Io(std::io::Error::from_raw_os_error(
                code.0 as i32,
            )));
        }
        Ok(handle.0 as usize)
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        if let Some(raw) = self.pending.take() {
            // SAFETY: the instance is owned by this listener and is closed once.
            unsafe {
                let _ = CloseHandle(HANDLE(raw as *mut c_void));
            }
        }
    }
}

/// One connected IPC client on the server side.
pub struct IpcConnection {
    stream: File,
}

impl IpcConnection {
    /// Read one versioned [`IpcRequest`] from the client.
    ///
    /// # Errors
    /// Returns [`IpcError::Closed`], [`IpcError::VersionMismatch`], or codec/I/O errors.
    pub fn read_request(&mut self) -> Result<IpcRequest, IpcError> {
        read_ipc_request(&mut self.stream)
    }

    /// Send one versioned [`IpcResponse`] to the client.
    ///
    /// # Errors
    /// Returns codec or pipe write errors.
    pub fn write_response(&mut self, response: &IpcResponse) -> Result<(), IpcError> {
        write_ipc_response(&mut self.stream, response)
    }
}

/// Blocking IPC client used by `libretab` (CLI) and `libretab-gui`.
pub struct IpcClient {
    stream: File,
}

impl IpcClient {
    /// Connect to a running `libretabd` pipe.
    ///
    /// Retries for up to [`CONNECT_TIMEOUT`] while every server instance is
    /// busy, which is normal if another client is being served.
    ///
    /// # Errors
    /// Propagates pipe connection errors, including a missing daemon.
    pub fn connect(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let name = wide(&pipe_name(path.as_ref()));
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            // SAFETY: the name is a live NUL-terminated UTF-16 string and the
            // returned handle is owned here.
            match unsafe {
                CreateFileW(
                    PCWSTR(name.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            } {
                Ok(handle) => {
                    // SAFETY: `handle` is a connected pipe and ownership moves
                    // into the File, which closes it once.
                    let stream = unsafe { File::from_raw_handle(handle.0) };
                    return Ok(Self { stream });
                }
                Err(err) if err.code() == HRESULT::from_win32(ERROR_PIPE_BUSY.0) => {
                    if Instant::now() >= deadline {
                        return Err(IpcError::Io(std::io::Error::other(err)));
                    }
                    // SAFETY: the name is live and the time-out is bounded.
                    let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), CONNECT_RETRY_MS) };
                }
                Err(err) => {
                    let code = err.code();
                    if code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
                        || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
                    {
                        return Err(IpcError::Io(std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "the libretabd named pipe does not exist",
                        )));
                    }
                    return Err(IpcError::Io(std::io::Error::other(err)));
                }
            }
        }
    }

    /// Send `request` and wait for the matching [`IpcResponse`].
    ///
    /// # Errors
    /// Returns [`IpcError::VersionMismatch`], [`IpcError::Closed`], or codec/I/O errors.
    pub fn call(&mut self, request: &IpcRequest) -> Result<IpcResponse, IpcError> {
        write_ipc_request(&mut self.stream, request)?;
        read_ipc_response(&mut self.stream)
    }
}

/// Resolve a pipe path, prefixing a bare name with `\\.\pipe\`.
fn pipe_name(path: &Path) -> String {
    let raw = path.as_os_str().to_string_lossy().into_owned();
    if raw.starts_with(r"\\") {
        raw
    } else {
        format!(r"\\.\pipe\{raw}")
    }
}

fn security_descriptor() -> Result<PSECURITY_DESCRIPTOR, IpcError> {
    let sid = process_user_sid()?;
    let sid_text = sid_to_string(&sid)?;
    // SYSTEM and Administrators keep control; the logged-on user (the daemon's
    // CLI and dashboard) may connect. No other user can open the pipe.
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid_text})");
    let wide = wide(&sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `wide` is a live NUL-terminated string and the output pointer is
    // valid. A revision of 1 is SDDL_REVISION_1.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide.as_ptr()),
            1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|err| IpcError::Io(std::io::Error::other(err)))?;
    Ok(descriptor)
}

fn process_user_sid() -> Result<Vec<u8>, IpcError> {
    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentProcess` is a pseudo-handle and the token is owned here.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|err| IpcError::Io(std::io::Error::other(err)))?;

    let result = (|| {
        let mut size = 0_u32;
        // The first call sizes the buffer and is expected to fail with
        // ERROR_INSUFFICIENT_BUFFER; only the size matters.
        // SAFETY: a null buffer with length zero is the documented way to ask
        // for the required size.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut size) };
        if size == 0 {
            return Err(IpcError::Io(std::io::Error::other(
                "could not size the process token user information",
            )));
        }
        let mut buffer = vec![0_u8; size as usize];
        // SAFETY: `buffer` is `size` bytes and the returned structure fits.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                size,
                &mut size,
            )
        }
        .map_err(|err| IpcError::Io(std::io::Error::other(err)))?;
        // SAFETY: the buffer holds a TOKEN_USER whose SID points inside it.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        // SAFETY: `sid` points into `buffer` and is a valid SID.
        let length = unsafe { GetLengthSid(sid) } as usize;
        // SAFETY: the SID is `length` valid bytes inside the buffer.
        let bytes = unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), length) };
        Ok(bytes.to_vec())
    })();

    // SAFETY: the token is owned by this function and closed once.
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

fn sid_to_string(sid: &[u8]) -> Result<String, IpcError> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` holds a valid SID and the output pointer is valid.
    unsafe { ConvertSidToStringSidW(PSID(sid.as_ptr() as *mut c_void), &mut text) }
        .map_err(|err| IpcError::Io(std::io::Error::other(err)))?;
    // SAFETY: `ConvertSidToStringSidW` returned a NUL-terminated string.
    let result = unsafe { text.to_string() }
        .map_err(|_| IpcError::Io(std::io::Error::other("the user SID is not valid UTF-16")));
    // SAFETY: the string was allocated by the API with LocalAlloc.
    unsafe {
        LocalFree(Some(HLOCAL(text.0.cast())));
    }
    result
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
