//! Linux input injection through uinput.
//!
//! Two virtual devices are created: a pen tablet and a touchscreen. They are
//! separate because libinput classifies a device by its capabilities — a device
//! that can do both is treated as a tablet and its finger contacts are dropped.
//!
//! Both devices declare absolute axes spanning `0..=65535`, which the
//! compositor spreads over the whole logical desktop. Tablet coordinates are
//! therefore first projected into the virtual output's rectangle (see
//! [`crate::layout`]) and then onto the desktop bounding box.
//!
//! `ABS_X`/`ABS_Y` must carry a non-zero resolution: libinput ignores a tablet
//! without it ("missing tablet capabilities: resolution"), which is why the
//! devices below are built with [`AXIS_RESOLUTION`] units/mm. That, and the
//! single-point/tracking-id setup, are the fields spike S11 proved are needed.

use std::collections::BTreeSet;
use std::io;
use std::time::{Duration, Instant};

use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, BusType, EventType, InputEvent as RawInputEvent,
    InputId, KeyCode, PropType, UinputAbsSetup,
};
use libretab_proto::input::{
    InputEvent as ProtoInputEvent, PenEvent, PenPhase, PenTool, TouchEvent, TouchPhase, TouchPoint,
};

use crate::layout::{LayoutError, OutputGeometry, OutputMapping};
use crate::{InputError, InputSink};

/// Axis resolution in units per millimetre.
///
/// libinput rejects a tablet whose `ABS_X`/`ABS_Y` resolution is zero. The
/// synthetic panel has no real physical size, so 100 units/mm (a plausible
/// tablet digitizer density) is used consistently for both devices.
pub const AXIS_RESOLUTION: i32 = 100;

/// How often the compositor layout is re-read during a session.
///
/// Outputs can be moved or plugged in while streaming; a stale rectangle would
/// put the pointer on the wrong screen.
const LAYOUT_REFRESH: Duration = Duration::from_secs(30);

/// How often a failed mapping retries the layout query.
///
/// The compositor may not have enabled the virtual output at session start, so
/// the first frames can arrive before it has a rectangle.
const LAYOUT_RETRY: Duration = Duration::from_secs(2);

/// The pen device's name in the compositor.
pub const PEN_DEVICE_NAME: &str = "LibreTab pen";

/// The touchscreen device's name in the compositor.
pub const TOUCH_DEVICE_NAME: &str = "LibreTab touchscreen";

/// A uinput-backed [`InputSink`] with one pen tablet and one touchscreen.
#[derive(Debug)]
pub struct UinputSink {
    pen: VirtualDevice,
    touch: VirtualDevice,
    mapping: OutputMapping,
    last_refresh: Instant,
    pen_encoder: PenEncoder,
    touch_encoder: TouchEncoder,
}

impl UinputSink {
    /// Create both devices and read the output's position.
    ///
    /// # Errors
    /// Fails when `/dev/uinput` cannot be opened (missing permission or module)
    /// or when a device cannot be registered. The caller should log and carry
    /// on without input rather than end the stream.
    pub fn open(mapping: OutputMapping) -> Result<Self, InputError> {
        let pen = build_pen_device().map_err(|err| device_error("pen", err))?;
        let touch = build_touch_device().map_err(|err| device_error("touchscreen", err))?;
        Ok(Self {
            pen,
            touch,
            mapping,
            last_refresh: Instant::now(),
            pen_encoder: PenEncoder::default(),
            touch_encoder: TouchEncoder::default(),
        })
    }

    /// Re-read the compositor layout, for example when a screen is plugged in.
    ///
    /// # Errors
    /// Returns the query error; the previous layout stays in use.
    pub fn refresh_layout(&mut self) -> Result<(), LayoutError> {
        self.mapping.refresh()
    }

    /// The output rectangle currently in use.
    #[must_use]
    pub fn geometry(&self) -> Option<OutputGeometry> {
        self.mapping.geometry()
    }

    /// The output connector name input is mapped onto.
    #[must_use]
    pub fn output(&self) -> &str {
        &self.mapping.output
    }

