//! Virtual display backends, EDID generation, and frame capture.
//!
//! Each OS exposes a virtual monitor differently (`evdi` on Linux, `IddCx` on
//! Windows). Everything upstream of the capture boundary — EDID construction
//! from a tablet's advertised [`DisplayMode`] list, dirty-rectangle tracking,
//! and the encoding loop — talks only to [`DisplayBackend`].
//!
//! [`FakeDisplay`] implements [`DisplayBackend`] purely in memory so the full
//! host pipeline can run in CI without kernel modules or a compositor.

mod edid;
mod error;
#[cfg(unix)]
mod evdi;
mod fake;
mod frame;
#[cfg(windows)]
mod swdevice;
#[cfg(windows)]
mod windows_backend;
#[cfg(windows)]
mod windows_frames;
#[cfg(windows)]
pub mod windows_helper;

use std::time::Duration;

use libretab_proto::messages::DisplayMode;

pub use edid::build_edid;
pub use error::{DisplayError, OutputId};
#[cfg(unix)]
pub use evdi::EvdiBackend;
pub use fake::{FakeDisplay, FakeFrameBehavior};
pub use frame::{CapturedFrame, DirtyRect};
pub use libretab_encode::PixelFormat;
#[cfg(windows)]
pub use swdevice::{IddCxControl, IddCxDevice};
#[cfg(windows)]
pub use windows_backend::WindowsDisplayBackend;
#[cfg(windows)]
pub use windows_frames::{
    ConsumerStats, FrameInfo, FrameInfoSource, FrameStats, RingHandles, WindowsFrameSource,
    open_ring_handles,
};
#[cfg(windows)]
pub use windows_helper::{FrameHandles, HelperClient, SharedHelperClient};

/// A host virtual display backend.
///
/// Implementations manage one or more virtual outputs, advertise their
/// supported modes to the OS (typically via [`build_edid`]), and yield
/// captured frames without per-frame pixel buffer allocations.
pub trait DisplayBackend: Send {
    /// Human-readable backend name for logs and `libretab doctor` (for example
    /// `"evdi"`, `"iddcx"`, or `"fake"`).
    fn name(&self) -> &'static str;

    /// Create a virtual monitor advertising `modes` with `preferred` selected
    /// by default.
    ///
    /// `name` is used for the monitor name where the OS supports it (truncated
    /// to EDID limits).
    ///
    /// # Errors
    /// Returns [`DisplayError::InvalidModeList`] if `modes` is empty or does
    /// not contain `preferred`, or a backend-specific error if output creation
    /// fails.
    fn create_output(
        &mut self,
        name: &str,
        modes: &[DisplayMode],
        preferred: DisplayMode,
    ) -> Result<OutputId, DisplayError>;

    /// Wait up to `timeout` for the next frame on `id`.
    ///
    /// Returns `Ok(None)` if no frame arrived before `timeout`. Callers should
    /// check [`CapturedFrame::mode`] in case the OS compositor switched modes,
    /// and [`CapturedFrame::is_dirty`] before spending CPU/GPU time encoding an
    /// unchanged frame.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] if `id` is unknown or
    /// destroyed, or an OS/driver error if capture failed.
    fn next_frame(
        &mut self,
        id: OutputId,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError>;

    /// The mode currently active on `id` as chosen by the OS compositor, or
    /// `None` if the output is disabled/parked.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] if `id` is unknown or destroyed.
    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>, DisplayError>;

    /// Tear down the virtual output `id` and release its resources.
    ///
    /// # Errors
    /// Returns [`DisplayError::OutputNotFound`] if `id` is unknown or already
    /// destroyed.
    fn destroy_output(&mut self, id: OutputId) -> Result<(), DisplayError>;
}

/// A boxed backend is itself a backend, so callers can pick the backend at
/// runtime (for example `--display evdi` versus `--display fake`) without
/// making the whole capture pipeline generic over the choice.
impl<T: DisplayBackend + ?Sized> DisplayBackend for Box<T> {
    fn name(&self) -> &'static str {
        (**self).name()
    }

    fn create_output(
        &mut self,
        name: &str,
        modes: &[DisplayMode],
        preferred: DisplayMode,
    ) -> Result<OutputId, DisplayError> {
        (**self).create_output(name, modes, preferred)
    }

    fn next_frame(
        &mut self,
        id: OutputId,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        (**self).next_frame(id, timeout)
    }

    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>, DisplayError> {
        (**self).active_mode(id)
    }

    fn destroy_output(&mut self, id: OutputId) -> Result<(), DisplayError> {
        (**self).destroy_output(id)
    }
}
