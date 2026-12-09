//! Client half of the local protocol for `libretab-display-host`.
//!
//! The daemon is unprivileged and cannot open the driver's administrator-only
//! frame section itself. The privileged display helper owns the device and the
//! section, and hands the daemon duplicated section/event handles (ADR-0034).
//! This module defines the versioned pipe protocol and opens the helper's
//! pipe; the helper's server side uses the same codec.
//!
//! The format is little-endian and fixed-width, like `Control.h`: it is a
//! same-machine contract between two Rust binaries, not the tablet protocol.

// FFI is limited to opening and wrapping the named-pipe handle. The protocol
// codec itself is safe.
#![allow(unsafe_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use libretab_proto::messages::{DisplayMode, MAX_DISPLAY_MODES};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::core::{HRESULT, PCWSTR};

use crate::DisplayError;
use crate::swdevice::api_error;
use crate::windows_frames::{FrameInfo, FrameInfoSource};

/// Name of the helper's pipe. The helper creates it with a DACL for the
/// logged-on user, SYSTEM and Administrators.
pub const PIPE_NAME: &str = r"\\.\pipe\LibreTabDisplayHost";

/// Protocol version. Bump when any message layout changes.
pub const HELPER_ABI_VERSION: u32 = 1;

/// Request kinds.
pub const KIND_HELLO: u32 = 1;
/// Ask for the current ring geometry.
pub const KIND_FRAME_INFO: u32 = 2;
/// Replace the monitor's mode list.
pub const KIND_SET_MODES: u32 = 3;
/// Duplicate the current ring's section and event into a process.
pub const KIND_ATTACH: u32 = 4;
/// Remove the monitor and release the device.
pub const KIND_CLOSE: u32 = 5;

/// Success.
pub const STATUS_OK: u32 = 0;
/// The request failed; the payload is a UTF-8 message.
pub const STATUS_ERROR: u32 = 1;
/// ATTACH found no ring yet (no monitor or no presented frame).
pub const STATUS_NO_RING: u32 = 2;

const HEADER_LEN: usize = 16;
const MAX_PAYLOAD: usize = 64 * 1024;
const CONNECT_RETRY: Duration = Duration::from_millis(100);
const FRAME_INFO_LEN: usize = 40;
const ATTACH_LEN: usize = 8 + 8 + FRAME_INFO_LEN;

/// One decoded protocol message.
#[derive(Debug)]
pub struct Message {
    /// Request kind (echoed by responses).
    pub kind: u32,
    /// [`STATUS_OK`], [`STATUS_ERROR`] or [`STATUS_NO_RING`].
    pub status: u32,
    /// Raw payload.
    pub payload: Vec<u8>,
}

/// Write one message to a pipe.
///
/// # Errors
/// Returns the underlying I/O error when the pipe is closed or the payload is
/// too large for the protocol.
pub fn write_message(
    pipe: &mut File,
    kind: u32,
    status: u32,
    payload: &[u8],
) -> std::io::Result<()> {
    if payload.len() > MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "helper message is too large",
        ));
    }
    let mut header = [0_u8; HEADER_LEN];
    header[0..4].copy_from_slice(&HELPER_ABI_VERSION.to_le_bytes());
    header[4..8].copy_from_slice(&kind.to_le_bytes());
    header[8..12].copy_from_slice(&status.to_le_bytes());
    header[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    pipe.write_all(&header)?;
    pipe.write_all(payload)?;
    pipe.flush()
}

/// Read one message from a pipe.
///
/// # Errors
/// Returns the underlying I/O error on a closed/short pipe, or
/// [`std::io::ErrorKind::InvalidData`] when the header is malformed.
pub fn read_message(pipe: &mut File) -> std::io::Result<Message> {
    let mut header = [0_u8; HEADER_LEN];
    pipe.read_exact(&mut header)?;
    let version = u32::from_le_bytes(header[0..4].try_into().expect("4-byte slice"));
    let kind = u32::from_le_bytes(header[4..8].try_into().expect("4-byte slice"));
    let status = u32::from_le_bytes(header[8..12].try_into().expect("4-byte slice"));
    let length = u32::from_le_bytes(header[12..16].try_into().expect("4-byte slice")) as usize;
    if version != HELPER_ABI_VERSION || length > MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unexpected display-host message header",
        ));
    }
    let mut payload = vec![0_u8; length];
    pipe.read_exact(&mut payload)?;
    Ok(Message {
        kind,
        status,
        payload,
    })
}

