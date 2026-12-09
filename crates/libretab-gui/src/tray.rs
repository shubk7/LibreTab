//! Platform tray icon for the dashboard.
//!
//! Linux uses a StatusNotifierItem icon (KDE's tray) and Windows uses a
//! notification-area icon. Both modules expose the same [`Status`] and
//! [`Handle`] types so the worker and the rest of the UI stay
//! platform-independent. The tray is optional: if it cannot be created the
//! dashboard keeps working as a normal window.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(any(unix, windows)))]
mod unsupported;
#[cfg(not(any(unix, windows)))]
pub use unsupported::*;

/// The tray glyph (a small monitor) as 22x22 ARGB32 pixels.
///
/// The pixmap is drawn in code rather than loaded from a theme so the tray
/// looks the same when running from `cargo run` before anything is installed.
/// Linux passes it to StatusNotifierItem as-is; Windows converts it to RGBA.
#[cfg(any(unix, windows))]
pub(crate) fn icon_argb() -> Vec<u8> {
    const SIZE: i32 = 22;
    let mut data = vec![0u8; (SIZE * SIZE * 4) as usize];
    let mut pixel = |x: i32, y: i32, color: [u8; 4]| {
        if (0..SIZE).contains(&x) && (0..SIZE).contains(&y) {
            let offset = ((y * SIZE + x) * 4) as usize;
            data[offset..offset + 4].copy_from_slice(&color);
        }
    };

    // Frame, screen and stand: opaque where drawn, transparent elsewhere.
    let frame = [255, 220, 225, 232];
    let screen = [255, 59, 130, 246];
    let stand = [255, 120, 128, 140];
    for y in 3..=14 {
        for x in 2..=16 {
            pixel(x, y, frame);
        }
    }
    for y in 5..=12 {
        for x in 4..=14 {
            pixel(x, y, screen);
        }
    }
    for y in 15..=16 {
        for x in 8..=10 {
            pixel(x, y, stand);
        }
    }
    for x in 5..=13 {
        pixel(x, 17, stand);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_22x22_argb_with_transparent_corners() {
        let data = icon_argb();
        assert_eq!(data.len(), 22 * 22 * 4);
        // Top-left is outside the monitor glyph.
        assert_eq!(&data[0..4], &[0, 0, 0, 0]);
        // A pixel inside the screen is opaque blue.
        let offset = ((8 * 22 + 8) * 4) as usize;
        assert_eq!(&data[offset..offset + 4], &[255, 59, 130, 246]);
    }
}
