//! `libretab` command-line client for `libretabd`.

mod doctor;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use libretab_core::{
    ActiveSessionInfo, ConnectionState, DaemonStatus, DeviceTarget, IpcClient, IpcRequest,
    IpcResponse, PeerSummary, PipelineSnapshot, Settings, StageTiming, VisibleDevice,
    default_socket_path,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("libretab: {err}");
            ExitCode::FAILURE
        }
    }
}

struct Args {
    socket: PathBuf,
    serial: Option<String>,
    /// `--wifi` address for `pair`/`connect`.
    wifi: Option<String>,
    /// `--bitrate-mbps` for the `settings` command.
    bitrate_mbps: Option<u32>,
    /// `--keyframe-seconds` for the `settings` command.
    keyframe_seconds: Option<u32>,
    /// `--duplicate-idle-frames` for the `settings` command.
    duplicate_idle_frames: Option<bool>,
    command: String,
    positional: Vec<String>,
}

impl Args {
    fn parse() -> Result<Option<Self>, String> {
        let mut socket = default_socket_path();
        let mut serial = None;
        let mut wifi = None;
        let mut bitrate_mbps = None;
        let mut keyframe_seconds = None;
        let mut duplicate_idle_frames = None;
        let mut command = None;
        let mut positional = Vec::new();
        let mut args = std::env::args_os().skip(1);

        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => {
                    print_usage();
                    return Ok(None);
                }
                Some("--socket") => {
                    socket = PathBuf::from(next_value(&mut args, "--socket")?);
                }
                Some("--serial") => {
                    serial = Some(value_string(next_value(&mut args, "--serial")?)?);
                }
                Some("--wifi") => {
                    wifi = Some(value_string(next_value(&mut args, "--wifi")?)?);
                }
                Some("--bitrate-mbps") => {
                    bitrate_mbps = Some(number_value(&mut args, "--bitrate-mbps")?);
                }
                Some("--keyframe-seconds") => {
                    keyframe_seconds = Some(number_value(&mut args, "--keyframe-seconds")?);
                }
                Some("--duplicate-idle-frames") => {
                    duplicate_idle_frames = Some(bool_value(&mut args, "--duplicate-idle-frames")?);
                }
                Some(flag) if flag.starts_with('-') => {
                    return Err(format!("unknown option {flag:?}"));
                }
                Some(value) => {
                    if command.is_none() {
                        command = Some(value.to_owned());
                    } else {
                        positional.push(value.to_owned());
                    }
                }
                None => return Err("arguments must be valid UTF-8".to_owned()),
            }
        }

        Ok(Some(Self {
            socket,
            serial,
            wifi,
            bitrate_mbps,
            keyframe_seconds,
            duplicate_idle_frames,
            command: command.unwrap_or_else(|| "status".to_owned()),
            positional,
        }))
    }

    /// Resolve `--wifi`, `--serial` and a positional selector to a target.
    fn target(&self) -> Result<DeviceTarget, String> {
        if let Some(address) = &self.wifi {
            if self.serial.is_some() {
                return Err("--wifi and --serial cannot be combined".to_owned());
            }
            return Ok(DeviceTarget::Wifi {
                address: address.clone(),
            });
        }
        if let Some(serial) = &self.serial {
            return Ok(DeviceTarget::Adb {
                serial: Some(serial.clone()),
            });
        }
        Ok(DeviceTarget::parse(
            self.positional.first().map(String::as_str),
        ))
    }
}

