//! Measure encoder throughput for one mode: how long a full
//! convert-encode-drain cycle takes per frame, for both backends.
//!
//! The frame is pseudo-random noise with a forced keyframe on every frame —
//! the most expensive input an H.264 encoder can get — so the numbers are an
//! upper bound for real desktop content, which encodes several times faster.
//! Run it next to a busy compositor to see contention, not just the idle
//! cost (`docs/bench/2026-12-03-evdi-capture-rate.md` records both).
//!
//! ```sh
//! cargo run --release -p libretab-encode --features ffmpeg --example bench_encode
//! ```

use std::time::Instant;

use libretab_encode::{Backend, Encoder, EncoderConfig, FfmpegEncoder, PixelFormat, RawFrame};

fn main() {
    let width = 2000u16;
    let height = 1200u16;
    let stride = width as usize * 4;
    let mut data = vec![0u8; stride * height as usize];
    // Pseudo-random noise: worst case for the encoder.
    let mut state = 0x1234_5678u32;
    for byte in &mut data {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    for pixel in data.chunks_exact_mut(4) {
        pixel[3] = 255;
    }

    for (name, backend) in [("nvenc", Backend::Nvenc), ("x264", Backend::Software)] {
        let config =
            EncoderConfig::from_display_mode(width, height, 60_000, 12_000_000, 2).unwrap();
        let mut encoder = FfmpegEncoder::open_with(config, backend).unwrap();
        let mut packets = Vec::new();
        let mut times = Vec::new();
        for frame_index in 0..300u64 {
            let raw = RawFrame {
                width: width.into(),
                height: height.into(),
                format: PixelFormat::Bgra8,
                stride,
                data: &data,
                pts_us: frame_index * 16_667,
                // A keyframe on every frame keeps the cost at its ceiling.
                force_keyframe: true,
            };
            let started = Instant::now();
            encoder.encode(&raw, &mut packets).unwrap();
            times.push(started.elapsed().as_secs_f64() * 1000.0);
            packets.clear();
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "{name} {}x{}: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms",
            width,
            height,
            times[times.len() / 2],
            times[times.len() * 95 / 100],
            times.last().unwrap()
        );
    }
}
