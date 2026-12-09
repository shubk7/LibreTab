//! Reads the IddCx frame transport from the driver.
//!
//! The driver copies every acquired swap-chain frame into a named shared
//! section and signals a named event; this module maps both, copies the newest
//! complete slot into a staging buffer and hands the pixels to the pipeline in
//! the same BGRA layout evdi produces on Linux.
//!
//! The layout lives in `driver/windows/Control.h`; the constants and structs
//! here mirror it and the unit tests keep the two in sync. A consumer that is
//! allowed to open the control interface (SYSTEM or Administrators) is also
//! allowed to open the section: both use the same security boundary.

// FFI lives only in the platform modules: the workspace denies unsafe_code and
// this is the Windows shared-memory exception, like `swdevice`.
#![allow(unsafe_code)]

use std::ptr;
use std::slice;
use std::time::{Duration, Instant};

use libretab_proto::messages::DisplayMode;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{HRESULT, PCWSTR};

use crate::swdevice::{IddCxControl, api_error};
use crate::{CapturedFrame, DirtyRect, DisplayError, PixelFormat};

// Must match driver/windows/Control.h.
const FRAME_ABI_VERSION: u32 = 1;
const FRAME_FORMAT_BGRA8: u32 = 1;
const FRAME_HEADER_SIZE: usize = 4096;
const FRAME_PIXELS_OFFSET: usize = 64;
// A mode is validated by libretab-proto, and a section larger than this would
// fail to allocate in the driver anyway.
const MAX_DIMENSION: u32 = 16_384;
// The driver re-creates the ring on a mode change; poll the control interface
// for a new generation after this many empty waits.
const GENERATION_CHECK_INTERVAL: u32 = 20;
const ATTACH_RETRY: Duration = Duration::from_millis(50);
// Cap one event wait so the heartbeat is refreshed even when frames are idle.
const MAX_WAIT: Duration = Duration::from_millis(100);

/// Geometry of the driver's frame ring.
///
/// `generation` is 0 when no swap chain is assigned. Names are derived from
/// it, so a consumer must re-open the section after it changes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameInfo {
    /// ABI version, currently 1.
    pub version: u32,
    /// Ring generation; 0 means no ring exists.
    pub generation: u32,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Bytes per row in the ring, always `width * 4`.
    pub stride: u32,
    /// Pixel format; 1 is BGRA.
    pub format: u32,
    /// Active refresh rate in millihertz.
    pub refresh_mhz: u32,
    /// Number of ring slots.
    pub slot_count: u32,
    /// Bytes per slot, including the slot header and alignment padding.
    pub slot_size: u64,
}

const _: () = assert!(std::mem::size_of::<FrameInfo>() == 40);

/// Mirrors `LibreTabFrameHeader` in `Control.h`.
#[repr(C)]
struct FrameHeader {
    version: u32,
    generation: u32,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
    refresh_mhz: u32,
    slot_count: u32,
    slot_size: u64,
    qpc_frequency: u64,
    consumer_heartbeat: i64,
    publish_count: i64,
    drop_count: i64,
    heartbeat_seen: i64,
    qpc_last_publish: u64,
}

const _: () = assert!(std::mem::size_of::<FrameHeader>() == 88);

/// Mirrors the start of `LibreTabFrameSlot` in `Control.h`.
#[repr(C)]
struct SlotHeader {
    sequence: u64,
    qpc_present: u64,
    qpc_ready: u64,
}

const _: () = assert!(std::mem::size_of::<SlotHeader>() == 24);

/// Producer counters from the ring header, for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Frames the driver copied into the ring.
    pub publish_count: i64,
    /// Frames the driver skipped because no consumer was alive.
    pub drop_count: i64,
    /// Consumer heartbeat the driver read on its last check.
    pub heartbeat_seen: i64,
}

/// A source of ring geometry for a consumer.
///
/// A directly attached consumer reads it from the control interface. A
/// consumer that received duplicated handles from the privileged display
/// helper reads it over the helper's local pipe instead, because it has no
/// control handle of its own.
pub trait FrameInfoSource: Send {
    /// Current ring geometry; `generation` is 0 when no ring exists.
    fn frame_info(&self) -> Result<FrameInfo, DisplayError>;
}

