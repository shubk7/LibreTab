//! Raw input frames.

use crate::error::EncodeError;

/// Pixel layout of a [`RawFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PixelFormat {
    /// 32-bit BGRA, 8 bits per channel, alpha ignored.
    ///
    /// This is the byte order of XRGB8888/ARGB8888 on little-endian machines,
    /// which is what evdi and the Windows D3D11 readback path produce.
    Bgra8,
    /// 32-bit RGBA, 8 bits per channel, alpha ignored.
    ///
    /// This is the byte order of XBGR8888/ABGR8888 on little-endian machines.
    /// evdi's primary plane supports these too, and a GPU-backed compositor
    /// can pick them instead of XRGB8888/ARGB8888: KWin does when it renders
    /// the evdi output on an Intel GPU (B-018).
    Rgba8,
}

impl PixelFormat {
    /// Bytes per pixel.
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra8 | Self::Rgba8 => 4,
        }
    }
}

/// One captured frame, borrowed from the capture buffer.
///
/// The capture path maps a buffer, wraps it in a `RawFrame` and hands it to the
/// encoder, so this type never owns or copies pixels. Rows may be padded:
/// `stride` is the distance in bytes between the start of two rows and must be
/// at least `width * bytes_per_pixel`.
#[derive(Debug, Clone, Copy)]
pub struct RawFrame<'a> {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Pixel layout.
    pub format: PixelFormat,
    /// Bytes from one row to the next, including padding.
    pub stride: usize,
    /// Pixel data, at least `stride * height` bytes.
    pub data: &'a [u8],
    /// Presentation timestamp in microseconds. Monotonic within a stream.
    pub pts_us: u64,
    /// Ask the encoder for an IDR at this frame (the receiver lost a reference).
    pub force_keyframe: bool,
}

impl RawFrame<'_> {
    /// Check that the buffer is large enough for the declared geometry.
    ///
    /// Encoders call this before touching the pixels. It is public so capture
    /// backends and tests can validate a mapping before submitting it.
    ///
    /// # Errors
    /// Returns [`EncodeError::FrameMismatch`] if the frame does not match
    /// `width`/`height`/`format`, or [`EncodeError::FrameTooSmall`] if the
    /// buffer is too short.
    pub fn validate(
        &self,
        width: u32,
        height: u32,
        format: PixelFormat,
    ) -> Result<(), EncodeError> {
        if self.width != width || self.height != height || self.format != format {
            return Err(EncodeError::FrameMismatch {
                width: self.width,
                height: self.height,
                format: self.format,
                expected_width: width,
                expected_height: height,
                expected_format: format,
            });
        }
        if self.width == 0 || self.height == 0 {
            return Err(EncodeError::FrameTooSmall {
                len: self.data.len(),
                needed: 0,
            });
        }
        let Some(row_bytes) = (self.width as usize).checked_mul(self.format.bytes_per_pixel())
        else {
            return Err(EncodeError::FrameTooSmall {
                len: self.data.len(),
                needed: usize::MAX,
            });
        };
        if self.stride < row_bytes {
            return Err(EncodeError::FrameTooSmall {
                len: self.stride,
                needed: row_bytes,
            });
        }
        let Some(needed) = self.stride.checked_mul(self.height as usize) else {
            return Err(EncodeError::FrameTooSmall {
                len: self.data.len(),
                needed: usize::MAX,
            });
        };
        if self.data.len() < needed {
            return Err(EncodeError::FrameTooSmall {
                len: self.data.len(),
                needed,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(data: &[u8], stride: usize) -> RawFrame<'_> {
        RawFrame {
            width: 4,
            height: 2,
            format: PixelFormat::Bgra8,
            stride,
            data,
            pts_us: 0,
            force_keyframe: false,
        }
    }

    #[test]
    fn accepts_a_tightly_packed_frame() {
        let data = vec![0u8; 4 * 4 * 2];
        frame(&data, 16)
            .validate(4, 2, PixelFormat::Bgra8)
            .expect("valid");
    }

    #[test]
    fn accepts_an_rgba_frame() {
        let data = vec![0u8; 4 * 4 * 2];
        let raw = RawFrame {
            width: 4,
            height: 2,
            format: PixelFormat::Rgba8,
            stride: 16,
            data: &data,
            pts_us: 0,
            force_keyframe: false,
        };
        raw.validate(4, 2, PixelFormat::Rgba8).expect("valid");
        assert_eq!(PixelFormat::Rgba8.bytes_per_pixel(), 4);
    }

    #[test]
    fn accepts_rows_with_padding() {
        let data = vec![0u8; 24 * 2];
        frame(&data, 24)
            .validate(4, 2, PixelFormat::Bgra8)
            .expect("valid");
    }

    #[test]
    fn rejects_a_block_that_is_too_small() {
        let data = vec![0u8; 16];
        let err = frame(&data, 16)
            .validate(4, 2, PixelFormat::Bgra8)
            .expect_err("must reject");
        assert!(matches!(err, EncodeError::FrameTooSmall { .. }));
    }

    #[test]
    fn rejects_a_short_stride() {
        let data = vec![0u8; 16 * 2];
        let err = frame(&data, 8)
            .validate(4, 2, PixelFormat::Bgra8)
            .expect_err("must reject");
        assert!(matches!(err, EncodeError::FrameTooSmall { .. }));
    }

    #[test]
    fn rejects_a_geometry_mismatch() {
        let data = vec![0u8; 16 * 2];
        let err = frame(&data, 16)
            .validate(8, 2, PixelFormat::Bgra8)
            .expect_err("must reject");
        assert!(matches!(err, EncodeError::FrameMismatch { .. }));
    }
}
