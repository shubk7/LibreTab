//! Named-pipe server and device ownership for `libretab-display-host`.
//!
//! The helper is the only elevated LibreTab process. It accepts one connection
//! at a time from the daemon, applies mode lists to the software device and
//! duplicates the frame ring's section/event handles into the daemon process
//! after checking that the target belongs to the same user and session.

// FFI for the device, token/SID checks and the named pipe lives here.
#![allow(unsafe_code)]

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::ErrorKind;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::process::ExitCode;

use libretab_display::windows_helper::{
    KIND_ATTACH, KIND_CLOSE, KIND_FRAME_INFO, KIND_HELLO, KIND_SET_MODES, Message, PIPE_NAME,
    STATUS_ERROR, STATUS_NO_RING, STATUS_OK, decode_modes, encode_frame_info, read_message,
    write_message,
};
use libretab_display::{DisplayError, FrameInfo, IddCxControl, IddCxDevice, open_ring_handles};
use libretab_proto::messages::DisplayMode;
use tracing::{info, warn};
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows::Win32::Security::{
    EqualSid, GetLengthSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, NAMED_PIPE_MODE, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::{HRESULT, PCWSTR, PWSTR};

/// The helper's long-lived state. The device and control handle survive a
/// daemon reconnect so a stream restart does not flicker the monitor.
#[derive(Default)]
struct Helper {
    device: Option<IddCxDevice>,
    control: Option<IddCxControl>,
}

impl Helper {
    fn set_modes(&mut self, modes: &[DisplayMode]) -> Result<(), DisplayError> {
        if self.device.is_none() {
            let device = IddCxDevice::create()?;
            info!(instance = ?device.instance_id(), "created the LibreTab display device");
            self.device = Some(device);
        }
        let Some(device) = self.device.as_ref() else {
            return Err(DisplayError::Backend(
                "the display device disappeared while applying modes".into(),
            ));
        };
        device.set_modes(modes)?;
        // The control handle is tied to the instance ID, so refresh it after a
        // mode update in case the device was re-enumerated.
        self.control = Some(device.control()?);
        Ok(())
    }

    fn frame_info(&self) -> Result<FrameInfo, DisplayError> {
        match &self.control {
            Some(control) => control.frame_info(),
            None => Ok(FrameInfo::default()),
        }
    }

    fn attach(&self, pid: u32) -> Result<Option<(HANDLE, HANDLE, FrameInfo)>, DisplayError> {
        let info = self.frame_info()?;
        if info.generation == 0 || info.width == 0 {
            return Ok(None);
        }
        // Check the target before opening the ring: a rejected request should
        // not touch the administrator-only objects.
        let target = TargetProcess::open(pid)?;
        let ring = open_ring_handles(info)?;
        let section = target.duplicate(ring.section)?;
        let event = match target.duplicate(ring.event) {
            Ok(event) => event,
            Err(err) => {
                // SAFETY: `section` was duplicated into the target and is
                // owned by this function until it is handed to the client.
                unsafe {
                    let _ = CloseHandle(section);
                }
                return Err(err);
            }
        };
        Ok(Some((section, event, info)))
    }

    fn close(&mut self) {
        // Dropping the device removes the monitor; the control handle must go
        // first so the driver can tear the interface down cleanly.
        self.control = None;
        self.device = None;
        info!("closed the LibreTab display device");
    }
}

/// A process whose token and session have been checked against the helper.
struct TargetProcess {
    handle: HANDLE,
}

impl TargetProcess {
    fn open(pid: u32) -> Result<Self, DisplayError> {
        if pid == 0 {
            return Err(DisplayError::Backend(
                "the display helper rejected a zero process id".into(),
            ));
        }
        // SAFETY: the PID is caller-supplied and the returned handle is owned
        // by `TargetProcess` until drop.
        let handle = unsafe {
            OpenProcess(
                PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        }
        .map_err(|err| backend_error("could not open the target process", &err))?;
        let target = Self { handle };

        let current_sid = process_user_sid(unsafe { GetCurrentProcess() })?;
        let target_sid = process_user_sid(target.handle)?;
        // SAFETY: both slices hold valid SIDs from `GetTokenInformation`, and
        // they outlive the comparison.
        let same_user = unsafe {
            EqualSid(
                PSID(current_sid.as_ptr() as *mut c_void),
                PSID(target_sid.as_ptr() as *mut c_void),
            )
        }
        .is_ok();
        if !same_user {
            return Err(DisplayError::Backend(
                "the display helper only hands frames to the same user".into(),
            ));
        }

        let current_session = session_of(unsafe { GetCurrentProcessId() })?;
        let target_session = session_of(pid)?;
        if current_session != target_session {
            return Err(DisplayError::Backend(format!(
                "the display helper only hands frames to its own session ({current_session}, not {target_session})"
            )));
        }
        Ok(target)
    }

    fn duplicate(&self, source: HANDLE) -> Result<HANDLE, DisplayError> {
        let mut duplicated = HANDLE::default();
        // SAFETY: `source` belongs to this process and `self.handle` grants
        // PROCESS_DUP_HANDLE; the output pointer is valid.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source,
                self.handle,
                &mut duplicated,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(|err| backend_error("could not duplicate a frame handle", &err))?;
        Ok(duplicated)
    }
}

impl Drop for TargetProcess {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed once.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn run() -> ExitCode {
    init_tracing();
    let initial_modes = match parse_args() {
        Ok(modes) => modes,
        Err(message) => {
            eprintln!("libretab-display-host: {message}");
            return ExitCode::FAILURE;
        }
    };
    match serve_forever(initial_modes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("display helper stopped: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Parse `--modes LIST`, returning the initial mode list when present.
fn parse_args() -> Result<Option<Vec<DisplayMode>>, String> {
    let mut modes = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--modes" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--modes needs a comma-separated list".to_string())?;
                modes = Some(parse_modes(&value)?);
            }
            "--help" | "-h" => {
                println!(
                    "Usage: libretab-display-host [--modes WxH[@HZ],...]\n\
                     --modes pre-creates the monitor so the console session can animate it."
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(modes)
}

fn parse_modes(value: &str) -> Result<Vec<DisplayMode>, String> {
    if value.is_empty() {
        return Err("--modes cannot be empty".into());
    }
    value.split(',').map(parse_mode).collect()
}

fn parse_mode(value: &str) -> Result<DisplayMode, String> {
    let (size, refresh) = match value.split_once('@') {
        Some((size, refresh)) => (size, refresh),
        None => (value, "60"),
    };
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| format!("invalid mode {value:?}: expected WIDTHxHEIGHT[@HZ]"))?;
    let refresh_mhz = parse_refresh(refresh)?;
    let mode = DisplayMode {
        width: width
            .parse()
            .map_err(|_| format!("invalid width in {value:?}"))?,
        height: height
            .parse()
            .map_err(|_| format!("invalid height in {value:?}"))?,
        refresh_mhz,
    };
    mode.validate()
        .map_err(|err| format!("invalid mode {value:?}: {err}"))?;
    Ok(mode)
}

fn parse_refresh(value: &str) -> Result<u32, String> {
    let (whole, fraction) = match value.split_once('.') {
        Some(parts) => parts,
        None => (value, ""),
    };
    if fraction.len() > 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid refresh rate {value:?}: use at most three decimals"
        ));
    }
    let whole = whole
        .parse::<u32>()
        .map_err(|_| format!("invalid refresh rate {value:?}"))?;
    let fractional_mhz = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<u32>()
            .map_err(|_| format!("invalid refresh rate {value:?}"))?
            * 10_u32.pow(3 - fraction.len() as u32)
    };
    whole
        .checked_mul(1000)
        .and_then(|mhz| mhz.checked_add(fractional_mhz))
        .ok_or_else(|| format!("refresh rate {value:?} is too large"))
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}

fn serve_forever(initial_modes: Option<Vec<DisplayMode>>) -> Result<(), DisplayError> {
    let mut helper = Helper::default();
    if let Some(modes) = initial_modes {
        // Pre-create the monitor when the launcher passes a mode list, so the
        // console session has a display to animate before the daemon connects.
        helper.set_modes(&modes)?;
    }
    loop {
        let handle = match create_pipe() {
            Ok(handle) => handle,
            Err(err) => {
                // A previous instance can linger for a moment after a
                // disconnect; retry rather than exiting the helper.
                warn!("could not create the display-helper pipe: {err}");
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
        };

        if let Err(err) = connect_pipe(handle) {
            warn!("could not accept a display-helper connection: {err}");
            // SAFETY: the handle is still owned here.
            unsafe {
                let _ = CloseHandle(handle);
            }
            continue;
        }

        // SAFETY: `handle` is a connected pipe and ownership moves into the
        // File, which closes it once.
        let pipe = unsafe { File::from_raw_handle(handle.0) };
        match serve_client(pipe, &mut helper) {
            Ok(()) => info!("display-helper client disconnected"),
            Err(err) => warn!("display-helper client failed: {err}"),
        }
        // Dropping `pipe` disconnects and closes the instance.
        // SAFETY: closing the associated kernel object is what Drop already
        // does for the File; nothing else to release here.
    }
}

fn connect_pipe(handle: HANDLE) -> Result<(), DisplayError> {
    // SAFETY: `handle` is a named-pipe instance created by this process.
    match unsafe { ConnectNamedPipe(handle, None) } {
        Ok(()) => Ok(()),
        Err(err) if err.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0) => Ok(()),
        Err(err) => Err(backend_error("ConnectNamedPipe failed", &err)),
    }
}

fn serve_client(mut pipe: File, helper: &mut Helper) -> Result<(), DisplayError> {
    loop {
        let message = match read_message(&mut pipe) {
            Ok(message) => message,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(());
            }
            Err(err) => return Err(DisplayError::Io(err)),
        };
        let (status, payload) = dispatch(helper, &message);
        write_message(&mut pipe, message.kind, status, &payload).map_err(DisplayError::Io)?;
    }
}

