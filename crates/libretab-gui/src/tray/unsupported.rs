//! Tray stand-in for platforms without a tray implementation.
//!
//! The dashboard's worker updates a [`Status`] every second and repaints the
//! menu through [`Handle::refresh`]. On a build that is neither Unix nor
//! Windows, [`spawn`] returns `None` and the dashboard shows a normal window.
//! `--tray` then falls back to a visible window.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use crate::Command;

/// State the tray would show. Kept so the worker and the UI stay identical to
/// the Linux build.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Short state line, e.g. `idle` or `streaming to Galaxy Tab`.
    pub text: String,
    /// Whether a session is active.
    pub streaming: bool,
}

/// No tray icon exists, so there is nothing to refresh.
pub struct Handle;

impl Handle {
    /// Repaint the menu after the daemon state changed (no-op here).
    pub fn refresh(&self) {}
}

/// There is no system tray on this platform yet; the caller keeps the window
/// visible.
pub fn spawn(_commands: Sender<Command>, _status: Arc<Mutex<Status>>) -> Option<Handle> {
    None
}
