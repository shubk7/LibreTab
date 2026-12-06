//! FFmpeg-backed H.264 encoder.
//!
//! Encoder selection follows ADR-0021: `h264_nvenc` first, then `libx264`. All
//! frames are converted to planar 4:2:0 by [`crate::convert`] on the CPU, so an
//! encoder that only accepts hardware frames (`h264_vaapi`) cannot be used yet;
//! it needs a hardware-frame path that `ffmpeg-next` does not expose. See
//! `docs/ROADMAP.md`.

use std::sync::OnceLock;

use ffmpeg::format::Pixel;
use ffmpeg::{Dictionary, Rational, codec, color, frame, picture};
use ffmpeg_next as ffmpeg;

use crate::convert;
use crate::error::EncodeError;
use crate::{EncodedPacket, Encoder, EncoderConfig, PixelFormat, RawFrame};

/// Which FFmpeg encoder to try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Backend {
    /// Try hardware first, then software ([`Backend::Nvenc`],
    /// [`Backend::Software`]). This is what the daemon uses.
    Auto,
    /// Force `h264_nvenc` (NVIDIA).
    Nvenc,
    /// Force `libx264` (software).
    Software,
}

/// An H.264 encoder backed by FFmpeg's `avcodec`.
pub struct FfmpegEncoder {
    encoder: ffmpeg::codec::encoder::video::Encoder,
    config: EncoderConfig,
    backend: &'static str,
    time_base: Rational,
    /// YUV420P frame reused every call. Its buffers are sized once by
    /// [`frame::Video::new`]; conversion writes into it via the scratch
    /// planes below.
    converted: frame::Video,
    /// Scratch planes the BGRA/RGBA conversion fills directly. ffmpeg's frame
    /// cannot take three simultaneous mutable plane borrows, and the encoder
    /// crate forbids `unsafe`, so the conversion targets these and each plane
    /// is then copied in with one `copy_from_slice`. The strides match
    /// `converted` exactly, so the copies are flat and cheap.
    y_plane: Vec<u8>,
    cb_plane: Vec<u8>,
    cr_plane: Vec<u8>,
    /// True once `converted` holds a real picture. [`Encoder::encode_last`]
    /// repeats that picture, so it must reject calls before the first frame.
    has_frame: bool,
    flushed: bool,
}

impl FfmpegEncoder {
    /// Open the best available encoder.
    ///
    /// # Errors
    /// Returns [`EncodeError::InvalidConfig`] for a bad configuration and
    /// [`EncodeError::NoBackend`] if no candidate can be opened (for example,
    /// the FFmpeg build has neither NVENC nor libx264).
    pub fn open(config: EncoderConfig) -> Result<Self, EncodeError> {
        Self::open_with(config, Backend::Auto)
    }

    /// Open a specific backend, or the automatic order.
    ///
    /// # Errors
    /// See [`Self::open`].
    pub fn open_with(config: EncoderConfig, backend: Backend) -> Result<Self, EncodeError> {
        config.validate()?;
        ensure_init()?;

        let candidates: &[&'static str] = match backend {
            Backend::Auto => &["h264_nvenc", "libx264"],
            Backend::Nvenc => &["h264_nvenc"],
            Backend::Software => &["libx264"],
        };

        let mut failures = Vec::new();
        for name in candidates {
            match Self::try_open(&config, name) {
                Ok(encoder) => {
                    tracing::info!(
                        backend = name,
                        width = config.width,
                        height = config.height,
                        bitrate_bps = config.bitrate_bps,
                        "opened H.264 encoder"
                    );
                    return Ok(encoder);
                }
                Err(error) => {
                    tracing::debug!(backend = name, %error, "encoder unavailable");
                    failures.push(format!("{name}: {error}"));
                }
            }
        }
        Err(EncodeError::NoBackend {
            tried: failures.join("; "),
        })
    }

