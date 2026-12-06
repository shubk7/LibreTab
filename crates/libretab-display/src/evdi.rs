//! evdi [`DisplayBackend`] for Linux.
//!
//! evdi (the Extensible Virtual Display Interface) is an out-of-tree kernel
//! module plus a small LGPL library. The module creates extra `cardN` DRM
//! nodes; this backend opens one, connects it with the tablet's EDID (see
//! [`build_edid`]), and then receives the composited desktop as BGRA or RGBA
//! with dirty rectangles.
//!
//! Two behaviours the spike (`spikes/s1-evdi/`) established and this
//! implementation relies on:
//!
//! - The client must keep an `evdi_request_update` outstanding and ask for the
//!   next update immediately after each grab. Without an outstanding request
//!   the compositor's pageflips never complete and no frames arrive.
//! - KWin 6.7+ composites evdi outputs on the CPU (evdi is a platform DRM
//!   device without a render node), so mode changes and full-frame updates are
//!   normal; per-frame CPU cost is roughly linear in the mode's pixel count.
//!
//! `libevdi.so.1` is loaded with `dlopen` at runtime instead of linked at
//! build time. Users install evdi from their distribution (AUR/PPA) or through
//! DisplayLink's package, and CI runs on machines without it; a missing
//! library surfaces as a [`DisplayError::Backend`] with installation hints
//! rather than a build or link failure. The ABI we rely on is stable across
//! evdi 1.x and is verified via `evdi_get_lib_version` at load time.

// FFI lives only here: the workspace denies unsafe_code and this module is the
// evdi exception. The unsafe is confined to (a) dlopen/dlsym symbol loading,
// (b) `extern "C"` callbacks that only write fields, and (c) calls into
// libevdi with buffers and handles owned by this module. Everything public is
// safe Rust.
#![allow(unsafe_code)]

use std::collections::HashSet;
use std::ptr;
use std::time::{Duration, Instant};

use core::ffi::{c_int, c_uint, c_void};

use libretab_encode::PixelFormat;
use libretab_proto::messages::DisplayMode;

use crate::edid::build_edid;
use crate::error::DisplayError;
use crate::frame::{CapturedFrame, DirtyRect};
use crate::{DisplayBackend, OutputId};

/// evdi never reports more than this many dirty rectangles per grab
/// (`MAX_DIRTS` in `library/evdi_lib.c`).
const MAX_DIRTS: usize = 16;

/// Number of `/dev/dri/cardN` indexes evdi tracks (`EVDI_USAGE_LEN`).
const EVDI_USAGE_LEN: usize = 64;

/// DRM fourccs evdi's primary plane accepts. `AR24`/`XR24` are ARGB/XRGB8888,
/// i.e. BGRA byte order; `AB24`/`XB24` are ABGR/XBGR8888, i.e. RGBA byte order.
/// A compositor may choose either pair depending on its render device (KWin
/// picks ABGR when it renders evdi on an Intel GPU), so both are supported.
const FOURCC_AR24: u32 = 0x34325241; // 'A' 'R' '2' '4'
const FOURCC_XR24: u32 = 0x34325258; // 'X' 'R' '2' '4'
const FOURCC_AB24: u32 = 0x34324241; // 'A' 'B' '2' '4'
const FOURCC_XB24: u32 = 0x34324258; // 'X' 'B' '2' '4'

mod ffi {
    use core::ffi::{c_char, c_int, c_uint, c_void};
    use std::ffi::CStr;

    /// `RTLD_NOW | RTLD_LOCAL` on glibc/musl; `dlopen` is only ever called
    /// with these, so the constants live here instead of pulling in `libc`.
    pub const RTLD_NOW_LOCAL: c_int = 2;

    unsafe extern "C" {
        pub fn dlerror() -> *mut c_char;
        pub fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlclose(handle: *mut c_void) -> c_int;
    }

    /// Read and clear the pending dlerror message, if any.
    pub fn take_dlerror() -> Option<String> {
        // SAFETY: reads the thread-local error string immediately after the
        // failing call, before anything else can overwrite it.
        let message = unsafe { dlerror() };
        if message.is_null() {
            return None;
        }
        // SAFETY: dlerror strings are NUL-terminated and valid until the next
        // dlerror call.
        let owned = unsafe { CStr::from_ptr(message) }
            .to_string_lossy()
            .into_owned();
        Some(owned)
    }

