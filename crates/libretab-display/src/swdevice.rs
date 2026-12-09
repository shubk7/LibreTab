//! Windows software device for the LibreTab IddCx adapter.
//!
//! A root-enumerated driver package does not create a device by itself. The
//! host calls `SwDeviceCreate`, and PnP then binds `LibreTabIdd.inf` through
//! the hardware ID below. The monitor exists only while the returned handle is
//! open, which gives the daemon the same lifetime semantics as evdi output
//! ownership on Linux (ADR-0031, spike S5).
//!
//! Windows requires **administrator access** for `SwDeviceCreate`. A normal
//! user token fails with `E_ACCESSDENIED`; the privileged host shape is still
//! an M3 design question (R-016), not something this module works around.

// FFI lives only here: the workspace denies unsafe_code and this module is the
// Windows software-device exception. Everything public is safe Rust.
#![allow(unsafe_code)]

use std::ffi::{OsStr, c_void};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use libretab_proto::messages::{DisplayMode, MAX_DISPLAY_MODES};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CONFIGRET, CR_SUCCESS,
};
use windows::Win32::Devices::Enumeration::Pnp::{
    HSWDEVICE, SW_DEVICE_CREATE_INFO, SWDeviceCapabilitiesDriverRequired,
    SWDeviceCapabilitiesRemovable, SWDeviceCapabilitiesSilentInstall, SWDeviceLifetimeHandle,
    SwDeviceClose, SwDeviceCreate, SwDeviceSetLifetime,
};
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ,
    GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{Error, GUID, HRESULT, PCWSTR, w};

use crate::DisplayError;
use crate::windows_frames::FrameInfo;

const ENUMERATOR_NAME: &str = "LibreTab";
const INSTANCE_ID: &str = "LibreTabIdd";
// Must match the Models section of driver/windows/LibreTabIdd.inf.
const HARDWARE_ID: &str = "Root\\LibreTabIdd";
const DEVICE_DESCRIPTION: &str = "LibreTab Virtual Display";
const CREATE_TIMEOUT: Duration = Duration::from_secs(15);
// The device interface is registered by EvtDeviceAdd, which can run slightly
// after SwDeviceCreate's callback reports the PnP device. Bound the wait so a
// genuinely absent driver still fails.
const CONTROL_OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const CONTROL_OPEN_RETRY: Duration = Duration::from_millis(100);

// Must match driver/windows/Control.h.
const CONTROL_INTERFACE: GUID = GUID::from_u128(0x56577cb7_ab12_4691_ae87_e9f1cb58a2f9);
const CONTROL_VERSION: u32 = 1;
const IOCTL_SET_MODES: u32 = 0x0022_a000;
const IOCTL_GET_FRAME_INFO: u32 = 0x0022_6004;
// Must match driver/windows/Control.h.
const FRAME_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct ControlMode {
    width: u32,
    height: u32,
    refresh_mhz: u32,
}

#[repr(C)]
struct SetModesRequest {
    version: u32,
    count: u32,
    modes: [ControlMode; MAX_DISPLAY_MODES],
}

const _: () = assert!(size_of::<ControlMode>() == 12);
const _: () = assert!(size_of::<SetModesRequest>() == 776);

/// An owned LibreTab software device and its virtual monitor.
///
/// Creating this value asks PnP to enumerate the IddCx adapter. Dropping it
/// closes the handle, which removes the device and monitor. The caller must
/// have administrator access.
pub struct IddCxDevice {
    handle: HSWDEVICE,
    instance_id: Option<String>,
}

// SAFETY: after creation the handle is only used by `SwDeviceClose` in `Drop`.
// The Software Device API accepts a handle on any thread, and moving ownership
// does not introduce concurrent access.
unsafe impl Send for IddCxDevice {}

