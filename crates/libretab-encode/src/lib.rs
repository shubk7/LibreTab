//! Video encoding for LibreTab.
//!
//! The host captures a display frame as BGRA or RGBA pixels and hands it to an
//! [`Encoder`], which produces zero or more [`EncodedPacket`]s. Encoders are
//! synchronous and stateful: hardware encoders can hold frames back, so callers
//! must always drain the packets returned by a call and call
//! [`Encoder::flush`] at end of stream. Nothing here queues frames; the bounded
//! drop-oldest queue lives in `libretab-core`, in front of this crate.
//!
//! The only codec in v0 is H.264 (Baseline/Main-compatible, 4:2:0, no B-frames)
//! for `MediaCodec` on Android. The only backend is FFmpeg behind the `ffmpeg`
//! feature; [`Encoder`] exists so a test or platform backend can be substituted
//! without touching the pipeline.
//!
//! # Example
//!
//! ```no_run
//! # #[cfg(feature = "ffmpeg")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use libretab_encode::{Encoder, EncoderConfig, FfmpegEncoder, PixelFormat, RawFrame};
//!
//! let config = EncoderConfig::new(2000, 1200, 60, 1, 12_000_000, 120)?;
//! let mut encoder = FfmpegEncoder::open(config)?;
//! let pixels = vec![0u8; 2000 * 1200 * 4];
//! let frame = RawFrame {
//!     width: 2000,
//!     height: 1200,
//!     format: PixelFormat::Bgra8,
//!     stride: 2000 * 4,
//!     data: &pixels,
//!     pts_us: 0,
//!     force_keyframe: true,
//! };
//! let mut packets = Vec::new();
//! encoder.encode(&frame, &mut packets)?;
//! encoder.flush(&mut packets)?;
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "ffmpeg"))]
//! # fn main() {}
//! ```

mod config;
// Only the FFmpeg backend uses the converter, but its unit tests must run
// without the feature (and without FFmpeg headers).
#[cfg(any(feature = "ffmpeg", test))]
mod convert;
mod error;
mod frame;
mod packet;

#[cfg(feature = "ffmpeg")]
mod ffmpeg;

pub use config::EncoderConfig;
pub use error::EncodeError;
pub use frame::{PixelFormat, RawFrame};
pub use packet::EncodedPacket;

#[cfg(feature = "ffmpeg")]
pub use ffmpeg::{Backend, FfmpegEncoder};

/// A stateful video encoder.
///
/// Implementations are not required to return a packet for every frame. H.264
/// encoders may buffer frames to reorder or to allow hardware batching, so
/// callers must keep calling [`Encoder::encode`] and must call
/// [`Encoder::flush`] at end of stream.
pub trait Encoder: Send {
    /// Name of the chosen backend, for logs and capability reporting (for
    /// example `"h264_nvenc"` or `"libx264"`).
    fn backend_name(&self) -> &'static str;

    /// Configuration this encoder was opened with.
    fn config(&self) -> &EncoderConfig;

    /// Encode one frame, appending any completed packets to `out`.
    ///
    /// `out` is caller-owned so a hot loop can reuse one `Vec` and avoid an
    /// allocation per frame. It is never cleared, so drain it before the next
    /// call if the packets are not needed.
    ///
    /// # Errors
    /// See [`EncodeError`]. A frame that does not match the configured size and
    /// pixel format is rejected before it reaches the backend.
    fn encode(
        &mut self,
        frame: &RawFrame<'_>,
        out: &mut Vec<EncodedPacket>,
    ) -> Result<(), EncodeError>;

    /// Re-submit the most recently encoded frame with a new timestamp.
    ///
    /// This is how the pipeline keeps a steady refresh rate while the screen
    /// is static (ADR-0028): the encoder already holds the converted picture,
    /// so repeating it skips capture, conversion and the round trip through
    /// the display backend. The repeat is an ordinary coded frame, not a
    /// still-image trick, so the tablet decoder cannot tell it apart from a
    /// real update.
    ///
    /// `pts_us` must be later than the previous frame's timestamp. Callers
    /// must have completed at least one successful [`Encoder::encode`].
    ///
    /// # Errors
    /// Returns [`EncodeError::NoFrame`] before the first frame, and the usual
    /// encoder errors afterwards.
    fn encode_last(
        &mut self,
        pts_us: u64,
        force_keyframe: bool,
        out: &mut Vec<EncodedPacket>,
    ) -> Result<(), EncodeError>;

    /// Signal end of stream and append the remaining buffered packets.
    ///
    /// Calling it twice is a no-op. Encoding after this returns
    /// [`EncodeError::Flushed`].
    ///
    /// # Errors
    /// See [`EncodeError`].
    fn flush(&mut self, out: &mut Vec<EncodedPacket>) -> Result<(), EncodeError>;
}
