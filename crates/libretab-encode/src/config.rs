//! Encoder configuration.

use crate::error::EncodeError;

/// How an encoder is configured.
///
/// Width and height must be even because H.264 4:2:0 subsamples chroma by two.
/// The frame rate is expressed as a fraction to avoid the rounding error of a
/// floating-point refresh rate (`59.94` is `60_000 / 1_001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Frame width in pixels. Even and at least [`Self::MIN_DIMENSION`].
    pub width: u32,
    /// Frame height in pixels. Even and at least [`Self::MIN_DIMENSION`].
    pub height: u32,
    /// Frame-rate numerator (frames per `fps_den` seconds).
    pub fps_num: u32,
    /// Frame-rate denominator.
    pub fps_den: u32,
    /// Target bitrate in bits per second.
    pub bitrate_bps: u32,
    /// Distance between keyframes, in frames.
    pub keyframe_interval: u32,
}

impl EncoderConfig {
    /// Smallest accepted dimension. Smaller frames are not realistic for a
    /// tablet and some hardware encoders reject them.
    pub const MIN_DIMENSION: u32 = 16;

    /// Largest accepted dimension. H.264 level 6.2 tops out at 8192x4320; this
    /// is a guard against a bad mode list, not a codec limit.
    pub const MAX_DIMENSION: u32 = 8192;

    /// Create and validate a configuration.
    ///
    /// # Errors
    /// Returns [`EncodeError::InvalidConfig`] if a value is out of range or the
    /// dimensions are odd.
    pub fn new(
        width: u32,
        height: u32,
        fps_num: u32,
        fps_den: u32,
        bitrate_bps: u32,
        keyframe_interval: u32,
    ) -> Result<Self, EncodeError> {
        let config = Self {
            width,
            height,
            fps_num,
            fps_den,
            bitrate_bps,
            keyframe_interval,
        };
        config.validate()?;
        Ok(config)
    }

    /// Build a configuration from a display mode.
    ///
    /// `refresh_mhz` is the rate the tablet advertises in the protocol's
    /// `DisplayMode` (60 Hz = 60_000). The exact millihertz value is kept as a
    /// fraction (`59_940 / 1_000`). A keyframe is requested every
    /// `keyframe_seconds`, rounded up to whole frames.
    ///
    /// # Errors
    /// Returns [`EncodeError::InvalidConfig`] for a zero refresh rate or any
    /// value rejected by [`Self::new`].
    pub fn from_display_mode(
        width: u16,
        height: u16,
        refresh_mhz: u32,
        bitrate_bps: u32,
        keyframe_seconds: u32,
    ) -> Result<Self, EncodeError> {
        if refresh_mhz == 0 {
            return Err(EncodeError::InvalidConfig(
                "refresh rate must be greater than zero".into(),
            ));
        }
        if keyframe_seconds == 0 {
            return Err(EncodeError::InvalidConfig(
                "keyframe interval must be at least one second".into(),
            ));
        }
        // Keep millihertz as a fraction so 59.94 Hz is exact.
        let fps_num = refresh_mhz;
        let fps_den = 1000;
        // Round 1000 up so 59.94 Hz still covers the requested wall-clock time.
        let frames_per_second = refresh_mhz.div_ceil(1000);
        let keyframe_interval = frames_per_second.saturating_mul(keyframe_seconds);
        Self::new(
            u32::from(width),
            u32::from(height),
            fps_num,
            fps_den,
            bitrate_bps,
            keyframe_interval,
        )
    }