impl IddCxDevice {
    /// Create the LibreTab software device and wait for PnP to enumerate it.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] if the caller is not elevated, the
    /// driver package cannot be bound, or PnP does not finish within 15
    /// seconds.
    pub fn create() -> Result<Self, DisplayError> {
        let enumerator = wide(ENUMERATOR_NAME);
        let instance = wide(INSTANCE_ID);
        let hardware_ids = multi_sz(&[HARDWARE_ID]);
        let description = wide(DEVICE_DESCRIPTION);

        let create_info = SW_DEVICE_CREATE_INFO {
            cbSize: size_of::<SW_DEVICE_CREATE_INFO>() as u32,
            pszInstanceId: PCWSTR(instance.as_ptr()),
            pszzHardwareIds: PCWSTR(hardware_ids.as_ptr()),
            pszzCompatibleIds: PCWSTR::null(),
            pContainerId: ptr::null(),
            CapabilityFlags: (SWDeviceCapabilitiesRemovable.0
                | SWDeviceCapabilitiesSilentInstall.0
                | SWDeviceCapabilitiesDriverRequired.0) as u32,
            pszDeviceDescription: PCWSTR(description.as_ptr()),
            pszDeviceLocation: PCWSTR::null(),
            pSecurityDescriptor: ptr::null(),
        };

        let state = Arc::new(CreateState::default());
        // One strong reference belongs to the callback. It may run before
        // SwDeviceCreate returns, so ownership must be established up front.
        let context = Arc::into_raw(Arc::clone(&state)).cast::<c_void>();

        // SAFETY: all strings in `create_info` outlive this call. `context`
        // owns one Arc reference, reclaimed either by the callback or on the
        // initiation-error path below.
        let handle = match unsafe {
            SwDeviceCreate(
                PCWSTR(enumerator.as_ptr()),
                w!("HTREE\\ROOT\\0"),
                &create_info,
                None,
                Some(on_create),
                Some(context),
            )
        } {
            Ok(handle) => handle,
            Err(err) => {
                // SAFETY: creation was not initiated, so no callback can own
                // this reference.
                unsafe { drop(Arc::from_raw(context.cast::<CreateState>())) };
                return Err(api_error("SwDeviceCreate failed", &err));
            }
        };

        let Some(create_result) = wait_for_create(&state) else {
            // SAFETY: `handle` is live and owned by this function.
            unsafe { SwDeviceClose(handle) };
            // Do not reclaim the callback's Arc reference here. If Windows
            // invokes the callback after this timeout it still owns valid
            // state and reclaims it itself. If it never runs, one small
            // allocation is leaked on this already-failed path instead of
            // risking a use-after-free.
            return Err(DisplayError::Backend(format!(
                "SwDeviceCreate enumeration did not finish within {} seconds",
                CREATE_TIMEOUT.as_secs()
            )));
        };
        if create_result.is_err() {
            // SAFETY: `handle` is live and owned by this function.
            unsafe { SwDeviceClose(handle) };
            let err = Error::from_hresult(create_result);
            return Err(api_error(
                "PnP could not enumerate the LibreTab device",
                &err,
            ));
        }

        // The default is already handle lifetime. Set it explicitly because
        // monitor removal on daemon exit is part of the public contract.
        // SAFETY: `handle` is live and owned by this function.
        if let Err(err) = unsafe { SwDeviceSetLifetime(handle, SWDeviceLifetimeHandle) } {
            // SAFETY: `handle` is live and owned by this function.
            unsafe { SwDeviceClose(handle) };
            return Err(api_error("could not set the device lifetime", &err));
        }

        let instance_id = lock(&state.instance_id).clone();
        Ok(Self {
            handle,
            instance_id,
        })
    }

    /// Device instance ID assigned by PnP, for diagnostics.
    ///
    /// Windows normally returns `SWD\LibreTab\LibreTabIdd`, but callers must
    /// use this value rather than constructing the ID themselves.
    #[must_use]
    pub fn instance_id(&self) -> Option<&str> {
        self.instance_id.as_deref()
    }

