//! `libretab doctor`: read-only checks of the host environment.
//!
//! The checks are deliberately standalone: doctor must explain why a stream
//! cannot start even when the daemon is not running yet. Nothing here changes
//! the system (no module loading, no `sudo`, no key generation), and every
//! failure names the fix.

use std::path::Path;

use libretab_core::{
    AdbClient, AdbDeviceState, ConnectionState, IpcClient, IpcRequest, IpcResponse, SETTINGS_FILE,
    Settings, default_data_dir,
};

/// Outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    const fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "FAIL",
        }
    }
}

/// One line of the report.
struct Check {
    level: Level,
    title: &'static str,
    detail: String,
}

impl Check {
    fn ok(title: &'static str, detail: impl Into<String>) -> Self {
        Self {
            level: Level::Ok,
            title,
            detail: detail.into(),
        }
    }

    fn warn(title: &'static str, detail: impl Into<String>) -> Self {
        Self {
            level: Level::Warn,
            title,
            detail: detail.into(),
        }
    }

    fn fail(title: &'static str, detail: impl Into<String>) -> Self {
        Self {
            level: Level::Fail,
            title,
            detail: detail.into(),
        }
    }
}

/// Run every check, print the report, and return an error if any check failed.
///
/// Warnings do not fail the command: a missing daemon or an empty ADB device
/// list is normal before the first run.
pub fn run(socket: &Path) -> Result<(), String> {
    let checks = collect(socket);
    for check in &checks {
        println!(
            "{:<4} {:<18} {}",
            check.level.tag(),
            check.title,
            check.detail
        );
    }

    let failures = checks.iter().filter(|c| c.level == Level::Fail).count();
    let warnings = checks.iter().filter(|c| c.level == Level::Warn).count();
    if failures == 0 {
        if warnings == 0 {
            println!("\nNo problems found.");
        } else {
            println!("\nNo blocking problems found ({warnings} warning(s)).");
        }
        Ok(())
    } else {
        Err(format!("{failures} check(s) failed"))
    }
}

#[cfg(unix)]
fn collect(socket: &Path) -> Vec<Check> {
    let data_dir = default_data_dir();
    vec![
        session_check(env("XDG_SESSION_TYPE").as_deref()),
        compositor_check(env("XDG_CURRENT_DESKTOP").as_deref()),
        evdi_module_check(Path::new("/sys")),
        evdi_add_check(Path::new("/sys")),
        libevdi_check(),
        drm_check(Path::new("/dev/dri")),
        uinput_check(Path::new("/dev/uinput")),
        input_control_check(),
        store_check(),
        settings_check(data_dir.as_deref().ok()),
        daemon_check(socket),
        adb_check(),
    ]
}

/// Windows checks: the display comes from the IddCx helper, so probing its
/// pipe covers what evdi checks cover on Linux.
#[cfg(windows)]
fn collect(socket: &Path) -> Vec<Check> {
    let data_dir = default_data_dir();
    vec![
        display_helper_check(),
        store_check(),
        settings_check(data_dir.as_deref().ok()),
        daemon_check(socket),
        adb_check(),
    ]
}

/// Read an environment variable, treating an empty value as unset.
#[cfg(unix)]
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

#[cfg(unix)]
fn session_check(kind: Option<&str>) -> Check {
    match kind {
        Some(kind) if kind.eq_ignore_ascii_case("wayland") => Check::ok("session", "Wayland"),
        Some(kind) if kind.eq_ignore_ascii_case("x11") => Check::fail(
            "session",
            "X11 is not supported; log in to a Wayland session",
        ),
        Some(kind) => Check::warn(
            "session",
            format!("{kind} is not verified; LibreTab targets Wayland"),
        ),
        None => Check::warn(
            "session",
            "XDG_SESSION_TYPE is not set; assuming a Wayland session",
        ),
    }
}

#[cfg(unix)]
fn compositor_check(desktop: Option<&str>) -> Check {
    let desktop = desktop.unwrap_or("");
    let upper = desktop.to_ascii_uppercase();
    if upper.contains("KDE") {
        Check::ok("compositor", format!("KWin ({desktop})"))
    } else if desktop.is_empty() {
        Check::warn(
            "compositor",
            "XDG_CURRENT_DESKTOP is not set; KWin is the supported compositor",
        )
    } else {
        Check::warn(
            "compositor",
            format!("{desktop} is untested; KWin is the supported compositor"),
        )
    }
}