fn dispatch(helper: &mut Helper, message: &Message) -> (u32, Vec<u8>) {
    match message.kind {
        KIND_HELLO => (STATUS_OK, Vec::new()),
        KIND_FRAME_INFO => match helper.frame_info() {
            Ok(info) => (STATUS_OK, encode_frame_info(&info)),
            Err(err) => (STATUS_ERROR, err.to_string().into_bytes()),
        },
        KIND_SET_MODES => match decode_modes(&message.payload) {
            Ok(modes) => match helper.set_modes(&modes) {
                Ok(()) => (STATUS_OK, Vec::new()),
                Err(err) => (STATUS_ERROR, err.to_string().into_bytes()),
            },
            Err(err) => (STATUS_ERROR, err.to_string().into_bytes()),
        },
        KIND_ATTACH => match decode_pid(&message.payload) {
            Ok(pid) => match helper.attach(pid) {
                Ok(Some((section, event, info))) => {
                    let mut payload = Vec::with_capacity(56);
                    payload.extend_from_slice(&(section.0 as usize as u64).to_le_bytes());
                    payload.extend_from_slice(&(event.0 as usize as u64).to_le_bytes());
                    payload.extend_from_slice(&encode_frame_info(&info));
                    (STATUS_OK, payload)
                }
                Ok(None) => (STATUS_NO_RING, Vec::new()),
                Err(err) => (STATUS_ERROR, err.to_string().into_bytes()),
            },
            Err(err) => (STATUS_ERROR, err.to_string().into_bytes()),
        },
        KIND_CLOSE => {
            helper.close();
            (STATUS_OK, Vec::new())
        }
        other => (
            STATUS_ERROR,
            format!("unknown display-helper request {other}").into_bytes(),
        ),
    }
}

