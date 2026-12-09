//! Errors from virtual display backends and EDID generation.

use std::fmt;

use libretab_proto::error::MessageError;
use libretab_proto::messages::DisplayMode;

/// Opaque handle to a virtual output created by a [`DisplayBackend`](crate::DisplayBackend).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutputId(u32);

impl OutputId {
    /// Construct an `OutputId` from a backend-specific numeric identifier.
    #[must_use]
    pub const fn from_raw(id: u32) -> Self {
        Self(id)
    }

    /// Raw numeric identifier.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}

impl fmt::Display for OutputId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "output-{}", self.0)
    }
}

/// Errors returned by [`DisplayBackend`](crate::DisplayBackend) and [`build_edid`](crate::build_edid).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DisplayError {
    /// The mode list is empty, invalid, or does not include the preferred mode.
    #[error("invalid mode list: {0}")]
    InvalidModeList(String),

    /// One of the display modes failed protocol validation.
    #[error("invalid display mode {mode:?}: {source}")]
    InvalidMode {
        /// The offending mode.
        mode: DisplayMode,
        /// Underlying validation error.
        source: MessageError,
    },

    /// A mode cannot be represented in an EDID 1.4 detailed timing descriptor.
    #[error("cannot encode mode {width}x{height}@{refresh_mhz} mHz in EDID: {reason}")]
    Edid {
        /// Horizontal resolution.
        width: u16,
        /// Vertical resolution.
        height: u16,
        /// Refresh rate in millihertz.
        refresh_mhz: u32,
        /// Why EDID encoding failed.
        reason: &'static str,
    },

    /// The caller passed an unknown or already destroyed [`OutputId`].
    #[error("unknown display output {0}")]
    OutputNotFound(OutputId),

    /// Mode switching is not supported or the requested mode is not in the output's mode list.
    #[error("unsupported mode {0:?}")]
    UnsupportedMode(DisplayMode),

    /// The backend reached its limit on concurrent outputs.
    #[error("maximum number of virtual outputs reached")]
    TooManyOutputs,

    /// The display was re-created with a new ring; the caller must reopen the
    /// frame source.
    #[error("the display was re-created; reopen the frame source")]
    Stale,

    /// An OS or driver error from the underlying backend.
    #[error("display backend error: {0}")]
    Backend(String),

    /// An underlying I/O error.
    #[error("display I/O error: {0}")]
    Io(#[from] std::io::Error),
}