#[cfg(unix)]
fn evdi_module_check(sys: &Path) -> Check {
    if sys.join("module/evdi").is_dir() {
        Check::ok("evdi module", "loaded")
    } else {
        Check::fail(
            "evdi module",
            "not loaded; install evdi (DKMS) and run `sudo modprobe evdi initial_device_count=1`",
        )
    }
}

#[cfg(unix)]
fn evdi_add_check(sys: &Path) -> Check {
    let add = sys.join("devices/evdi/add");
    if !add.exists() {
        return Check::warn(
            "evdi node creation",
            "/sys/devices/evdi/add is missing (module not loaded)",
        );
    }
    // Opening for write without writing tests the effective permission; the
    // attribute is root-only on a stock system (R-013).
    match std::fs::OpenOptions::new().write(true).open(&add) {
        Ok(_) => Check::ok(
            "evdi node creation",
            "writable; the daemon can add evdi nodes",
        ),
        Err(err) => Check::warn(
            "evdi node creation",
            format!(
                "not writable by this user ({err}); pre-create nodes with initial_device_count"
            ),
        ),
    }
}

#[cfg(unix)]
fn libevdi_check() -> Check {
    match libretab_display::EvdiBackend::new() {
        Ok(_) => Check::ok("libevdi", "libevdi.so.1 loaded"),
        Err(err) => Check::fail(
            "libevdi",
            format!("{err}; set LD_LIBRARY_PATH to use a locally built libevdi"),
        ),
    }
}

#[cfg(unix)]
fn drm_check(dir: &Path) -> Check {
    let mut nodes: Vec<String> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            // `by-path` is a directory of aliases, not a DRM node.
            .filter(|entry| !entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    nodes.sort();
    if nodes.is_empty() {
        return Check::fail(
            "DRM devices",
            "no /dev/dri nodes; is the GPU driver loaded?",
        );
    }
    let readable = nodes
        .iter()
        .filter(|node| std::fs::File::open(dir.join(node)).is_ok())
        .count();
    if readable == 0 {
        Check::fail(
            "DRM devices",
            format!(
                "{} exist but none are readable; check the render/video group membership",
                nodes.join(", ")
            ),
        )
    } else {
        Check::ok(
            "DRM devices",
            format!("{} ({readable} readable)", nodes.join(", ")),
        )
    }
}

#[cfg(windows)]
fn display_helper_check() -> Check {
    use std::time::Duration;

    // Short timeout: doctor must stay responsive, and the helper is local.
    let mut client = match libretab_display::HelperClient::connect(Duration::from_secs(1)) {
        Ok(client) => client,
        Err(err) => {
            return Check::fail(
                "display helper",
                format!("{err}; run libretab-display-host.exe (install.ps1 registers it at logon)"),
            );
        }
    };
    match client.frame_info() {
        Ok(info) if info.generation == 0 => Check::ok(
            "display helper",
            "running; no frame ring yet (the monitor has not presented a frame)",
        ),
        Ok(info) => Check::ok(
            "display helper",
            format!(
                "running; ring {}x{} at {:.1} Hz, {} slots (generation {})",
                info.width,
                info.height,
                f64::from(info.refresh_mhz) / 1000.0,
                info.slot_count,
                info.generation
            ),
        ),
        Err(err) => Check::fail(
            "display helper",
            format!("running but the frame ring query failed: {err}"),
        ),
    }
}

/// Touch and pen injection needs to reach the compositor's device settings.
///
/// The synthetic devices have to be assigned to the virtual output before they
/// can land on it, which happens over KWin's D-Bus interface (ADR-0036) using
/// `kscreen-doctor` for the layout and `busctl` for the call. Both are warnings:
/// video streaming works without input.
#[cfg(unix)]
fn input_control_check() -> Check {
    for tool in ["kscreen-doctor", "busctl"] {
        if !in_path(tool) {
            return Check::warn(
                "input (compositor)",
                format!(
                    "{tool} is not installed; touch and pen need it to find the virtual output"
                ),
            );
        }
    }
    let query = std::process::Command::new("busctl")
        .args([
            "--user",
            "get-property",
            "org.kde.KWin",
            "/org/kde/KWin/InputDevice",
            "org.kde.KWin.InputDeviceManager",
            "devicesSysNames",
        ])
        .output();
    match query {
        Ok(output) if output.status.success() => Check::ok(
            "input (compositor)",
            "KWin exposes its input devices; touch and pen can be assigned to the virtual output",
        ),
        Ok(_) => Check::warn(
            "input (compositor)",
            "KWin did not answer on the session bus; touch and pen follow the active output or the internal panel",
        ),
        Err(err) => Check::warn(
            "input (compositor)",
            format!("the session bus is unavailable: {err}"),
        ),
    }
}

/// Whether `tool` can be found in `PATH`.
///
/// Used instead of running the tool: `kscreen-doctor` has no `--version`, and a
/// check must not start a compositor query with side effects.
#[cfg(unix)]
fn in_path(tool: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(tool).is_file())
}