    // Everything below mirrors `library/evdi_lib.h` from evdi 1.15.1. The C
    // ABI is stable across 1.x (the library is DisplayLink's supported
    // interface), and `evdi_get_lib_version` is checked at load time so a
    // future layout change is reported instead of causing UB.

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct evdi_rect {
        pub x1: c_int,
        pub y1: c_int,
        pub x2: c_int,
        pub y2: c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct evdi_mode {
        pub width: c_int,
        pub height: c_int,
        pub refresh_rate: c_int,
        pub bits_per_pixel: c_int,
        pub pixel_format: c_uint,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct evdi_buffer {
        pub id: c_int,
        pub buffer: *mut c_void,
        pub width: c_int,
        pub height: c_int,
        pub stride: c_int,
        pub rects: *mut evdi_rect,
        pub rect_count: c_int,
    }

    /// Unused by LibreTab, but part of `evdi_event_context`'s layout.
    #[repr(C)]
    pub struct evdi_cursor_set {
        pub hot_x: i32,
        pub hot_y: i32,
        pub width: u32,
        pub height: u32,
        pub enabled: u8,
        pub buffer_length: u32,
        pub buffer: *mut u32,
        pub pixel_format: u32,
        pub stride: u32,
    }

    #[repr(C)]
    pub struct evdi_cursor_move {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    pub struct evdi_ddcci_data {
        pub address: u16,
        pub flags: u16,
        pub buffer_length: u32,
        pub buffer: *mut u8,
    }

    pub type EvdiHandle = *mut c_void;

    /// All seven handlers plus `user_data`, in declaration order: dropping or
    /// reordering any field would corrupt every call into our callbacks.
    #[repr(C)]
    pub struct evdi_event_context {
        pub dpms_handler: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
        pub mode_changed_handler: Option<unsafe extern "C" fn(evdi_mode, *mut c_void)>,
        pub update_ready_handler: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
        pub crtc_state_handler: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
        pub cursor_set_handler: Option<unsafe extern "C" fn(evdi_cursor_set, *mut c_void)>,
        pub cursor_move_handler: Option<unsafe extern "C" fn(evdi_cursor_move, *mut c_void)>,
        pub ddcci_data_handler: Option<unsafe extern "C" fn(evdi_ddcci_data, *mut c_void)>,
        pub user_data: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct evdi_lib_version {
        pub version_major: c_int,
        pub version_minor: c_int,
        pub version_patchlevel: c_int,
    }

    /// `evdi_device_status::AVAILABLE` (the other values, `UNRECOGNIZED = 1`
    /// and `NOT_PRESENT = 2`, simply mean "no usable node here").
    pub const AVAILABLE: c_int = 0;

    pub type FnGetLibVersion = unsafe extern "C" fn(*mut evdi_lib_version);
    pub type FnCheckDevice = unsafe extern "C" fn(c_int) -> c_int;
    pub type FnOpen = unsafe extern "C" fn(c_int) -> EvdiHandle;
    pub type FnOpenAttachedTo = unsafe extern "C" fn(*const c_char) -> EvdiHandle;
    pub type FnClose = unsafe extern "C" fn(EvdiHandle);
    pub type FnConnect2 = unsafe extern "C" fn(EvdiHandle, *const u8, c_uint, u32, u32);
    pub type FnDisconnect = unsafe extern "C" fn(EvdiHandle);
    pub type FnRegisterBuffer = unsafe extern "C" fn(EvdiHandle, evdi_buffer);
    pub type FnUnregisterBuffer = unsafe extern "C" fn(EvdiHandle, c_int);
    pub type FnRequestUpdate = unsafe extern "C" fn(EvdiHandle, c_int) -> bool;
    pub type FnGrabPixels = unsafe extern "C" fn(EvdiHandle, *mut evdi_rect, *mut c_int);
    pub type FnHandleEvents = unsafe extern "C" fn(EvdiHandle, *mut evdi_event_context);
    pub type FnGetEventReady = unsafe extern "C" fn(EvdiHandle) -> c_int;
}

/// Look up one evdi symbol and reinterpret it as its declared signature.
///
/// The transmute is spelled out with the concrete function-pointer type at
/// each call site, so the compiler (and a reviewer) can check it against the
/// `mod ffi` declarations.
macro_rules! resolve {
    ($handle:expr, $name:expr, $ty:ty) => {{
        // SAFETY: `$handle` came from a successful dlopen and outlives the call.
        let symbol = unsafe { ffi::dlsym($handle, $name.as_ptr()) };
        if symbol.is_null() {
            return Err(DisplayError::Backend(format!(
                "libevdi.so.1 is missing symbol {:?}; the installed version \
                 is too old or too new",
                $name
            )));
        }
        // SAFETY: `$ty` is the signature evdi declares for this exact symbol,
        // and function pointers are pointer-sized.
        unsafe { std::mem::transmute::<*mut c_void, $ty>(symbol) }
    }};
}

/// The loaded `libevdi.so.1` and its resolved symbols.
struct Lib {
    handle: *mut c_void,
    get_lib_version: ffi::FnGetLibVersion,
    check_device: ffi::FnCheckDevice,
    open: ffi::FnOpen,
    open_attached_to: ffi::FnOpenAttachedTo,
    close: ffi::FnClose,
    connect2: ffi::FnConnect2,
    disconnect: ffi::FnDisconnect,
    register_buffer: ffi::FnRegisterBuffer,
    unregister_buffer: ffi::FnUnregisterBuffer,
    request_update: ffi::FnRequestUpdate,
    grab_pixels: ffi::FnGrabPixels,
    handle_events: ffi::FnHandleEvents,
    get_event_ready: ffi::FnGetEventReady,
}

// SAFETY: `Lib` owns an opaque dlopen handle and plain function pointers. The
// library is thread-safe (it only does ioctls plus a mutex-protected buffer
// list) and nothing here is shared across threads: every `EvdiOutput` keeps
// its own handle and is owned by one session thread.
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

impl std::fmt::Debug for Lib {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lib").finish_non_exhaustive()
    }
}

impl Lib {
    /// Load `libevdi.so.1` and check the ABI version.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the library is missing or a
    /// symbol is unresolved.
    fn open() -> Result<Self, DisplayError> {
        // libevdi 1.15.1 assumes the kernel module is loaded: without it,
        // `evdi_open_attached_to` dereferences a null device list and the
        // whole daemon dies with SIGSEGV instead of returning an error
        // (B-016). Check the module before touching the library so a missing
        // module is a clear, recoverable failure.
        if !std::path::Path::new("/sys/module/evdi").exists() {
            return Err(DisplayError::Backend(
                "the evdi kernel module is not loaded; run 'sudo modprobe evdi' \
                 (or insmod the built module with initial_device_count=1) and \
                 try again"
                    .to_owned(),
            ));
        }

        // SAFETY: loading a library by its stable soname; NULL is a valid
        // (absent) result and `dlerror` reports why.
        let handle = unsafe { ffi::dlopen(c"libevdi.so.1".as_ptr(), ffi::RTLD_NOW_LOCAL) };
        if handle.is_null() {
            let detail = ffi::take_dlerror().unwrap_or_else(|| "library not found".to_owned());
            return Err(DisplayError::Backend(format!(
                "could not load libevdi.so.1 ({detail}); install the evdi \
                 package for your distribution (Arch: evdi, Ubuntu: \
                 displaylink / evdi-dkms) and load the module with \
                 'modprobe evdi'"
            )));
        }

        // SAFETY: `handle` came from a successful dlopen and stays open until
        // `Drop`. Every `resolve!` names the signature evdi declares for that
        // symbol, and a missing symbol is reported instead of guessed.
        let lib = Self {
            handle,
            get_lib_version: resolve!(handle, c"evdi_get_lib_version", ffi::FnGetLibVersion),
            check_device: resolve!(handle, c"evdi_check_device", ffi::FnCheckDevice),
            open: resolve!(handle, c"evdi_open", ffi::FnOpen),
            open_attached_to: resolve!(handle, c"evdi_open_attached_to", ffi::FnOpenAttachedTo),
            close: resolve!(handle, c"evdi_close", ffi::FnClose),
            connect2: resolve!(handle, c"evdi_connect2", ffi::FnConnect2),
            disconnect: resolve!(handle, c"evdi_disconnect", ffi::FnDisconnect),
            register_buffer: resolve!(handle, c"evdi_register_buffer", ffi::FnRegisterBuffer),
            unregister_buffer: resolve!(handle, c"evdi_unregister_buffer", ffi::FnUnregisterBuffer),
            request_update: resolve!(handle, c"evdi_request_update", ffi::FnRequestUpdate),
            grab_pixels: resolve!(handle, c"evdi_grab_pixels", ffi::FnGrabPixels),
            handle_events: resolve!(handle, c"evdi_handle_events", ffi::FnHandleEvents),
            get_event_ready: resolve!(handle, c"evdi_get_event_ready", ffi::FnGetEventReady),
        };
        lib.check_version()?;
        Ok(lib)
    }

    fn check_version(&self) -> Result<(), DisplayError> {
        let mut version = ffi::evdi_lib_version {
            version_major: 0,
            version_minor: 0,
            version_patchlevel: 0,
        };
        // SAFETY: `version` is a valid out-parameter owned by this call.
        unsafe { (self.get_lib_version)(&mut version) };
        if version.version_major != 1 {
            return Err(DisplayError::Backend(format!(
                "libevdi {} is not ABI-compatible with this backend (expected \
                 1.x)",
                version.version_major
            )));
        }
        tracing::debug!(
            major = version.version_major,
            minor = version.version_minor,
            patch = version.version_patchlevel,
            "loaded libevdi"
        );
        Ok(())
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        // SAFETY: `self.handle` came from dlopen and all device handles were
        // closed before the backend is dropped.
        unsafe { ffi::dlclose(self.handle) };
    }
}

/// Events the kernel queues for one output. Handlers only record facts; all
/// evdi calls happen from [`EvdiOutput::next_frame`] so nothing is re-entrant.
#[derive(Default)]
struct Events {
    mode: Option<ffi::evdi_mode>,
    update_ready: bool,
    dpms_on: Option<bool>,
}

impl Events {
    fn context(&mut self) -> ffi::evdi_event_context {
        ffi::evdi_event_context {
            dpms_handler: Some(on_dpms),
            mode_changed_handler: Some(on_mode_changed),
            update_ready_handler: Some(on_update_ready),
            crtc_state_handler: None,
            cursor_set_handler: None,
            cursor_move_handler: None,
            ddcci_data_handler: None,
            user_data: ptr::from_mut(self).cast(),
        }
    }
}

unsafe extern "C" fn on_dpms(dpms_mode: c_int, user_data: *mut c_void) {
    // SAFETY: `user_data` is the `Events` the context was created from, and
    // outlives the call (see `Events::context`). Handlers only write fields;
    // nothing here may panic across the FFI boundary.
    let events = unsafe { (user_data as *mut Events).as_mut() };
    let Some(events) = events else { return };
    events.dpms_on = Some(dpms_mode == 0);
}

unsafe extern "C" fn on_mode_changed(mode: ffi::evdi_mode, user_data: *mut c_void) {
    // SAFETY: see `on_dpms`.
    let events = unsafe { (user_data as *mut Events).as_mut() };
    let Some(events) = events else { return };
    events.mode = Some(mode);
}

unsafe extern "C" fn on_update_ready(_buffer_id: c_int, user_data: *mut c_void) {
    // SAFETY: see `on_dpms`.
    let events = unsafe { (user_data as *mut Events).as_mut() };
    let Some(events) = events else { return };
    events.update_ready = true;
}

/// The evdi request/grab handshake, kept free of FFI so the contract can be
/// unit-tested (B-004).
///
/// evdi only allows grabbing when it has granted an update: either
/// `evdi_request_update` returned `true`, or an `update_ready` event arrived.
/// Grabbing at any other time reads stale pixels, and never requesting at all
/// stalls the compositor (B-002).
#[derive(Debug, Default)]
struct UpdateGate {
    /// A request is outstanding; wait for `update_ready`.
    awaiting_update: bool,
    /// evdi granted a grab that has not been consumed yet.
    ready_to_grab: bool,
}

impl UpdateGate {
    /// A mode change invalidates both halves: the old buffer and any grant
    /// that referred to it are gone.
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// True when the caller should issue `evdi_request_update` now.
    fn should_request(&self, buffer_registered: bool) -> bool {
        buffer_registered && !self.awaiting_update && !self.ready_to_grab
    }

    /// Record the boolean returned by `evdi_request_update`.
    fn on_request_result(&mut self, ready: bool) {
        if ready {
            self.ready_to_grab = true;
        } else {
            self.awaiting_update = true;
        }
    }

    /// Record an `update_ready` event.
    fn on_update_ready(&mut self) {
        self.awaiting_update = false;
        self.ready_to_grab = true;
    }

    /// Consume the grant. True exactly once per grant, so a failed grab
    /// re-requests instead of spinning on stale pixels.
    fn take_grant(&mut self) -> bool {
        std::mem::take(&mut self.ready_to_grab)
    }
}

/// One opened evdi node (`/dev/dri/cardN`) connected to a virtual monitor.
struct EvdiOutput {
    id: OutputId,
    handle: ffi::EvdiHandle,
    lib: std::sync::Arc<Lib>,
    edid: Vec<u8>,
    buffer: Vec<u8>,
    buffer_registered: bool,
    /// Mode as last reported by the kernel; `None` until the compositor
    /// enables the output.
    mode: Option<DisplayMode>,
    /// Pixel layout of the capture buffer for the current mode. evdi can
    /// report either BGRA or RGBA depending on what the compositor rendered.
    format: PixelFormat,
    events: Events,
    gate: UpdateGate,
    raw_rects: [ffi::evdi_rect; MAX_DIRTS],
    dirty: Vec<DirtyRect>,
    started: Instant,
}

impl std::fmt::Debug for EvdiOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvdiOutput")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("buffer_registered", &self.buffer_registered)
            .field("gate", &self.gate)
            .finish_non_exhaustive()
    }
}

impl EvdiOutput {
    fn mode_from_raw(raw: &ffi::evdi_mode) -> Result<(DisplayMode, PixelFormat), DisplayError> {
        if raw.width <= 0 || raw.height <= 0 {
            return Err(DisplayError::Backend(format!(
                "evdi reported an invalid mode {width}x{height}",
                width = raw.width,
                height = raw.height
            )));
        }
        if raw.bits_per_pixel != 32 {
            return Err(DisplayError::Backend(format!(
                "evdi reported pixel format 0x{:08x} ({} bpp), but this \
                 backend only handles 32-bit BGRA/RGBA (AR24/XR24/AB24/XB24)",
                raw.pixel_format, raw.bits_per_pixel
            )));
        }
        let format = match raw.pixel_format {
            FOURCC_AR24 | FOURCC_XR24 => PixelFormat::Bgra8,
            FOURCC_AB24 | FOURCC_XB24 => PixelFormat::Rgba8,
            other => {
                return Err(DisplayError::Backend(format!(
                    "evdi reported unsupported pixel format 0x{other:08x} \
                     (32 bpp); expected AR24/XR24 (BGRA) or AB24/XB24 (RGBA)"
                )));
            }
        };
        let Some(refresh_mhz) = u32::try_from(raw.refresh_rate)
            .ok()
            .and_then(|hz| hz.checked_mul(1_000))
        else {
            return Err(DisplayError::Backend(format!(
                "evdi reported refresh rate {} Hz",
                raw.refresh_rate
            )));
        };
        Ok((
            DisplayMode {
                width: raw.width as u16,
                height: raw.height as u16,
                refresh_mhz,
            },
            format,
        ))
    }

