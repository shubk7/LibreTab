//! Mapping from daemon IPC types to the strings and rows the dashboard shows.
//!
//! Kept free of IPC and of the event loop so the formatting rules can be
//! tested without a daemon: `main.rs` only moves these values into Slint.

use libretab_core::{ConnectionState, DaemonStatus, Settings, VisibleDevice};

use crate::{DeviceRow, PeerRow, StageRow};

/// Values for the pairing panel; the code is empty when no challenge is
/// pending, so a stale code can never stay on screen.
pub struct PairingView {
    pub visible: bool,
    pub device: String,
    pub fingerprint: String,
    pub code: String,
}

pub fn pairing_view(challenge: Option<&libretab_core::PairChallenge>) -> PairingView {
    match challenge {
        Some(challenge) => PairingView {
            visible: true,
            device: challenge.device_name.clone(),
            fingerprint: challenge.fingerprint.clone(),
            code: challenge.code.clone(),
        },
        None => PairingView {
            visible: false,
            device: String::new(),
            fingerprint: String::new(),
            code: String::new(),
        },
    }
}

/// One-line daemon state for the header.
pub fn state_text(status: &DaemonStatus) -> String {
    match status.state {
        ConnectionState::Idle => "idle, waiting for a tablet".to_owned(),
        ConnectionState::Pairing => "pairing, waiting for confirmation".to_owned(),
        ConnectionState::Connected => match &status.active {
            Some(active) => format!("streaming to {}", active.peer_name),
            None => "streaming".to_owned(),
        },
    }
}

/// Short state line for the tray menu.
pub fn tray_text(status: &DaemonStatus) -> String {
    match status.state {
        ConnectionState::Idle => "idle".to_owned(),
        ConnectionState::Pairing => "pairing, waiting for confirmation".to_owned(),
        ConnectionState::Connected => match &status.active {
            Some(active) => format!("streaming to {}", active.peer_name),
            None => "streaming".to_owned(),
        },
    }
}

/// SpinBox values for the settings panel (Slint ints are 32-bit).
///
/// The daemon validates its ranges, so a value that does not fit an `i32` is
/// clamped rather than dropped; it can only come from a corrupt status reply.
pub fn settings_fields(settings: &Settings) -> (i32, i32, bool) {
    (
        i32::try_from(settings.bitrate_mbps).unwrap_or(i32::MAX),
        i32::try_from(settings.keyframe_seconds).unwrap_or(i32::MAX),
        settings.duplicate_idle_frames,
    )
}

/// Rows for the "Tablets" panel (ADB and Wi-Fi).
pub fn device_rows(devices: &[VisibleDevice]) -> Vec<DeviceRow> {
    devices
        .iter()
        .map(|device| {
            let paired = device
                .paired_name
                .as_deref()
                .zip(device.paired_fingerprint.as_deref());
            let transport = device.transport.name();
            let detail = match paired {
                Some((name, fingerprint)) => format!(
                    "{}  ·  {transport}  ·  {fingerprint}  ·  paired as {name}",
                    device.id
                ),
                None => format!("{}  ·  {transport}  ·  not paired", device.id),
            };
            DeviceRow {
                // The Slint row calls this `serial`; it holds the transport-
                // prefixed selector the daemon expects back.
                serial: device.id.as_str().into(),
                model: device.model.as_deref().unwrap_or_default().into(),
                state: device.state.as_str().into(),
                detail: detail.into(),
                paired: paired.is_some(),
            }
        })
        .collect()
}

/// Rows for the "Paired tablets" panel.
pub fn peer_rows(status: &DaemonStatus) -> Vec<PeerRow> {
    status
        .paired_peers
        .iter()
        .map(|peer| PeerRow {
            name: peer.name.as_str().into(),
            fingerprint: peer.fingerprint.as_str().into(),
            serial: peer.adb_serial.as_deref().unwrap_or("-").into(),
            paired_at: format_unix_date(peer.paired_at_unix_s).into(),
        })
        .collect()
}

/// Stage latency rows, or nothing until frames have been measured.
pub fn stage_rows(status: &DaemonStatus) -> Vec<StageRow> {
    let Some(stats) = &status.stats else {
        return Vec::new();
    };
    let latency = stats.latency;
    if latency.frames == 0 {
        return Vec::new();
    }
    [
        ("capture", latency.capture),
        ("encode", latency.encode),
        ("queue", latency.queue),
        ("send", latency.send),
    ]
    .into_iter()
    .map(|(name, timing)| StageRow {
        name: name.into(),
        p50: millis(timing.p50_us).into(),
        p95: millis(timing.p95_us).into(),
    })
    .collect()
}

