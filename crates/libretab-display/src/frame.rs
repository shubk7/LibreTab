//! Captured frames and dirty rectangles.

use libretab_encode::{PixelFormat, RawFrame};
use libretab_proto::messages::DisplayMode;

/// A changed rectangle within a [`CapturedFrame`], in pixels from top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    /// Left edge in pixels.
    pub x: u32,
    /// Top edge in pixels.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl DirtyRect {
    /// A rectangle covering the entire frame.
    #[must_use]
    pub const fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }
}

/// One captured display frame, borrowed from the backend's staging buffer.
///
/// Backends reuse their capture buffer across calls so the hot capture loop
/// does not allocate. Hand [`CapturedFrame::as_raw_frame`] directly to an
/// [`Encoder`](libretab_encode::Encoder) and drop the frame before calling
/// [`DisplayBackend::next_frame`](crate::DisplayBackend::next_frame) again.
#[derive(Debug, Clone, Copy)]
pub struct CapturedFrame<'a> {
    /// Display mode active when this frame was captured.
    pub mode: DisplayMode,
    /// Pixel layout of [`Self::data`].
    pub format: PixelFormat,
    /// Bytes between the start of consecutive rows (including padding).
    pub stride: usize,
    /// Raw pixel buffer, at least `stride * mode.height` bytes.
    pub data: &'a [u8],
    /// Monotonic capture timestamp in microseconds.
    pub pts_us: u64,
    /// Regions that changed since the previous frame.
    ///
    /// An empty slice means nothing changed; backends that cannot track dirty
    /// rectangles return a single [`DirtyRect::full`] covering the frame.
    pub dirty_rects: &'a [DirtyRect],
}

impl<'a> CapturedFrame<'a> {
    /// True if any pixels changed since the previous frame.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        !self.dirty_rects.is_empty()
    }

    /// Borrow this capture frame as a [`RawFrame`] for [`libretab_encode::Encoder`].
    #[must_use]
    pub fn as_raw_frame(&self, force_keyframe: bool) -> RawFrame<'a> {
        RawFrame {
            width: u32::from(self.mode.width),
            height: u32::from(self.mode.height),
            format: self.format,
            stride: self.stride,
            data: self.data,
            pts_us: self.pts_us,
            force_keyframe,
        }
    }
}
