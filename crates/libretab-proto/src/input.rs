//! Input-channel payloads (tablet -> host).
//!
//! Touch and pen samples travel on [`Channel::Input`](crate::framing::Channel::Input)
//! as one postcard-encoded [`InputFrame`] per chunk. They are **not** control
//! messages: input has its own channel and is never dropped, so it must not
//! queue behind control traffic (see `docs/PROTOCOL.md`).
//!
//! Like every peer-supplied payload, a decoded frame is untrusted: [`InputFrame::decode`]
//! bounds the encoded size and the number of events and points, and validates
//! the pen fields that later code relies on.

use serde::{Deserialize, Serialize};

use crate::error::{MessageError, Result};
use crate::framing::MAX_CHUNK_PAYLOAD;

/// Maximum number of events in one input frame.
///
/// One `MotionEvent` batch (current sample plus its historical samples) fits
/// comfortably; the cap only stops a peer from making the host allocate.
pub const MAX_INPUT_EVENTS: usize = 64;

/// Maximum simultaneous touch points in one event.
pub const MAX_TOUCH_POINTS: usize = 32;

/// Maximum encoded size of an input frame.
pub const MAX_INPUT_MESSAGE: usize = 4_096;

/// Maximum magnitude of a tilt component, in hundredths of a degree.
///
/// The tablet derives `tilt_x`/`tilt_y` from `AXIS_TILT` and
/// `AXIS_ORIENTATION`; 90° is straight down against the surface, so nothing
/// legitimate exceeds it.
pub const MAX_TILT_CENTIDEGREES: i16 = 9_000;

/// One batch of input events, in tablet time order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputFrame {
    /// Monotonic counter for drop and ordering diagnostics. Input is never
    /// dropped, so a gap means a bug, not congestion.
    pub seq: u32,
    /// Events, oldest first.
    pub events: Vec<InputEvent>,
}

/// A single input event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Finger contact set change.
    Touch(TouchEvent),
    /// Pen contact or hover sample.
    Pen(PenEvent),
    /// Drop all contacts: the app lost focus or the user cancelled a gesture.
    Cancel,
}

/// Phase of a touch event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchPhase {
    /// At least one new contact went down.
    Down,
    /// Contacts moved; the set of points is the current one.
    Move,
    /// Contacts lifted; `points` holds the contacts that remained.
    Up,
    /// The gesture was cancelled by the system.
    Cancel,
}

/// A set of finger contacts after one event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchEvent {
    /// What changed.
    pub phase: TouchPhase,
    /// Contacts still down after this event, with stable ids for the gesture.
    pub points: Vec<TouchPoint>,
    /// Tablet clock in microseconds; only meaningful to the tablet.
    pub event_us: u64,
}

/// One finger contact, normalized to the video area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchPoint {
    /// Pointer id, stable for the duration of the contact.
    pub id: u8,
    /// Horizontal position, `0..=65535` across the video width.
    pub x: u16,
    /// Vertical position, `0..=65535` across the video height.
    pub y: u16,
    /// Normalized pressure, `0..=65535`; screens without pressure report the
    /// maximum while the contact is down.
    pub pressure: u16,
    /// Normalized contact size (major axis), `0` when unknown.
    pub size: u16,
}

/// Phase of a pen event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PenPhase {
    /// The pen touched the surface.
    Down,
    /// The pen moved while touching.
    Move,
    /// The pen left the surface but stays in range.
    Up,
    /// The pen is in range but not touching (hover).
    Hover,
    /// The pen left the digitizer's range.
    Leave,
}

/// Which end of the pen is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PenTool {
    /// Normal pen tip.
    Pen,
    /// Eraser end, on pens that have one.
    Eraser,
}

/// One pen sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PenEvent {
    /// What changed.
    pub phase: PenPhase,
    /// Horizontal position, `0..=65535` across the video width.
    pub x: u16,
    /// Vertical position, `0..=65535` across the video height.
    pub y: u16,
    /// Normalized pressure, `0..=65535`; `0` while hovering and on `Up`.
    pub pressure: u16,
    /// Tilt of the pen in the X direction, hundredths of a degree,
    /// `-9000..=9000`.
    pub tilt_x: i16,
    /// Tilt of the pen in the Y direction, hundredths of a degree,
    /// `-9000..=9000`.
    pub tilt_y: i16,
    /// Distance from the surface in device units while hovering, `0` when
    /// touching or unknown. The unit is the digitizer's, not centimetres.
    pub distance: u16,
    /// Active tool.
    pub tool: PenTool,
    /// Buttons held: bit 0 is the barrel button, bit 1 the second button.
    pub buttons: u8,
    /// Tablet clock in microseconds; only meaningful to the tablet.
    pub event_us: u64,
}

