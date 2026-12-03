//! Measure the compositor's commit cadence on a real evdi output.
//!
//! `evdi_capture` reports the average rate and the copy cost; this example
//! records the interval between frames instead, so a steady low rate can be
//! told apart from a 60 Hz stream that skips every fifth vblank. That is the
//! difference between "the compositor cannot keep up" and "the compositor is
//! not asked to produce a frame at every vblank", which have different fixes.
//!
//! It also samples `kwin_wayland`'s CPU time, so the rate can be compared with
//! the compositor's actual work instead of guessed from it.
//!
//! Linux-only, needs the evdi kernel module and a running compositor. The
//! desktop gains a virtual monitor while this runs. Mirror the laptop panel
//! onto it (or put a moving window on it) so frames keep arriving:
//!
//! ```text
//! LD_LIBRARY_PATH=/path/to/evdi/library cargo run -p libretab-display \
//!     --example evdi_rate -- 10 2000x1200@60
//! ```
//!
//! The first mode is the preferred (and active) one; pass several to compare
//! mirror targets, e.g. `-- 10 1920x1200@60 2000x1200@60`. With no arguments
//! it measures the tablet's native 2000x1200@60 for 10 seconds.

#![cfg(unix)]

use std::process::ExitCode;
use std::time::{Duration, Instant};

use libretab_display::{DisplayBackend, EvdiBackend};
use libretab_proto::messages::DisplayMode;

fn main() -> ExitCode {
    let (seconds, modes) = match parse_args() {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let preferred = modes[0];

    let mut backend = match EvdiBackend::new() {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let id = match backend.create_output("LibreTab rate", &modes, preferred) {
        Ok(id) => id,
        Err(err) => {
            eprintln!("could not create an evdi output: {err}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "evdi_rate: {}x{}@{:.3} Hz, measuring for {seconds} s; mirror the panel or move a window onto the output",
        preferred.width,
        preferred.height,
        preferred.refresh_mhz as f64 / 1000.0
    );

    let kwin = find_process("kwin_wayland").map(|pid| (pid, cpu_seconds(pid)));
    let self_cpu = cpu_seconds(std::process::id());
    let started = Instant::now();
    let deadline = started + Duration::from_secs(seconds);
    let mut last = started;
    let mut frames = 0u64;
    let mut intervals = Vec::new();
    let mut per_second = Vec::new();
    let mut next_second = 1u64;
    let mut frames_at_boundary = 0u64;

    while Instant::now() < deadline {
        match backend.next_frame(id, Duration::from_millis(500)) {
            Ok(Some(_frame)) => {}
            Ok(None) => continue,
            Err(err) => {
                eprintln!("capture failed: {err}");
                let _ = backend.destroy_output(id);
                return ExitCode::FAILURE;
            }
        }
        let now = Instant::now();
        frames += 1;
        // The interval ends at the compositor's commit for this frame.
        intervals.push(now.duration_since(last));
        last = now;

        let elapsed = now.duration_since(started).as_secs();
        if elapsed >= next_second {
            per_second.push((next_second, frames - frames_at_boundary));
            frames_at_boundary = frames;
            next_second = elapsed + 1;
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    let mode = backend.active_mode(id).expect("output exists");
    println!(
        "evdi_rate: {frames} frames in {elapsed:.2} s ({:.1} fps), mode {:?}",
        frames as f64 / elapsed,
        mode
    );

    if intervals.len() > 1 {
        // The first interval spans output creation to the first frame.
        let mut sorted: Vec<f64> = intervals
            .iter()
            .skip(1)
            .map(|interval| interval.as_secs_f64() * 1000.0)
            .collect();
        sorted.sort_by(f64::total_cmp);
        let period_ms = 1000.0 / (preferred.refresh_mhz as f64 / 1000.0);
        println!(
            "evdi_rate: interval p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms (one {:.1} ms vblank)",
            percentile(&sorted, 0.50),
            percentile(&sorted, 0.95),
            sorted.last().copied().unwrap_or(0.0),
            period_ms
        );

        let mut on_time = 0;
        let mut late = 0;
        let mut skipped = 0;
        for &interval in &sorted {
            if interval <= period_ms * 1.5 {
                on_time += 1;
            } else if interval <= period_ms * 2.5 {
                late += 1;
            } else {
                skipped += 1;
            }
        }
        println!(
            "evdi_rate: {on_time} on time, {late} one vblank late, {skipped} two or more late"
        );
        println!(
            "evdi_rate: implied rate from p50 {:.1} fps, from mean {:.1} fps",
            1000.0 / percentile(&sorted, 0.50),
            sorted.len() as f64 / sorted.iter().sum::<f64>() * 1000.0
        );
    }

    for (second, count) in per_second {
        println!("evdi_rate: second {second}: {count} frames");
    }

    let used = cpu_seconds(std::process::id()) - self_cpu;
    println!(
        "evdi_rate: process CPU {used:.2} s ({:.0}% of one core)",
        used / elapsed * 100.0
    );
    if let Some((pid, start)) = kwin {
        let used = cpu_seconds(pid) - start;
        println!(
            "evdi_rate: kwin_wayland CPU {used:.2} s ({:.0}% of one core)",
            used / elapsed * 100.0
        );
    }

    if let Err(err) = backend.destroy_output(id) {
        eprintln!("could not destroy the output: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

fn parse_args() -> Result<(u64, Vec<DisplayMode>), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = match args.first() {
        Some(value) => value
            .parse::<u64>()
            .map_err(|_| format!("invalid seconds {value:?}: expected a whole number"))?,
        None => 10,
    };
    let mode_args = args.get(1..).unwrap_or_default();
    let modes = if mode_args.is_empty() {
        vec![DisplayMode {
            width: 2000,
            height: 1200,
            refresh_mhz: 60_000,
        }]
    } else {
        mode_args
            .iter()
            .map(|arg| parse_mode(arg))
            .collect::<Result<_, _>>()?
    };
    Ok((seconds, modes))
}

fn parse_mode(arg: &str) -> Result<DisplayMode, String> {
    let (size, refresh_hz) = match arg.split_once('@') {
        Some((size, refresh)) => (
            size,
            refresh
                .parse::<u32>()
                .map_err(|_| format!("invalid refresh rate in {arg:?}"))?,
        ),
        None => (arg, 60),
    };
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| format!("invalid mode {arg:?}: expected WIDTHxHEIGHT[@HZ]"))?;
    Ok(DisplayMode {
        width: width
            .parse::<u16>()
            .map_err(|_| format!("invalid width in {arg:?}"))?,
        height: height
            .parse::<u16>()
            .map_err(|_| format!("invalid height in {arg:?}"))?,
        refresh_mhz: refresh_hz * 1_000,
    })
}

/// Find a process by the name in `/proc/<pid>/comm`.
fn find_process(comm: &str) -> Option<u32> {
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        if name.trim() == comm {
            return Some(pid);
        }
    }
    None
}

/// CPU seconds used by a process, from fields 14 and 15 of `/proc/<pid>/stat`.
/// Every Linux target uses 100 clock ticks per second.
fn cpu_seconds(pid: u32) -> f64 {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return 0.0;
    };
    let ticks: u64 = stat
        .split_whitespace()
        .skip(13)
        .take(2)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum();
    ticks as f64 / 100.0
}
