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

#[cfg(all(target_os = "linux", feature = "uinput"))]
fn main() {
    use libretab_input::uinput::{PEN_DEVICE_NAME, TOUCH_DEVICE_NAME, UinputSink};
    use libretab_input::{InputSink, layout::OutputMapping};
    use libretab_proto::input::{
        InputEvent, PenEvent, PenPhase, PenTool, TouchEvent, TouchPhase, TouchPoint,
    };

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("usage: uinput_probe [--output NAME] [--gesture] [--hold SECONDS]");
        return;
    }
    let gesture = args.iter().any(|arg| arg == "--gesture");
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

    // No configured fallback: this probe is about what the compositor says, so
    // a missing rectangle should show up as a mapping error rather than a guess.
    let mapping = OutputMapping::new(output.clone(), None);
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
    let mut events = vec![InputEvent::Pen(PenEvent {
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
    })];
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
    events.push(fingers(TouchPhase::Down));
    events.push(fingers(TouchPhase::Up));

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
