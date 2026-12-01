//! Write an EDID for a tablet's mode list to stdout.
//!
//! Used by the evdi spike (`spikes/s1-evdi/`) and handy when debugging what a
//! compositor or `edid-decode` makes of the modes we advertise:
//!
//! ```text
//! cargo run -p libretab-display --example edid > /tmp/edid.bin
//! edid-decode --check /tmp/edid.bin
//! ```
//!
//! Arguments are `WIDTHxHEIGHT[@REFRESH_HZ]`, the first one being preferred.
//! With no arguments the Galaxy Tab S6 Lite modes are used.

use std::process::ExitCode;

use libretab_display::build_edid;
use libretab_proto::messages::DisplayMode;

fn main() -> ExitCode {
    let modes = match parse_modes() {
        Ok(modes) => modes,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let Some(&preferred) = modes.first() else {
        eprintln!("at least one mode is required");
        return ExitCode::FAILURE;
    };

    match build_edid("LibreTab", &modes, preferred) {
        Ok(edid) => {
            use std::io::Write as _;
            if let Err(err) = std::io::stdout().write_all(&edid) {
                eprintln!("could not write EDID: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("could not build EDID: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_modes() -> Result<Vec<DisplayMode>, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return Ok(vec![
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
            DisplayMode {
                width: 1280,
                height: 800,
                refresh_mhz: 60_000,
            },
        ]);
    }

    args.iter().map(|arg| parse_mode(arg)).collect()
}

fn parse_mode(arg: &str) -> Result<DisplayMode, String> {
    let (size, refresh_hz) = match arg.split_once('@') {
        Some((size, refresh)) => (
            size,
            refresh.parse::<u32>().map_err(|_| {
                format!("invalid refresh rate in {arg:?}: expected whole hertz, e.g. 60")
            })?,
        ),
        None => (arg, 60),
    };
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| format!("invalid mode {arg:?}: expected WIDTHxHEIGHT[@HZ]"))?;
    let width = width
        .parse::<u16>()
        .map_err(|_| format!("invalid width in {arg:?}"))?;
    let height = height
        .parse::<u16>()
        .map_err(|_| format!("invalid height in {arg:?}"))?;

    Ok(DisplayMode {
        width,
        height,
        refresh_mhz: refresh_hz * 1_000,
    })
}