    /// Open the local control interface belonging to this device.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] if the driver interface is not yet
    /// present or cannot be opened with administrator access.
    pub fn control(&self) -> Result<IddCxControl, DisplayError> {
        IddCxControl::open_for_device(self.instance_id())
    }

    /// Replace the monitor's advertised mode list. The first mode is
    /// preferred; refresh rates are passed through in millihertz.
    ///
    /// # Errors
    /// Returns [`DisplayError::InvalidModeList`] for an empty/oversized list,
    /// [`DisplayError::InvalidMode`] for a mode outside protocol limits, or
    /// [`DisplayError::Backend`] if the driver rejects the update.
    pub fn set_modes(&self, modes: &[DisplayMode]) -> Result<(), DisplayError> {
        self.control()?.set_modes(modes)
    }
}

impl Drop for IddCxDevice {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns the handle and closes it once.
        unsafe { SwDeviceClose(self.handle) };
    }
}

/// An open handle to the LibreTab driver's local control interface.
///
/// This is separate from [`IddCxDevice`] so a control client can update an
/// existing monitor without trying to create a second software device.
pub struct IddCxControl {
    handle: HANDLE,
}

// SAFETY: the file handle is only used by DeviceIoControl through `&self` and
// by CloseHandle in Drop. Moving it transfers ownership without concurrency.
unsafe impl Send for IddCxControl {}

impl IddCxControl {
    /// Open the present LibreTab control interface.
    ///
    /// The current driver supports one device. Future multi-monitor support
    /// should open through [`IddCxDevice::control`] instead, which filters by
    /// the PnP instance ID.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] if no interface is present or the
    /// caller cannot open it.
    pub fn open() -> Result<Self, DisplayError> {
        Self::open_for_device(None)
    }

    fn open_for_device(instance_id: Option<&str>) -> Result<Self, DisplayError> {
        let deadline = Instant::now() + CONTROL_OPEN_TIMEOUT;
        loop {
            if let Some(control) = Self::try_open(instance_id)? {
                return Ok(control);
            }
            if Instant::now() >= deadline {
                return Err(DisplayError::Backend(
                    "the LibreTab driver control interface is not present".into(),
                ));
            }
            // Setup code calls this, not the video hot path. A short blocking
            // wait is simpler than making the device-creation API asynchronous.
            std::thread::sleep(CONTROL_OPEN_RETRY);
        }
    }

    fn try_open(instance_id: Option<&str>) -> Result<Option<Self>, DisplayError> {
        let filter = instance_id.map(wide);
        let filter_ptr = filter
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));

        let mut length = 0_u32;
        // SAFETY: `length` is a valid out pointer and the optional device ID
        // is a live NUL-terminated UTF-16 string.
        let result = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut length,
                &CONTROL_INTERFACE,
                filter_ptr,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if result != CR_SUCCESS {
            return Err(cm_error("could not size the device interface list", result));
        }
        if length == 0 {
            return Ok(None);
        }

        let mut path = vec![0_u16; length as usize];
        // SAFETY: `path` has exactly the capacity returned by the size call,
        // and the other arguments are unchanged.
        let result = unsafe {
            CM_Get_Device_Interface_ListW(
                &CONTROL_INTERFACE,
                filter_ptr,
                &mut path,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if result != CR_SUCCESS {
            return Err(cm_error("could not list the device interface", result));
        }
        if path.first() == Some(&0) {
            return Ok(None);
        }

        // SAFETY: the configuration-manager list is a NUL-terminated device
        // interface path valid for this call. No security attributes or
        // template handle are needed.
        let handle = match unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        } {
            Ok(handle) => handle,
            // The interface can disappear between the list call and CreateFile
            // if the device is being removed. Treat it like a missing device so
            // the caller can retry or report absence.
            Err(err)
                if err.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
                    || err.code() == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0) =>
            {
                return Ok(None);
            }
            Err(err) => {
                return Err(api_error(
                    "could not open the LibreTab control interface",
                    &err,
                ));
            }
        };
        Ok(Some(Self { handle }))
    }

    /// Replace the monitor's advertised mode list. The first mode is
    /// preferred; refresh rates are passed through in millihertz.
    ///
    /// # Errors
    /// Returns [`DisplayError::InvalidModeList`] for an empty/oversized list,
    /// [`DisplayError::InvalidMode`] for a mode outside protocol limits, or
    /// [`DisplayError::Backend`] if the driver rejects the update.
    pub fn set_modes(&self, modes: &[DisplayMode]) -> Result<(), DisplayError> {
        let request = build_set_modes_request(modes)?;
        // SAFETY: `request` is a fixed-size repr(C) input buffer that lives
        // for the synchronous call. There is no output or overlapped state.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_SET_MODES,
                Some((&request as *const SetModesRequest).cast()),
                size_of::<SetModesRequest>() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .map_err(|err| api_error("the driver rejected the mode update", &err))
    }
}

