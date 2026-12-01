//! Host-only reproduction of the evdi -> NVENC path across a mode switch.
//!
//! Run it, then change the virtual output's mode while it streams:
//!   kscreen-doctor output.DVI-I-1.mode.1920x1080@60
//!
//! Needs libevdi.so.1 (LD_LIBRARY_PATH) and the evdi module loaded.

use std::time::{Duration, Instant};

use libretab_display::{DisplayBackend, EvdiBackend};
use libretab_encode::{Backend, Encoder, EncoderConfig, FfmpegEncoder};
use libretab_proto::messages::DisplayMode;

fn main() {
    let modes = vec![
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
    ];

    let mut backend = EvdiBackend::new().expect("load libevdi");
    let id = backend
        .create_output("LibreTab", &modes, modes[0])
        .expect("output");
    let mut encoder: Option<FfmpegEncoder> = None;
    let mut active: Option<DisplayMode> = None;
    let mut packets = Vec::new();
    let started = Instant::now();

    while started.elapsed() < Duration::from_secs(120) {
        let frame = match backend.next_frame(id, Duration::from_millis(500)) {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(err) => {
                eprintln!("capture failed: {err}");
                break;
            }
        };

        if active != Some(frame.mode) {
            // Same ordering as the fixed DisplayPipeline (B-008): destroy the
            // old NVENC session before creating its replacement.
            if let Some(mut old) = encoder.take() {
                packets.clear();
                old.flush(&mut packets).expect("flush old encoder");
            }
            let config = EncoderConfig::from_display_mode(
                frame.mode.width,
                frame.mode.height,
                frame.mode.refresh_mhz,
                12_000_000,
                2,
            )
            .expect("config");
            let new_encoder = FfmpegEncoder::open_with(config, Backend::Nvenc).expect("open nvenc");
            // Same order as DisplayPipeline::step: create the new encoder, then
            // drop the old one.
            encoder = Some(new_encoder);
            active = Some(frame.mode);
            println!(
                "switched to {:?} after {:.1?}",
                frame.mode,
                started.elapsed()
            );
        }

        packets.clear();
        let raw = frame.as_raw_frame(true);
        encoder
            .as_mut()
            .expect("encoder")
            .encode(&raw, &mut packets)
            .expect("encode");
    }

    backend.destroy_output(id).expect("destroy");
    println!("done");
}
