//! In-memory fake [`DisplayBackend`] for headless pipeline tests.

use std::collections::HashMap;
use std::time::Duration;

use libretab_encode::PixelFormat;
use libretab_proto::messages::DisplayMode;

use crate::edid::{build_edid, validate_and_order_modes};
use crate::error::DisplayError;
use crate::frame::{CapturedFrame, DirtyRect};
use crate::{DisplayBackend, OutputId};

/// Controls what the next [`FakeDisplay::next_frame`] call returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeFrameBehavior {
    /// Emit a frame with a moving BGRA pattern and a full-frame dirty rect.
    Dirty,
    /// Emit a frame whose `dirty_rects` slice is empty (nothing changed).
    Unchanged,
    /// Return `Ok(None)` without producing a frame (simulates timeout / idle).
    Timeout,
}

struct FakeOutput {
    modes: Vec<DisplayMode>,
    active_mode: DisplayMode,
    edid: Vec<u8>,
    buffer: Vec<u8>,
    dirty_rects: Vec<DirtyRect>,
    frame_index: u64,
    pts_us: u64,
    behavior: FakeFrameBehavior,
}

impl FakeOutput {
    fn resize_buffer(&mut self) {
        let len = usize::from(self.active_mode.width) * usize::from(self.active_mode.height) * 4;
        self.buffer.resize(len, 0);
    }

    fn paint_pattern(&mut self) {
        let w = usize::from(self.active_mode.width);
        let h = usize::from(self.active_mode.height);
        let stride = w * 4;
        let offset = (self.frame_index as usize * 7) % 256;

        for y in 0..h {
            let row = &mut self.buffer[y * stride..(y + 1) * stride];
            let g = ((y + offset) % 256) as u8;
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let b = ((x + offset) % 256) as u8;
                let r = (((x ^ y) + offset) % 256) as u8;
                px[0] = b;
                px[1] = g;
                px[2] = r;
                px[3] = 0xFF;
            }
        }
    }
}

/// Deterministic, software-only display backend for unit and integration tests.
///
/// Generates moving BGRA frames without any OS display API, kernel module, or
/// compositor, while exercising the same mode validation, EDID generation,
/// zero-allocation buffer reuse, and mode-switch paths as real backends.
#[derive(Default)]
pub struct FakeDisplay {
    next_id: u32,
    outputs: HashMap<OutputId, FakeOutput>,
}

impl FakeDisplay {
    /// Create an empty fake display backend.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inspect the EDID bytes built when `id` was created.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] if `id` is invalid or destroyed.
    pub fn edid(&self, id: OutputId) -> Result<&[u8], DisplayError> {
        self.outputs
            .get(&id)
            .map(|out| out.edid.as_slice())
            .ok_or(DisplayError::OutputNotFound(id))
    }

    /// Switch the active mode of `id` to another mode in its advertised list.
    ///
    /// Simulates the user changing resolution or refresh rate in OS display
    /// settings.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] or [`DisplayError::UnsupportedMode`].
    pub fn switch_mode(&mut self, id: OutputId, mode: DisplayMode) -> Result<(), DisplayError> {
        let output = self
            .outputs
            .get_mut(&id)
            .ok_or(DisplayError::OutputNotFound(id))?;
        if !output.modes.contains(&mode) {
            return Err(DisplayError::UnsupportedMode(mode));
        }
        output.active_mode = mode;
        output.resize_buffer();
        Ok(())
    }

    /// Control whether subsequent [`DisplayBackend::next_frame`] calls emit
    /// dirty frames, unchanged frames, or timeouts.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] if `id` is invalid or destroyed.
    pub fn set_behavior(
        &mut self,
        id: OutputId,
        behavior: FakeFrameBehavior,
    ) -> Result<(), DisplayError> {
        let output = self
            .outputs
            .get_mut(&id)
            .ok_or(DisplayError::OutputNotFound(id))?;
        output.behavior = behavior;
        Ok(())
    }
}

impl DisplayBackend for FakeDisplay {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn create_output(
        &mut self,
        name: &str,
        modes: &[DisplayMode],
        preferred: DisplayMode,
    ) -> Result<OutputId, DisplayError> {
        let ordered = validate_and_order_modes(modes, preferred)?;
        let edid = build_edid(name, &ordered, preferred)?;

        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(DisplayError::TooManyOutputs)?;
        let id = OutputId::from_raw(self.next_id);

        let mut output = FakeOutput {
            modes: ordered,
            active_mode: preferred,
            edid,
            buffer: Vec::new(),
            dirty_rects: Vec::with_capacity(1),
            frame_index: 0,
            pts_us: 0,
            behavior: FakeFrameBehavior::Dirty,
        };
        output.resize_buffer();
        self.outputs.insert(id, output);
        Ok(id)
    }