    /// Map one tablet point, re-reading the layout when it goes stale or when
    /// a mapping fails.
    fn map_point(&mut self, x: u16, y: u16) -> Result<(u16, u16), InputError> {
        if self.last_refresh.elapsed() >= LAYOUT_REFRESH {
            self.last_refresh = Instant::now();
            let _ = self.mapping.refresh();
        }
        match self.mapping.map(x, y) {
            Ok(point) => Ok(point),
            Err(err) => {
                // Retry at most once per LAYOUT_RETRY so a disabled output does
                // not turn every event into a D-Bus round trip.
                if self.last_refresh.elapsed() >= LAYOUT_RETRY {
                    self.last_refresh = Instant::now();
                    let _ = self.mapping.refresh();
                    if let Ok(point) = self.mapping.map(x, y) {
                        return Ok(point);
                    }
                }
                Err(err)
            }
        }
    }
}

fn device_error(kind: &str, err: io::Error) -> InputError {
    let hint = if err.kind() == io::ErrorKind::PermissionDenied {
        " (the LibreTab udev rule grants /dev/uinput to the seat user; install it or add yourself to the group it names)"
    } else {
        ""
    };
    InputError::Device(format!("could not create the {kind} device: {err}{hint}"))
}

fn axis(code: AbsoluteAxisCode, min: i32, max: i32, resolution: i32) -> UinputAbsSetup {
    UinputAbsSetup::new(code, AbsInfo::new(0, min, max, 0, 0, resolution))
}

fn build_pen_device() -> io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    keys.insert(KeyCode::BTN_TOOL_PEN);
    keys.insert(KeyCode::BTN_TOOL_RUBBER);
    keys.insert(KeyCode::BTN_TOUCH);
    keys.insert(KeyCode::BTN_STYLUS);
    keys.insert(KeyCode::BTN_STYLUS2);

    let mut props = AttributeSet::<PropType>::new();
    props.insert(PropType::DIRECT);

    let builder = VirtualDevice::builder()?
        .name(PEN_DEVICE_NAME)
        .input_id(input_id(0x0002))
        .with_keys(&keys)?
        .with_properties(&props)?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_X, 0, 65_535, AXIS_RESOLUTION))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_Y, 0, 65_535, AXIS_RESOLUTION))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_PRESSURE, 0, 65_535, 0))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_TILT_X, -9_000, 9_000, 0))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_TILT_Y, -9_000, 9_000, 0))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_DISTANCE, 0, 1_023, 0))?;
    builder.build()
}

fn build_touch_device() -> io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    keys.insert(KeyCode::BTN_TOUCH);

    let mut props = AttributeSet::<PropType>::new();
    props.insert(PropType::DIRECT);

    VirtualDevice::builder()?
        .name(TOUCH_DEVICE_NAME)
        .input_id(input_id(0x0001))
        .with_keys(&keys)?
        .with_properties(&props)?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_X, 0, 65_535, AXIS_RESOLUTION))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_Y, 0, 65_535, AXIS_RESOLUTION))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_MT_SLOT, 0, 31, 0))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_MT_TRACKING_ID, 0, 65_535, 0))?
        .with_absolute_axis(&axis(
            AbsoluteAxisCode::ABS_MT_POSITION_X,
            0,
            65_535,
            AXIS_RESOLUTION,
        ))?
        .with_absolute_axis(&axis(
            AbsoluteAxisCode::ABS_MT_POSITION_Y,
            0,
            65_535,
            AXIS_RESOLUTION,
        ))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_MT_PRESSURE, 0, 65_535, 0))?
        .with_absolute_axis(&axis(AbsoluteAxisCode::ABS_MT_TOUCH_MAJOR, 0, 65_535, 0))?
        .build()
}

/// A stable identifier for the synthetic devices.
///
/// `BUS_VIRTUAL` plus the sample vendor/product the kernel docs use makes it
/// obvious in `libinput list-devices` that these are not real hardware.
fn input_id(product: u16) -> InputId {
    InputId::new(BusType::BUS_VIRTUAL, 0x1234, product, 0x0001)
}

