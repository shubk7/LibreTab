//! Manual check that the uinput devices exist, carry the right axes and reach
//! the compositor.
//!
//! CI cannot run this: it needs `/dev/uinput` and a compositor that accepts the
//! device (the tests in `uinput.rs` cover the encoding instead). Run it on a
//! desktop with the evdi output enabled:
//!
//! ```text
//! just input-probe            # create the devices, report the mapping
//! just input-probe --gesture  # also draw a pen stroke and tap two fingers
//! ```
//!
//! The devices are destroyed when the probe exits. While it runs, another
//! terminal shows what the kernel and libinput made of them:
//!
//! ```text
//! libinput list-devices | grep -A 12 LibreTab
//! sudo libinput debug-events --show-keycodes   # prints the injected events
//! ```
//!
//! `--gesture` really moves the pointer and clicks, so close what matters
//! first. Without it nothing is injected beyond device creation.
//!
//! Two flags help when a compositor maps the two devices differently (KWin
//! sends a tablet tool to one output and a touchscreen to another):
//!
//! ```text
//! just input-probe --gesture --pen-only     # stroke only
//! just input-probe --gesture --touch-only   # two-finger tap only
//! just input-probe --at 32767,32767         # one pen tap at a raw point
//! ```

#[cfg(all(target_os = "linux", feature = "uinput"))]
fn main() {
    use libretab_input::uinput::{PEN_DEVICE_NAME, TOUCH_DEVICE_NAME, UinputSink};
    use libretab_input::{InputSink, layout::OutputMapping};
    use libretab_proto::input::{
        InputEvent, PenEvent, PenPhase, PenTool, TouchEvent, TouchPhase, TouchPoint,
    };

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "usage: uinput_probe [--output NAME] [--gesture] [--pen-only] [--touch-only] [--at X,Y] [--delay SECONDS] [--hold SECONDS]"
        );
        return;
    }
    let gesture = args.iter().any(|arg| arg == "--gesture");
    // Isolate the two devices when a compositor maps them differently (KWin
    // maps a tablet onto one output but a touchscreen onto another, so the
    // plain gesture cannot tell which of them moved the pointer).
    let pen_only = args.iter().any(|arg| arg == "--pen-only");
    let touch_only = args.iter().any(|arg| arg == "--touch-only");
    // Wait before injecting, so a human can look at the freshly created devices
    // (or assign them to an output) while they exist.
    let delay = args
        .iter()
        .position(|arg| arg == "--delay")
        .and_then(|index| args.get(index + 1))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    // A single pen tap at one raw 0..=65535 point, to calibrate where the
    // compositor puts absolute coordinates.
    let at = args
        .iter()
        .position(|arg| arg == "--at")
        .and_then(|index| args.get(index + 1))
        .and_then(|value| value.split_once(','))
        .and_then(|(x, y)| Some((x.parse::<u16>().ok()?, y.parse::<u16>().ok()?)));
    let gesture = gesture || at.is_some();
    // Keep the devices alive so another terminal can inspect what the kernel
    // and udev made of them (`libinput list-devices`, `udevadm info`).
    let hold = args
        .iter()
        .position(|arg| arg == "--hold")
        .and_then(|index| args.get(index + 1))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let output = args
        .iter()
        .position(|arg| arg == "--output")
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| libretab_input::layout::EVDI_OUTPUT_NAME.to_owned());

    // The probe is about what the compositor says, so a missing output shows up
    // as a mapping error instead of a guess.
    let mapping = OutputMapping::new(output.clone());
    println!("output: {output}");
    match mapping.geometry() {
        Some(geometry) => println!(
            "geometry: x={} y={} {}x{}",
            geometry.x, geometry.y, geometry.width, geometry.height
        ),
        None => println!(
            "geometry: unknown (is the output enabled? the probe will report a mapping error)"
        ),
    }

    let mut sink = match UinputSink::open(mapping) {
        Ok(sink) => sink,
        Err(err) => {
            eprintln!("could not create the uinput devices: {err}");
            std::process::exit(1);
        }
    };
    println!("created \"{PEN_DEVICE_NAME}\" and \"{TOUCH_DEVICE_NAME}\"");

    if delay > 0 {
        println!("injecting in {delay} s");
        std::thread::sleep(std::time::Duration::from_secs(delay));
    }

    if !gesture {
        println!("no events injected; re-run with --gesture to draw and tap");
        if hold > 0 {
            println!("holding the devices for {hold} s");
            std::thread::sleep(std::time::Duration::from_secs(hold));
        }
        return;
    }

    // A diagonal pen stroke: hover in, touch down, move across the output with
    // rising pressure, then lift. Intermediate points are what a moving pen
    // sends, and they are what the mapping is checked against.
    let points = [1_000_u16, 16_000, 32_000, 48_000, 64_535];
    let mut events = Vec::new();
    if !touch_only {
        events.push(InputEvent::Pen(PenEvent {
            phase: PenPhase::Hover,
            x: 0,
            y: 0,
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            distance: 80,
            tool: PenTool::Pen,
            buttons: 0,
            event_us: 0,
        }));
        events.push(InputEvent::Pen(PenEvent {
            phase: PenPhase::Down,
            x: points[0],
            y: points[0],
            pressure: 1_000,
            tilt_x: 0,
            tilt_y: 0,
            distance: 0,
            tool: PenTool::Pen,
            buttons: 0,
            event_us: 1,
        }));
        for (index, x) in points.iter().enumerate().skip(1) {
            events.push(InputEvent::Pen(PenEvent {
                phase: PenPhase::Move,
                x: *x,
                y: *x,
                pressure: 1_000 + (index as u16) * 12_000,
                tilt_x: 1_500,
                tilt_y: -1_500,
                distance: 0,
                tool: PenTool::Pen,
                buttons: 0,
                event_us: 2 + index as u64,
            }));
        }
        events.push(InputEvent::Pen(PenEvent {
            phase: PenPhase::Up,
            x: points[points.len() - 1],
            y: points[points.len() - 1],
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            distance: 0,
            tool: PenTool::Pen,
            buttons: 0,
            event_us: 10,
        }));
    }

    // A two-finger tap in the middle of the output, so the touchscreen half of
    // the sink is exercised too.
    let fingers = |phase: TouchPhase| {
        InputEvent::Touch(TouchEvent {
            phase,
            points: vec![
                TouchPoint {
                    id: 0,
                    x: 30_000,
                    y: 30_000,
                    pressure: 40_000,
                    size: 500,
                },
                TouchPoint {
                    id: 1,
                    x: 36_000,
                    y: 30_000,
                    pressure: 40_000,
                    size: 500,
                },
            ],
            event_us: 20,
        })
    };
    if !pen_only {
        events.push(fingers(TouchPhase::Down));
        events.push(fingers(TouchPhase::Up));
    }

    // A single tap at one raw point replaces the whole gesture, so the
    // compositor's absolute mapping can be measured point by point.
    if let Some((x, y)) = at {
        if touch_only {
            let point = TouchPoint {
                id: 0,
                x,
                y,
                pressure: 40_000,
                size: 500,
            };
            events = vec![
                InputEvent::Touch(TouchEvent {
                    phase: TouchPhase::Down,
                    points: vec![point],
                    event_us: 0,
                }),
                InputEvent::Touch(TouchEvent {
                    phase: TouchPhase::Up,
                    points: Vec::new(),
                    event_us: 1,
                }),
            ];
        } else {
            let tap = |phase: PenPhase, pressure: u16| {
                InputEvent::Pen(PenEvent {
                    phase,
                    x,
                    y,
                    pressure,
                    tilt_x: 0,
                    tilt_y: 0,
                    distance: if phase == PenPhase::Hover { 80 } else { 0 },
                    tool: PenTool::Pen,
                    buttons: 0,
                    event_us: 0,
                })
            };
            events = vec![
                tap(PenPhase::Hover, 0),
                tap(PenPhase::Down, 32_000),
                tap(PenPhase::Up, 0),
            ];
        }
    }

    for event in &events {
        if let Err(err) = sink.apply(event) {
            eprintln!("injecting {event:?} failed: {err}");
            std::process::exit(1);
        }
        // Slow enough to watch, and to keep the kernel's event rate plausible.
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    println!("injected {} events", events.len());
    if hold > 0 {
        println!("holding the devices for {hold} s");
        std::thread::sleep(std::time::Duration::from_secs(hold));
    }
}

#[cfg(not(all(target_os = "linux", feature = "uinput")))]
fn main() {
    eprintln!("uinput_probe needs Linux and the `uinput` feature");
    std::process::exit(1);
}