    fn next_frame(
        &mut self,
        id: OutputId,
        _timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        let output = self
            .outputs
            .get_mut(&id)
            .ok_or(DisplayError::OutputNotFound(id))?;

        match output.behavior {
            FakeFrameBehavior::Timeout => return Ok(None),
            FakeFrameBehavior::Unchanged => {
                output.dirty_rects.clear();
            }
            FakeFrameBehavior::Dirty => {
                output.paint_pattern();
                output.dirty_rects.clear();
                output.dirty_rects.push(DirtyRect::full(
                    u32::from(output.active_mode.width),
                    u32::from(output.active_mode.height),
                ));
            }
        }

        // Advance presentation timestamp according to the active refresh rate.
        let frame_step_us = 1_000_000_000u64 / u64::from(output.active_mode.refresh_mhz);
        let pts_us = output.pts_us;
        output.pts_us = output.pts_us.saturating_add(frame_step_us);
        output.frame_index = output.frame_index.wrapping_add(1);

        let stride = usize::from(output.active_mode.width) * 4;
        Ok(Some(CapturedFrame {
            mode: output.active_mode,
            format: PixelFormat::Bgra8,
            stride,
            data: &output.buffer,
            pts_us,
            dirty_rects: &output.dirty_rects,
        }))
    }

    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>, DisplayError> {
        self.outputs
            .get(&id)
            .map(|out| Some(out.active_mode))
            .ok_or(DisplayError::OutputNotFound(id))
    }

    fn destroy_output(&mut self, id: OutputId) -> Result<(), DisplayError> {
        self.outputs
            .remove(&id)
            .map(|_| ())
            .ok_or(DisplayError::OutputNotFound(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u16, height: u16, refresh_mhz: u32) -> DisplayMode {
        DisplayMode {
            width,
            height,
            refresh_mhz,
        }
    }

    #[test]
    fn creates_captures_switches_and_destroys_output() {
        let mut display = FakeDisplay::new();
        let preferred = mode(320, 240, 60_000);
        let alt = mode(160, 120, 60_000);

        let id = display
            .create_output("FakeTab", &[alt, preferred], preferred)
            .expect("create output");
        assert_eq!(display.active_mode(id).expect("mode"), Some(preferred));
        assert!(!display.edid(id).expect("edid").is_empty());

        let frame1 = display
            .next_frame(id, Duration::from_millis(10))
            .expect("frame1")
            .expect("some frame");
        assert_eq!(frame1.mode, preferred);
        assert!(frame1.is_dirty());
        assert!(
            frame1
                .as_raw_frame(true)
                .validate(320, 240, PixelFormat::Bgra8)
                .is_ok()
        );
        let first_pts = frame1.pts_us;
        let first_byte = frame1.data[0];

        let frame2 = display
            .next_frame(id, Duration::from_millis(10))
            .expect("frame2")
            .expect("some frame");
        assert!(frame2.pts_us > first_pts);
        assert_ne!(frame2.data[0], first_byte);

        display.switch_mode(id, alt).expect("switch mode");
        assert_eq!(display.active_mode(id).expect("mode"), Some(alt));
        let frame3 = display
            .next_frame(id, Duration::from_millis(10))
            .expect("frame3")
            .expect("some frame");
        assert_eq!(frame3.mode, alt);
        assert_eq!(frame3.data.len(), 160 * 120 * 4);

        display.destroy_output(id).expect("destroy");
        assert!(matches!(
            display.next_frame(id, Duration::from_millis(10)),
            Err(DisplayError::OutputNotFound(_))
        ));
    }

    #[test]
    fn supports_unchanged_and_timeout_behaviors() {
        let mut display = FakeDisplay::new();
        let m = mode(128, 96, 60_000);
        let id = display.create_output("FakeTab", &[m], m).expect("create");

        display
            .set_behavior(id, FakeFrameBehavior::Unchanged)
            .expect("unchanged");
        let frame = display
            .next_frame(id, Duration::from_millis(10))
            .expect("ok")
            .expect("frame");
        assert!(!frame.is_dirty());

        display
            .set_behavior(id, FakeFrameBehavior::Timeout)
            .expect("timeout");
        assert!(
            display
                .next_frame(id, Duration::from_millis(10))
                .expect("ok")
                .is_none()
        );
    }

    #[test]
    fn rejects_switching_to_unadvertised_mode() {
        let mut display = FakeDisplay::new();
        let m = mode(320, 240, 60_000);
        let id = display.create_output("FakeTab", &[m], m).expect("create");
        let other = mode(640, 480, 60_000);

        assert!(matches!(
            display.switch_mode(id, other),
            Err(DisplayError::UnsupportedMode(_))
        ));
    }
}