fn millis(us: u32) -> String {
    format!("{:.1} ms", f64::from(us) / 1000.0)
}

/// Active session line.
pub fn session_text(status: &DaemonStatus) -> String {
    match &status.active {
        Some(active) => format!(
            "{}  ·  {}  ·  {}",
            active.peer_name, active.peer_fingerprint, active.transport
        ),
        None => String::new(),
    }
}

/// Backend and mode line.
pub fn stream_text(status: &DaemonStatus) -> String {
    match &status.active {
        Some(active) => format!(
            "{} + {}  ·  {}x{} @ {:.2} Hz",
            active.display_backend,
            active.encoder_backend,
            active.active_mode.width,
            active.active_mode.height,
            f64::from(active.active_mode.refresh_mhz) / 1000.0
        ),
        None => String::new(),
    }
}

/// Pipeline counters line.
pub fn counters_text(status: &DaemonStatus) -> String {
    match status.stats {
        Some(stats) => format!(
            "{} captured  ·  {} encoded  ·  {} repeated  ·  {} unchanged  ·  {} cadence  ·  {} dropped  ·  last encode {:.1} ms",
            stats.frames_captured,
            stats.frames_encoded,
            stats.frames_duplicated,
            stats.frames_skipped_unchanged,
            stats.frames_skipped_cadence,
            stats.packets_dropped,
            f64::from(stats.last_encode_us) / 1000.0
        ),
        None => String::new(),
    }
}

/// UTC calendar date for a Unix timestamp, without pulling in a date crate.
///
/// Pairing dates are informational, so UTC (not the local time zone) is fine
/// and avoids a timezone database dependency.
pub fn format_unix_date(unix_s: u64) -> String {
    let days = i64::try_from(unix_s / 86_400).unwrap_or(i64::MAX);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Convert days since 1970-01-01 to a proleptic Gregorian date.
///
/// This is Howard Hinnant's `civil_from_days` algorithm: shift the epoch to
/// 0000-03-01 so leap days fall at the end of the year, which makes the
/// 400-year cycle arithmetic exact.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11], March = 0
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc_calendar_days() {
        assert_eq!(format_unix_date(0), "1970-01-01");
        assert_eq!(format_unix_date(1_700_000_000), "2023-11-14");
        // Leap day.
        assert_eq!(format_unix_date(1_709_164_800), "2024-02-29");
    }

    #[test]
    fn settings_fit_the_spin_boxes() {
        let settings = Settings {
            bitrate_mbps: 20,
            keyframe_seconds: 2,
            duplicate_idle_frames: false,
        };
        assert_eq!(settings_fields(&settings), (20, 2, false));
    }

    #[test]
    fn stages_are_named_and_in_milliseconds() {
        assert_eq!(millis(6_200), "6.2 ms");
        assert_eq!(millis(0), "0.0 ms");
    }

    #[test]
    fn devices_show_pairing_state() {
        let devices = vec![
            VisibleDevice {
                id: "adb:R52X".to_owned(),
                transport: libretab_core::DeviceTransport::Adb,
                state: "device".to_owned(),
                model: Some("SM-P620".to_owned()),
                paired_name: Some("Galaxy Tab S6 Lite".to_owned()),
                paired_fingerprint: Some("1234abcd".to_owned()),
            },
            VisibleDevice {
                id: "wifi:192.168.1.5:45123".to_owned(),
                transport: libretab_core::DeviceTransport::Wifi,
                state: "discovered".to_owned(),
                model: None,
                paired_name: None,
                paired_fingerprint: None,
            },
        ];

        let rows = device_rows(&devices);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].paired);
        assert!(rows[0].detail.contains("paired as Galaxy Tab S6 Lite"));
        assert!(rows[0].detail.contains("adb"));
        assert_eq!(rows[0].serial.as_str(), "adb:R52X");
        assert_eq!(rows[0].model.as_str(), "SM-P620");
        assert!(!rows[1].paired);
        assert!(rows[1].detail.contains("wifi"));
        assert_eq!(rows[1].serial.as_str(), "wifi:192.168.1.5:45123");
        assert_eq!(rows[1].model.as_str(), "");
        assert!(rows[1].detail.contains("not paired"));
    }
}