impl FrameInfoSource for IddCxControl {
    fn frame_info(&self) -> Result<FrameInfo, DisplayError> {
        IddCxControl::frame_info(self)
    }
}

/// An opened section and event for a ring, before mapping.
///
/// The privileged display helper uses this to obtain handles it can duplicate
/// into the daemon; the daemon maps them with [`WindowsFrameSource::from_handles`].
pub struct RingHandles {
    /// Shared-section handle, opened for read/write.
    pub section: HANDLE,
    /// Auto-reset ready event.
    pub event: HANDLE,
}

impl Drop for RingHandles {
    fn drop(&mut self) {
        // SAFETY: both handles are owned by this value and closed at most once.
        unsafe {
            let _ = CloseHandle(self.section);
            let _ = CloseHandle(self.event);
        }
    }
}

/// Open the current ring's section and event by name.
///
/// This is the privileged half of the frame transport: the objects are
/// administrator-only, so only the display helper can call it. The daemon
/// receives the handles duplicated into its process instead.
///
/// # Errors
/// Returns [`DisplayError::Backend`] when the geometry is invalid or the
/// section/event cannot be opened.
pub fn open_ring_handles(info: FrameInfo) -> Result<RingHandles, DisplayError> {
    validate(&info)?;
    let section_name = wide(&format!("Global\\LibreTabFrames.{}", info.generation));
    // SAFETY: the name is a live NUL-terminated UTF-16 string. Read/write is
    // required because the consumer bumps the heartbeat in the header.
    let section = unsafe {
        OpenFileMappingW(
            FILE_MAP_READ.0 | FILE_MAP_WRITE.0,
            false,
            PCWSTR(section_name.as_ptr()),
        )
    }
    .map_err(|err| api_error("could not open the LibreTab frame section", &err))?;

    let event_name = wide(&format!("Global\\LibreTabFramesReady.{}", info.generation));
    // SAFETY: the name is a live NUL-terminated UTF-16 string.
    let event = match unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            PCWSTR(event_name.as_ptr()),
        )
    } {
        Ok(handle) => handle,
        Err(err) => {
            // SAFETY: the section handle is owned here and closed once.
            unsafe {
                let _ = CloseHandle(section);
            }
            return Err(api_error("could not open the LibreTab frame event", &err));
        }
    };
    Ok(RingHandles { section, event })
}

/// A consumer of the driver's shared frame ring.
///
/// Attaching takes ownership of the control handle so the frame info and the
/// control interface cannot drift apart. Only one consumer is supported; the
/// driver reacts to the newest heartbeat.
pub struct WindowsFrameSource {
    info_source: Box<dyn FrameInfoSource>,
    mapping: HANDLE,
    ready: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    info: FrameInfo,
    staging: Vec<u8>,
    full_rect: DirtyRect,
    // Highest published sequence already copied.
    sequence: u64,
    // QPC timestamp of the frame just copied into `staging`.
    last_qpc_ready: u64,
    empty_waits: u32,
    // Incremented once per `next_frame` so the driver sees a live consumer.
    heartbeat: i64,
    // Diagnostics for the example and the VM harness.
    wake_count: u64,
    timeout_count: u64,
    retry_count: u64,
}

/// Counters describing how the consumer spent its time, for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsumerStats {
    /// Event wake-ups.
    pub wakes: u64,
    /// Waits that reached their timeout.
    pub timeouts: u64,
    /// Copies discarded because the driver overwrote the slot (seqlock).
    pub retries: u64,
}

// SAFETY: the handles in this value were transferred to it. The ring is
// produced by the driver with its own synchronization (seqlock), and the
// heartbeat is the only value this side writes. Moving ownership between
// threads does not introduce concurrency.
unsafe impl Send for WindowsFrameSource {}

