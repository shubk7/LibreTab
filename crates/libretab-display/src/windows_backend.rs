//! Windows [`DisplayBackend`] driven by the privileged display helper.
//!
//! The daemon is unprivileged, so it cannot create the software device or open
//! the driver's administrator-only frame ring. It talks to
//! `libretab-display-host` over a local pipe (ADR-0034) and receives the ring's
//! section and event as handles duplicated into its own process. This module
//! adapts that pair to the OS-neutral [`DisplayBackend`] trait.
//!
//! One helper owns one monitor, so this backend supports a single output.

use std::time::{Duration, Instant};

use libretab_proto::messages::DisplayMode;

use crate::edid::validate_and_order_modes;
use crate::windows_frames::WindowsFrameSource;
use crate::windows_helper::SharedHelperClient;
use crate::{CapturedFrame, DisplayBackend, DisplayError, OutputId};

/// How long to wait for the helper's pipe to appear when connecting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long `create_output` waits for the first frame ring after setting modes.
const RING_TIMEOUT: Duration = Duration::from_secs(15);
/// Retry interval while waiting for a ring or re-attaching after a change.
const RING_RETRY: Duration = Duration::from_millis(50);
/// The single output this backend exposes.
const OUTPUT_ID: OutputId = OutputId::from_raw(1);

/// A Windows virtual display whose device is owned by `libretab-display-host`.
pub struct WindowsDisplayBackend {
    helper: SharedHelperClient,
    output: Option<WindowsOutput>,
}

struct WindowsOutput {
    /// Attachment to the current ring; `None` while re-attaching after a
    /// generation change.
    source: Option<WindowsFrameSource>,
}

impl WindowsDisplayBackend {
    /// Connect to a running display helper and prepare an idle backend.
    ///
    /// # Errors
    /// Returns [`DisplayError::Backend`] when the helper does not appear within
    /// `timeout` or rejects the protocol.
    pub fn connect(timeout: Duration) -> Result<Self, DisplayError> {
        let client = crate::windows_helper::HelperClient::connect(timeout)?;
        Ok(Self {
            helper: SharedHelperClient::new(client),
            output: None,
        })
    }

    /// Connect using the default timeout.
    ///
    /// # Errors
    /// Same as [`Self::connect`].
    pub fn connect_default() -> Result<Self, DisplayError> {
        Self::connect(CONNECT_TIMEOUT)
    }

    fn attach(&self, timeout: Duration) -> Result<WindowsFrameSource, DisplayError> {
        let deadline = Instant::now() + timeout;
        let pid = std::process::id();
        loop {
            let handles = self.helper.with_client(|client| client.attach(pid))?;
            if let Some(handles) = handles {
                let (section, event, info) = handles.into_parts();
                return WindowsFrameSource::from_handles(
                    section,
                    event,
                    info,
                    Box::new(self.helper.clone()),
                );
            }
            if Instant::now() >= deadline {
                return Err(DisplayError::Backend(
                    "the LibreTab display did not publish a frame ring".into(),
                ));
            }
            std::thread::sleep(RING_RETRY);
        }
    }

    /// Re-attach when the helper reports a new ring generation.
    ///
    /// Runs before the source is borrowed for a frame, so the mutable update
    /// does not overlap the returned `CapturedFrame` borrow.
    fn ensure_current_source(&mut self) -> Result<(), DisplayError> {
        enum State {
            Ready,
            Attach,
            Drop,
        }
        let state = {
            let Some(output) = self.output.as_ref() else {
                return Ok(());
            };
            let info = self.helper.with_client(|client| client.frame_info())?;
            match &output.source {
                Some(source) => {
                    if info.generation == 0 {
                        State::Drop
                    } else if source.info().generation != info.generation {
                        State::Attach
                    } else {
                        State::Ready
                    }
                }
                None => {
                    if info.generation == 0 {
                        State::Ready
                    } else {
                        State::Attach
                    }
                }
            }
        };
        match state {
            State::Ready => Ok(()),
            State::Drop => {
                if let Some(output) = self.output.as_mut() {
                    output.source = None;
                }
                Ok(())
            }
            State::Attach => {
                let source = self.attach(RING_RETRY)?;
                if let Some(output) = self.output.as_mut() {
                    output.source = Some(source);
                }
                Ok(())
            }
        }
    }
}

impl DisplayBackend for WindowsDisplayBackend {
    fn name(&self) -> &'static str {
        "iddcx"
    }

    fn create_output(
        &mut self,
        _name: &str,
        modes: &[DisplayMode],
        preferred: DisplayMode,
    ) -> Result<OutputId, DisplayError> {
        if self.output.is_some() {
            return Err(DisplayError::TooManyOutputs);
        }
        let ordered = validate_and_order_modes(modes, preferred)?;
        self.helper
            .with_client(|client| client.set_modes(&ordered))?;
        let source = self.attach(RING_TIMEOUT)?;
        self.output = Some(WindowsOutput {
            source: Some(source),
        });
        Ok(OUTPUT_ID)
    }

    fn next_frame(
        &mut self,
        id: OutputId,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame<'_>>, DisplayError> {
        if id != OUTPUT_ID || self.output.is_none() {
            return Err(DisplayError::OutputNotFound(id));
        }
        // Attach or re-attach before borrowing the source for the frame.
        self.ensure_current_source()?;
        let Some(output) = self.output.as_mut() else {
            return Err(DisplayError::OutputNotFound(id));
        };
        let Some(source) = output.source.as_mut() else {
            return Ok(None);
        };
        match source.next_frame(timeout) {
            Ok(frame) => Ok(frame),
            // The ring changed between the generation check and the copy. The
            // next call sees the new generation and re-attaches; report an idle
            // frame now instead of mutating while the source is borrowed.
            Err(DisplayError::Stale) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn active_mode(&self, id: OutputId) -> Result<Option<DisplayMode>, DisplayError> {
        if id != OUTPUT_ID {
            return Err(DisplayError::OutputNotFound(id));
        }
        let info = self.helper.with_client(|client| client.frame_info())?;
        if info.generation == 0 || info.width == 0 {
            return Ok(None);
        }
        Ok(Some(DisplayMode {
            width: u16::try_from(info.width)
                .map_err(|_| DisplayError::Backend("frame width is out of range".into()))?,
            height: u16::try_from(info.height)
                .map_err(|_| DisplayError::Backend("frame height is out of range".into()))?,
            refresh_mhz: info.refresh_mhz,
        }))
    }

    fn destroy_output(&mut self, id: OutputId) -> Result<(), DisplayError> {
        if id != OUTPUT_ID || self.output.is_none() {
            return Err(DisplayError::OutputNotFound(id));
        }
        // Drop the mapping first so the helper can close the device cleanly.
        self.output = None;
        self.helper.with_client(|client| client.close())
    }
}
