//! Windows notification-area tray icon for the dashboard.
//!
//! `tray-icon` must be created on the thread that runs the Win32 message loop,
//! which is Slint's UI thread. [`spawn`] therefore runs before `run_event_loop`,
//! creates the icon there, and keeps both the icon and a Slint [`Timer`] alive
//! for the life of the process. The timer polls the menu channels; the worker
//! thread only sends a refresh signal over a plain channel, so it never touches
//! a Win32 handle.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::{Timer, TimerMode};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::Command;

/// State shared between the worker thread (writer) and the menu (reader).
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Short state line, e.g. `idle` or `streaming to Galaxy Tab`.
    pub text: String,
    /// Whether a session is active, which enables "Disconnect".
    pub streaming: bool,
}

/// Live tray handle kept by the dashboard worker.
///
/// The icon itself lives on the UI thread; this only holds the channel that
/// asks it to re-read [`Status`].
pub struct Handle {
    refresh: Sender<()>,
}

impl Handle {
    /// Repaint the menu after the daemon state changed.
    pub fn refresh(&self) {
        let _ = self.refresh.send(());
    }
}

/// Create the tray icon on the UI thread.
///
/// Returns `None` when Explorer is not reachable (for example in a service
/// session) or the icon cannot be created; the caller then keeps the window
/// visible. Must be called before the Slint event loop runs, and on the same
/// thread that will run it.
pub fn spawn(commands: Sender<Command>, status: Arc<Mutex<Status>>) -> Option<Handle> {
    let (refresh_tx, refresh_rx) = mpsc::channel();

    let menu = Menu::new();
    let open = MenuItem::new("Open dashboard", true, None);
    let status_item = MenuItem::new("libretabd is not running", false, None);
    let disconnect = MenuItem::new("Disconnect", false, None);
    let quit = MenuItem::new("Quit dashboard", true, None);
    menu.append_items(&[
        &open,
        &status_item,
        &PredefinedMenuItem::separator(),
        &disconnect,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;

    let tray = TrayIconBuilder::new()
        .with_tooltip("LibreTab")
        .with_icon(icon()?)
        .with_menu(Box::new(menu))
        .build()
        .map_err(|err| eprintln!("libretab-gui: system tray unavailable ({err})"))
        .ok()?;

    // The callback owns the icon so it lives as long as the timer. Slint
    // timers started before a context exists are moved into the context when
    // the event loop starts, so this works from here.
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        while refresh_rx.try_recv().is_ok() {
            let snapshot = status
                .lock()
                .map(|status| status.clone())
                .unwrap_or_default();
            status_item.set_text(escape_label(&snapshot.text));
            disconnect.set_enabled(snapshot.streaming);
            let _ = tray.set_tooltip(Some(format!("LibreTab - {}", snapshot.text)));
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == *open.id() {
                let _ = commands.send(Command::Show);
            } else if event.id == *disconnect.id() {
                let _ = commands.send(Command::Disconnect);
            } else if event.id == *quit.id() {
                let _ = commands.send(Command::Quit);
            }
        }

        // Left-clicking the icon opens the dashboard; the right button opens
        // the menu. Double clicks are reported separately by Windows.
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let _ = commands.send(Command::Show);
                }
                _ => {}
            }
        }
    });
    // The timer must outlive `spawn`; it belongs to the UI thread and is not
    // replaced, so leaking this one word-sized handle is deliberate.
    std::mem::forget(timer);

    Some(Handle {
        refresh: refresh_tx,
    })
}

/// Windows menus treat `&` as the mnemonic marker; double it so names such as
/// "Tablet & Co" are shown literally.
fn escape_label(text: &str) -> String {
    text.replace('&', "&&")
}

/// Convert the shared ARGB pixmap to the RGBA format `tray-icon` expects.
fn icon() -> Option<Icon> {
    let argb = super::icon_argb();
    let rgba = argb
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[1], pixel[2], pixel[3], pixel[0]])
        .collect();
    Icon::from_rgba(rgba, 22, 22)
        .map_err(|err| eprintln!("libretab-gui: tray icon is invalid ({err})"))
        .ok()
}
