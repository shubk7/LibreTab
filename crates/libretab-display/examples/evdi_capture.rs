//! Stream a real evdi output for a few seconds and report capture cost.
//!
//! Linux-only, needs the evdi kernel module and a running compositor. The
//! desktop gains a virtual monitor while this runs:
//!
//! ```text
//! LD_LIBRARY_PATH=/path/to/evdi/library cargo run -p libretab-display \
//!     --example evdi_capture -- 10 /tmp/evdi-frame.ppm
//! ```

#![cfg(unix)]

use std::process::ExitCode;
use std::time::{Duration, Instant};

use libretab_display::{DisplayBackend, EvdiBackend, PixelFormat};
use libretab_proto::messages::DisplayMode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = args
        .first()
        .and_then(|arg| arg.parse::<u64>().ok())
        .unwrap_or(10);
    let ppm_path = args.get(1);

    let modes = vec![DisplayMode {
        width: 2000,
        height: 1200,
        refresh_mhz: 60_000,
    }];

    let mut backend = match EvdiBackend::new() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let id = match backend.create_output("LibreTab", &modes, modes[0]) {
        Ok(id) => id,
        Err(err) => {
            eprintln!("could not create an evdi output: {err}");
            return ExitCode::FAILURE;
        }
    };

    println!("evdi: connected, streaming for {seconds} s (watch KDE display settings)");

    let started = Instant::now();
    let deadline = started + Duration::from_secs(seconds);
    let mut frames = 0u64;
    let mut dirty_pixels = 0u64;
    let mut wrote_ppm = false;
    let mut last_report = Duration::ZERO;

    while Instant::now() < deadline {
        let frame = match backend.next_frame(id, Duration::from_millis(500)) {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(err) => {
                eprintln!("capture failed: {err}");
                let _ = backend.destroy_output(id);
                return ExitCode::FAILURE;
            }
        };
        frames += 1;
        dirty_pixels += frame
            .dirty_rects
            .iter()
            .map(|rect| u64::from(rect.width) * u64::from(rect.height))
            .sum::<u64>();

        if frames == 1 {
            // Recording the format makes it visible which byte order the
            // compositor handed us (BGRA on llvmpipe, RGBA on Intel).
            println!(
                "evdi: first frame {}x{} {:?}, stride {}",
                frame.mode.width, frame.mode.height, frame.format, frame.stride
            );
        }

        // A heartbeat, so a caller that kills us mid-stream can still tell
        // from the log that frames were arriving during its measurement.
        let elapsed = started.elapsed();
        if elapsed >= last_report + Duration::from_secs(2) {
            last_report = elapsed;
            println!("evdi: {:>3}s {frames} frames so far", elapsed.as_secs());
        }

        if let (Some(path), false) = (ppm_path, wrote_ppm) {
            if let Err(err) = write_ppm(path, &frame) {
                eprintln!("could not write {path}: {err}");
            } else {
                println!(
                    "evdi: wrote {path} ({}x{})",
                    frame.mode.width, frame.mode.height
                );
            }
            wrote_ppm = true;
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    let mode = backend.active_mode(id).expect("output exists");
    println!(
        "evdi: {frames} frames in {elapsed:.2} s ({:.1} fps), mode {mode:?}",
        frames as f64 / elapsed
    );
    if let Some(mode) = mode {
        let full = f64::from(mode.width) * f64::from(mode.height);
        println!(
            "evdi: dirty area averages {:.1}% of a frame",
            if frames > 0 {
                dirty_pixels as f64 * 100.0 / (frames as f64 * full)
            } else {
                0.0
            }
        );
    }
    println!("evdi: process CPU time was {} s", cpu_seconds());

    if let Err(err) = backend.destroy_output(id) {
        eprintln!("could not destroy the output: {err}");
        return ExitCode::FAILURE;
    }
    if frames == 0 {
        eprintln!("evdi: no frames arrived; the compositor may not have enabled the output");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn cpu_seconds() -> String {
    // getrusage would need libc; /proc/self/stat is fine for a Linux example.
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let ticks: u64 = stat
        .split_whitespace()
        .skip(13)
        .take(2)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum();
    format!("{:.3}", ticks as f64 / 100.0)
}

fn write_ppm(path: &str, frame: &libretab_display::CapturedFrame<'_>) -> std::io::Result<()> {
    use std::io::Write as _;

    let mut file = std::fs::File::create(path)?;
    write!(
        file,
        "P6\n{} {}\n255\n",
        frame.mode.width, frame.mode.height
    )?;
    for row in frame
        .data
        .chunks_exact(frame.stride)
        .take(usize::from(frame.mode.height))
    {
        for pixel in row[..usize::from(frame.mode.width) * 4].chunks_exact(4) {
            // evdi is BGRA or RGBA depending on the compositor's render device;
            // PPM wants RGB.
            let (r, g, b) = match frame.format {
                PixelFormat::Bgra8 => (pixel[2], pixel[1], pixel[0]),
                PixelFormat::Rgba8 => (pixel[0], pixel[1], pixel[2]),
                other => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("unsupported pixel format {other:?}"),
                    ));
                }
            };
            file.write_all(&[r, g, b])?;
        }
    }
    Ok(())
}
