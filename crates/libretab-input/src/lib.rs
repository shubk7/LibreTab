//! Turn decoded tablet input into operating-system pointer events.
//!
//! The tablet sends [`InputEvent`]s with normalized coordinates over the
//! session's input channel; this crate maps them onto the virtual output and
//! injects them. The public surface is the [`InputSink`] trait so the daemon can
//! be tested without a real device, plus the Linux uinput, layout and KWin
//! helpers.
//!
//! Platform notes: Linux creates uinput devices and assigns them to the virtual
//! output through KWin, because a compositor binds each tablet/touchscreen to one
//! output ([`kwin`], [`layout`]). Windows injects synthetic pointers through the
//! elevated display helper (see `docs/PROTOCOL.md` and ADR-0036).

use libretab_proto::input::InputEvent;
use thiserror::Error;

pub mod layout;

#[cfg(all(target_os = "linux", feature = "uinput"))]
pub mod kwin;

#[cfg(all(target_os = "linux", feature = "uinput"))]
pub mod uinput;

/// Anything that can consume decoded input events.
///
/// Implementations must not block the session reader: a uinput write is a
/// syscall, and failures are reported rather than retried.
pub trait InputSink: Send {
    /// Apply one event in tablet order.
    ///
    /// # Errors
    /// Fails when the underlying device rejects a write. The caller logs and
    /// keeps the session; input must never tear down a working stream.
    fn apply(&mut self, event: &InputEvent) -> Result<(), InputError>;
}

/// Why an input event could not be applied.
#[derive(Debug, Error)]
pub enum InputError {
    /// The virtual device could not be created or written to.
    #[error("input device: {0}")]
    Device(String),
    /// The virtual output's geometry is unknown, so coordinates cannot be
    /// mapped.
    #[error("output geometry: {0}")]
    Geometry(String),
    /// This build cannot inject this kind of event yet.
    #[error("input injection is not implemented for {0} on this platform")]
    Unsupported(&'static str),
}

/// An [`InputSink`] that discards events, for platforms and tests without
/// injection.
#[derive(Debug, Default)]
pub struct NullSink;

impl InputSink for NullSink {
    fn apply(&mut self, _event: &InputEvent) -> Result<(), InputError> {
        Ok(())
    }
}