fn decode_pid(payload: &[u8]) -> Result<u32, DisplayError> {
    let bytes: [u8; 4] = payload
        .try_into()
        .map_err(|_| DisplayError::Backend("attach payload must be four bytes".into()))?;
    let pid = u32::from_le_bytes(bytes);
    if pid == 0 {
        return Err(DisplayError::Backend(
            "attach payload has a zero pid".into(),
        ));
    }
    Ok(pid)
}

fn create_pipe() -> Result<HANDLE, DisplayError> {
    let descriptor = security_descriptor()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let name = wide(PIPE_NAME);
    // Local IPC only: refuse SMB clients even if they authenticate as this user.
    let mode = NAMED_PIPE_MODE(
        PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0 | PIPE_REJECT_REMOTE_CLIENTS.0,
    );
    // SAFETY: `name` is a live NUL-terminated UTF-16 string and `attributes`
    // (including the descriptor it points at) outlives the call.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            mode,
            1,
            0,
            0,
            0,
            Some(&attributes),
        )
    };
    // Capture the error before `LocalFree`; another call may overwrite it.
    let last_error = if handle.is_invalid() {
        Some(std::io::Error::last_os_error())
    } else {
        None
    };
    // SAFETY: the descriptor was allocated by the security-descriptor helper
    // and is no longer needed once the pipe exists.
    unsafe {
        LocalFree(Some(HLOCAL(descriptor.0)));
    }
    if let Some(err) = last_error {
        return Err(DisplayError::Io(err));
    }
    Ok(handle)
}