impl WindowsFrameSource {
    /// Attach to the running driver's frame ring.
    ///
    /// Waits up to `timeout` for the monitor's swap chain to be assigned.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when no ring appears in time, the
    /// section or event cannot be opened, or the driver reports an ABI this
    /// build does not understand.
    pub fn attach(control: IddCxControl, timeout: Duration) -> Result<Self, DisplayError> {
        let deadline = Instant::now() + timeout;
        let mut control = control;
        loop {
            let info = control.frame_info()?;
            if info.generation != 0 && info.width != 0 {
                match Self::try_open(control, info) {
                    Ok(Opened::Ready(source)) => return Ok(source),
                    Ok(Opened::Missing(returned)) => control = returned,
                    Err(err) => return Err(err),
                }
            }
            if Instant::now() >= deadline {
                return Err(DisplayError::Backend(
                    "the LibreTab display did not publish a frame ring".into(),
                ));
            }
            std::thread::sleep(ATTACH_RETRY);
        }
    }

    /// Geometry of the attached ring.
    #[must_use]
    pub fn info(&self) -> FrameInfo {
        self.info
    }

    /// Consumer-side counters for this attachment.
    #[must_use]
    pub fn consumer_stats(&self) -> ConsumerStats {
        ConsumerStats {
            wakes: self.wake_count,
            timeouts: self.timeout_count,
            retries: self.retry_count,
        }
    }

    /// Producer counters, read straight from the shared header.
    #[must_use]
    pub fn stats(&self) -> FrameStats {
        let header = self.header();
        // SAFETY: both counters live in the mapped header and are written by
        // the driver with interlocked operations.
        unsafe {
            FrameStats {
                publish_count: ptr::read_volatile(ptr::addr_of!((*header).publish_count)),
                drop_count: ptr::read_volatile(ptr::addr_of!((*header).drop_count)),
                heartbeat_seen: ptr::read_volatile(ptr::addr_of!((*header).heartbeat_seen)),
            }
        }
    }

    fn try_open(control: IddCxControl, info: FrameInfo) -> Result<Opened, DisplayError> {
        validate(&info)?;

        let section_name = wide(&format!("Global\\LibreTabFrames.{}", info.generation));
        // SAFETY: the name is a live NUL-terminated UTF-16 string. A map view
        // is opened read/write because the consumer bumps the heartbeat.
        let mapping = match unsafe {
            OpenFileMappingW(
                FILE_MAP_READ.0 | FILE_MAP_WRITE.0,
                false,
                PCWSTR(section_name.as_ptr()),
            )
        } {
            Ok(handle) => handle,
            Err(err) if is_not_found(&err) => return Ok(Opened::Missing(control)),
            Err(err) => {
                return Err(api_error("could not open the LibreTab frame section", &err));
            }
        };

        // SAFETY: `mapping` is a live section handle and a zero size maps the
        // whole object.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0) };
        if view.Value.is_null() {
            // SAFETY: the mapping handle is owned here and closed once.
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return Err(last_error("could not map the LibreTab frame section"));
        }

        let event_name = wide(&format!("Global\\LibreTabFramesReady.{}", info.generation));
        // SAFETY: the name is a live NUL-terminated UTF-16 string.
        let ready = match unsafe {
            OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE,
                false,
                PCWSTR(event_name.as_ptr()),
            )
        } {
            Ok(handle) => handle,
            Err(err) => {
                // SAFETY: both handles are owned here and released once.
                unsafe {
                    let _ = UnmapViewOfFile(view);
                    let _ = CloseHandle(mapping);
                }
                if is_not_found(&err) {
                    return Ok(Opened::Missing(control));
                }
                return Err(api_error("could not open the LibreTab frame event", &err));
            }
        };