/// Touch and pen injection needs write access to `/dev/uinput`.
///
/// Opening the node does not create a device, so this is a read-only probe.
/// A missing rule is a warning, not a failure: video streaming works without
/// input, and doctor already explains how to install the rule.
fn uinput_check(node: &Path) -> Check {
    match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)
    {
        Ok(_) => Check::ok("input (uinput)", "/dev/uinput is writable"),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Check::warn(
            "input (uinput)",
            "install packaging/linux/60-libretab.rules (grants the seat user access), then udevadm control --reload",
        ),
        Err(err) => Check::warn(
            "input (uinput)",
            format!(
                "/dev/uinput is not usable: {err}; load the uinput module to enable touch and pen"
            ),
        ),
    }
}

fn store_check() -> Check {
    let dir = match default_data_dir() {
        Ok(dir) => dir,
        Err(err) => return Check::fail("data directory", format!("{err}")),
    };
    if !dir.exists() {
        return Check::warn(
            "data directory",
            format!("{} not created yet (created on first start)", dir.display()),
        );
    }
    store_permissions(&dir)
}

#[cfg(unix)]
fn store_permissions(dir: &Path) -> Check {
    use std::os::unix::fs::PermissionsExt;

    let Ok(metadata) = std::fs::metadata(dir) else {
        return Check::fail(
            "data directory",
            format!("cannot inspect {}", dir.display()),
        );
    };
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Check::fail(
            "data directory",
            format!(
                "{} is accessible to other users (mode {mode:o}); run `chmod 700`",
                dir.display()
            ),
        );
    }
    if dir.join("host.key").exists() {
        Check::ok(
            "data directory",
            format!("{} (mode {mode:o})", dir.display()),
        )
    } else {
        Check::warn(
            "data directory",
            format!(
                "{} has no host key yet; the daemon creates it",
                dir.display()
            ),
        )
    }
}

#[cfg(not(unix))]
fn store_permissions(dir: &Path) -> Check {
    Check::ok("data directory", dir.display().to_string())
}

/// Parse the settings file the daemon would read, without writing anything.
///
/// A broken file stops the next daemon start, so report it here while the
/// daemon is still up (or before the first run) with the parser's line.
fn settings_check(data_dir: Option<&Path>) -> Check {
    let Some(dir) = data_dir else {
        return Check::warn("settings", "cannot determine the data directory");
    };
    let path = dir.join(SETTINGS_FILE);
    if !path.exists() {
        return Check::ok(
            "settings",
            format!("defaults ({} not created yet)", path.display()),
        );
    }
    match Settings::load(dir) {
        Ok(settings) => Check::ok(
            "settings",
            format!(
                "{} Mbit/s, keyframe every {} s, duplicate idle frames {} ({})",
                settings.bitrate_mbps,
                settings.keyframe_seconds,
                if settings.duplicate_idle_frames {
                    "on"
                } else {
                    "off"
                },
                path.display()
            ),
        ),
        Err(err) => Check::fail("settings", format!("{err}; fix or delete the file")),
    }
}

fn daemon_check(socket: &Path) -> Check {
    let Ok(mut client) = IpcClient::connect(socket) else {
        return Check::warn(
            "daemon",
            format!(
                "not running at {}; start it with `libretabd`",
                socket.display()
            ),
        );
    };
    match client.call(&IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => {
            let state = match status.state {
                ConnectionState::Idle => "idle".to_owned(),
                ConnectionState::Pairing => "waiting for pairing".to_owned(),
                ConnectionState::Connected => match &status.active {
                    Some(active) => format!("streaming to {}", active.peer_name),
                    None => "streaming".to_owned(),
                },
            };
            Check::ok(
                "daemon",
                format!(
                    "running at {}, {state}, protocol {}",
                    socket.display(),
                    status.protocol_version
                ),
            )
        }
        Ok(_) => Check::warn("daemon", "unexpected reply to a status request"),
        Err(err) => Check::warn("daemon", format!("running but IPC failed: {err}")),
    }
}

