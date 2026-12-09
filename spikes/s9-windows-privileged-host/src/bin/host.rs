//! Elevated side of the S9 probe.
//!
//! Creates an administrator-only section and event, duplicates their handles
//! into a target (limited) process, and then writes counters into the section
//! while reading the target's heartbeat. The target maps the duplicated
//! handles and proves both directions work without the section DACL allowing
//! it to open the objects by name.
//!
//! Usage: host.exe --client-pid PID --handles PATH [--seconds N]

use std::env;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::process::ExitCode;
use std::ptr;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, LocalFree, DUPLICATE_HANDLE_OPTIONS, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE,
    SECTION_MAP_READ, SECTION_MAP_WRITE,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, SetEvent, PROCESS_DUP_HANDLE,
    SYNCHRONIZATION_SYNCHRONIZE,
};

const MAGIC: u64 = 0x5a5a_1234_5678_9abc;
const OFFSET_COUNTER: usize = 8;
const OFFSET_HEARTBEAT: usize = 16;
const SECONDS: u64 = 4;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("host: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut client_pid = None;
    let mut handles_path = None;
    let mut seconds = SECONDS;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--client-pid" => client_pid = args.next().and_then(|v| v.parse().ok()),
            "--handles" => handles_path = args.next(),
            "--seconds" => seconds = args.next().and_then(|v| v.parse().ok()).unwrap_or(SECONDS),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let client_pid = client_pid.ok_or("--client-pid is required")?;
    let handles_path = handles_path.ok_or("--handles is required")?;

    let descriptor = security_descriptor()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };

    // SAFETY: the attributes point at a live descriptor for the duration of
    // both create calls; a 4096-byte section is enough for the probe.
    let section = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            Some(&attributes),
            PAGE_READWRITE,
            0,
            4096,
            w!("Global\\S9ProbeFrames"),
        )
    }?;
    // SAFETY: the event uses the same live attributes; auto-reset matches the
    // driver's frame event.
    let event =
        unsafe { CreateEventW(Some(&attributes), false, false, w!("Global\\S9ProbeReady")) }?;
    // SAFETY: the descriptor is no longer needed after both objects exist.
    unsafe {
        LocalFree(Some(HLOCAL(descriptor.0)));
    }

    // SAFETY: the section handle is live and a zero size maps the whole object.
    let view = unsafe { MapViewOfFile(section, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
    if view.Value.is_null() {
        return Err("could not map the probe section".into());
    }
    let base = view.Value.cast::<u8>();
    // SAFETY: the mapping is at least 4096 bytes; the offsets are inside it.
    unsafe {
        ptr::write_volatile(base.cast::<u64>(), MAGIC);
        ptr::write_volatile(base.add(OFFSET_COUNTER).cast::<u64>(), 0);
        ptr::write_volatile(base.add(OFFSET_HEARTBEAT).cast::<u64>(), 0);
    }

    // SAFETY: the PID and handles are valid; the target gets only the access it
    // needs to map the section and wait on the event.
    let process = unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, client_pid) }?;
    let mut client_section = HANDLE::default();
    let mut client_event = HANDLE::default();
    unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            section,
            process,
            &mut client_section,
            SECTION_MAP_READ.0 | SECTION_MAP_WRITE.0,
            false,
            DUPLICATE_HANDLE_OPTIONS(0),
        )?;
        DuplicateHandle(
            GetCurrentProcess(),
            event,
            process,
            &mut client_event,
            SYNCHRONIZATION_SYNCHRONIZE.0,
            false,
            DUPLICATE_HANDLE_OPTIONS(0),
        )?;
    }
    std::fs::write(
        &handles_path,
        format!(
            "section={} event={}\n",
            client_section.0 as usize, client_event.0 as usize
        ),
    )?;
    println!("host: duplicated handles into pid {client_pid}");

    // Give the client time to read the file and map before the first event.
    std::thread::sleep(Duration::from_millis(500));
    let mut counter = 0_u64;
    for _ in 0..(seconds * 10) {
        counter += 1;
        // SAFETY: the counter offset is inside the mapped section. Only this
        // process writes it.
        unsafe { ptr::write_volatile(base.add(OFFSET_COUNTER).cast::<u64>(), counter) };
        // SAFETY: the event handle is live and owned here.
        unsafe {
            SetEvent(event)?;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // SAFETY: the heartbeat offset is inside the mapped section; the client
    // writes it, this side only reads.
    let heartbeat = unsafe { ptr::read_volatile(base.add(OFFSET_HEARTBEAT).cast::<u64>()) };
    println!("host: counter={counter} heartbeat={heartbeat}");
    if heartbeat == 0 {
        return Err("the limited client never wrote a heartbeat".into());
    }

    // SAFETY: every handle and the view are owned here and released once.
    unsafe {
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(process);
        let _ = CloseHandle(client_section);
        let _ = CloseHandle(client_event);
        let _ = CloseHandle(event);
        let _ = CloseHandle(section);
    }
    Ok(())
}

fn security_descriptor() -> Result<PSECURITY_DESCRIPTOR, Box<dyn std::error::Error>> {
    // SYSTEM and Administrators only, the same boundary as the driver's ring.
    let sddl: Vec<u16> = OsStr::new("D:P(A;;GA;;;SY)(A;;GA;;;BA)")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the string is NUL-terminated and the output pointer is valid.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            1,
            &mut descriptor,
            None,
        )?;
    }
    Ok(descriptor)
}
