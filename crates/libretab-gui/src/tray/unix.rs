//! StatusNotifierItem tray icon for the dashboard.
//!
//! KDE shows the icon in its system tray and opens this menu on click. The
//! tray is optional: desktops without a StatusNotifierWatcher (stock GNOME)
//! return an error from `spawn`, and the dashboard keeps working as a normal
//! window. Menu callbacks only push a [`Command`] into the worker's channel, so
//! a slow daemon can never freeze the tray.
//!
//! The icon is an in-memory pixmap rather than a theme name, so the tray shows
//! the same glyph when running from `cargo run` before anything is installed.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use ksni::menu::{MenuItem, StandardItem};

use crate::Command;

/// State shared between the worker thread (writer) and the menu (reader).
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Short state line, e.g. `idle` or `streaming to Galaxy Tab`.
    pub text: String,
    /// Whether a session is active, which enables "Disconnect".
    pub streaming: bool,
}

pub struct Tray {
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

/// Live tray handle kept by the dashboard worker.
///
/// Wraps the ksni handle so the rest of the GUI does not depend on ksni and can
/// use the same `refresh` call on every platform.
pub struct Handle(ksni::blocking::Handle<Tray>);

impl Handle {
    /// Repaint the menu after the daemon state changed.
    pub fn refresh(&self) {
        let _ = self.0.update(|_| {});
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "libretab".to_owned()
    }

    fn title(&self) -> String {
        "LibreTab".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![icon()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let text = self
            .status
            .lock()
            .map(|status| status.text.clone())
            .unwrap_or_default();
        ksni::ToolTip {
            title: "LibreTab".to_owned(),
            description: text,
            ..ksni::ToolTip::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let status = self
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default();
        let open = self.commands.clone();
        let disconnect = self.commands.clone();
        let quit = self.commands.clone();

        vec![
            MenuItem::Standard(StandardItem {
                label: "Open dashboard".to_owned(),
                activate: Box::new(move |_| {
                    let _ = open.send(Command::Show);
                }),
                ..StandardItem::default()
            }),
            MenuItem::Standard(StandardItem {
                // A disabled item is the simplest state line: KDE renders it
                // greyed out and it cannot be activated.
                label: escape_label(&status.text),
                enabled: false,
                ..StandardItem::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "Disconnect".to_owned(),
                enabled: status.streaming,
                activate: Box::new(move |_| {
                    let _ = disconnect.send(Command::Disconnect);
                }),
                ..StandardItem::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "Quit dashboard".to_owned(),
                activate: Box::new(move |_| {
                    let _ = quit.send(Command::Quit);
                }),
                ..StandardItem::default()
            }),
        ]
    }
}

/// Spawn the tray in the background.
///
/// Returns `None` (and logs once to stderr) when the desktop has no
/// StatusNotifierWatcher; the caller then keeps the window visible.
pub fn spawn(commands: Sender<Command>, status: Arc<Mutex<Status>>) -> Option<Handle> {
    use ksni::blocking::TrayMethods;

    let tray = Tray { commands, status };
    // Do not assume the watcher exists: `--tray` starts hidden, and spawning
    // successfully without an icon would leave no way to open the window.
    match tray.spawn() {
        Ok(handle) => Some(Handle(handle)),
        Err(err) => {
            eprintln!("libretab-gui: system tray unavailable ({err})");
            None
        }
    }
}

/// ksni treats a single `_` as an access-key marker and hides it; double them
/// so peer names such as `Galaxy_Tab` survive.
fn escape_label(text: &str) -> String {
    text.replace('_', "__")
}

/// 22x22 monitor glyph in ARGB32 (network byte order).
fn icon() -> ksni::Icon {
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

    ksni::Icon {
        width: SIZE,
        height: SIZE,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;
    use std::sync::mpsc;

    fn tray_with(status: Status) -> (Tray, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        (
            Tray {
                commands: tx,
                status: Arc::new(Mutex::new(status)),
            },
            rx,
        )
    }

    fn labels(items: &[MenuItem<Tray>]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some(item.label.clone()),
                MenuItem::Separator => None,
                _ => None,
            })
            .collect()
    }

    #[test]
    fn menu_shows_state_and_only_enables_disconnect_while_streaming() {
        let (tray, _rx) = tray_with(Status {
            text: "streaming to Galaxy_Tab".to_owned(),
            streaming: true,
        });
        let items = tray.menu();
        assert_eq!(
            labels(&items),
            vec![
                "Open dashboard",
                "streaming to Galaxy__Tab",
                "Disconnect",
                "Quit dashboard"
            ]
        );
        let disconnect = items
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "Disconnect" => Some(item),
                _ => None,
            })
            .expect("disconnect item");
        assert!(disconnect.enabled);

        let (idle, _rx) = tray_with(Status {
            text: "idle".to_owned(),
            streaming: false,
        });
        let idle_items = idle.menu();
        let idle_disconnect = idle_items
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "Disconnect" => Some(item),
                _ => None,
            })
            .expect("disconnect item");
        assert!(!idle_disconnect.enabled);
    }

    #[test]
    fn icon_is_argb_pixels() {
        let icon = icon();
        assert_eq!(icon.width, 22);
        assert_eq!(icon.height, 22);
        assert_eq!(icon.data.len(), 22 * 22 * 4);
        // Top-left corner is transparent, the screen is opaque blue.
        assert_eq!(&icon.data[0..4], &[0, 0, 0, 0]);
        let screen = ((6 * 22 + 6) * 4) as usize;
        assert_eq!(&icon.data[screen..screen + 4], &[255, 59, 130, 246]);
    }
}