    fn try_open(config: &EncoderConfig, name: &'static str) -> Result<Self, EncodeError> {
        let codec = codec::encoder::find_by_name(name).ok_or(ffmpeg::Error::EncoderNotFound)?;
        let mut context = codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()?;
        context.set_width(config.width);
        context.set_height(config.height);
        context.set_format(Pixel::YUV420P);
        // Timestamps stay in microseconds end to end. Both tested encoders keep
        // this time base, and `time_base` below is read after open regardless.
        context.set_time_base(Rational(1, 1_000_000));
        context.set_frame_rate(Some(Rational(config.fps_num as i32, config.fps_den as i32)));
        context.set_gop(config.keyframe_interval);
        context.set_max_b_frames(0);
        // Tag the bitstream so the tablet's decoder does not guess.
        context.set_colorspace(color::Space::BT709);
        context.set_color_range(color::Range::MPEG);
        context.set_color_primaries(color::Primaries::BT709);
        context.set_color_transfer_characteristic(color::TransferCharacteristic::BT709);

        let encoder = context.open_with(candidate_options(name, config))?;
        let time_base = encoder.time_base();
        let mut converted = frame::Video::new(Pixel::YUV420P, config.width, config.height);
        // Scratch planes sized to ffmpeg's own plane buffers, so the final
        // copy per plane is a single `copy_from_slice` with equal lengths.
        let y_plane = vec![0u8; converted.data_mut(0).len()];
        let cb_plane = vec![0u8; converted.data_mut(1).len()];
        let cr_plane = vec![0u8; converted.data_mut(2).len()];

        Ok(Self {
            encoder,
            config: *config,
            backend: name,
            time_base,
            converted,
            y_plane,
            cb_plane,
            cr_plane,
            has_frame: false,
            flushed: false,
        })
    }