/// Encode [`FrameInfo`] for the protocol.
#[must_use]
pub fn encode_frame_info(info: &FrameInfo) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_INFO_LEN);
    out.extend_from_slice(&info.version.to_le_bytes());
    out.extend_from_slice(&info.generation.to_le_bytes());
    out.extend_from_slice(&info.width.to_le_bytes());
    out.extend_from_slice(&info.height.to_le_bytes());
    out.extend_from_slice(&info.stride.to_le_bytes());
    out.extend_from_slice(&info.format.to_le_bytes());
    out.extend_from_slice(&info.refresh_mhz.to_le_bytes());
    out.extend_from_slice(&info.slot_count.to_le_bytes());
    out.extend_from_slice(&info.slot_size.to_le_bytes());
    out
}

/// Decode [`FrameInfo`] from the protocol.
///
/// # Errors
/// Returns an error when the payload length is not exactly 40 bytes.
pub fn decode_frame_info(payload: &[u8]) -> Result<FrameInfo, DisplayError> {
    if payload.len() != FRAME_INFO_LEN {
        return Err(DisplayError::Backend(format!(
            "frame info payload has {} bytes, expected {FRAME_INFO_LEN}",
            payload.len()
        )));
    }
    let u32_at = |offset: usize| {
        u32::from_le_bytes(
            payload[offset..offset + 4]
                .try_into()
                .expect("4-byte slice"),
        )
    };
    let u64_at = |offset: usize| {
        u64::from_le_bytes(
            payload[offset..offset + 8]
                .try_into()
                .expect("8-byte slice"),
        )
    };
    Ok(FrameInfo {
        version: u32_at(0),
        generation: u32_at(4),
        width: u32_at(8),
        height: u32_at(12),
        stride: u32_at(16),
        format: u32_at(20),
        refresh_mhz: u32_at(24),
        slot_count: u32_at(28),
        slot_size: u64_at(32),
    })
}

/// Encode a mode list: `count` then `count` records of
/// `{width u32, height u32, refresh_mhz u32}`.
#[must_use]
pub fn encode_modes(modes: &[DisplayMode]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + modes.len() * 12);
    out.extend_from_slice(&(modes.len() as u32).to_le_bytes());
    for mode in modes {
        out.extend_from_slice(&u32::from(mode.width).to_le_bytes());
        out.extend_from_slice(&u32::from(mode.height).to_le_bytes());
        out.extend_from_slice(&mode.refresh_mhz.to_le_bytes());
    }
    out
}

/// Decode a mode list from the protocol.
///
/// # Errors
/// Returns an error for a bad length or a count above the protocol maximum.
pub fn decode_modes(payload: &[u8]) -> Result<Vec<DisplayMode>, DisplayError> {
    if payload.len() < 4 {
        return Err(DisplayError::Backend(
            "mode list payload is too short".into(),
        ));
    }
    let count = u32::from_le_bytes(payload[0..4].try_into().expect("4-byte slice")) as usize;
    if count > MAX_DISPLAY_MODES || payload.len() != 4 + count * 12 {
        return Err(DisplayError::Backend(
            "mode list payload has an invalid length".into(),
        ));
    }
    let mut modes = Vec::with_capacity(count);
    for index in 0..count {
        let base = 4 + index * 12;
        let width = u32::from_le_bytes(payload[base..base + 4].try_into().expect("4-byte slice"));
        let height = u32::from_le_bytes(
            payload[base + 4..base + 8]
                .try_into()
                .expect("4-byte slice"),
        );
        let refresh_mhz = u32::from_le_bytes(
            payload[base + 8..base + 12]
                .try_into()
                .expect("4-byte slice"),
        );
        modes.push(DisplayMode {
            width: u16::try_from(width)
                .map_err(|_| DisplayError::Backend("mode width is out of range".into()))?,
            height: u16::try_from(height)
                .map_err(|_| DisplayError::Backend("mode height is out of range".into()))?,
            refresh_mhz,
        });
    }
    Ok(modes)
}