    /// Validate every field.
    ///
    /// # Errors
    /// Returns [`EncodeError::InvalidConfig`] describing the first bad value.
    pub fn validate(&self) -> Result<(), EncodeError> {
        if self.width < Self::MIN_DIMENSION
            || self.height < Self::MIN_DIMENSION
            || self.width > Self::MAX_DIMENSION
            || self.height > Self::MAX_DIMENSION
        {
            return Err(EncodeError::InvalidConfig(format!(
                "dimensions {}x{} outside {}..={}",
                self.width,
                self.height,
                Self::MIN_DIMENSION,
                Self::MAX_DIMENSION
            )));
        }
        if !self.width.is_multiple_of(2) || !self.height.is_multiple_of(2) {
            return Err(EncodeError::InvalidConfig(format!(
                "dimensions {}x{} must be even for 4:2:0",
                self.width, self.height
            )));
        }
        if self.fps_num == 0 || self.fps_den == 0 {
            return Err(EncodeError::InvalidConfig(
                "frame rate must be greater than zero".into(),
            ));
        }
        // FFmpeg takes the frame rate as two i32s. A million is far beyond any
        // real display and keeps the conversion in `ffmpeg.rs` lossless.
        if self.fps_num > 1_000_000 || self.fps_den > 1_000_000 {
            return Err(EncodeError::InvalidConfig(format!(
                "frame rate {}/{} is out of range",
                self.fps_num, self.fps_den
            )));
        }
        if self.bitrate_bps == 0 {
            return Err(EncodeError::InvalidConfig(
                "bitrate must be greater than zero".into(),
            ));
        }
        if self.keyframe_interval == 0 {
            return Err(EncodeError::InvalidConfig(
                "keyframe interval must be at least one frame".into(),
            ));
        }
        Ok(())
    }

    /// Frame rate as a floating-point number of frames per second. Only for
    /// logging and rate-control heuristics; the wire format never uses it.
    #[must_use]
    pub fn frame_rate(&self) -> f64 {
        f64::from(self.fps_num) / f64::from(self.fps_den)
    }

    /// Nominal duration of one frame in microseconds.
    #[must_use]
    pub fn frame_duration_us(&self) -> u64 {
        // fps_den cannot be zero after validation, but this may be called on a
        // struct built by hand; fall back to 60 fps rather than divide by zero.
        if self.fps_num == 0 || self.fps_den == 0 {
            return 16_667;
        }
        u64::from(self.fps_den) * 1_000_000 / u64::from(self.fps_num)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_normal_tablet_mode() {
        let config = EncoderConfig::new(2000, 1200, 60, 1, 12_000_000, 120).expect("valid");
        assert_eq!(config.width, 2000);
        assert!((config.frame_rate() - 60.0).abs() < f64::EPSILON);
        assert_eq!(config.frame_duration_us(), 16_666);
    }

    #[test]
    fn rejects_odd_dimensions() {
        let err = EncoderConfig::new(2001, 1200, 60, 1, 1_000_000, 60).expect_err("odd width");
        assert!(matches!(err, EncodeError::InvalidConfig(_)));
    }

    #[test]
    fn rejects_tiny_and_huge_dimensions() {
        assert!(EncoderConfig::new(8, 8, 60, 1, 1_000_000, 60).is_err());
        assert!(EncoderConfig::new(9000, 100, 60, 1, 1_000_000, 60).is_err());
    }

    #[test]
    fn rejects_zero_rate_bitrate_or_gop() {
        assert!(EncoderConfig::new(320, 240, 0, 1, 1_000_000, 60).is_err());
        assert!(EncoderConfig::new(320, 240, 60, 0, 1_000_000, 60).is_err());
        assert!(EncoderConfig::new(320, 240, 60, 1, 0, 60).is_err());
        assert!(EncoderConfig::new(320, 240, 60, 1, 1_000_000, 0).is_err());
    }

    #[test]
    fn builds_from_a_display_mode() {
        let config =
            EncoderConfig::from_display_mode(2000, 1200, 60_000, 12_000_000, 2).expect("valid");
        assert_eq!(config.width, 2000);
        assert_eq!(config.height, 1200);
        assert_eq!(config.fps_num, 60_000);
        assert_eq!(config.fps_den, 1000);
        assert_eq!(config.keyframe_interval, 120);
    }

    #[test]
    fn keeps_fractional_refresh_rates_exact() {
        let config =
            EncoderConfig::from_display_mode(1920, 1080, 59_940, 8_000_000, 2).expect("valid");
        assert_eq!(config.fps_num, 59_940);
        assert_eq!(config.fps_den, 1000);
        assert!((config.frame_rate() - 59.94).abs() < 1e-9);
        // ceil(59.94) * 2 keeps the wall-clock interval at least two seconds.
        assert_eq!(config.keyframe_interval, 120);
    }

    #[test]
    fn rejects_a_mode_without_a_refresh_rate() {
        assert!(EncoderConfig::from_display_mode(1920, 1080, 0, 8_000_000, 2).is_err());
    }
}