    /// (Re)allocate and register the capture buffer for `mode`.
    fn resize_buffer(&mut self, mode: DisplayMode) {
        if self.buffer_registered {
            // SAFETY: `self.handle` is a live evdi handle and id 0 was
            // registered.
            unsafe { (self.lib.unregister_buffer)(self.handle, 0) };
            self.buffer_registered = false;
        }
        let stride = usize::from(mode.width) * 4;
        self.buffer.resize(stride * usize::from(mode.height), 0);
        let buffer = ffi::evdi_buffer {
            id: 0,
            buffer: self.buffer.as_mut_ptr().cast(),
            width: c_int::from(mode.width),
            height: c_int::from(mode.height),
            stride: stride as c_int,
            rects: ptr::null_mut(),
            rect_count: 0,
        };
        // SAFETY: `self.handle` is a live evdi handle; `buffer` borrows
        // `self.buffer`, which outlives the registration (it is only
        // unregistered in this method or in `Drop`).
        unsafe { (self.lib.register_buffer)(self.handle, buffer) };
        self.buffer_registered = true;
        self.gate.reset();
        tracing::debug!(?mode, "evdi registered a capture buffer");
    }

    /// Ask evdi for the next update. `true` means pixels were grabbed into
    /// `self.buffer` and `self.dirty` describes what changed.
    fn grab(&mut self) -> bool {
        if !self.buffer_registered {
            return false;
        }
        let mut count = MAX_DIRTS as c_int;
        // SAFETY: `self.handle` is live, buffer 0 is registered with a live
        // allocation, and `raw_rects`/`count` are valid out-parameters.
        unsafe { (self.lib.grab_pixels)(self.handle, self.raw_rects.as_mut_ptr(), &mut count) };
        if count <= 0 {
            // A failed grab (mode changed between request and grab) leaves the
            // buffer stale; the caller re-requests after handling the mode.
            return false;
        }
        let Some(mode) = self.mode else {
            return false;
        };
        let (width, height) = (u32::from(mode.width), u32::from(mode.height));
        self.dirty.clear();
        for raw in &self.raw_rects[..count as usize] {
            let (x1, y1, x2, y2) = (raw.x1, raw.y1, raw.x2, raw.y2);
            if x1 < 0 || y1 < 0 || x2 <= x1 || y2 <= y1 {
                continue;
            }
            // Clamp: kernel rectangles are trusted but cheap to defend.
            let x = (x1 as u32).min(width);
            let y = (y1 as u32).min(height);
            let w = (x2 as u32).min(width).saturating_sub(x);
            let h = (y2 as u32).min(height).saturating_sub(y);
            if w == 0 || h == 0 {
                continue;
            }
            self.dirty.push(DirtyRect {
                x,
                y,
                width: w,
                height: h,
            });
        }
        !self.dirty.is_empty()
    }