impl IddCxControl {
    /// Read the geometry of the driver's current frame ring.
    ///
    /// A `generation` of 0 means no swap chain is assigned, so there is
    /// nothing to read until the monitor is active.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] if the driver rejects the request or
    /// the interface disappeared.
    pub fn frame_info(&self) -> Result<FrameInfo, DisplayError> {
        let version = FRAME_ABI_VERSION;
        let mut info = FrameInfo::default();
        let mut returned = 0_u32;
        // SAFETY: the input is a live u32 and the output is a live
        // `FrameInfo`; both match the sizes passed. The call is synchronous
        // with no overlapped state.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_GET_FRAME_INFO,
                Some((&version as *const u32).cast()),
                size_of::<u32>() as u32,
                Some((&mut info as *mut FrameInfo).cast()),
                size_of::<FrameInfo>() as u32,
                Some(&mut returned),
                None,
            )
        }
        .map_err(|err| api_error("could not read the LibreTab frame ring", &err))?;
        Ok(info)
    }
}

impl Drop for IddCxControl {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns the file handle and closes it once.
        if let Err(err) = unsafe { CloseHandle(self.handle) } {
            // Drop cannot report this; it indicates a harness/programming
            // error rather than a recoverable runtime condition.
            debug_assert!(false, "CloseHandle failed for IddCxControl: {err}");
        }
    }
}

fn build_set_modes_request(modes: &[DisplayMode]) -> Result<SetModesRequest, DisplayError> {
    if modes.is_empty() {
        return Err(DisplayError::InvalidModeList(
            "at least one display mode is required".into(),
        ));
    }
    if modes.len() > MAX_DISPLAY_MODES {
        return Err(DisplayError::InvalidModeList(format!(
            "{} display modes exceeds {MAX_DISPLAY_MODES}",
            modes.len()
        )));
    }

    let mut request = SetModesRequest {
        version: CONTROL_VERSION,
        count: modes.len() as u32,
        modes: [ControlMode {
            width: 0,
            height: 0,
            refresh_mhz: 0,
        }; MAX_DISPLAY_MODES],
    };
    for (index, mode) in modes.iter().copied().enumerate() {
        mode.validate()
            .map_err(|source| DisplayError::InvalidMode { mode, source })?;
        request.modes[index] = ControlMode {
            width: u32::from(mode.width),
            height: u32::from(mode.height),
            refresh_mhz: mode.refresh_mhz,
        };
    }
    Ok(request)
}

fn cm_error(action: &str, result: CONFIGRET) -> DisplayError {
    DisplayError::Backend(format!("{action} (CONFIGRET {})", result.0))
}

#[derive(Default)]
struct CreateState {
    result: Mutex<Option<HRESULT>>,
    instance_id: Mutex<Option<String>>,
    done: Condvar,
}