fn security_descriptor() -> Result<PSECURITY_DESCRIPTOR, DisplayError> {
    let sid = process_user_sid(unsafe { GetCurrentProcess() })?;
    let sid_text = sid_to_string(&sid)?;
    // SYSTEM and Administrators keep control; the logged-on user (the daemon)
    // may connect. No other user can open the pipe.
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
    .map_err(|err| backend_error("could not build the display-helper pipe DACL", &err))?;
    Ok(descriptor)
}

fn process_user_sid(process: HANDLE) -> Result<Vec<u8>, DisplayError> {
    let mut token = HANDLE::default();
    // SAFETY: `process` is a valid process handle and the token is owned here.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }
        .map_err(|err| backend_error("could not open a process token", &err))?;

    let result = (|| {
        let mut size = 0_u32;
        // The first call sizes the buffer and is expected to fail with
        // ERROR_INSUFFICIENT_BUFFER; only the size matters.
        // SAFETY: a null buffer with length zero is the documented way to ask
        // for the required size.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut size) };
        if size == 0 {
            return Err(DisplayError::Backend(
                "could not size the process token user information".into(),
            ));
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
        .map_err(|err| backend_error("could not read the process token user", &err))?;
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

fn sid_to_string(sid: &[u8]) -> Result<String, DisplayError> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` holds a valid SID and the output pointer is valid.
    unsafe { ConvertSidToStringSidW(PSID(sid.as_ptr() as *mut c_void), &mut text) }
        .map_err(|err| backend_error("could not format a user SID", &err))?;
    // SAFETY: `ConvertSidToStringSidW` returned a NUL-terminated string.
    let result = unsafe { text.to_string() }
        .map_err(|_| DisplayError::Backend("the user SID is not valid UTF-16".into()));
    // SAFETY: the string was allocated by the API with LocalAlloc.
    unsafe {
        LocalFree(Some(HLOCAL(text.0.cast())));
    }
    result
}

fn session_of(pid: u32) -> Result<u32, DisplayError> {
    let mut session = 0_u32;
    // SAFETY: the output pointer is valid.
    unsafe { ProcessIdToSessionId(pid, &mut session) }
        .map_err(|err| backend_error("could not read a process session", &err))?;
    Ok(session)
}

fn backend_error(action: &str, error: &windows::core::Error) -> DisplayError {
    DisplayError::Backend(format!("{action}: {error}"))
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