    /// Request the next update if the gate says one is due.
    fn pump(&mut self) {
        if !self.gate.should_request(self.buffer_registered) {
            return;
        }
        // SAFETY: `self.handle` is a live evdi handle and buffer 0 is
        // registered.
        let ready = unsafe { (self.lib.request_update)(self.handle, 0) };
        self.gate.on_request_result(ready);
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        let deadline = Instant::now() + timeout;
        loop {
            // Apply a mode the kernel announced since the last iteration.
            if let Some(raw) = self.events.mode.take() {
                let (mode, format) = Self::mode_from_raw(&raw)?;
                tracing::info!(?mode, ?format, "evdi compositor switched mode");
                self.mode = Some(mode);
                self.format = format;
                self.resize_buffer(mode);
            }

            if self.events.update_ready {
                self.events.update_ready = false;
                self.gate.on_update_ready();
            }

            self.pump();

            // The grant is consumed whether or not the grab produced pixels,
            // so a failed grab re-requests instead of spinning on stale data.
            let grabbed = self.gate.take_grant() && self.grab();
            // Re-arm before returning the frame so a request stays
            // outstanding while the caller encodes and sends it: the update
            // handshake is meant to be continuous, and a request only made on
            // the next call leaves a gap of one frame.
            self.pump();
            if grabbed && let Some(mode) = self.mode {
                let stride = usize::from(mode.width) * 4;
                return Ok(Some(CapturedFrame {
                    mode,
                    format: self.format,
                    stride,
                    data: &self.buffer[..stride * usize::from(mode.height)],
                    pts_us: u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX),
                    dirty_rects: &self.dirty,
                }));
            }

            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }

            // SAFETY: `self.handle` is a live evdi handle.
            let fd = unsafe { (self.lib.get_event_ready)(self.handle) };
            if fd < 0 {
                return Err(DisplayError::Backend(
                    "evdi did not return a pollable event fd".to_owned(),
                ));
            }

            let remaining = deadline - now;
            let mut poll_fds = [libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            }];
            let ready = unsafe {
                libc::poll(
                    poll_fds.as_mut_ptr(),
                    1,
                    remaining.as_millis().min(i32::MAX as u128) as c_int,
                )
            };
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(DisplayError::Io(err));
            }
            if ready == 0 {
                continue;
            }

            let mut context = self.events.context();
            // SAFETY: `self.handle` is live and `context.user_data` points at
            // `self.events`, which outlives the call.
            unsafe { (self.lib.handle_events)(self.handle, &mut context) };
        }
    }
}

impl Drop for EvdiOutput {
    fn drop(&mut self) {
        if self.buffer_registered {
            // SAFETY: `self.handle` is live and buffer 0 was registered.
            unsafe { (self.lib.unregister_buffer)(self.handle, 0) };
            self.buffer_registered = false;
        }
        // SAFETY: `self.handle` is live; disconnect is idempotent.
        unsafe { (self.lib.disconnect)(self.handle) };
        // SAFETY: `self.handle` came from evdi_open/evdi_open_attached_to and
        // is closed exactly once, here.
        unsafe { (self.lib.close)(self.handle) };
    }
}

