//! `libretab` command-line client for `libretabd`.

mod doctor;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use libretab_core::{
    ActiveSessionInfo, ConnectionState, DaemonStatus, IpcClient, IpcRequest, IpcResponse,
    PeerSummary, PipelineSnapshot, StageTiming, VisibleDevice, default_socket_path,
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
    command: String,
    positional: Vec<String>,
}

impl Args {
    fn parse() -> Result<Option<Self>, String> {
        let mut socket = default_socket_path();
        let mut serial = None;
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
            command: command.unwrap_or_else(|| "status".to_owned()),
            positional,
        }))
    }
}

fn run() -> Result<(), String> {
    let Some(args) = Args::parse()? else {
        return Ok(());
    };

    let socket = args.socket.as_path();
    match args.command.as_str() {
        "status" => print_response(call(socket, IpcRequest::Status)?),
        "devices" => print_response(call(socket, IpcRequest::ListDevices)?),
        "pair" => pair(
            socket,
            args.serial.or_else(|| args.positional.first().cloned()),
        ),
        "connect" => {
            let serial = args.serial.or_else(|| args.positional.first().cloned());
            print_response(call(socket, IpcRequest::Connect { serial })?)
        }
        "disconnect" => print_response(call(socket, IpcRequest::Disconnect)?),
        "unpair" => {
            let selector = args
                .serial
                .or_else(|| args.positional.first().cloned())
                .ok_or_else(|| "usage: libretab unpair <name|serial|fingerprint>".to_owned())?;
            print_response(call(socket, IpcRequest::Unpair { selector })?)
        }
        "shutdown" => print_response(call(socket, IpcRequest::Shutdown)?),
        "doctor" => doctor::run(socket),
        other => Err(format!(
            "unknown command {other:?}\nrun `libretab --help` for the command list"
        )),
    }
}

fn pair(socket: &std::path::Path, serial: Option<String>) -> Result<(), String> {
    let response = call(socket, IpcRequest::Pair { serial })?;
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
        IpcResponse::Devices(devices) => {
            print_devices(&devices);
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
    println!("Host key: {}", status.host_fingerprint);

    if let Some(active) = &status.active {
        print_connected(active);
    }
    if let Some(stats) = status.stats {
        println!(
            "Pipeline: {} captured, {} encoded, {} unchanged, {} dropped, last encode {} us",
            stats.frames_captured,
            stats.frames_encoded,
            stats.frames_skipped_unchanged,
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

fn print_devices(devices: &[VisibleDevice]) {
    if devices.is_empty() {
        println!("No ADB devices.");
        return;
    }
    for device in devices {
        let paired = match (&device.paired_name, &device.paired_fingerprint) {
            (Some(name), Some(fingerprint)) => format!("paired: {name} ({fingerprint})"),
            _ => "not paired".to_owned(),
        };
        let model = device.model.as_deref().unwrap_or("-");
        println!(
            "{}  state={}  model={}  {paired}",
            device.serial, device.state, model
        );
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

fn print_usage() {
    println!(concat!(
        "libretab - LibreTab command-line client\n",
        "\n",
        "Usage: libretab [--socket <PATH>] [--serial <SERIAL>] <COMMAND>\n",
        "\n",
        "Commands:\n",
        "  status                show daemon, session and paired tablets (default)\n",
        "  devices               list tablets visible over ADB\n",
        "  pair [SERIAL]         pair a tablet using the 6-digit code\n",
        "  connect [SERIAL]      reconnect to a paired tablet and stream\n",
        "  disconnect            end the active session\n",
        "  unpair <SELECTOR>     forget a tablet (name, serial, key or prefix)\n",
        "  shutdown              stop libretabd\n",
        "  doctor                check the host environment (modules, permissions, ADB)\n",
        "\n",
        "Options:\n",
        "  --socket <PATH>       daemon IPC socket (default: $XDG_RUNTIME_DIR/libretab/daemon.sock)\n",
        "  --serial <SERIAL>     choose an ADB device when several are connected\n",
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
            frames_skipped_unchanged: 0,
            packets_dropped: 0,
            last_encode_us: 1000,
            latency,
        }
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