    fn drain(&mut self, out: &mut Vec<EncodedPacket>) -> Result<(), EncodeError> {
        loop {
            let mut packet = ffmpeg::Packet::empty();
            match self.encoder.receive_packet(&mut packet) {
                Ok(()) => {
                    let Some(data) = packet.data() else {
                        continue;
                    };
                    if data.is_empty() {
                        continue;
                    }
                    out.push(EncodedPacket {
                        data: data.to_vec(),
                        pts_us: pts_to_us(self.time_base, packet.pts()),
                        keyframe: packet.is_key(),
                    });
                }
                // EAGAIN means "send more input"; EOF means "everything is out".
                Err(ffmpeg::Error::Eof)
                | Err(ffmpeg::Error::Other {
                    errno: ffmpeg::error::EAGAIN,
                }) => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Convert the frame's BGRA/RGBA pixels into YUV420P and move them into
    /// the reused ffmpeg frame.
    fn convert(&mut self, source: &RawFrame<'_>) {
        let strides = convert::YuvStrides {
            y: self.converted.stride(0),
            cb: self.converted.stride(1),
            cr: self.converted.stride(2),
        };
        {
            let mut planes = convert::YuvPlanes {
                y: &mut self.y_plane,
                cb: &mut self.cb_plane,
                cr: &mut self.cr_plane,
            };
            match source.format {
                PixelFormat::Bgra8 => convert::bgra_to_yuv420(source, &mut planes, strides),
                PixelFormat::Rgba8 => convert::rgba_to_yuv420(source, &mut planes, strides),
            }
        }
        // The scratch planes were sized from `data_mut` at open, so every
        // copy here is exact.
        self.converted.data_mut(0).copy_from_slice(&self.y_plane);
        self.converted.data_mut(1).copy_from_slice(&self.cb_plane);
        self.converted.data_mut(2).copy_from_slice(&self.cr_plane);
    }

    /// Stamp the retained YUV frame and hand it to FFmpeg.
    ///
    /// The AVFrame is reused, so both the timestamp and the picture type are
    /// reset every call: a stale `I` would force an IDR on a frame that did
    /// not ask for one.
    fn send_converted(
        &mut self,
        pts_us: u64,
        force_keyframe: bool,
        out: &mut Vec<EncodedPacket>,
    ) -> Result<(), EncodeError> {
        let pts = self.timestamp(pts_us);
        self.converted.set_pts(Some(pts));
        self.converted.set_kind(if force_keyframe {
            picture::Type::I
        } else {
            picture::Type::None
        });
        self.encoder.send_frame(&self.converted)?;
        self.has_frame = true;
        self.drain(out)
    }

    /// Convert microseconds to the encoder's own time base.
    fn timestamp(&self, pts_us: u64) -> i64 {
        let numerator = i64::from(self.time_base.numerator()).max(1);
        let denominator = i64::from(self.time_base.denominator()).max(1);
        let ticks =
            i128::from(pts_us) * i128::from(denominator) / (1_000_000 * i128::from(numerator));
        i64::try_from(ticks).unwrap_or(i64::MAX)
    }
}

impl Encoder for FfmpegEncoder {
    fn backend_name(&self) -> &'static str {
        self.backend
    }

    fn config(&self) -> &EncoderConfig {
        &self.config
    }

    fn encode(
        &mut self,
        frame: &RawFrame<'_>,
        out: &mut Vec<EncodedPacket>,
    ) -> Result<(), EncodeError> {
        if self.flushed {
            return Err(EncodeError::Flushed);
        }
        frame.validate(self.config.width, self.config.height, frame.format)?;

        self.convert(frame);
        self.send_converted(frame.pts_us, frame.force_keyframe, out)
    }

    fn encode_last(
        &mut self,
        pts_us: u64,
        force_keyframe: bool,
        out: &mut Vec<EncodedPacket>,
    ) -> Result<(), EncodeError> {
        if self.flushed {
            return Err(EncodeError::Flushed);
        }
        if !self.has_frame {
            return Err(EncodeError::NoFrame);
        }
        self.send_converted(pts_us, force_keyframe, out)
    }

    fn flush(&mut self, out: &mut Vec<EncodedPacket>) -> Result<(), EncodeError> {
        if self.flushed {
            return Ok(());
        }
        self.encoder.send_eof()?;
        self.flushed = true;
        self.drain(out)
    }
}

/// Encoder options for each candidate. These mirror spike S2
/// (`spikes/s2-ffmpeg-encode/`) and ADR-0021.
fn candidate_options(name: &str, config: &EncoderConfig) -> Dictionary<'static> {
    let bitrate = config.bitrate_bps.to_string();
    let maxrate = bitrate.clone();
    // Half a second of rate-control slack: enough for a busy scene without
    // letting a burst sit in the encoder for long.
    let bufsize = (config.bitrate_bps / 2).max(100_000).to_string();

    let mut options = Dictionary::new();
    options.set("b", &bitrate);
    options.set("maxrate", &maxrate);
    options.set("bufsize", &bufsize);
    match name {
        "h264_nvenc" => {
            options.set("preset", "p1");
            options.set("tune", "ll");
            options.set("rc", "cbr");
            options.set("zerolatency", "1");
            options.set("forced-idr", "1");
            options.set("bf", "0");
            options.set("delay", "0");
        }
        "libx264" => {
            options.set("preset", "ultrafast");
            options.set("tune", "zerolatency");
            options.set("bf", "0");
        }
        _ => {}
    }
    options
}

/// Initialise FFmpeg once per process and quiet its default banner.
fn ensure_init() -> Result<(), EncodeError> {
    static INIT: OnceLock<Result<(), ffmpeg::Error>> = OnceLock::new();
    let result = *INIT.get_or_init(|| {
        ffmpeg::log::set_level(ffmpeg::log::Level::Warning);
        ffmpeg::init()
    });
    result?;
    Ok(())
}

/// Convert a packet timestamp in `time_base` units to microseconds.
fn pts_to_us(time_base: Rational, pts: Option<i64>) -> u64 {
    let Some(pts) = pts else {
        return 0;
    };
    let numerator = i64::from(time_base.numerator()).max(1);
    let denominator = i64::from(time_base.denominator()).max(1);
    let micros = i128::from(pts) * i128::from(numerator) * 1_000_000 / i128::from(denominator);
    u64::try_from(micros.max(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 240;
    const FPS: u32 = 60;
    const PTS_STEP_US: u64 = 1_000_000 / FPS as u64;

    fn config() -> EncoderConfig {
        EncoderConfig::new(WIDTH, HEIGHT, FPS, 1, 2_000_000, 120).expect("config")
    }

    fn pixels(value: u8) -> Vec<u8> {
        vec![value; (WIDTH * HEIGHT * 4) as usize]
    }

    fn frame<'a>(data: &'a [u8], index: u64, force_keyframe: bool) -> RawFrame<'a> {
        RawFrame {
            width: WIDTH,
            height: HEIGHT,
            format: PixelFormat::Bgra8,
            stride: (WIDTH * 4) as usize,
            data,
            pts_us: index * PTS_STEP_US,
            force_keyframe,
        }
    }

    fn contains_nal(data: &[u8], nal_header: u8) -> bool {
        data.windows(5)
            .any(|window| window[..4] == [0, 0, 0, 1] && window[4] & 0x1f == nal_header)
    }

    #[test]
    fn software_backend_produces_a_decodable_stream_shape() {
        let mut encoder =
            FfmpegEncoder::open_with(config(), Backend::Software).expect("libx264 opens");
        assert_eq!(encoder.backend_name(), "libx264");

        let mut packets = Vec::new();
        let data = pixels(128);
        for index in 0..12 {
            encoder
                .encode(&frame(&data, index, index == 0), &mut packets)
                .expect("encode");
        }
        encoder.flush(&mut packets).expect("flush");

        assert!(!packets.is_empty(), "encoder produced no packets");
        let first = packets.first().expect("first packet");
        assert!(first.keyframe, "the first packet must be an IDR");
        assert_eq!(first.pts_us, 0);
        assert!(
            contains_nal(&first.data, 7) && contains_nal(&first.data, 8),
            "the first packet must carry SPS (7) and PPS (8) in-band"
        );
        assert!(
            packets.iter().all(|packet| !packet.data.is_empty()),
            "empty packets must be filtered out"
        );
    }

    #[test]
    fn a_forced_keyframe_becomes_an_idr_at_the_requested_timestamp() {
        let mut encoder =
            FfmpegEncoder::open_with(config(), Backend::Software).expect("libx264 opens");
        let data = pixels(90);
        let mut packets = Vec::new();
        for index in 0..10 {
            encoder
                .encode(&frame(&data, index, index == 0 || index == 6), &mut packets)
                .expect("encode");
        }
        // 120-frame GOP means frame 6 would not be a keyframe without the request.
        let key = packets
            .iter()
            .find(|packet| packet.keyframe && packet.pts_us == 6 * PTS_STEP_US)
            .expect("forced keyframe at frame 6");
        assert!(contains_nal(&key.data, 7), "IDR must include SPS");
    }

    #[test]
    fn encode_last_repeats_the_retained_picture_at_a_new_timestamp() {
        let mut encoder =
            FfmpegEncoder::open_with(config(), Backend::Software).expect("libx264 opens");
        let data = pixels(70);
        let mut packets = Vec::new();

        let error = encoder
            .encode_last(PTS_STEP_US, false, &mut packets)
            .expect_err("nothing to repeat before the first frame");
        assert!(matches!(error, EncodeError::NoFrame));

        encoder
            .encode(&frame(&data, 0, true), &mut packets)
            .expect("first frame");
        packets.clear();

        encoder
            .encode_last(2 * PTS_STEP_US, false, &mut packets)
            .expect("repeat");
        let repeat = packets.first().expect("repeat packet");
        assert_eq!(repeat.pts_us, 2 * PTS_STEP_US);
        assert!(!repeat.keyframe, "a plain repeat must not force an IDR");

        packets.clear();
        encoder
            .encode_last(3 * PTS_STEP_US, true, &mut packets)
            .expect("repeat with keyframe");
        let forced = packets.first().expect("forced packet");
        assert_eq!(forced.pts_us, 3 * PTS_STEP_US);
        assert!(forced.keyframe, "a requested IDR must be honoured");
        assert!(contains_nal(&forced.data, 7), "IDR must include SPS");
    }

    #[test]
    fn flush_is_idempotent_and_closes_the_encoder() {
        let mut encoder =
            FfmpegEncoder::open_with(config(), Backend::Software).expect("libx264 opens");
        let data = pixels(10);
        let mut packets = Vec::new();
        encoder
            .encode(&frame(&data, 0, true), &mut packets)
            .expect("encode");
        encoder.flush(&mut packets).expect("first flush");
        let after_first = packets.len();
        encoder.flush(&mut packets).expect("second flush");
        assert_eq!(packets.len(), after_first, "second flush emits nothing");

        let error = encoder
            .encode(&frame(&data, 1, false), &mut packets)
            .expect_err("encoding after flush must fail");
        assert!(matches!(error, EncodeError::Flushed));
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU with NVENC; run on the Windows/hardware tier"]
    fn nvenc_backend_encodes() {
        let mut encoder = FfmpegEncoder::open_with(config(), Backend::Nvenc).expect("nvenc opens");
        assert_eq!(encoder.backend_name(), "h264_nvenc");
        let data = pixels(200);
        let mut packets = Vec::new();
        for index in 0..8 {
            encoder
                .encode(&frame(&data, index, index == 0), &mut packets)
                .expect("encode");
        }
        encoder.flush(&mut packets).expect("flush");
        assert!(!packets.is_empty());
        assert!(packets.first().expect("packet").keyframe);
    }

    #[test]
    fn rejects_a_frame_with_the_wrong_geometry() {
        let mut encoder =
            FfmpegEncoder::open_with(config(), Backend::Software).expect("libx264 opens");
        let data = pixels(10);
        let mut wrong = frame(&data, 0, false);
        wrong.width = 160;
        let mut packets = Vec::new();
        let error = encoder
            .encode(&wrong, &mut packets)
            .expect_err("must reject");
        assert!(matches!(error, EncodeError::FrameMismatch { .. }));
    }
}