        let source = Self {
            info_source: Box::new(control),
            mapping,
            ready,
            view,
            info,
            staging: vec![0_u8; info.stride as usize * info.height as usize],
            full_rect: DirtyRect::full(info.width, info.height),
            sequence: 0,
            last_qpc_ready: 0,
            empty_waits: 0,
            heartbeat: 0,
            wake_count: 0,
            timeout_count: 0,
            retry_count: 0,
        };
        // Dropping the source on a mismatch closes every handle.
        source.verify_header()?;
        Ok(Opened::Ready(source))
    }

    /// Attach to a ring whose section and event handles were duplicated into
    /// this process by the privileged display helper.
    ///
    /// The handles are owned by the returned source and closed on drop.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the geometry is invalid or the
    /// section header does not match the helper's frame info.
    pub fn from_handles(
        mapping: HANDLE,
        ready: HANDLE,
        info: FrameInfo,
        info_source: Box<dyn FrameInfoSource>,
    ) -> Result<Self, DisplayError> {
        if let Err(err) = validate(&info) {
            // SAFETY: both handles were transferred to this function.
            unsafe {
                let _ = CloseHandle(ready);
                let _ = CloseHandle(mapping);
            }
            return Err(err);
        }
        // SAFETY: `mapping` is a live section handle and a zero size maps the
        // whole object.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0) };
        if view.Value.is_null() {
            // SAFETY: both handles are owned here and closed once.
            unsafe {
                let _ = CloseHandle(ready);
                let _ = CloseHandle(mapping);
            }
            return Err(last_error(
                "could not map the duplicated LibreTab frame section",
            ));
        }

        let source = Self {
            info_source,
            mapping,
            ready,
            view,
            info,
            staging: vec![0_u8; info.stride as usize * info.height as usize],
            full_rect: DirtyRect::full(info.width, info.height),
            sequence: 0,
            last_qpc_ready: 0,
            empty_waits: 0,
            heartbeat: 0,
            wake_count: 0,
            timeout_count: 0,
            retry_count: 0,
        };
        // Dropping the source on a mismatch closes every handle.
        source.verify_header()?;
        Ok(source)
    }

    /// Wait up to `timeout` for a frame newer than the last one returned.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the driver re-created the ring
    /// (the caller must attach again) or when the section becomes invalid.
    pub fn next_frame(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        // The driver only copies while a consumer proves it is alive. One
        // heartbeat per call is plenty: callers wait at most 100 ms, and the
        // driver tolerates two seconds without a change.
        self.touch();

        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait_ms = remaining.min(MAX_WAIT).as_millis() as u32;
            // SAFETY: `ready` is a live auto-reset event owned by this value.
            let wait = unsafe { WaitForSingleObject(self.ready, wait_ms) };
            if wait == WAIT_OBJECT_0 {
                self.wake_count += 1;
                if self.copy_newest()? {
                    // Leave the loop before taking the borrow of `staging`, so
                    // the mutable borrow ends and the frame can be returned.
                    break;
                }
                // Signalled without a newer complete slot: loop until the
                // deadline instead of spinning on the same wake-up.
            } else if wait != WAIT_TIMEOUT {
                return Err(last_error("waiting for a LibreTab frame failed"));
            } else {
                self.timeout_count += 1;
            }

            if Instant::now() >= deadline {
                self.empty_waits += 1;
                if self.empty_waits >= GENERATION_CHECK_INTERVAL {
                    self.empty_waits = 0;
                    self.check_generation()?;
                }
                return Ok(None);
            }
        }
        Ok(Some(self.frame()))
    }

    /// Copy the newest complete slot into `staging`.
    ///
    /// Returns false when there is nothing newer to copy, either because no
    /// slot has been published yet or because the driver overwrote the slot
    /// during the copy.
    fn copy_newest(&mut self) -> Result<bool, DisplayError> {
        let base = self.view.Value.cast::<u8>();
        // SAFETY: the section begins with the header, which `verify_header`
        // validated before this source was created.
        let generation =
            unsafe { ptr::read_volatile(ptr::addr_of!((*base.cast::<FrameHeader>()).generation)) };
        if generation != self.info.generation {
            return Err(stale());
        }

        let Some((sequence, slot)) = self.newest_slot() else {
            return Ok(false);
        };

        // Copy the pixels out: the encoder holds a frame for milliseconds, far
        // longer than the driver's next slot, so borrowing the mapping would
        // race with the producer.
        let stride = self.info.stride as usize;
        let height = self.info.height as usize;
        let source = self.slot_pixels(slot);
        // SAFETY: `validate` proved the ring contains this slot and its pixels,
        // and the destination buffer was allocated for `stride * height`.
        unsafe {
            ptr::copy_nonoverlapping(source, self.staging.as_mut_ptr(), stride * height);
        }

        // Seqlock: the driver sets the sequence to an odd value before writing
        // the slot and back to an even value afterwards. A different value
        // means the copy may mix two frames.
        if self.slot_sequence(slot) != sequence {
            self.retry_count += 1;
            return Ok(false);
        }

        self.sequence = sequence;
        // SAFETY: the slot header is inside the mapping and its sequence was
        // just verified as complete.
        self.last_qpc_ready =
            unsafe { ptr::read_volatile(ptr::addr_of!((*self.slot_header(slot)).qpc_ready)) };
        Ok(true)
    }

    fn frame(&self) -> CapturedFrame<'_> {
        let qpc_ready = self.last_qpc_ready;
        let qpc_frequency =
            unsafe { ptr::read_volatile(ptr::addr_of!((*self.header()).qpc_frequency)) };
        let pts_us = qpc_ready
            .saturating_mul(1_000_000)
            .checked_div(qpc_frequency)
            .unwrap_or(0);
        let stride = self.info.stride as usize;
        CapturedFrame {
            mode: DisplayMode {
                width: self.info.width as u16,
                height: self.info.height as u16,
                refresh_mhz: self.info.refresh_mhz,
            },
            format: PixelFormat::Bgra8,
            stride,
            data: &self.staging[..stride * self.info.height as usize],
            pts_us,
            dirty_rects: slice::from_ref(&self.full_rect),
        }
    }

    fn header(&self) -> *const FrameHeader {
        self.view.Value.cast::<FrameHeader>()
    }

    fn slot_header(&self, slot: u32) -> *const SlotHeader {
        let offset = FRAME_HEADER_SIZE + slot as usize * self.info.slot_size as usize;
        // SAFETY: the base is the mapped section and the offset is bounded by
        // `validate`.
        unsafe {
            self.view
                .Value
                .cast::<u8>()
                .add(offset)
                .cast::<SlotHeader>()
        }
    }

    fn slot_pixels(&self, slot: u32) -> *const u8 {
        let offset = FRAME_HEADER_SIZE + slot as usize * self.info.slot_size as usize;
        // SAFETY: same proof as `slot_header`; the pixels start after the
        // slot header and `validate` proved they fit in the slot.
        unsafe {
            self.view
                .Value
                .cast::<u8>()
                .add(offset + FRAME_PIXELS_OFFSET)
        }
    }

    fn slot_sequence(&self, slot: u32) -> u64 {
        let sequence = unsafe { ptr::addr_of!((*self.slot_header(slot)).sequence) };
        // SAFETY: the driver writes the sequence atomically; a volatile read
        // is enough on x86-64, and a torn value simply fails the comparison.
        unsafe { ptr::read_volatile(sequence) }
    }

    fn newest_slot(&self) -> Option<(u64, u32)> {
        let mut best: Option<(u64, u32)> = None;
        for slot in 0..self.info.slot_count {
            let sequence = self.slot_sequence(slot);
            if sequence == 0 || !sequence.is_multiple_of(2) || sequence <= self.sequence {
                continue;
            }
            if best.is_none_or(|(current, _)| sequence > current) {
                best = Some((sequence, slot));
            }
        }
        best
    }

    fn verify_header(&self) -> Result<(), DisplayError> {
        let header = self.header();
        // SAFETY: every field read here is inside the mapped header.
        let fields = unsafe {
            (
                ptr::read_volatile(ptr::addr_of!((*header).version)),
                ptr::read_volatile(ptr::addr_of!((*header).generation)),
                ptr::read_volatile(ptr::addr_of!((*header).width)),
                ptr::read_volatile(ptr::addr_of!((*header).height)),
                ptr::read_volatile(ptr::addr_of!((*header).stride)),
                ptr::read_volatile(ptr::addr_of!((*header).slot_count)),
                ptr::read_volatile(ptr::addr_of!((*header).slot_size)),
            )
        };
        if fields.0 != FRAME_ABI_VERSION {
            return Err(DisplayError::Backend(format!(
                "the LibreTab frame ring uses ABI {}, this build understands {FRAME_ABI_VERSION}",
                fields.0
            )));
        }
        if fields.1 != self.info.generation
            || fields.2 != self.info.width
            || fields.3 != self.info.height
            || fields.4 != self.info.stride
            || fields.5 != self.info.slot_count
            || fields.6 != self.info.slot_size
        {
            return Err(DisplayError::Backend(
                "the LibreTab frame ring does not match the control interface".into(),
            ));
        }
        Ok(())
    }

    fn check_generation(&mut self) -> Result<(), DisplayError> {
        let info = self.info_source.frame_info()?;
        if info.generation != self.info.generation {
            return Err(stale());
        }
        Ok(())
    }

    fn touch(&mut self) {
        self.heartbeat = self.heartbeat.wrapping_add(1);
        let heartbeat =
            unsafe { ptr::addr_of_mut!((*self.header().cast_mut()).consumer_heartbeat) };
        // SAFETY: only this consumer writes the field, it is 8-byte aligned
        // inside the section, and the section is mapped read/write.
        unsafe { ptr::write_volatile(heartbeat, self.heartbeat) };
    }
}

