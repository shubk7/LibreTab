//! Pointing the synthetic devices at the virtual output through KWin.
//!
//! KWin does not let one absolute device span the whole logical desktop. Every
//! tablet and touchscreen is bound to a single output: a tablet tool follows the
//! *active* output while it has none, and a touchscreen falls back to the
//! internal panel by name/UUID or physical size (B-066). Both devices therefore
//! have to be told which output they belong to.
//!
//! The assignment itself is a KCM setting and lives in `kcminputrc`, but that
//! file is only read when KWin sees a new device, and KWin keeps its own cached
//! copy: writing it from another process (tried with `kwriteconfig6` plus the
//! `KGlobalSettings.notifyChange` signal and `org.kde.KWin.reconfigure`) changes
//! nothing until KWin restarts. KWin does export the same switch over D-Bus —
//! the writable `outputName` property on `org.kde.KWin.InputDevice`, which is
//! what the Input Devices KCM uses — and setting it applies immediately *and*
//! makes KWin persist the output UUID in `kcminputrc`.
//!
//! `busctl` (systemd) is used instead of linking a D-Bus library: this crate
//! already shells out to `kscreen-doctor` for the layout, and a handful of calls
//! per session does not justify a new dependency tree. The calls run on the
//! input mapping worker, never on the video path or the session reader that
//! injects motion events (B-071).

use std::process::Command;

use thiserror::Error;

/// KWin's bus name.
const SERVICE: &str = "org.kde.KWin";
/// Object path of the manager that lists every input device's sysname.
const MANAGER_PATH: &str = "/org/kde/KWin/InputDevice";
/// Interface of that manager.
const MANAGER_INTERFACE: &str = "org.kde.KWin.InputDeviceManager";
/// Object path prefix of one input device.
pub const DEVICE_PATH_PREFIX: &str = "/org/kde/KWin/InputDevice/";
/// Interface of one input device; `outputName` is writable.
pub const DEVICE_INTERFACE: &str = "org.kde.KWin.InputDevice";

/// Which synthetic device to look for on KWin's side.
///
/// The name alone would be enough in practice, but the vendor and product ids
/// make it impossible to reassign a real device that happens to share a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceId {
    /// Device name, as libinput reports it.
    pub name: &'static str,
    /// Vendor id (`id/vendor` in sysfs, decimal in D-Bus replies).
    pub vendor: u16,
    /// Product id.
    pub product: u16,
}

impl DeviceId {
    /// Describe one of our devices.
    #[must_use]
    pub const fn new(name: &'static str, vendor: u16, product: u16) -> Self {
        Self {
            name,
            vendor,
            product,
        }
    }

    /// Whether one of KWin's devices is this one.
    fn matches(&self, other: &DeviceIdentity) -> bool {
        self.name == other.name && self.vendor == other.vendor && self.product == other.product
    }
}

/// Assign every matching device to `output`, returning how many were found.
///
/// KWin resolves the name against its live outputs, so the output must already
/// be enabled; callers retry while the compositor has not enabled it yet.
///
/// # Errors
/// Fails when KWin is not on the session bus (another compositor, or no session)
/// or when `busctl` is missing.
pub fn assign_to_output(output: &str, devices: &[DeviceId]) -> Result<usize, KwinError> {
    let mut assigned = 0;
    for sysname in device_sysnames()? {
        let path = format!("{DEVICE_PATH_PREFIX}{sysname}");
        // A device can disappear between listing and reading (or KWin can keep
        // a stale object for a moment); skip it instead of failing the rest.
        let Some(identity) = device_identity(&path) else {
            continue;
        };
        if !devices.iter().any(|device| device.matches(&identity)) {
            continue;
        }
        run(&[
            "set-property",
            SERVICE,
            &path,
            DEVICE_INTERFACE,
            "outputName",
            "s",
            output,
        ])?;
        assigned += 1;
    }
    Ok(assigned)
}

/// The sysnames of every input device KWin knows, for example `event12`.
fn device_sysnames() -> Result<Vec<String>, KwinError> {
    let text = run(&[
        "get-property",
        SERVICE,
        MANAGER_PATH,
        MANAGER_INTERFACE,
        "devicesSysNames",
    ])?;
    Ok(parse_string_list(&text))
}