fn run() -> Result<(), String> {
    let Some(args) = Args::parse()? else {
        return Ok(());
    };

    let socket = args.socket.as_path();
    let changes_settings = args.bitrate_mbps.is_some()
        || args.keyframe_seconds.is_some()
        || args.duplicate_idle_frames.is_some();
    if changes_settings && args.command != "settings" {
        return Err(
            "--bitrate-mbps, --keyframe-seconds and --duplicate-idle-frames only apply to the \
             `settings` command"
                .to_owned(),
        );
    }
    match args.command.as_str() {
        "status" => print_response(call(socket, IpcRequest::Status)?),
        "devices" => print_response(call(socket, IpcRequest::ListDevices)?),
        "pair" => pair(socket, args.target()?),
        "connect" => print_response(call(
            socket,
            IpcRequest::Connect {
                target: args.target()?,
            },
        )?),
        "disconnect" => print_response(call(socket, IpcRequest::Disconnect)?),
        "unpair" => {
            let selector = args
                .serial
                .or_else(|| args.positional.first().cloned())
                .ok_or_else(|| "usage: libretab unpair <name|serial|fingerprint>".to_owned())?;
            print_response(call(socket, IpcRequest::Unpair { selector })?)
        }
        "settings" => settings(
            socket,
            args.bitrate_mbps,
            args.keyframe_seconds,
            args.duplicate_idle_frames,
        ),
        "shutdown" => print_response(call(socket, IpcRequest::Shutdown)?),
        "doctor" => doctor::run(socket),
        other => Err(format!(
            "unknown command {other:?}\nrun `libretab --help` for the command list"
        )),
    }
}

/// Show the streaming settings, or replace the given fields and show the reply.
fn settings(
    socket: &std::path::Path,
    bitrate_mbps: Option<u32>,
    keyframe_seconds: Option<u32>,
    duplicate_idle_frames: Option<bool>,
) -> Result<(), String> {
    let current = match call(socket, IpcRequest::Status)? {
        IpcResponse::Status(status) => status.settings,
        other => return print_response(other),
    };

    if bitrate_mbps.is_none() && keyframe_seconds.is_none() && duplicate_idle_frames.is_none() {
        println!("{}", settings_line(&current));
        return Ok(());
    }

    // Unspecified flags keep their current value: the daemon replaces the
    // whole struct, so the client has to merge before sending.
    let next = Settings {
        bitrate_mbps: bitrate_mbps.unwrap_or(current.bitrate_mbps),
        keyframe_seconds: keyframe_seconds.unwrap_or(current.keyframe_seconds),
        duplicate_idle_frames: duplicate_idle_frames.unwrap_or(current.duplicate_idle_frames),
    };
    print_response(call(socket, IpcRequest::SetSettings { settings: next })?)
}

fn settings_line(settings: &Settings) -> String {
    format!(
        "Settings: {} Mbit/s, keyframe every {} s, duplicate idle frames {}",
        settings.bitrate_mbps,
        settings.keyframe_seconds,
        if settings.duplicate_idle_frames {
            "on"
        } else {
            "off"
        }
    )
}

fn pair(socket: &std::path::Path, target: DeviceTarget) -> Result<(), String> {
    let response = call(socket, IpcRequest::Pair { target })?;
    let IpcResponse::PairChallenge(challenge) = response else {
        return print_response(response);
    };

    println!(
        "Pairing with {} ({}).",
        challenge.device_name, challenge.fingerprint
    );
    println!("Code on both screens: {}", challenge.code);
    print!("Do the codes match? [y/N] ");
    io::stdout()
        .flush()
        .map_err(|err| format!("could not write prompt: {err}"))?;

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("could not read confirmation: {err}"))?;
    let accept = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !accept {
        println!("Rejected; no key was stored.");
    }

    let response = call(
        socket,
        IpcRequest::ConfirmPair {
            pairing_id: challenge.pairing_id,
            accept,
        },
    )?;
    print_response(response)
}

fn call(socket: &std::path::Path, request: IpcRequest) -> Result<IpcResponse, String> {
    let mut client = IpcClient::connect(socket).map_err(|err| {
        format!(
            "cannot reach libretabd at {}: {err}\nstart it with `libretabd`",
            socket.display()
        )
    })?;
    client
        .call(&request)
        .map_err(|err| format!("daemon IPC failed: {err}"))
}

fn print_response(response: IpcResponse) -> Result<(), String> {
    match response {
        IpcResponse::Error { message } => Err(message),
        IpcResponse::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        IpcResponse::Status(status) => {
            print_status(&status);
            Ok(())
        }
        IpcResponse::Devices { devices, warnings } => {
            print_devices(&devices, &warnings);
            Ok(())
        }
        IpcResponse::Connected(info) => {
            print_connected(&info);
            Ok(())
        }
        IpcResponse::PairChallenge(challenge) => {
            println!(
                "Pairing code for {}: {}",
                challenge.device_name, challenge.code
            );
            Ok(())
        }
    }
}