impl Drop for WindowsFrameSource {
    fn drop(&mut self) {
        // SAFETY: each handle and the view are owned by this value and released
        // exactly once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.ready);
            let _ = CloseHandle(self.mapping);
        }
    }
}

enum Opened {
    Ready(WindowsFrameSource),
    Missing(IddCxControl),
}

fn validate(info: &FrameInfo) -> Result<(), DisplayError> {
    if info.version != FRAME_ABI_VERSION {
        return Err(DisplayError::Backend(format!(
            "the LibreTab frame ring reports ABI {}, this build understands {FRAME_ABI_VERSION}",
            info.version
        )));
    }
    if info.format != FRAME_FORMAT_BGRA8 {
        return Err(DisplayError::Backend(format!(
            "the LibreTab frame ring uses pixel format {}, expected BGRA",
            info.format
        )));
    }
    if info.width == 0
        || info.height == 0
        || info.width > MAX_DIMENSION
        || info.height > MAX_DIMENSION
        || info.stride != info.width * 4
    {
        return Err(DisplayError::Backend(format!(
            "the LibreTab frame ring has an invalid geometry: {}x{} stride {}",
            info.width, info.height, info.stride
        )));
    }
    let minimum_slot = FRAME_PIXELS_OFFSET as u64 + u64::from(info.stride) * u64::from(info.height);
    if info.slot_count == 0 || info.slot_count > 8 || info.slot_size < minimum_slot {
        return Err(DisplayError::Backend(
            "the LibreTab frame ring has an invalid slot layout".into(),
        ));
    }
    Ok(())
}