impl InputSink for UinputSink {
    fn apply(&mut self, event: &ProtoInputEvent) -> Result<(), InputError> {
        match event {
            ProtoInputEvent::Pen(pen) => {
                let position = self.map_point(pen.x, pen.y)?;
                let events = self.pen_encoder.encode(pen, position);
                self.pen
                    .emit(&events)
                    .map_err(|err| InputError::Device(format!("pen write failed: {err}")))
            }
            ProtoInputEvent::Touch(touch) => {
                let mut points = Vec::with_capacity(touch.points.len());
                for point in &touch.points {
                    points.push((*point, self.map_point(point.x, point.y)?));
                }
                let events = self.touch_encoder.encode(touch, &points);
                self.touch
                    .emit(&events)
                    .map_err(|err| InputError::Device(format!("touch write failed: {err}")))
            }
            ProtoInputEvent::Cancel => {
                // Release everything: the app lost the gesture, so the host must
                // not keep a stuck contact or a held button.
                let pen = self.pen_encoder.cancel();
                let touch = self.touch_encoder.cancel();
                self.pen
                    .emit(&pen)
                    .and_then(|()| self.touch.emit(&touch))
                    .map_err(|err| InputError::Device(format!("cancel write failed: {err}")))
            }
        }
    }
}

/// Translate [`PenEvent`]s into uinput events.
#[derive(Debug, Default)]
struct PenEncoder {
    in_range: bool,
    down: bool,
    buttons: u8,
    tool: Option<PenTool>,
}

impl PenEncoder {
    fn encode(&mut self, event: &PenEvent, position: (u16, u16)) -> Vec<RawInputEvent> {
        let mut out = Vec::with_capacity(16);
        if self.tool != Some(event.tool) {
            if let Some(old) = self.tool.take() {
                out.push(key(tool_key(old), 0));
            }
            out.push(key(tool_key(event.tool), 1));
            self.tool = Some(event.tool);
        }
        if !self.in_range {
            out.push(key(tool_key(event.tool), 1));
            self.in_range = true;
        }
        match event.phase {
            PenPhase::Down | PenPhase::Move => {
                if !self.down {
                    out.push(key(KeyCode::BTN_TOUCH, 1));
                    self.down = true;
                }
                out.push(absolute(AbsoluteAxisCode::ABS_PRESSURE, event.pressure));
                out.push(absolute(AbsoluteAxisCode::ABS_DISTANCE, 0));
            }
            PenPhase::Up => {
                if self.down {
                    out.push(absolute(AbsoluteAxisCode::ABS_PRESSURE, 0));
                    out.push(key(KeyCode::BTN_TOUCH, 0));
                    self.down = false;
                }
            }
            PenPhase::Hover => {
                if self.down {
                    out.push(absolute(AbsoluteAxisCode::ABS_PRESSURE, 0));
                    out.push(key(KeyCode::BTN_TOUCH, 0));
                    self.down = false;
                }
                out.push(absolute(
                    AbsoluteAxisCode::ABS_DISTANCE,
                    event.distance.min(1_023),
                ));
            }
            PenPhase::Leave => {
                if self.down {
                    out.push(absolute(AbsoluteAxisCode::ABS_PRESSURE, 0));
                    out.push(key(KeyCode::BTN_TOUCH, 0));
                    self.down = false;
                }
                out.push(key(KeyCode::BTN_TOOL_PEN, 0));
                out.push(key(KeyCode::BTN_TOOL_RUBBER, 0));
                self.in_range = false;
                self.tool = None;
            }
        }
        // The barrel button is a key, not an axis, so only send changes.
        if event.phase != PenPhase::Leave && event.buttons != self.buttons {
            if (event.buttons ^ self.buttons) & 0b01 != 0 {
                out.push(key(
                    KeyCode::BTN_STYLUS,
                    i32::from(event.buttons & 0b01 != 0),
                ));
            }
            if (event.buttons ^ self.buttons) & 0b10 != 0 {
                out.push(key(
                    KeyCode::BTN_STYLUS2,
                    i32::from(event.buttons & 0b10 != 0),
                ));
            }
            self.buttons = event.buttons;
        }
        out.push(absolute(AbsoluteAxisCode::ABS_X, position.0));
        out.push(absolute(AbsoluteAxisCode::ABS_Y, position.1));
        out
    }

