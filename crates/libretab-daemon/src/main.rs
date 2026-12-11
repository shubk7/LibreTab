//! `libretabd` binary entry point.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use libretab_core::AdbClient;
use libretab_daemon::{DaemonConfig, DisplayKind};
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("libretabd: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = DaemonConfig::from_env()?;
    let mut args = std::env::args_os().skip(1);

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                print_usage();
                return Ok(());
            }
            Some("--socket") => {
                config.socket_path = PathBuf::from(next_value(&mut args, "--socket")?);
            }
            Some("--data-dir") => {
                config.data_dir = PathBuf::from(next_value(&mut args, "--data-dir")?);
            }
            Some("--adb") => {
                let value = next_value(&mut args, "--adb")?;
                let address = value
                    .to_string_lossy()
                    .parse()
                    .map_err(|_| format!("invalid ADB server address {value:?}"))?;
                config.adb = AdbClient::new(address);
            }
            Some("--no-wifi") => {
                config.wifi = false;
            }
            Some("--display") => {
                let value = next_value(&mut args, "--display")?;
                let value = value.to_string_lossy();
                config.display = DisplayKind::parse(&value).ok_or_else(|| {
                    let backends = if cfg!(windows) {
                        "fake or iddcx"
                    } else {
                        "fake or evdi"
                    };
                    format!("unknown display backend {value:?} (try {backends})")
                })?;
            }
            Some(other) => return Err(format!("unknown argument {other:?}").into()),
            None => return Err("arguments must be valid UTF-8".into()),
        }
    }

    libretab_daemon::run(config)?;
    Ok(())
}

fn next_value(
    args: &mut impl Iterator<Item = OsString>,
    flag: &str,
) -> Result<OsString, Box<dyn std::error::Error>> {
    args.next()
        .ok_or_else(|| format!("{flag} needs a value").into())
}

fn print_usage() {
    // Print the real defaults: Windows uses a named pipe and %LOCALAPPDATA%,
    // so the XDG paths would send Windows users looking for the wrong thing.
    let socket = libretab_core::default_socket_path();
    let data_dir = libretab_core::default_data_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_else(|err| format!("unavailable ({err})"));
    println!(
        concat!(
            "libretabd - LibreTab host daemon\n",
            "\n",
            "Usage: libretabd [OPTIONS]\n",
            "\n",
            "Options:\n",
            "  --socket <PATH>     IPC socket path (default: {})\n",
            "  --data-dir <PATH>   host key and peer store (default: {})\n",
            "  --adb <HOST:PORT>   ADB server address (default: $ADB_SERVER_SOCKET or 127.0.0.1:5037)\n",
            "  --no-wifi           do not browse the LAN for Wi-Fi tablets\n",
        ),
        socket.display(),
        data_dir
    );
    if cfg!(windows) {
        println!(
            "  --display <KIND>    display backend: fake (default) or iddcx (through libretab-display-host)"
        );
    } else {
        println!(
            "  --display <KIND>    display backend: fake (default) or evdi (needs libevdi.so.1 and a node)"
        );
    }
    println!("  -h, --help          show this help");
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}