fn print_status(status: &DaemonStatus) {
    println!(
        "Daemon:   {}",
        match status.state {
            ConnectionState::Idle => "idle",
            ConnectionState::Pairing => "waiting for pairing confirmation",
            ConnectionState::Connected => "streaming",
        }
    );
    println!("Protocol: {}", status.protocol_version);
    println!("Display:  {}", status.display_backend);
    println!("{}", settings_line(&status.settings));
    println!("Host key: {}", status.host_fingerprint);

    if let Some(active) = &status.active {
        print_connected(active);
    }
    if let Some(stats) = status.stats {
        println!(
            "Pipeline: {} captured, {} encoded, {} repeated, {} unchanged, {} cadence, {} dropped, last encode {} us",
            stats.frames_captured,
            stats.frames_encoded,
            stats.frames_duplicated,
            stats.frames_skipped_unchanged,
            stats.frames_skipped_cadence,
            stats.packets_dropped,
            stats.last_encode_us
        );
        print_latency(&stats);
    }

    if status.paired_peers.is_empty() {
        println!("Paired tablets: none");
    } else {
        println!("Paired tablets ({}):", status.paired_peers.len());
        for peer in &status.paired_peers {
            print_peer(peer);
        }
    }

    if let Some(err) = &status.last_error {
        println!("Last error: {err}");
    }
}

/// Print the rolling host-side stage timings as median / p95 milliseconds.
///
/// The capture figure is the wait for the compositor to deliver a frame, so it
/// approximates the frame period; it is the number to watch when the stream
/// runs below the output's refresh rate.
fn print_latency(stats: &PipelineSnapshot) {
    if let Some(text) = format_latency(stats) {
        println!("{text}");
    }
}

fn format_latency(stats: &PipelineSnapshot) -> Option<String> {
    let latency = stats.latency;
    if latency.frames == 0 {
        return None;
    }
    let mut lines = vec![format!(
        "Latency over the last {} encoded frames (p50 / p95):",
        latency.frames
    )];
    lines.push(stage_line(
        "capture",
        latency.capture,
        "waiting for a compositor frame",
    ));
    lines.push(stage_line("encode", latency.encode, ""));
    lines.push(stage_line("queue", latency.queue, ""));
    lines.push(stage_line("send", latency.send, ""));
    Some(lines.join("\n"))
}

fn stage_line(name: &str, timing: StageTiming, note: &str) -> String {
    let note = if note.is_empty() {
        String::new()
    } else {
        format!("  ({note})")
    };
    format!(
        "  {name:<7} {:6.1} / {:6.1} ms{note}",
        f64::from(timing.p50_us) / 1000.0,
        f64::from(timing.p95_us) / 1000.0,
    )
}

fn print_connected(active: &ActiveSessionInfo) {
    println!(
        "Session:  {} ({}) over {}",
        active.peer_name, active.peer_fingerprint, active.transport
    );
    println!(
        "Stream:   {} + {} at {}x{} @ {:.2} Hz",
        active.display_backend,
        active.encoder_backend,
        active.active_mode.width,
        active.active_mode.height,
        f64::from(active.active_mode.refresh_mhz) / 1000.0
    );
}

fn print_peer(peer: &PeerSummary) {
    let serial = peer.adb_serial.as_deref().unwrap_or("-");
    println!(
        "  {}  {}  serial {}  paired at unix {}",
        peer.name, peer.fingerprint, serial, peer.paired_at_unix_s
    );
}

fn print_devices(devices: &[VisibleDevice], warnings: &[String]) {
    if devices.is_empty() {
        println!("No tablets found.");
    }
    for device in devices {
        let paired = match (&device.paired_name, &device.paired_fingerprint) {
            (Some(name), Some(fingerprint)) => format!("paired: {name} ({fingerprint})"),
            _ => "not paired".to_owned(),
        };
        let model = device.model.as_deref().unwrap_or("-");
        let transport = device.transport.name();
        println!(
            "{}  [{transport}] state={}  model={}  {paired}",
            device.id, device.state, model
        );
    }
    for warning in warnings {
        println!("warning: {warning}");
    }
}