/// Name, vendor and product of one device, or `None` when it is gone.
fn device_identity(path: &str) -> Option<DeviceIdentity> {
    let text = run(&[
        "get-property",
        SERVICE,
        path,
        DEVICE_INTERFACE,
        "name",
        "vendor",
        "product",
    ])
    .ok()?;
    parse_identity(&text)
}

#[derive(Debug, PartialEq, Eq)]
struct DeviceIdentity {
    name: String,
    vendor: u16,
    product: u16,
}

/// Run one `busctl` call and return its stdout.
fn run(args: &[&str]) -> Result<String, KwinError> {
    let output = Command::new("busctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|err| KwinError::Unavailable(format!("could not run busctl: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KwinError::Bus(stderr.trim().to_owned()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parse `busctl`'s `as 3 "event0" "event1" "event2"` reply.
///
/// Only the quoted strings are needed, so the count and the type prefix are
/// ignored. A device name never contains a quote (libinput takes it from sysfs).
fn parse_string_list(text: &str) -> Vec<String> {
    text.split('"')
        .enumerate()
        .filter(|(index, _)| index % 2 == 1)
        .map(|(_, item)| item.to_owned())
        .collect()
}

/// Parse the reply to `get-property ... name vendor product`.
///
/// `busctl` prints one line per property, each as `<type> <value>`:
/// `s "LibreTab pen"`, `u 4660`, `u 2`.
fn parse_identity(text: &str) -> Option<DeviceIdentity> {
    let mut name = None;
    let mut vendor = None;
    let mut product = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("s ") {
            name = Some(value.trim_matches('"').to_owned());
        } else if let Some(value) = line.strip_prefix("u ") {
            let number = value.trim().parse::<u32>().ok()?;
            let number = u16::try_from(number).ok()?;
            match (vendor, product) {
                (None, _) => vendor = Some(number),
                (Some(_), None) => product = Some(number),
                _ => return None,
            }
        }
    }
    Some(DeviceIdentity {
        name: name?,
        vendor: vendor?,
        product: product?,
    })
}

/// Why the devices could not be assigned to the output.
#[derive(Debug, Error)]
pub enum KwinError {
    /// KWin is not reachable on the session bus, or `busctl` is not installed.
    #[error("the compositor's input device interface is unavailable: {0}")]
    Unavailable(String),
    /// A call failed on the bus.
    #[error("the compositor rejected an input device call: {0}")]
    Bus(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_sysname_list() {
        let text = r#"as 4 "event8" "event3" "event4" "event10""#;
        assert_eq!(
            parse_string_list(text),
            vec!["event8", "event3", "event4", "event10"]
        );
        assert!(parse_string_list("").is_empty());
        assert!(parse_string_list("as 0").is_empty());
    }

    #[test]
    fn parses_an_identity_reply() {
        let text = "s \"LibreTab pen\"\nu 4660\nu 2\n";
        assert_eq!(
            parse_identity(text),
            Some(DeviceIdentity {
                name: "LibreTab pen".to_owned(),
                vendor: 4660,
                product: 2
            })
        );
    }

    #[test]
    fn a_reply_without_all_three_fields_is_rejected() {
        assert_eq!(parse_identity("s \"LibreTab pen\"\nu 4660\n"), None);
        assert_eq!(parse_identity("s \"LibreTab pen\"\nu 70000\nu 2\n"), None);
        assert_eq!(parse_identity(""), None);
    }

    #[test]
    fn a_device_is_matched_by_name_and_ids() {
        let pen = DeviceId::new("LibreTab pen", 0x1234, 0x0002);
        let ours = DeviceIdentity {
            name: "LibreTab pen".to_owned(),
            vendor: 0x1234,
            product: 0x0002,
        };
        assert!(pen.matches(&ours));

        // Same name, different hardware: never touch it.
        let other_product = DeviceIdentity {
            product: 0x0001,
            ..ours
        };
        assert!(!pen.matches(&other_product));

        // Same ids, different name (a real tablet with our name is unlikely,
        // but the name is part of the identity on purpose).
        let other_name = DeviceIdentity {
            name: "Wacom Intuos".to_owned(),
            vendor: 0x1234,
            product: 0x0002,
        };
        assert!(!pen.matches(&other_name));
    }
}
