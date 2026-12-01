//! Tier 2 check against a real evdi kernel module and a running compositor.
//!
//! This is not part of CI: it needs `evdi` loaded (with a node the test user
//! may open) and a desktop that will enable the new output. Run it manually
//! with `just evdi-test`, ideally while watching KDE's display settings.
//!
//! The desktop session is modified for the duration of the test: a virtual
//! monitor appears and then disappears again.
//!
//! One test on purpose: the evdi nodes are shared kernel resources, so two
//! tests running on different threads would connect the same card and steal
//! each other's connection (B-003).

#![cfg(unix)]

use std::time::{Duration, Instant};

use libretab_display::{DisplayBackend, EvdiBackend};
use libretab_proto::messages::DisplayMode;

fn tablet_modes() -> Vec<DisplayMode> {
    vec![
        DisplayMode {
            width: 2000,
            height: 1200,
            refresh_mhz: 60_000,
        },
        DisplayMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        DisplayMode {
            width: 1280,
            height: 800,
            refresh_mhz: 60_000,
        },
    ]
}

#[test]
#[ignore = "needs the evdi kernel module and a running compositor (Tier 2)"]
fn evdi_backend_creates_captures_and_cleans_up() {
    let mut backend = EvdiBackend::new().expect("load libevdi.so.1");
    let modes = tablet_modes();
    let id = backend
        .create_output("LibreTab", &modes, modes[0])
        .expect("create an evdi output");

    let deadline = Instant::now() + Duration::from_secs(45);
    let mut frames = 0u32;
    while Instant::now() < deadline && frames < 3 {
        let Some(frame) = backend
            .next_frame(id, Duration::from_secs(5))
            .expect("capture from evdi")
        else {
            continue;
        };
        assert!(
            modes.contains(&frame.mode),
            "unexpected mode {:?}",
            frame.mode
        );
        assert_eq!(
            frame.data.len(),
            frame.stride * usize::from(frame.mode.height),
            "buffer size must match stride * height"
        );
        assert!(frame.is_dirty(), "a captured frame should have dirty rects");
        assert_eq!(frame.stride, usize::from(frame.mode.width) * 4);
        assert!(
            frame.data.iter().any(|&byte| byte != 0),
            "the captured desktop should not be all zeros"
        );
        let mode = frame.mode;
        assert_eq!(backend.active_mode(id).expect("active mode"), Some(mode));
        frames += 1;
    }

    backend.destroy_output(id).expect("destroy the output");
    assert!(
        frames > 0,
        "no frames arrived within 45 s; check that the compositor enabled the \
         output (kscreen-doctor -o) and see spikes/s1-evdi/README.md"
    );

    // The node must be reusable after a destroy, and dropping the backend has
    // to disconnect cleanly (the extra monitor should disappear from KDE).
    let id = backend
        .create_output("LibreTab", &modes, modes[0])
        .expect("reuse the evdi node after destroy");
    backend
        .destroy_output(id)
        .expect("destroy the second output");
    drop(backend);
}