impl InputFrame {
    /// Serialize for the input channel.
    ///
    /// # Errors
    /// Returns [`MessageError::TooLarge`] if the encoded frame exceeds
    /// [`MAX_INPUT_MESSAGE`], or [`MessageError::Invalid`] if a field is out of
    /// range.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let bytes = postcard::to_allocvec(self)?;
        if bytes.len() > MAX_INPUT_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_INPUT_MESSAGE,
            }
            .into());
        }
        Ok(bytes)
    }

    /// Deserialize and validate a frame received on the input channel.
    ///
    /// # Errors
    /// Returns an error for an oversized, truncated or otherwise invalid
    /// frame. The caller should drop the frame rather than end the session:
    /// input is not worth tearing down a working stream for.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_INPUT_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_INPUT_MESSAGE,
            }
            .into());
        }
        let frame: Self = postcard::from_bytes(bytes)?;
        frame.validate()?;
        Ok(frame)
    }

    fn validate(&self) -> std::result::Result<(), MessageError> {
        if self.events.is_empty() {
            return Err(MessageError::Invalid(
                "input frame carries no events".into(),
            ));
        }
        if self.events.len() > MAX_INPUT_EVENTS {
            return Err(MessageError::Invalid(format!(
                "input frame has {} events, limit is {MAX_INPUT_EVENTS}",
                self.events.len()
            )));
        }
        for event in &self.events {
            event.validate()?;
        }
        Ok(())
    }
}

impl InputEvent {
    fn validate(&self) -> std::result::Result<(), MessageError> {
        match self {
            Self::Touch(touch) => touch.validate(),
            Self::Pen(pen) => pen.validate(),
            Self::Cancel => Ok(()),
        }
    }
}

impl TouchEvent {
    fn validate(&self) -> std::result::Result<(), MessageError> {
        if self.points.len() > MAX_TOUCH_POINTS {
            return Err(MessageError::Invalid(format!(
                "touch event has {} points, limit is {MAX_TOUCH_POINTS}",
                self.points.len()
            )));
        }
        // `Down` and `Move` describe contacts that exist; `Up` may lift the
        // last finger, and `Cancel` may clear an already empty set.
        if matches!(self.phase, TouchPhase::Down | TouchPhase::Move) && self.points.is_empty() {
            return Err(MessageError::Invalid("touch event has no points".into()));
        }
        Ok(())
    }
}

impl PenEvent {
    fn validate(&self) -> std::result::Result<(), MessageError> {
        if !(-MAX_TILT_CENTIDEGREES..=MAX_TILT_CENTIDEGREES).contains(&self.tilt_x) {
            return Err(MessageError::Invalid(format!(
                "pen tilt_x {} is outside -{MAX_TILT_CENTIDEGREES}..={MAX_TILT_CENTIDEGREES}",
                self.tilt_x
            )));
        }
        if !(-MAX_TILT_CENTIDEGREES..=MAX_TILT_CENTIDEGREES).contains(&self.tilt_y) {
            return Err(MessageError::Invalid(format!(
                "pen tilt_y {} is outside -{MAX_TILT_CENTIDEGREES}..={MAX_TILT_CENTIDEGREES}",
                self.tilt_y
            )));
        }
        if self.buttons & !0b11 != 0 {
            return Err(MessageError::Invalid(format!(
                "pen buttons 0x{:02x} set undefined bits",
                self.buttons
            )));
        }
        Ok(())
    }
}