fn next_value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<OsString, String> {
    args.next().ok_or_else(|| format!("{flag} needs a value"))
}

fn value_string(value: OsString) -> Result<String, String> {
    value
        .into_string()
        .map_err(|_| "arguments must be valid UTF-8".to_owned())
}

fn number_value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<u32, String> {
    next_value(args, flag)?
        .to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("{flag} needs a whole number"))
}

fn bool_value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<bool, String> {
    next_value(args, flag)?
        .to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("{flag} needs `true` or `false`"))
}

fn print_usage() {
    println!(concat!(
        "libretab - LibreTab command-line client\n",
        "\n",
        "Usage: libretab [--socket <PATH>] [--serial <SERIAL> | --wifi <ADDR>] <COMMAND>\n",
        "\n",
        "Commands:\n",
        "  status                show daemon, session and paired tablets (default)\n",
        "  devices               list tablets visible over ADB and Wi-Fi\n",
        "  pair [SELECTOR]       pair a tablet using the 6-digit code\n",
        "  connect [SELECTOR]    reconnect to a paired tablet and stream\n",
        "  disconnect            end the active session\n",
        "  unpair <SELECTOR>     forget a tablet (name, serial, key or prefix)\n",
        "  settings [--bitrate-mbps N] [--keyframe-seconds N]\n",
        "                        show streaming settings, or change them (next session)\n",
        "  shutdown              stop libretabd\n",
        "  doctor                check the host environment (modules, permissions, ADB)\n",
        "\n",
        "Options:\n",
        "  --socket <PATH>       daemon IPC socket (default: $XDG_RUNTIME_DIR/libretab/daemon.sock)\n",
        "  --serial <SERIAL>     choose an ADB device when several are connected\n",
        "  --wifi <HOST:PORT>    reach a tablet over Wi-Fi (address shown in the app)\n",
        "  --bitrate-mbps <N>    target video bitrate for `settings` (1-100)\n",
        "  --keyframe-seconds <N>\n",
        "                        seconds between keyframes for `settings` (1-30)\n",
        "  --duplicate-idle-frames <true|false>\n",
        "                        repeat the last frame while the screen is static\n",
        "  -h, --help            show this help"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretab_core::LatencySnapshot;

    fn snapshot(latency: LatencySnapshot) -> PipelineSnapshot {
        PipelineSnapshot {
            frames_captured: 1,
            frames_encoded: 1,
            frames_duplicated: 0,
            frames_skipped_unchanged: 0,
            frames_skipped_cadence: 0,
            packets_dropped: 0,
            last_encode_us: 1000,
            latency,
        }
    }

    #[test]
    fn settings_line_shows_all_values() {
        let settings = Settings {
            bitrate_mbps: 20,
            keyframe_seconds: 2,
            duplicate_idle_frames: true,
        };
        assert_eq!(
            settings_line(&settings),
            "Settings: 20 Mbit/s, keyframe every 2 s, duplicate idle frames on"
        );
    }

    #[test]
    fn latency_is_hidden_until_frames_are_measured() {
        assert_eq!(format_latency(&snapshot(LatencySnapshot::default())), None);
    }

    #[test]
    fn latency_lists_every_stage_in_milliseconds() {
        let text = format_latency(&snapshot(LatencySnapshot {
            capture: StageTiming {
                p50_us: 16_500,
                p95_us: 21_000,
            },
            encode: StageTiming {
                p50_us: 6_100,
                p95_us: 8_200,
            },
            queue: StageTiming {
                p50_us: 30,
                p95_us: 90,
            },
            send: StageTiming {
                p50_us: 900,
                p95_us: 1_500,
            },
            frames: 128,
        }))
        .expect("latency text");

        assert!(text.starts_with("Latency over the last 128 encoded frames"));
        assert!(text.contains("capture   16.5 /   21.0 ms"));
        assert!(text.contains("encode     6.1 /    8.2 ms"));
        assert!(text.contains("queue      0.0 /    0.1 ms"));
        assert!(text.contains("send       0.9 /    1.5 ms"));
    }
}
