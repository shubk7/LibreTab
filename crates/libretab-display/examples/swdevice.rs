//! Own the LibreTab software device from a standalone process.
//!
//! This is the host half of the Windows driver test loop. With no argument it
//! keeps the monitor alive until the process is stopped; `SECONDS` holds it for
//! a bounded time instead. The process must run with administrator access.
//!
//! ```powershell
//! cargo run -p libretab-display --example swdevice -- 120
//! ```

use std::process::ExitCode;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use libretab_display::IddCxDevice;

#[cfg(windows)]
fn main() -> ExitCode {
    let hold_seconds = match hold_seconds() {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };

    let device = match IddCxDevice::create() {
        Ok(device) => device,
        Err(err) => {
            eprintln!("could not create the LibreTab display device: {err}");
            return ExitCode::FAILURE;
        }
    };
    println!("created {:?}", device.instance_id());

    match hold_seconds {
        Some(seconds) => {
            println!("holding the device for {seconds} seconds");
            std::thread::sleep(Duration::from_secs(seconds));
        }
        None => {
            println!("holding the device until this process is stopped");
            loop {
                std::thread::park();
            }
        }
    }

    drop(device);
    println!("closed the device");
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn hold_seconds() -> Result<Option<u64>, String> {
    let mut args = std::env::args().skip(1);
    let Some(value) = args.next() else {
        return Ok(None);
    };
    if args.next().is_some() {
        return Err("usage: swdevice [SECONDS]".into());
    }
    if value == "--help" || value == "-h" {
        return Err("usage: swdevice [SECONDS] (omit SECONDS to hold until stopped)".into());
    }
    let seconds = value
        .parse::<u64>()
        .map_err(|_| format!("invalid hold time {value:?}: expected seconds"))?;
    if seconds == 0 {
        return Err("SECONDS must be greater than zero (or omitted to hold until stopped)".into());
    }
    Ok(Some(seconds))
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("the swdevice example is Windows-only");
    ExitCode::FAILURE
}