/// Frames larger than the framing layer can carry are a programming error, not
/// something to discover at encode time; keep the two limits in sync.
const _: () = assert!(MAX_INPUT_MESSAGE <= MAX_CHUNK_PAYLOAD);

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(points: usize) -> InputFrame {
        InputFrame {
            seq: 7,
            events: vec![InputEvent::Touch(TouchEvent {
                phase: TouchPhase::Move,
                points: (0..points)
                    .map(|i| TouchPoint {
                        id: i as u8,
                        x: 1000 * i as u16,
                        y: 2000,
                        pressure: 65_535,
                        size: 10,
                    })
                    .collect(),
                event_us: 123_456,
            })],
        }
    }

    fn pen() -> InputFrame {
        InputFrame {
            seq: 8,
            events: vec![
                InputEvent::Pen(PenEvent {
                    phase: PenPhase::Down,
                    x: 32_000,
                    y: 16_000,
                    pressure: 2_048,
                    tilt_x: -1_234,
                    tilt_y: 4_500,
                    distance: 0,
                    tool: PenTool::Pen,
                    buttons: 0b01,
                    event_us: 999,
                }),
                InputEvent::Cancel,
            ],
        }
    }

    #[test]
    fn touch_frames_round_trip() {
        let frame = touch(10);
        let bytes = frame.encode().expect("encode");
        assert_eq!(InputFrame::decode(&bytes).expect("decode"), frame);
    }

    #[test]
    fn pen_frames_round_trip() {
        let frame = pen();
        let bytes = frame.encode().expect("encode");
        assert_eq!(InputFrame::decode(&bytes).expect("decode"), frame);
    }

    #[test]
    fn frames_with_too_many_events_are_rejected() {
        let mut frame = pen();
        frame.events = vec![InputEvent::Cancel; MAX_INPUT_EVENTS + 1];
        assert!(frame.encode().is_err());
    }

    #[test]
    fn frames_with_too_many_points_are_rejected() {
        let frame = touch(MAX_TOUCH_POINTS + 1);
        assert!(frame.encode().is_err());
    }

    #[test]
    fn empty_frames_are_rejected() {
        let frame = InputFrame {
            seq: 0,
            events: Vec::new(),
        };
        assert!(frame.encode().is_err());
    }

    #[test]
    fn touch_events_without_points_are_rejected() {
        let frame = touch(0);
        assert!(frame.encode().is_err());

        // Lifting the last finger is a valid, empty `Up`.
        let last_up = InputFrame {
            seq: 2,
            events: vec![InputEvent::Touch(TouchEvent {
                phase: TouchPhase::Up,
                points: Vec::new(),
                event_us: 1,
            })],
        };
        assert!(last_up.encode().is_ok());

        // A cancel may clear an empty set.
        let cancel = InputFrame {
            seq: 1,
            events: vec![InputEvent::Touch(TouchEvent {
                phase: TouchPhase::Cancel,
                points: Vec::new(),
                event_us: 0,
            })],
        };
        assert!(cancel.encode().is_ok());
    }

    #[test]
    fn out_of_range_tilt_and_buttons_are_rejected() {
        let mut frame = pen();
        if let InputEvent::Pen(event) = &mut frame.events[0] {
            event.tilt_x = MAX_TILT_CENTIDEGREES + 1;
        }
        assert!(frame.encode().is_err());

        let mut frame = pen();
        if let InputEvent::Pen(event) = &mut frame.events[0] {
            event.tilt_y = -MAX_TILT_CENTIDEGREES - 1;
        }
        assert!(frame.encode().is_err());

        let mut frame = pen();
        if let InputEvent::Pen(event) = &mut frame.events[0] {
            event.buttons = 0b100;
        }
        assert!(frame.encode().is_err());
    }

    #[test]
    fn a_full_frame_fits_the_size_limit() {
        let mut events = Vec::new();
        for i in 0..MAX_INPUT_EVENTS {
            events.push(InputEvent::Pen(PenEvent {
                phase: PenPhase::Move,
                x: i as u16 * 1000,
                y: 60_000,
                pressure: 65_535,
                tilt_x: -MAX_TILT_CENTIDEGREES,
                tilt_y: MAX_TILT_CENTIDEGREES,
                distance: 65_535,
                tool: PenTool::Pen,
                buttons: 0b11,
                event_us: u64::MAX,
            }));
        }
        let frame = InputFrame {
            seq: u32::MAX,
            events,
        };
        let bytes = frame.encode().expect("a full frame must fit");
        assert!(bytes.len() <= MAX_INPUT_MESSAGE);
    }

    #[test]
    fn oversized_payloads_are_rejected_before_decoding() {
        assert!(InputFrame::decode(&vec![0u8; MAX_INPUT_MESSAGE + 1]).is_err());
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(InputFrame::decode(&[0xff, 0xff, 0xff]).is_err());
        assert!(InputFrame::decode(&[]).is_err());
    }
}
