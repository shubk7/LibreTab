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

use windows::Win32::Devices::Enumeration::Pnp::{
    HSWDEVICE, SW_DEVICE_CREATE_INFO, SWDeviceCapabilitiesDriverRequired,
    SWDeviceCapabilitiesRemovable, SWDeviceCapabilitiesSilentInstall, SWDeviceLifetimeHandle,
    SwDeviceClose, SwDeviceCreate, SwDeviceSetLifetime,
};
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::core::{Error, HRESULT, PCWSTR, w};

use crate::DisplayError;

const ENUMERATOR_NAME: &str = "LibreTab";
const INSTANCE_ID: &str = "LibreTabIdd";
// Must match the Models section of driver/windows/LibreTabIdd.inf.
const HARDWARE_ID: &str = "Root\\LibreTabIdd";
const DEVICE_DESCRIPTION: &str = "LibreTab Virtual Display";
const CREATE_TIMEOUT: Duration = Duration::from_secs(15);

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
}

impl Drop for IddCxDevice {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns the handle and closes it once.
        unsafe { SwDeviceClose(self.handle) };
    }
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

fn api_error(action: &str, err: &Error) -> DisplayError {
    let mut message = format!("{action}: {err}");
    if err.code() == E_ACCESSDENIED {
        message.push_str("; SwDeviceCreate requires administrator access");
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
    use super::{multi_sz, wide};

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
}
