//! Spike S5: create the production LibreTab software device from Rust.
//!
//! S4 proved that IddCx works with a host app that calls `SwDeviceCreate`, but
//! that app was Microsoft's MS-PL sample. The production path is the Rust
//! daemon, so this checks the `windows` crate's binding of the same API, the
//! instance-ID convention, the hardware ID that binds `LibreTabIdd.inf`, and
//! that closing the handle removes the device and its monitor.
//!
//! Run it in a Windows guest with the driver package already staged, and with
//! any previous device removed. It holds the device for a few seconds so the
//! display probe can run in another session.

use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, HRESULT, PCWSTR};
use windows::Win32::Devices::Enumeration::Pnp::{
    SWDeviceCapabilitiesDriverRequired, SWDeviceCapabilitiesRemovable,
    SWDeviceCapabilitiesSilentInstall, SWDeviceLifetimeHandle, SwDeviceClose, SwDeviceCreate,
    SwDeviceSetLifetime, HSWDEVICE, SW_DEVICE_CREATE_INFO,
};

/// State shared with the creation callback. `SwDeviceCreate` may call the
/// callback before it returns, so this has to exist before the call and stay
/// alive until after the wait.
#[derive(Default)]
struct CreateState {
    result: Mutex<Option<HRESULT>>,
    instance_id: Mutex<Option<String>>,
    done: Condvar,
}

unsafe extern "system" fn on_create(
    _device: HSWDEVICE,
    create_result: HRESULT,
    context: *const std::ffi::c_void,
    instance_id: PCWSTR,
) {
    if context.is_null() {
        return;
    }
    // The creator passes one Arc strong reference to this exactly-once callback.
    let state = unsafe { Arc::from_raw(context.cast::<CreateState>()) };
    if let Ok(mut slot) = state.result.lock() {
        *slot = Some(create_result);
    }
    if !instance_id.is_null() {
        if let Ok(text) = instance_id.to_string() {
            if let Ok(mut slot) = state.instance_id.lock() {
                *slot = Some(text);
            }
        }
    }
    state.done.notify_one();
}

/// A null-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// A multi-string list: each entry null-terminated, then a final null.
fn multi_sz(items: &[&str]) -> Vec<u16> {
    let mut buffer = Vec::new();
    for item in items {
        buffer.extend(OsStr::new(item).encode_wide());
        buffer.push(0);
    }
    buffer.push(0);
    buffer
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hold_secs = std::env::args()
        .nth(1)
        .map(|arg| arg.parse::<u64>())
        .transpose()?
        .unwrap_or(30);

    let enumerator = wide("LibreTab");
    let instance = wide("LibreTabIdd");
    // Must match the Models section of LibreTabIdd.inf.
    let hardware_ids = multi_sz(&["Root\\LibreTabIdd"]);
    let description = wide("LibreTab Virtual Display");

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
    let context = Arc::into_raw(Arc::clone(&state)).cast::<std::ffi::c_void>();

    // SAFETY: every pointer in create_info points into locals that live for
    // the call; the callback only touches `state`, which outlives the wait.
    let device = unsafe {
        SwDeviceCreate(
            PCWSTR(enumerator.as_ptr()),
            w!("HTREE\\ROOT\\0"),
            &create_info,
            None,
            Some(on_create),
            Some(context),
        )?
    };
    println!("SwDeviceCreate returned a device handle");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut result_slot = state
        .result
        .lock()
        .expect("create-state mutex is not shared");
    while result_slot.is_none() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let (next, timeout) = state
            .done
            .wait_timeout(result_slot, deadline - now)
            .expect("create-state mutex is not shared");
        result_slot = next;
        if timeout.timed_out() {
            break;
        }
    }
    let create_result = *result_slot;
    drop(result_slot);

    match create_result {
        Some(hr) if hr.is_ok() => println!("creation callback: success ({hr:?})"),
        Some(hr) => {
            println!("creation callback: failed ({hr:?})");
            unsafe { SwDeviceClose(device) };
            return Ok(());
        }
        None => {
            println!("creation callback: never called within 15 s");
            unsafe { SwDeviceClose(device) };
            return Ok(());
        }
    }

    if let Ok(instance_id) = state.instance_id.lock() {
        println!("instance id: {instance_id:?}");
    }

    // The default is already handle lifetime; set it explicitly because it is
    // what makes the monitor disappear when the daemon exits.
    // SAFETY: `device` is a live software-device handle.
    unsafe { SwDeviceSetLifetime(device, SWDeviceLifetimeHandle)? };

    println!("holding the device for {hold_secs} s; run the display probe now");
    std::thread::sleep(Duration::from_secs(hold_secs));

    // SAFETY: closing the only handle removes the device from PnP.
    unsafe { SwDeviceClose(device) };
    println!("closed the handle; the device should now be gone");
    Ok(())
}
