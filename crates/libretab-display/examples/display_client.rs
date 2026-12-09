//! Capture frames through the privileged display helper (unprivileged client).
//!
//! Unlike `swdevice --capture`, this example never opens the driver's control
//! interface or the administrator-only frame section. It connects to
//! `libretab-display-host` over its local pipe, creates a virtual output and
//! receives the ring as handles duplicated into this process (ADR-0034). It is
//! the daemon's path in miniature, and the VM `helper` stage runs it from a
//! limited scheduled task.
//!
//! ```powershell
//! cargo run -p libretab-display --example display_client -- --seconds 5 --modes 2000x1200@60,1920x1080@60
//! ```

#[cfg(windows)]
use std::collections::BTreeSet;
use std::process::ExitCode;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
use libretab_display::{DisplayBackend, WindowsDisplayBackend};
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

    let mut backend = match WindowsDisplayBackend::connect(Duration::from_secs(10)) {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("could not reach the LibreTab display helper: {err}");
            return ExitCode::FAILURE;
        }
    };

    let preferred = options.modes[0];
    let id = match backend.create_output("LibreTab", &options.modes, preferred) {
        Ok(id) => id,
        Err(err) => {
            eprintln!("could not create the virtual output: {err}");
            return ExitCode::FAILURE;
        }
    };

    let deadline = Instant::now() + Duration::from_secs(options.seconds);
    let started = Instant::now();
    let mut frames = 0_u64;
    let mut checksums = BTreeSet::new();
    let mut last_mode = None;
    let mut non_zero = 0_usize;
    while Instant::now() < deadline {
        match backend.next_frame(id, Duration::from_millis(100)) {
            Ok(Some(frame)) => {
                frames += 1;
                checksums.insert(sample_hash(frame.data));
                non_zero = sample_non_zero(frame.data);
                last_mode = Some(frame.mode);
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

    let Some(mode) = last_mode else {
        eprintln!("the helper delivered no frames in {} s", options.seconds);
        return ExitCode::FAILURE;
    };
    let elapsed = started.elapsed().as_secs_f64();
    let fps = if elapsed > 0.0 {
        frames as f64 / elapsed
    } else {
        0.0
    };
    println!(
        "RESULT: backend=iddcx geometry={}x{}@{} captured {frames} frames in {elapsed:.2}s ({fps:.1} fps) with {} distinct samples, {}% non-zero",
        mode.width,
        mode.height,
        mode.refresh_mhz,
        checksums.len(),
        non_zero * 100 / SAMPLE_LIMIT
    );
    ExitCode::SUCCESS
}

#[cfg(windows)]
#[derive(Debug)]
struct Options {
    seconds: u64,
    modes: Vec<DisplayMode>,
}

#[cfg(windows)]
impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            seconds: 5,
            modes: vec![
                DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000,
                },
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
            ],
        };
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--seconds" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| "--seconds needs a number".to_string())?;
                    options.seconds = value
                        .parse()
                        .map_err(|_| format!("invalid seconds {value:?}"))?;
                }
                "--modes" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| "--modes needs a comma-separated list".to_string())?;
                    options.modes = parse_modes(value)?;
                }
                value => return Err(format!("unknown option {value:?}")),
            }
            index += 1;
        }
        if options.seconds == 0 {
            return Err("--seconds must be greater than zero".into());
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

// Sampling keeps the capture loop fast enough to measure the transport rather
// than the checksum: a full-frame hash would cost more than the copy.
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
        "Usage: display_client [--seconds N] [--modes LIST]\n",
        "LIST is WIDTHxHEIGHT[@HZ], comma-separated; the first mode is preferred.\n",
        "Connects to libretab-display-host and captures through duplicated handles."
    ));
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("display_client is a Windows-only example");
    ExitCode::FAILURE
}