    fn cancel(&mut self) -> Vec<RawInputEvent> {
        let mut out = Vec::new();
        if self.down {
            out.push(absolute(AbsoluteAxisCode::ABS_PRESSURE, 0));
            out.push(key(KeyCode::BTN_TOUCH, 0));
            self.down = false;
        }
        for (bit, code) in [(0b01, KeyCode::BTN_STYLUS), (0b10, KeyCode::BTN_STYLUS2)] {
            if self.buttons & bit != 0 {
                out.push(key(code, 0));
            }
        }
        self.buttons = 0;
        if self.in_range {
            out.push(key(KeyCode::BTN_TOOL_PEN, 0));
            out.push(key(KeyCode::BTN_TOOL_RUBBER, 0));
            self.in_range = false;
        }
        self.tool = None;
        out
    }
}

fn tool_key(tool: PenTool) -> KeyCode {
    match tool {
        PenTool::Pen => KeyCode::BTN_TOOL_PEN,
        PenTool::Eraser => KeyCode::BTN_TOOL_RUBBER,
    }
}

/// Translate [`TouchEvent`]s into multitouch protocol-B events.
#[derive(Debug, Default)]
struct TouchEncoder {
    active: BTreeSet<u8>,
    down: bool,
}

impl TouchEncoder {
    fn encode(
        &mut self,
        event: &TouchEvent,
        points: &[(TouchPoint, (u16, u16))],
    ) -> Vec<RawInputEvent> {
        let mut out = Vec::with_capacity(points.len() * 5 + 4);
        if event.phase == TouchPhase::Cancel {
            return self.cancel();
        }
        let current: BTreeSet<u8> = points.iter().map(|(point, _)| point.id).collect();
        // Contacts that disappeared must clear their slot before the new
        // positions are written, otherwise a lifted finger keeps its old
        // position and can be seen as a phantom touch.
        for gone in self.active.difference(&current) {
            out.push(absolute(
                AbsoluteAxisCode::ABS_MT_SLOT,
                i32::from(*gone) % 32,
            ));
            out.push(absolute(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1));
        }
        if !self.down && !current.is_empty() {
            out.push(key(KeyCode::BTN_TOUCH, 1));
            self.down = true;
        }
        for (point, (x, y)) in points {
            let slot = i32::from(point.id) % 32;
            out.push(absolute(AbsoluteAxisCode::ABS_MT_SLOT, slot));
            if !self.active.contains(&point.id) {
                out.push(absolute(
                    AbsoluteAxisCode::ABS_MT_TRACKING_ID,
                    i32::from(point.id),
                ));
            }
            out.push(absolute(AbsoluteAxisCode::ABS_MT_POSITION_X, *x));
            out.push(absolute(AbsoluteAxisCode::ABS_MT_POSITION_Y, *y));
            out.push(absolute(AbsoluteAxisCode::ABS_MT_PRESSURE, point.pressure));
            out.push(absolute(AbsoluteAxisCode::ABS_MT_TOUCH_MAJOR, point.size));
        }
        self.active = current;
        if self.active.is_empty() && self.down {
            out.push(key(KeyCode::BTN_TOUCH, 0));
            self.down = false;
        }
        out
    }

    fn cancel(&mut self) -> Vec<RawInputEvent> {
        let mut out = Vec::with_capacity(self.active.len() * 2 + 1);
        for id in &self.active {
            out.push(absolute(AbsoluteAxisCode::ABS_MT_SLOT, i32::from(*id) % 32));
            out.push(absolute(AbsoluteAxisCode::ABS_MT_TRACKING_ID, -1));
        }
        self.active.clear();
        if self.down {
            out.push(key(KeyCode::BTN_TOUCH, 0));
            self.down = false;
        }
        out
    }
}

fn key(code: KeyCode, value: i32) -> RawInputEvent {
    RawInputEvent::new(EventType::KEY.0, code.0, value)
}