/// evdi-based [`DisplayBackend`] (Linux only).
///
/// Each [`DisplayBackend::create_output`] takes one evdi node: an available
/// one if the module pre-created nodes (`modprobe evdi
/// initial_device_count=N`), otherwise it asks the kernel module to create a
/// new one, which needs root. See `docs/PLATFORMS.md` and risk R-013 for the
/// packaging story.
#[derive(Debug)]
pub struct EvdiBackend {
    lib: std::sync::Arc<Lib>,
    outputs: Vec<EvdiOutput>,
    /// Device indexes this backend has open, mirroring the library's global
    /// `card_usage` table so one backend never opens the same card twice.
    used_indexes: HashSet<usize>,
    started: Instant,
}

impl EvdiBackend {
    /// Load `libevdi.so.1` and prepare the backend.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the library is missing, too old,
    /// or ABI-incompatible.
    pub fn new() -> Result<Self, DisplayError> {
        let lib = Lib::open()?;
        Ok(Self {
            lib: std::sync::Arc::new(lib),
            outputs: Vec::new(),
            used_indexes: HashSet::new(),
            started: Instant::now(),
        })
    }

    fn open_device(&mut self) -> Result<(OutputId, ffi::EvdiHandle), DisplayError> {
        if let Some(found) = self.open_available_node() {
            return Ok(found);
        }

        // No free node: ask the module to create one. This writes to
        // /sys/devices/evdi/add and needs root, so it usually only works for
        // pre-created nodes in production (see PLATFORMS.md).
        // SAFETY: NULL asks the library to create a generic device; it owns
        // the returned handle.
        let handle = unsafe { (self.lib.open_attached_to)(ptr::null()) };
        if handle.is_null() {
            return Err(DisplayError::Backend(
                "no evdi device is available and creating one needs root; \
                 either load the module with 'modprobe evdi \
                 initial_device_count=1' or allow the daemon to create nodes \
                 (docs/PLATFORMS.md)"
                    .to_owned(),
            ));
        }

        // We reached this point only when no node was available, so the first
        // AVAILABLE index we do not use yet is the one that was just created.
        if let Some((index, _)) = self.scan_available_node() {
            let id = OutputId::from_raw(index as u32);
            self.used_indexes.insert(index);
            return Ok((id, handle));
        }

        // The node exists but we cannot map it to a card index; keep the
        // handle with a synthetic id outside the card range.
        let id = OutputId::from_raw(EVDI_USAGE_LEN as u32);
        Ok((id, handle))
    }

