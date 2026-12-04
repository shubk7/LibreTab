//! Encoder errors.

use crate::frame::PixelFormat;

/// Why an encode operation failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The requested configuration is not usable.
    #[error("invalid encoder config: {0}")]
    InvalidConfig(String),

    /// The frame does not match the size or pixel format the encoder was
    /// opened for.
    #[error(
        "frame is {width}x{height} {format:?}, encoder expects {expected_width}x{expected_height} {expected_format:?}"
    )]
    FrameMismatch {
        /// Frame width.
        width: u32,
        /// Frame height.
        height: u32,
        /// Frame pixel format.
        format: PixelFormat,
        /// Configured width.
        expected_width: u32,
        /// Configured height.
        expected_height: u32,
        /// Configured pixel format.
        expected_format: PixelFormat,
    },

    /// The pixel buffer is smaller than `stride * height`.
    #[error("frame buffer is too small: {len} bytes, need {needed}")]
    FrameTooSmall {
        /// Actual buffer length.
        len: usize,
        /// Required buffer length.
        needed: usize,
    },

    /// No candidate backend could be opened.
    #[error("no usable encoder backend (tried {tried})")]
    NoBackend {
        /// Human-readable list of candidates and why each failed.
        tried: String,
    },

    /// The encoder was already flushed and cannot accept more frames.
    #[error("encoder is already flushed")]
    Flushed,

    /// [`Encoder::encode_last`](crate::Encoder::encode_last) was called before
    /// any frame had been encoded, so there is nothing to repeat.
    #[error("no frame has been encoded yet")]
    NoFrame,

    /// The FFmpeg backend failed.
    #[cfg(feature = "ffmpeg")]
    #[error("ffmpeg error: {0}")]
    Ffmpeg(#[from] ffmpeg_next::Error),
}