/// An open connection to the privileged display helper.
pub struct HelperClient {
    pipe: File,
}

impl HelperClient {
    /// Connect and perform the protocol handshake, retrying until `timeout`.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the helper does not appear in
    /// time, rejects the protocol, or the pipe fails.
    pub fn connect(timeout: Duration) -> Result<Self, DisplayError> {
        let name = wide(PIPE_NAME);
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: the name is a live NUL-terminated UTF-16 string and the
            // returned handle is owned here.
            let handle = match unsafe {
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
                Ok(handle) => handle,
                Err(err) if is_not_found(&err) => {
                    if Instant::now() >= deadline {
                        return Err(DisplayError::Backend(
                            "the LibreTab display helper is not running".into(),
                        ));
                    }
                    std::thread::sleep(CONNECT_RETRY);
                    continue;
                }
                Err(err) => {
                    return Err(api_error(
                        "could not open the LibreTab display helper pipe",
                        &err,
                    ));
                }
            };
            // SAFETY: `handle` is a live pipe handle and ownership moves into
            // the File, which closes it once.
            let pipe = unsafe { File::from_raw_handle(handle.0) };
            let mut client = Self { pipe };
            // A version mismatch or a broken pipe is not retryable.
            client.request(KIND_HELLO, &[])?;
            return Ok(client);
        }
    }

    /// Ask the helper for the current ring geometry.
    ///
    /// # Errors
    /// Returns an error when the helper cannot be reached or the payload is
    /// malformed.
    pub fn frame_info(&mut self) -> Result<FrameInfo, DisplayError> {
        let message = self.request(KIND_FRAME_INFO, &[])?;
        decode_frame_info(&message)
    }

    /// Replace the monitor's mode list through the helper.
    ///
    /// # Errors
    /// Returns an error when the helper cannot apply the list.
    pub fn set_modes(&mut self, modes: &[DisplayMode]) -> Result<(), DisplayError> {
        self.request(KIND_SET_MODES, &encode_modes(modes))?;
        Ok(())
    }

    /// Remove the monitor and release the device.
    ///
    /// # Errors
    /// Returns an error when the helper cannot close the device.
    pub fn close(&mut self) -> Result<(), DisplayError> {
        self.request(KIND_CLOSE, &[])?;
        Ok(())
    }

    /// Ask the helper to duplicate the current ring into this process.
    ///
    /// Returns `Ok(None)` when no ring exists yet (no monitor, or nothing has
    /// been presented).
    ///
    /// # Errors
    /// Returns an error when the helper rejects the request.
    pub fn attach(&mut self, process_id: u32) -> Result<Option<FrameHandles>, DisplayError> {
        let response = self.request_raw(KIND_ATTACH, &process_id.to_le_bytes())?;
        if response.status == STATUS_NO_RING {
            return Ok(None);
        }
        if response.status != STATUS_OK {
            return Err(error_from(response));
        }
        if response.payload.len() != ATTACH_LEN {
            return Err(DisplayError::Backend(
                "the helper returned an invalid attach payload".into(),
            ));
        }
        let section = u64::from_le_bytes(response.payload[0..8].try_into().expect("8-byte slice"));
        let event = u64::from_le_bytes(response.payload[8..16].try_into().expect("8-byte slice"));
        let info = decode_frame_info(&response.payload[16..])?;
        Ok(Some(FrameHandles {
            section: Some(HANDLE(section as usize as *mut std::ffi::c_void)),
            event: Some(HANDLE(event as usize as *mut std::ffi::c_void)),
            info,
        }))
    }

    fn request(&mut self, kind: u32, payload: &[u8]) -> Result<Vec<u8>, DisplayError> {
        let response = self.request_raw(kind, payload)?;
        if response.status != STATUS_OK {
            return Err(error_from(response));
        }
        Ok(response.payload)
    }

    fn request_raw(&mut self, kind: u32, payload: &[u8]) -> Result<Message, DisplayError> {
        write_message(&mut self.pipe, kind, STATUS_OK, payload).map_err(DisplayError::Io)?;
        let response = read_message(&mut self.pipe).map_err(DisplayError::Io)?;
        if response.kind != kind {
            return Err(DisplayError::Backend(format!(
                "display helper replied to kind {} with {}",
                kind, response.kind
            )));
        }
        Ok(response)
    }
}