    fn scan_available_node(&self) -> Option<(usize, ())> {
        for index in 0..EVDI_USAGE_LEN {
            if self.used_indexes.contains(&index) {
                continue;
            }
            // SAFETY: `index` is in the library's valid range.
            let status = unsafe { (self.lib.check_device)(index as c_int) };
            if status == ffi::AVAILABLE {
                return Some((index, ()));
            }
        }
        None
    }

    fn open_available_node(&mut self) -> Option<(OutputId, ffi::EvdiHandle)> {
        let (index, ()) = self.scan_available_node()?;
        // SAFETY: `index` is in the library's valid range.
        let handle = unsafe { (self.lib.open)(index as c_int) };
        if handle.is_null() {
            return None;
        }
        self.used_indexes.insert(index);
        Some((OutputId::from_raw(index as u32), handle))
    }
}

impl DisplayBackend for EvdiBackend {
    fn name(&self) -> &'static str {
        "evdi"
    }

    fn create_output(
        &mut self,
        name: &str,
        modes: &[DisplayMode],
        preferred: DisplayMode,
    ) -> Result<OutputId, DisplayError> {
        let edid = build_edid(name, modes, preferred)?;

        let (id, handle) = self.open_device()?;
        let (area_limit, pps_limit) = connect_limits(modes, preferred);

        let output = EvdiOutput {
            id,
            handle,
            lib: std::sync::Arc::clone(&self.lib),
            edid,
            buffer: Vec::new(),
            buffer_registered: false,
            mode: None,
            format: PixelFormat::Bgra8,
            events: Events::default(),
            gate: UpdateGate::default(),
            raw_rects: [ffi::evdi_rect {
                x1: 0,
                y1: 0,
                x2: 0,
                y2: 0,
            }; MAX_DIRTS],
            dirty: Vec::with_capacity(MAX_DIRTS),
            started: self.started,
        };

        // SAFETY: `handle` is live and `output.edid` outlives the connection
        // (it is only dropped in `destroy_output`/`Drop`).
        unsafe {
            (self.lib.connect2)(
                output.handle,
                output.edid.as_ptr(),
                output.edid.len() as c_uint,
                area_limit,
                pps_limit,
            );
        }
        self.outputs.push(output);
        Ok(id)
    }

    fn next_frame(
        &mut self,
        id: OutputId,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        let output = self
            .outputs
            .iter_mut()
            .find(|output| output.id == id)
            .ok_or(DisplayError::OutputNotFound(id))?;
        output.next_frame(timeout)
    }

    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>, DisplayError> {
        let output = self
            .outputs
            .iter()
            .find(|output| output.id == id)
            .ok_or(DisplayError::OutputNotFound(id))?;
        Ok(output.mode)
    }

    fn destroy_output(&mut self, id: OutputId) -> Result<(), DisplayError> {
        let Some(index) = self.outputs.iter().position(|output| output.id == id) else {
            return Err(DisplayError::OutputNotFound(id));
        };
        // Dropping disconnects, unregisters the buffer and closes the handle.
        self.outputs.remove(index);
        self.used_indexes.remove(&(id.as_raw() as usize));
        Ok(())
    }
}

impl Drop for EvdiBackend {
    fn drop(&mut self) {
        for output in self.outputs.drain(..) {
            drop(output);
        }
        self.used_indexes.clear();
    }
}

// SAFETY: every evdi handle and buffer is owned by exactly one `EvdiOutput`,
// which is only accessed through `&mut self` of the backend. The library
// handle is shared behind `Arc<Lib>` and only dispatches ioctls.
unsafe impl Send for EvdiBackend {}

