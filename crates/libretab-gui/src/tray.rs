//! Platform tray icon for the dashboard.
//!
//! Linux uses a StatusNotifierItem icon (KDE's tray); Windows has no tray yet.
//! Both modules expose the same [`Status`] and [`Handle`] types so the worker
//! and the rest of the UI stay platform-independent. The tray is optional: if
//! it cannot be created the dashboard keeps working as a normal window.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(not(unix))]
mod unsupported;
#[cfg(not(unix))]
pub use unsupported::*;