fn absolute(code: AbsoluteAxisCode, value: impl Into<i32>) -> RawInputEvent {
    RawInputEvent::new(EventType::ABSOLUTE.0, code.0, value.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::DesktopLayout;

    fn pen(phase: PenPhase, x: u16, y: u16) -> PenEvent {
        PenEvent {
            phase,
            x,
            y,
            pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) {
                32_000
            } else {
                0
            },
            tilt_x: 0,
            tilt_y: 0,
            distance: if phase == PenPhase::Hover { 80 } else { 0 },
            tool: PenTool::Pen,
            buttons: 0,
            event_us: 0,
        }
    }

    fn has(events: &[RawInputEvent], type_: EventType, code: u16, value: i32) -> bool {
        events.iter().any(|event| {
            event.event_type() == type_ && event.code() == code && event.value() == value
        })
    }

    fn values(events: &[RawInputEvent], code: u16) -> Vec<i32> {
        events
            .iter()
            .filter(|event| event.code() == code)
            .map(RawInputEvent::value)
            .collect()
    }

    #[test]
    fn a_pen_contact_presses_tool_and_touch_once() {
        let mut encoder = PenEncoder::default();
        let down = encoder.encode(&pen(PenPhase::Down, 100, 200), (1_000, 2_000));
        assert!(has(&down, EventType::KEY, KeyCode::BTN_TOOL_PEN.0, 1));
        assert!(has(&down, EventType::KEY, KeyCode::BTN_TOUCH.0, 1));
        assert!(has(
            &down,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_X.0,
            1_000
        ));
        assert!(has(
            &down,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_Y.0,
            2_000
        ));
        assert!(has(
            &down,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_PRESSURE.0,
            32_000
        ));

        let moving = encoder.encode(&pen(PenPhase::Move, 300, 400), (3_000, 4_000));
        assert!(!has(&moving, EventType::KEY, KeyCode::BTN_TOOL_PEN.0, 1));
        assert!(!has(&moving, EventType::KEY, KeyCode::BTN_TOUCH.0, 1));
        assert_eq!(
            values(&moving, AbsoluteAxisCode::ABS_PRESSURE.0),
            vec![32_000]
        );
    }

    #[test]
    fn lifting_releases_pressure_and_touch_but_keeps_the_tool_in_range() {
        let mut encoder = PenEncoder::default();
        encoder.encode(&pen(PenPhase::Down, 1, 1), (1, 1));
        let up = encoder.encode(&pen(PenPhase::Up, 2, 2), (2, 2));
        assert!(has(
            &up,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_PRESSURE.0,
            0
        ));
        assert!(has(&up, EventType::KEY, KeyCode::BTN_TOUCH.0, 0));
        assert!(!has(&up, EventType::KEY, KeyCode::BTN_TOOL_PEN.0, 0));
    }

    #[test]
    fn hover_reports_distance_and_no_pressure() {
        let mut encoder = PenEncoder::default();
        let hover = encoder.encode(&pen(PenPhase::Hover, 10, 20), (100, 200));
        assert!(has(
            &hover,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_DISTANCE.0,
            80
        ));
        assert!(!has(&hover, EventType::KEY, KeyCode::BTN_TOUCH.0, 1));
    }

    #[test]
    fn leaving_range_releases_the_tool() {
        let mut encoder = PenEncoder::default();
        encoder.encode(&pen(PenPhase::Hover, 10, 20), (100, 200));
        let leave = encoder.encode(&pen(PenPhase::Leave, 10, 20), (100, 200));
        assert!(has(&leave, EventType::KEY, KeyCode::BTN_TOOL_PEN.0, 0));
    }

    #[test]
    fn the_barrel_button_is_a_key_edge() {
        let mut encoder = PenEncoder::default();
        let mut pressed = pen(PenPhase::Down, 5, 5);
        pressed.buttons = 0b01;
        let events = encoder.encode(&pressed, (5, 5));
        assert!(has(&events, EventType::KEY, KeyCode::BTN_STYLUS.0, 1));

        pressed.phase = PenPhase::Move;
        let held = encoder.encode(&pressed, (6, 6));
        assert!(values(&held, KeyCode::BTN_STYLUS.0).is_empty());

        pressed.buttons = 0;
        let released = encoder.encode(&pressed, (7, 7));
        assert!(has(&released, EventType::KEY, KeyCode::BTN_STYLUS.0, 0));
    }

    #[test]
    fn the_eraser_uses_the_rubber_tool() {
        let mut encoder = PenEncoder::default();
        let mut event = pen(PenPhase::Down, 5, 5);
        event.tool = PenTool::Eraser;
        let events = encoder.encode(&event, (5, 5));
        assert!(has(&events, EventType::KEY, KeyCode::BTN_TOOL_RUBBER.0, 1));
        assert!(!has(&events, EventType::KEY, KeyCode::BTN_TOOL_PEN.0, 1));
    }

    fn point(id: u8, x: u16, y: u16) -> TouchPoint {
        TouchPoint {
            id,
            x,
            y,
            pressure: 40_000,
            size: 100,
        }
    }

    #[test]
    fn a_touch_assigns_a_tracking_id_and_releases_it_on_lift() {
        let mut encoder = TouchEncoder::default();
        let first = point(3, 100, 100);
        let down = encoder.encode(
            &TouchEvent {
                phase: TouchPhase::Down,
                points: vec![first],
                event_us: 0,
            },
            &[(first, (1_000, 1_000))],
        );
        assert!(has(&down, EventType::KEY, KeyCode::BTN_TOUCH.0, 1));
        assert!(has(
            &down,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_MT_TRACKING_ID.0,
            3
        ));

        let lifted = encoder.encode(
            &TouchEvent {
                phase: TouchPhase::Up,
                points: Vec::new(),
                event_us: 1,
            },
            &[],
        );
        assert!(has(
            &lifted,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_MT_TRACKING_ID.0,
            -1
        ));
        assert!(has(&lifted, EventType::KEY, KeyCode::BTN_TOUCH.0, 0));
    }

    #[test]
    fn a_second_finger_gets_its_own_slot_without_retracking_the_first() {
        let mut encoder = TouchEncoder::default();
        let a = point(1, 10, 10);
        encoder.encode(
            &TouchEvent {
                phase: TouchPhase::Down,
                points: vec![a],
                event_us: 0,
            },
            &[(a, (100, 100))],
        );
        let b = point(2, 20, 20);
        let second = encoder.encode(
            &TouchEvent {
                phase: TouchPhase::Down,
                points: vec![a, b],
                event_us: 1,
            },
            &[(a, (100, 100)), (b, (200, 200))],
        );
        assert_eq!(
            values(&second, AbsoluteAxisCode::ABS_MT_TRACKING_ID.0),
            vec![2]
        );
        assert!(has(
            &second,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_MT_SLOT.0,
            2
        ));
    }

    #[test]
    fn cancel_releases_every_contact_and_the_button() {
        let mut encoder = TouchEncoder::default();
        let a = point(0, 10, 10);
        encoder.encode(
            &TouchEvent {
                phase: TouchPhase::Down,
                points: vec![a],
                event_us: 0,
            },
            &[(a, (100, 100))],
        );
        let cancelled = encoder.cancel();
        assert!(has(
            &cancelled,
            EventType::ABSOLUTE,
            AbsoluteAxisCode::ABS_MT_TRACKING_ID.0,
            -1
        ));
        assert!(has(&cancelled, EventType::KEY, KeyCode::BTN_TOUCH.0, 0));
        assert!(encoder.active.is_empty());
    }

    #[test]
    fn fallback_geometry_maps_corners_and_centre() {
        let mapping = OutputMapping::from_layout(
            "DVI-I-1",
            Some(OutputGeometry {
                x: 0,
                y: 0,
                width: 2000,
                height: 1200,
            }),
            DesktopLayout {
                screens: Vec::new(),
            },
        );
        assert_eq!(mapping.map(0, 0).expect("map"), (0, 0));
        assert_eq!(mapping.map(65_535, 65_535).expect("map"), (65_535, 65_535));
        let (x, y) = mapping.map(32_767, 32_767).expect("map");
        // Two roundings on the fallback path (tablet -> output pixel ->
        // absolute axis) can shift a point by under one output pixel.
        assert!((x as i32 - 32_767).abs() <= 64, "x was {x}");
        assert!((y as i32 - 32_767).abs() <= 64, "y was {y}");
    }

    #[test]
    fn mapping_without_layout_or_fallback_is_an_error() {
        let mapping = OutputMapping::from_layout(
            "DVI-I-1",
            None,
            DesktopLayout {
                screens: Vec::new(),
            },
        );
        assert!(matches!(mapping.map(0, 0), Err(InputError::Geometry(_))));
    }
}
