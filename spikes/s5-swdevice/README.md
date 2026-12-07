# S5: Create the IddCx software device from Rust

**Question.** Can the production Rust host create the LibreTab software device with the `windows` crate, bind the production IddCx package, keep the monitor alive, and remove it again by closing the handle? Does the creating process need elevation?

**Why it matters.** ADR-0031 makes the daemon, not the WDK's `devgen` or a sample app, own the software device. S4 proved the API from Microsoft's sample host, but not the Rust binding, the production hardware ID, or the privilege boundary.

**Method.**

1. Build and stage the production driver in the Windows 11 dev VM. Remove its previous `ROOT\DEVGEN\LIBRETABIDD` device so only the new device is under test.
2. Build this standalone crate with `cargo build --release`. It calls `SwDeviceCreate` with enumerator `LibreTab`, instance `LibreTabIdd`, hardware ID `Root\LibreTabIdd`, and parent `HTREE\ROOT\0`.
3. Start the executable from an **elevated scheduled task**, holding the handle for 150 seconds. An SSH-started child dies with its session, so it is not a valid long-lived host. While it is running, query PnP and run `scripts/windows/check-display.ps1` in the console session.
4. Let the process exit and check the device, monitor and adapter again.
5. Run the same executable for five seconds from a scheduled task with `RunLevel Limited` and record the creation result.

The initial exploration used `winget install --id Rustlang.Rustup -e` and stable Rust 1.100.1. `just vm-toolchain win11` now installs the repo-pinned Rust 1.99.1 toolchain as well, so this setup is reproducible.

**Environment.**

- Host: CachyOS, libvirt/qemu, the persistent `win11` dev overlay.
- Guest: Windows 11 Home 26H2, build 26300; SDK/WDK 26100; production `LibreTabIdd` package staged as `oem2.inf`.
- Rust `windows` crate 0.62.2, `x86_64-pc-windows-msvc`.
- The test certificate is trusted only in this throwaway VM.

**Result. Works, with an administrator requirement (2026-12-07).**

- `SwDeviceCreate` returned a handle and the callback reported `S_OK`. PnP assigned `SWD\LibreTab\LibreTabIdd`.
- The production package bound automatically: `LibreTab Virtual Display`, `CM_PROB_NONE`. The console probe found the adapter at `\\.\DISPLAY13`, enumerated `2000x1200@60`, `1920x1080@60` and `1024x768@60`, and applied `2000x1200@60` successfully.
- Closing the handle removed the monitor and display adapter. The PnP node became `CM_PROB_PHANTOM`; a later create reused it and started normally.
- With a limited (non-elevated) token, creation failed immediately with `0x80070005` (`E_ACCESSDENIED`). This matches the API documentation: administrator access is required to enumerate a software device.

**Recommendation.**

- Use the production `IddCxDevice` RAII wrapper in `crates/libretab-display/src/swdevice.rs`; keep it alive for the monitor's lifetime and read the real instance ID from the callback rather than constructing it. `examples/swdevice.rs` is the standalone host used by `just vm-driver`, replacing devgen.
- Decide the privileged host shape before the Windows daemon milestone. A normal user-session dashboard cannot create the monitor directly. An elevated daemon or a small privileged service/helper is required; that choice is recorded as R-016, not decided by this spike.
- Keep the display probe in the interactive console session and the device host in a scheduled task. Killing either process is a valid removal test: Windows closes the handle and the monitor disappears.

The small crate here is the throwaway proof. The production implementation adds bounded waiting, safe callback-context ownership, error text and unit tests; it is what the VM harness now exercises end to end.