/// Section and event handles duplicated into this process, plus geometry.
pub struct FrameHandles {
    section: Option<HANDLE>,
    event: Option<HANDLE>,
    /// Geometry the helper reported for these handles.
    pub info: FrameInfo,
}

impl FrameHandles {
    /// Take ownership of the raw handles.
    #[must_use]
    pub fn into_parts(mut self) -> (HANDLE, HANDLE, FrameInfo) {
        (
            self.section.take().unwrap_or_default(),
            self.event.take().unwrap_or_default(),
            self.info,
        )
    }
}

impl Drop for FrameHandles {
    fn drop(&mut self) {
        // SAFETY: both handles are owned by this value and closed at most once.
        unsafe {
            if let Some(section) = self.section.take() {
                let _ = CloseHandle(section);
            }
            if let Some(event) = self.event.take() {
                let _ = CloseHandle(event);
            }
        }
    }
}

/// A shared helper connection usable as a [`FrameInfoSource`].
///
/// The backend and the frame source share one pipe so mode updates and
/// generation checks serialize on the same request/response stream.
#[derive(Clone)]
pub struct SharedHelperClient {
    inner: Arc<Mutex<HelperClient>>,
}

impl SharedHelperClient {
    /// Wrap an open helper connection.
    #[must_use]
    pub fn new(client: HelperClient) -> Self {
        Self {
            inner: Arc::new(Mutex::new(client)),
        }
    }

    /// Run `operation` with exclusive access to the pipe.
    ///
    /// # Errors
    /// Returns whatever `operation` returns.
    pub fn with_client<T>(
        &self,
        operation: impl FnOnce(&mut HelperClient) -> Result<T, DisplayError>,
    ) -> Result<T, DisplayError> {
        let mut client = lock(&self.inner);
        operation(&mut client)
    }
}

impl FrameInfoSource for SharedHelperClient {
    fn frame_info(&self) -> Result<FrameInfo, DisplayError> {
        self.with_client(HelperClient::frame_info)
    }
}

fn error_from(message: Message) -> DisplayError {
    let text = String::from_utf8_lossy(&message.payload).into_owned();
    DisplayError::Backend(format!("the LibreTab display helper failed: {text}"))
}

fn is_not_found(error: &windows::core::Error) -> bool {
    let code = error.code();
    code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
        || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
}

fn wide(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_info_round_trips() {
        let info = FrameInfo {
            version: 1,
            generation: 7,
            width: 2000,
            height: 1200,
            stride: 8000,
            format: 1,
            refresh_mhz: 60_000,
            slot_count: 3,
            slot_size: 9_601_024,
        };
        assert_eq!(decode_frame_info(&encode_frame_info(&info)).unwrap(), info);
    }

    #[test]
    fn modes_round_trip() {
        let modes = vec![
            DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 60_000,
            },
            DisplayMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 59_940,
            },
        ];
        assert_eq!(decode_modes(&encode_modes(&modes)).unwrap(), modes);
    }

    #[test]
    fn rejects_a_mode_count_above_the_protocol_maximum() {
        let mut payload = ((MAX_DISPLAY_MODES + 1) as u32).to_le_bytes().to_vec();
        payload.resize(4 + (MAX_DISPLAY_MODES + 1) * 12, 0);
        assert!(decode_modes(&payload).is_err());
    }
}