/// Pixel-area and pixels-per-second limits for `evdi_connect2`, sized for the
/// largest advertised mode at its refresh rate.
fn connect_limits(modes: &[DisplayMode], preferred: DisplayMode) -> (u32, u32) {
    let area_for =
        |mode: DisplayMode| -> u32 { u32::from(mode.width).saturating_mul(u32::from(mode.height)) };
    let area = modes.iter().copied().map(area_for).max().unwrap_or(1);
    let refresh = modes
        .iter()
        .copied()
        .map(|mode| mode.refresh_mhz)
        .max()
        .unwrap_or(preferred.refresh_mhz);
    let pps = area.saturating_mul(refresh / 1_000).max(1);
    (area.max(1), pps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_limits_cover_the_largest_mode() {
        let modes = [
            DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 60_000,
            },
            DisplayMode {
                width: 1280,
                height: 800,
                refresh_mhz: 60_000,
            },
        ];
        let (area, pps) = connect_limits(&modes, modes[0]);
        assert_eq!(area, 2_400_000);
        assert_eq!(pps, 144_000_000);
    }

    #[test]
    fn connect_limits_survive_degenerate_lists() {
        let (area, pps) = connect_limits(
            &[],
            DisplayMode {
                width: 640,
                height: 480,
                refresh_mhz: 60_000,
            },
        );
        // An empty list is rejected earlier by `build_edid`; the limit math
        // still has to stay positive and must not overflow.
        assert_eq!(area, 1);
        assert_eq!(pps, 60);
    }

    #[test]
    fn parses_kernel_modes() {
        let raw = ffi::evdi_mode {
            width: 2000,
            height: 1200,
            refresh_rate: 60,
            bits_per_pixel: 32,
            pixel_format: FOURCC_AR24,
        };
        let (mode, format) = EvdiOutput::mode_from_raw(&raw).expect("valid mode");
        assert_eq!(
            mode,
            DisplayMode {
                width: 2000,
                height: 1200,
                refresh_mhz: 60_000
            }
        );
        assert_eq!(format, PixelFormat::Bgra8);

        let odd = ffi::evdi_mode {
            width: 1920,
            height: 1080,
            refresh_rate: 144,
            bits_per_pixel: 32,
            pixel_format: FOURCC_XR24,
        };
        let (mode, format) = EvdiOutput::mode_from_raw(&odd).expect("XR24 is also BGRA");
        assert_eq!(
            mode,
            DisplayMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 144_000
            }
        );
        assert_eq!(format, PixelFormat::Bgra8);
    }

    #[test]
    fn parses_rgba_kernel_modes() {
        for pixel_format in [FOURCC_AB24, FOURCC_XB24] {
            let raw = ffi::evdi_mode {
                width: 2000,
                height: 1200,
                refresh_rate: 60,
                bits_per_pixel: 32,
                pixel_format,
            };
            let (mode, format) = EvdiOutput::mode_from_raw(&raw).expect("AB24/XB24 are RGBA");
            assert_eq!(
                mode,
                DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000
                }
            );
            assert_eq!(format, PixelFormat::Rgba8, "fourcc 0x{pixel_format:08x}");
        }
    }

    #[test]
    fn rejects_unsupported_pixel_formats() {
        let raw = ffi::evdi_mode {
            width: 2000,
            height: 1200,
            refresh_rate: 60,
            bits_per_pixel: 16,
            pixel_format: 0x36314752, // RG16
        };
        let err = EvdiOutput::mode_from_raw(&raw).expect_err("16 bpp is unsupported");
        assert!(err.to_string().contains("32-bit"), "{err}");
    }

    #[test]
    fn loading_without_dependencies_reports_install_hints() {
        // On machines with libevdi and the module installed this succeeds; on
        // CI one or both are missing, and the error must tell the user what to
        // install. The module is checked before the library (B-016), so either
        // message is valid depending on which piece is absent.
        match EvdiBackend::new() {
            Ok(_) => {}
            Err(err) => {
                let message = err.to_string();
                assert!(
                    message.contains("libevdi.so.1") || message.contains("kernel module"),
                    "error should name the missing piece: {message}"
                );
                assert!(
                    message.contains("modprobe"),
                    "error should explain how to load the module: {message}"
                );
            }
        }
    }

    #[test]
    fn gate_requests_only_when_no_update_is_outstanding() {
        let mut gate = UpdateGate::default();
        assert!(gate.should_request(true));
        gate.on_request_result(false);
        assert!(
            !gate.should_request(true),
            "an outstanding request must not be repeated"
        );
        assert!(!gate.take_grant());
        gate.on_update_ready();
        assert!(gate.take_grant());
        assert!(!gate.take_grant(), "a grant is consumed exactly once");
        assert!(
            gate.should_request(true),
            "after grabbing, the next update must be requested (B-002)"
        );
    }

    #[test]
    fn gate_grants_immediately_when_the_kernel_has_pixels() {
        let mut gate = UpdateGate::default();
        gate.on_request_result(true);
        assert!(gate.take_grant());
        assert!(!gate.take_grant());
        assert!(gate.should_request(true));
    }

    #[test]
    fn gate_never_requests_without_a_buffer() {
        let gate = UpdateGate::default();
        assert!(!gate.should_request(false));
    }

    #[test]
    fn gate_resets_on_mode_change() {
        let mut gate = UpdateGate::default();
        gate.on_request_result(true);
        gate.reset();
        assert!(
            !gate.take_grant(),
            "a grant from the old mode must not be reused"
        );
        assert!(gate.should_request(true));
    }
}