unsafe extern "system" fn on_create(
    _device: HSWDEVICE,
    create_result: HRESULT,
    context: *const c_void,
    instance_id: PCWSTR,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: `create` passes one Arc strong reference as the callback context,
    // and Windows invokes this callback once for that creation request.
    let state = unsafe { Arc::from_raw(context.cast::<CreateState>()) };

    *lock(&state.result) = Some(create_result);
    if !instance_id.is_null() {
        // SAFETY: Windows supplies a NUL-terminated UTF-16 string valid for
        // this callback; `to_string` copies it before returning.
        if let Ok(text) = unsafe { instance_id.to_string() } {
            *lock(&state.instance_id) = Some(text);
        }
    }
    state.done.notify_one();
}

fn wait_for_create(state: &CreateState) -> Option<HRESULT> {
    let deadline = Instant::now() + CREATE_TIMEOUT;
    let mut result = lock(&state.result);
    loop {
        if let Some(hr) = *result {
            return Some(hr);
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let (next, timeout) = match state.done.wait_timeout(result, deadline - now) {
            Ok(waited) => waited,
            Err(poisoned) => poisoned.into_inner(),
        };
        result = next;
        if timeout.timed_out() {
            return *result;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn api_error(action: &str, err: &Error) -> DisplayError {
    let mut message = format!("{action}: {err}");
    if err.code() == E_ACCESSDENIED {
        message.push_str("; administrator access is required");
    }
    DisplayError::Backend(message)
}

/// A NUL-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// A Windows multi-string: each item NUL-terminated, then a final NUL.
fn multi_sz(items: &[&str]) -> Vec<u16> {
    let mut buffer = Vec::new();
    for item in items {
        buffer.extend(OsStr::new(item).encode_wide());
        buffer.push(0);
    }
    buffer.push(0);
    buffer
}

#[cfg(test)]
mod tests {
    use libretab_proto::messages::{DisplayMode, MAX_DISPLAY_MODES};

    use super::{CONTROL_VERSION, IOCTL_SET_MODES, build_set_modes_request, multi_sz, wide};
    use crate::DisplayError;

    #[test]
    fn wide_string_is_nul_terminated() {
        assert_eq!(wide("LibreTab"), [76, 105, 98, 114, 101, 84, 97, 98, 0]);
    }

    #[test]
    fn hardware_ids_have_two_final_nuls() {
        assert_eq!(
            multi_sz(&["A", "BC"]),
            [65, 0, 66, 67, 0, 0],
            "each entry and then the list itself must be terminated"
        );
    }

    #[test]
    fn mode_request_preserves_order_and_millihertz() {
        let modes = [
            DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 59_940,
            },
            DisplayMode {
                width: 1280,
                height: 720,
                refresh_mhz: 60_000,
            },
        ];
        let request = build_set_modes_request(&modes).unwrap();
        assert_eq!(request.version, CONTROL_VERSION);
        assert_eq!(request.count, 2);
        assert_eq!(request.modes[0].width, 2000);
        assert_eq!(request.modes[0].height, 1200);
        assert_eq!(request.modes[0].refresh_mhz, 59_940);
        assert_eq!(request.modes[1].width, 1280);
        assert_eq!(IOCTL_SET_MODES, 0x0022_a000);
    }

    #[test]
    fn mode_request_rejects_empty_oversized_and_invalid_lists() {
        assert!(matches!(
            build_set_modes_request(&[]),
            Err(DisplayError::InvalidModeList(_))
        ));
        let too_many = vec![
            DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 60_000,
            };
            MAX_DISPLAY_MODES + 1
        ];
        assert!(matches!(
            build_set_modes_request(&too_many),
            Err(DisplayError::InvalidModeList(_))
        ));
        let invalid = [DisplayMode {
            width: 2000,
            height: 1200,
            refresh_mhz: 0,
        }];
        assert!(matches!(
            build_set_modes_request(&invalid),
            Err(DisplayError::InvalidMode { .. })
        ));
    }
}