fn stale() -> DisplayError {
    DisplayError::Stale
}

fn is_not_found(error: &windows::core::Error) -> bool {
    let code = error.code();
    code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
        || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
}

fn last_error(action: &str) -> DisplayError {
    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    DisplayError::Backend(format!("{action}: OS error {code}"))
}

fn wide(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_info() -> FrameInfo {
        FrameInfo {
            version: FRAME_ABI_VERSION,
            generation: 7,
            width: 2000,
            height: 1200,
            stride: 8000,
            format: FRAME_FORMAT_BGRA8,
            refresh_mhz: 60_000,
            slot_count: 3,
            slot_size: 9_601_024,
        }
    }

    #[test]
    fn accepts_the_default_mode() {
        assert!(validate(&default_info()).is_ok());
    }

    #[test]
    fn rejects_a_slot_that_cannot_hold_the_pixels() {
        let mut info = default_info();
        info.slot_size = 64;
        assert!(validate(&info).is_err());
    }

    #[test]
    fn rejects_a_stride_that_is_not_width_times_four() {
        let mut info = default_info();
        info.stride += 4;
        assert!(validate(&info).is_err());
    }

    #[test]
    fn rejects_an_unknown_abi() {
        let mut info = default_info();
        info.version = 2;
        assert!(validate(&info).is_err());
    }
}
