//! `libretab-display-host`: the privileged half of the Windows display path.
//!
//! `SwDeviceCreate` and the driver's frame ring are administrator-only
//! (ADR-0033), while the daemon, protocol stack and networking stay
//! unprivileged (ADR-0034). This process is started elevated per session by the
//! installer's logon task. It owns the software device, applies mode lists and
//! duplicates the ring's section/event handles into the daemon over a local
//! named pipe.
//!
//! Windows only: on other platforms the binary exits with an explanatory
//! message so a workspace build still succeeds.

use std::process::ExitCode;

#[cfg(windows)]
mod server;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        server::run()
    }
    #[cfg(not(windows))]
    {
        eprintln!("libretab-display-host is a Windows-only binary");
        ExitCode::FAILURE
    }
}
