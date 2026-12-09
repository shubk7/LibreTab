//! Limited side of the S9 probe.
//!
//! Polls for the handle file the elevated host writes, maps the duplicated
//! section handle, waits on the duplicated event and writes a heartbeat. The
//! section DACL is administrator-only, so if this works the limited process
//! really is using the duplicated handles rather than opening the objects.
//!
//! Usage: client.exe --handles PATH [--seconds N]

use std::env;
use std::process::ExitCode;
use std::ptr;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, FILE_MAP_READ,
};
use windows::Win32::System::Threading::WaitForSingleObject;

const MAGIC: u64 = 0x5a5a_1234_5678_9abc;
const OFFSET_COUNTER: usize = 8;
const OFFSET_HEARTBEAT: usize = 16;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("client: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut handles_path = None;
    let mut seconds = 6_u64;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--handles" => handles_path = args.next(),
            "--seconds" => seconds = args.next().and_then(|v| v.parse().ok()).unwrap_or(6),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let handles_path = handles_path.ok_or("--handles is required")?;

    // The host duplicates the handles after this process starts, so wait for
    // the file instead of assuming an order between the two scheduled tasks.
    let deadline = Instant::now() + Duration::from_secs(15);
    let contents = loop {
        if let Ok(contents) = std::fs::read_to_string(&handles_path) {
            if contents.contains("section=") {
                break contents;
            }
        }
        if Instant::now() >= deadline {
            return Err("the host never published the handles file".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (section_value, event_value) = parse(&contents)?;
    println!("client: got section={section_value} event={event_value}");

    let section = HANDLE(section_value as *mut std::ffi::c_void);
    let event = HANDLE(event_value as *mut std::ffi::c_void);

    // The section DACL is administrator-only. If this limited process can
    // open the name, the probe would not prove that the duplicated handle is
    // what made the mapping possible.
    // SAFETY: the name is a static NUL-terminated string.
    if let Ok(named) = unsafe {
        OpenFileMappingW(
            FILE_MAP_READ.0,
            false,
            windows::core::w!("Global\\S9ProbeFrames"),
        )
    } {
        // SAFETY: the handle was just opened and is owned here.
        unsafe {
            let _ = CloseHandle(named);
        }
        return Err("the limited client opened the admin-only section by name".into());
    }
    println!("client: named open was denied, as intended");

    // SAFETY: both handles were duplicated into this process by the host with
    // map-read/write and wait access respectively.
    let view = unsafe { MapViewOfFile(section, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
    if view.Value.is_null() {
        return Err("could not map the duplicated section handle".into());
    }
    let base = view.Value.cast::<u8>();
    // SAFETY: the mapping is at least 4096 bytes.
    let magic = unsafe { ptr::read_volatile(base.cast::<u64>()) };
    if magic != MAGIC {
        return Err(format!("unexpected magic {magic:#x}").into());
    }

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut wakes = 0_u64;
    let mut last_counter = 0_u64;
    while Instant::now() < deadline {
        // SAFETY: the event handle was duplicated with SYNCHRONIZE.
        let wait = unsafe { WaitForSingleObject(event, 100) };
        if wait == WAIT_OBJECT_0 {
            wakes += 1;
            // SAFETY: the counter is inside the mapping; the host writes it.
            last_counter = unsafe { ptr::read_volatile(base.add(OFFSET_COUNTER).cast::<u64>()) };
            // SAFETY: the heartbeat is inside the mapping and only this
            // process writes it.
            unsafe {
                ptr::write_volatile(base.add(OFFSET_HEARTBEAT).cast::<u64>(), wakes);
            }
        }
    }
    println!("client: wakes={wakes} last_counter={last_counter}");
    if wakes == 0 {
        return Err("the duplicated event never signalled".into());
    }

    // SAFETY: every handle and the view are owned here and released once.
    unsafe {
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(event);
        let _ = CloseHandle(section);
    }
    Ok(())
}

fn parse(contents: &str) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let mut section = None;
    let mut event = None;
    for field in contents.split_whitespace() {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        let value: u64 = value.parse()?;
        match key {
            "section" => section = Some(value),
            "event" => event = Some(value),
            _ => {}
        }
    }
    Ok((
        section.ok_or("missing section handle")?,
        event.ok_or("missing event handle")?,
    ))
}
