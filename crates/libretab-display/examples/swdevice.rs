//! Own or control the LibreTab software device from a standalone process.
//!
//! With no argument this keeps the monitor alive until the process is stopped.
//! `SECONDS` holds it for a bounded time. `--modes LIST` replaces the driver's
//! default mode list after creation. `--control-only` updates an existing
//! device instead of creating one. `--capture SECONDS` reads the driver's frame
//! ring and prints throughput statistics. Every operation needs administrator
//! access: capture too, because the frame section has the same security
//! descriptor as the control interface.
//!
//! ```powershell
//! cargo run -p libretab-display --example swdevice -- --modes 2000x1200@60,1280x720@59.94
//! cargo run -p libretab-display --example swdevice -- --control-only --modes 1600x900@60
//! cargo run -p libretab-display --example swdevice -- --capture 5
//! ```

#[cfg(windows)]
use std::collections::BTreeSet;
use std::process::ExitCode;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
use libretab_display::{IddCxControl, IddCxDevice, WindowsFrameSource};
#[cfg(windows)]
use libretab_proto::messages::DisplayMode;

#[cfg(windows)]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_usage();
        return ExitCode::SUCCESS;
    }
    let options = match Options::parse(&args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };

    if options.control_only {
        let result = IddCxControl::open()
            .and_then(|control| control.set_modes(options.modes.as_deref().unwrap_or(&[])));
        return match result {
            Ok(()) => {
                println!("updated the existing device's mode list");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("could not update the mode list: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(seconds) = options.capture_seconds {
        return capture(seconds);
    }

    let device = match IddCxDevice::create() {
        Ok(device) => device,
        Err(err) => {
            eprintln!("could not create the LibreTab display device: {err}");
            return ExitCode::FAILURE;
        }
    };
    println!("created {:?}", device.instance_id());

    if let Some(modes) = options.modes.as_deref() {
        if let Err(err) = device.set_modes(modes) {
            eprintln!("could not set the mode list: {err}");
            return ExitCode::FAILURE;
        }
        println!("applied {} display modes", modes.len());
    }

    match options.hold_seconds {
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
#[derive(Default)]
struct Options {
    control_only: bool,
    modes: Option<Vec<DisplayMode>>,
    hold_seconds: Option<u64>,
    capture_seconds: Option<u64>,
}

#[cfg(windows)]
impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--control-only" => options.control_only = true,
                "--capture" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| "--capture needs a number of seconds".to_string())?;
                    let seconds = value
                        .parse::<u64>()
                        .map_err(|_| format!("invalid capture time {value:?}: expected seconds"))?;
                    if seconds == 0 {
                        return Err("--capture must be greater than zero".into());
                    }
                    options.capture_seconds = Some(seconds);
                }
                "--modes" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| "--modes needs a comma-separated list".to_string())?;
                    options.modes = Some(parse_modes(value)?);
                }
                value if value.starts_with('-') => {
                    return Err(format!("unknown option {value:?}"));
                }
                value => {
                    if options.hold_seconds.is_some() {
                        return Err("only one SECONDS argument is allowed".into());
                    }
                    let seconds = value
                        .parse::<u64>()
                        .map_err(|_| format!("invalid hold time {value:?}: expected seconds"))?;
                    if seconds == 0 {
                        return Err("SECONDS must be greater than zero".into());
                    }
                    options.hold_seconds = Some(seconds);
                }
            }
            index += 1;
        }

        if options.control_only {
            if options.modes.is_none() {
                return Err("--control-only requires --modes".into());
            }
            if options.hold_seconds.is_some() {
                return Err("--control-only does not accept SECONDS".into());
            }
            if options.capture_seconds.is_some() {
                return Err("--control-only does not accept --capture".into());
            }
        }
        if options.capture_seconds.is_some() && options.hold_seconds.is_some() {
            return Err("--capture does not accept SECONDS".into());
        }
        Ok(options)
    }
}

#[cfg(windows)]
fn parse_modes(value: &str) -> Result<Vec<DisplayMode>, String> {
    if value.is_empty() {
        return Err("--modes cannot be empty".into());
    }
    value.split(',').map(parse_mode).collect()
}

#[cfg(windows)]
fn parse_mode(value: &str) -> Result<DisplayMode, String> {
    let (size, refresh) = match value.split_once('@') {
        Some((size, refresh)) => (size, refresh),
        None => (value, "60"),
    };
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| format!("invalid mode {value:?}: expected WIDTHxHEIGHT[@HZ]"))?;
    Ok(DisplayMode {
        width: width
            .parse()
            .map_err(|_| format!("invalid width in {value:?}"))?,
        height: height
            .parse()
            .map_err(|_| format!("invalid height in {value:?}"))?,
        refresh_mhz: parse_refresh(refresh)?,
    })
}