fn adb_check() -> Check {
    let client = match AdbClient::from_env() {
        Ok(client) => client,
        Err(err) => return Check::fail("ADB", format!("bad ADB_SERVER_SOCKET: {err}")),
    };
    match client.devices() {
        Err(err) => Check::warn(
            "ADB",
            format!(
                "server not reachable at {} ({err}); USB streaming needs `adb start-server`",
                client.address()
            ),
        ),
        Ok(devices) if devices.is_empty() => {
            Check::warn("ADB", "server reachable, no devices connected")
        }
        Ok(devices) => Check::ok(
            "ADB",
            devices
                .iter()
                .map(|device| format!("{} ({})", device.serial, adb_state(&device.state)))
                .collect::<Vec<_>>()
                .join(", "),
        ),
    }
}

fn adb_state(state: &AdbDeviceState) -> &str {
    match state {
        AdbDeviceState::Device => "device",
        AdbDeviceState::Offline => "offline",
        AdbDeviceState::Unauthorized => "unauthorized",
        AdbDeviceState::Other(other) => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!("libretab-doctor-{name}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[cfg(unix)]
    #[test]
    fn accepts_only_wayland_sessions() {
        assert_eq!(session_check(Some("wayland")).level, Level::Ok);
        assert_eq!(session_check(Some("x11")).level, Level::Fail);
        assert_eq!(session_check(Some("tty")).level, Level::Warn);
        assert_eq!(session_check(None).level, Level::Warn);
    }

    #[cfg(unix)]
    #[test]
    fn kwin_is_the_supported_compositor() {
        assert_eq!(compositor_check(Some("KDE")).level, Level::Ok);
        assert_eq!(compositor_check(Some("GNOME")).level, Level::Warn);
        assert_eq!(compositor_check(None).level, Level::Warn);
    }

    #[cfg(unix)]
    #[test]
    fn detects_the_evdi_module_and_node_permissions() {
        let sys = temp_dir("evdi");
        assert_eq!(evdi_module_check(&sys).level, Level::Fail);

        std::fs::create_dir_all(sys.join("module/evdi")).expect("fake module");
        assert_eq!(evdi_module_check(&sys).level, Level::Ok);

        assert_eq!(evdi_add_check(&sys).level, Level::Warn, "no add node");
        std::fs::create_dir_all(sys.join("devices/evdi")).expect("fake devices");
        std::fs::write(sys.join("devices/evdi/add"), b"").expect("fake add node");
        assert_eq!(evdi_add_check(&sys).level, Level::Ok, "writable node");

        let _ = std::fs::remove_dir_all(&sys);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_group_or_world_accessible_data_directories() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("store");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
            .expect("loosen permissions");
        assert_eq!(store_permissions(&dir).level, Level::Fail);

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .expect("tighten permissions");
        assert_eq!(
            store_permissions(&dir).level,
            Level::Warn,
            "no host key yet"
        );

        std::fs::write(dir.join("host.key"), b"placeholder").expect("fake key");
        assert_eq!(store_permissions(&dir).level, Level::Ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_are_parsed_without_writing() {
        let dir = temp_dir("settings");
        let check = settings_check(Some(&dir));
        assert_eq!(check.level, Level::Ok, "missing file means defaults");
        assert!(check.detail.contains("defaults"));

        std::fs::write(
            dir.join(SETTINGS_FILE),
            "bitrate_mbps = 20\nkeyframe_seconds = 2\n",
        )
        .expect("write settings");
        let check = settings_check(Some(&dir));
        assert_eq!(check.level, Level::Ok);
        assert!(check.detail.contains("20 Mbit/s"));

        std::fs::write(dir.join(SETTINGS_FILE), "bitrate_mbps = 0\n").expect("write settings");
        let check = settings_check(Some(&dir));
        assert_eq!(check.level, Level::Fail, "out of range blocks the daemon");

        assert_eq!(settings_check(None).level, Level::Warn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn reports_drm_nodes() {
        let dir = temp_dir("drm");
        assert_eq!(drm_check(&dir).level, Level::Fail, "empty directory");
        std::fs::write(dir.join("card0"), b"").expect("fake card");
        std::fs::write(dir.join("renderD128"), b"").expect("fake render node");
        std::fs::create_dir(dir.join("by-path")).expect("fake aliases");
        let check = drm_check(&dir);
        assert_eq!(check.level, Level::Ok);
        assert!(check.detail.contains("card0"));
        assert!(check.detail.contains("renderD128"));
        assert!(
            !check.detail.contains("by-path"),
            "directories are not DRM nodes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