#[cfg(windows)]
fn parse_refresh(value: &str) -> Result<u32, String> {
    let (whole, fraction) = match value.split_once('.') {
        Some(parts) => parts,
        None => (value, ""),
    };
    if fraction.len() > 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid refresh rate {value:?}: use at most three decimals"
        ));
    }
    let whole = whole
        .parse::<u32>()
        .map_err(|_| format!("invalid refresh rate {value:?}"))?;
    let fractional_mhz = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<u32>()
            .map_err(|_| format!("invalid refresh rate {value:?}"))?
            * 10_u32.pow(3 - fraction.len() as u32)
    };
    whole
        .checked_mul(1000)
        .and_then(|mhz| mhz.checked_add(fractional_mhz))
        .ok_or_else(|| format!("refresh rate {value:?} is too large"))
}

#[cfg(windows)]
fn capture(seconds: u64) -> ExitCode {
    let control = match IddCxControl::open() {
        Ok(control) => control,
        Err(err) => {
            eprintln!("could not open the control interface: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut source = match WindowsFrameSource::attach(control, Duration::from_secs(10)) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("could not attach to the frame ring: {err}");
            return ExitCode::FAILURE;
        }
    };
    let info = source.info();
    println!(
        "ring generation={} {}x{} refresh={}mHz stride={} slots={} slot_bytes={}",
        info.generation,
        info.width,
        info.height,
        info.refresh_mhz,
        info.stride,
        info.slot_count,
        info.slot_size
    );

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut frames = 0_u64;
    let mut checksums = BTreeSet::new();
    let mut non_zero = 0_usize;
    let started = Instant::now();
    while Instant::now() < deadline {
        match source.next_frame(Duration::from_millis(100)) {
            Ok(Some(frame)) => {
                frames += 1;
                checksums.insert(sample_hash(frame.data));
                non_zero = sample_non_zero(frame.data);
                if frames % 30 == 1 {
                    println!(
                        "frame {frames} pts={}us {}x{}",
                        frame.pts_us, frame.mode.width, frame.mode.height
                    );
                }
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!("capture failed after {frames} frames: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    let fps = if elapsed > 0.0 {
        frames as f64 / elapsed
    } else {
        0.0
    };
    let stats = source.stats();
    let consumer = source.consumer_stats();
    println!(
        "RESULT: captured {frames} frames in {elapsed:.2}s ({fps:.1} fps) at {}x{} with {} distinct samples, {}% non-zero, driver published {} dropped {} (heartbeat seen {}, wakes {}, timeouts {}, retries {})",
        info.width,
        info.height,
        checksums.len(),
        non_zero * 100 / SAMPLE_LIMIT,
        stats.publish_count,
        stats.drop_count,
        stats.heartbeat_seen,
        consumer.wakes,
        consumer.timeouts,
        consumer.retries
    );
    if frames == 0 {
        eprintln!("no frames were delivered");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

// Sampling keeps the capture loop fast enough to measure the ring rather than
// the checksum: a full-frame hash would cost more than the copy.
#[cfg(windows)]
const SAMPLE_STRIDE: usize = 4093;
#[cfg(windows)]
const SAMPLE_LIMIT: usize = 4096;

#[cfg(windows)]
fn sample_hash(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in data.iter().step_by(SAMPLE_STRIDE).take(SAMPLE_LIMIT) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(windows)]
fn sample_non_zero(data: &[u8]) -> usize {
    data.iter()
        .step_by(SAMPLE_STRIDE)
        .take(SAMPLE_LIMIT)
        .filter(|byte| **byte != 0)
        .count()
}

#[cfg(windows)]
fn print_usage() {
    println!(concat!(
        "Usage: swdevice [--control-only] [--modes LIST] [--capture SECONDS] [SECONDS]\n",
        "LIST is WIDTHxHEIGHT[@HZ], comma-separated (for example\n",
        "2000x1200@60,1920x1080@59.94). Omit SECONDS to hold until stopped.\n",
        "--control-only updates an existing device and requires --modes.\n",
        "--capture reads the driver's frame ring for SECONDS and prints statistics."
    ));
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("the swdevice example is Windows-only");
    ExitCode::FAILURE
}
